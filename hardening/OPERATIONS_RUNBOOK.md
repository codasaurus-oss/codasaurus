# Operations Runbook: Graceful Drain and Ingress Backpressure

**Status:** Design proposal (no implementation in this change)  
**Scope:** `src/serve.rs`, `src/bot/worker.rs`, `src/bot/queue.rs`, `src/bot/mod.rs`, `src/bot_runtime.rs`  
**Constraint honored:** no `cargo` commands run; no `src/` edits; code read only.

This document is grounded in code read at branch `hardening/2026-11-29`, HEAD `eff8ea3`. Every claim cites `file:line`. Claims I cannot verify without running the system are labeled **UNVERIFIED-RUNTIME**.

---

## 1. Current Shutdown Sequence, Precisely

### 1.1 Entry and worker startup

- `main()` parses CLI and, for `serve`, builds a tokio runtime and blocks on `serve::serve(...)` (`src/main.rs:113-151`, runtime created at `149`, `block_on` at `150`).
- `serve()` initializes telemetry, creates the DB pool, syncs config, resolves bot config, applies offline mode, connects Redis, arms bootstrap if needed, builds the router, binds TCP, and serves (`src/serve.rs:42-144`).
- `build_router()` registers webhook/API/health routes, sets config pool, sets bot config, and always starts review workers via `bot::ensure_review_worker(pool)` (`src/serve.rs:159-194`). It logs "Review queue worker started" (`src/serve.rs:194`).
- `ensure_review_worker()` is idempotent via `WORKER_STARTED` atomic swap; first call invokes `worker::start_review_worker(pool)` (`src/bot/mod.rs:142-164`).

### 1.2 Worker and listener task lifetimes

- `start_review_worker()` calls `start_queue_listener()` then spawns `n` worker loops with `tokio::spawn` and drops the `JoinHandle`s (`src/bot/worker.rs:74-138`). `n` defaults to `min(REVIEW_PERMITS.available_permits(),4)` clamped to `1..=8` unless `CODASAURUS_QUEUE_WORKERS` is set (`src/bot/worker.rs:76-82`).
- `start_queue_listener()` is idempotent via `LISTENER_STARTED` atomic swap (`src/bot/worker.rs:20,26-29`). It reads `DATABASE_URL`; if missing, logs and returns, leaving polling as the only wake-up path (`src/bot/worker.rs:29-33`). Otherwise it spawns a detached task that maintains a dedicated `PgListener` connection, listens on `review_jobs_ready`, notifies waiters on notifications, reconnects on connection close/error, and also notifies every 30s timeout as a fallback scan (`src/bot/worker.rs:37-69`).
- Each worker loop: computes `timeout_secs` from `BotRuntimeConfig::default().review_timeout_secs` (`src/bot/worker.rs:90`, default 300s at `src/bot_runtime.rs:19`), computes `stale_secs = (timeout_secs as i64).saturating_add(120).max(600)` (`src/bot/worker.rs:92`), computes `batch_size` from `CODASAURUS_CLAIM_BATCH` clamped `1..=50` (`src/bot/worker.rs:93-98`), claims a batch (`src/bot/worker.rs:98`), processes jobs concurrently in a `JoinSet` and awaits all join results before next claim (`src/bot/worker.rs:99-118`), or idles on `QUEUE_NOTIFY` / 2s sleep (`src/bot/worker.rs:119-129`). Worker 0 runs periodic cleanup every ~30 idle ticks (`src/bot/worker.rs:121-124`, `src/bot/maintenance.rs:6-39`).
- `process_claimed_job()` spawns a heartbeat task that sleeps 10s then calls `queue::heartbeat(pool, id, &lease)`; it extends lease on success, breaks on lease loss, warns and continues on error (`src/bot/worker.rs:142-155`). Heartbeat handle is aborted on all terminal paths after processing (`src/bot/worker.rs:157-159,174-176,197-199,206-208,391-393`).
- `process_queued_review()` acquires a global review semaphore permit, takes a per-PR lock, runs review under `tokio::time::timeout(Duration::from_secs(timeout_secs), ...)` (`src/bot/worker.rs:266-313`), then records done/superseded/deferred/failed/dead based on outcome and lease ownership (`src/bot/worker.rs:314-389`).

No worker, listener, or heartbeat handle is stored in a shutdown registry. No `CancellationToken`, no `watch::Receiver<bool>`, no `JoinSet` owned by `serve()`, no signal is sent to workers on shutdown. This is visible by absence in `src/serve.rs:145-156` and by the detached spawns in `src/bot/worker.rs:37,86,113,145`.

### 1.3 SIGTERM/Ctrl+C sequence today

`shutdown_signal()` waits on Ctrl+C or SIGTERM (unix) and prints a shutdown message (`src/serve.rs:576-602`). It is passed to `axum::serve(...).with_graceful_shutdown(shutdown_signal())` (`src/serve.rs:145-150`).

Observed code order on signal:

1. `shutdown_signal()` completes after Ctrl+C or SIGTERM (`src/serve.rs:576-602`).
2. Axum graceful shutdown begins: server stops accepting new connections and waits for in-flight HTTP requests/connections to complete per axum/tower/hyper graceful shutdown semantics (**UNVERIFIED-RUNTIME** for exact in-flight request drain deadline; axum API is invoked at `src/serve.rs:145-150` but no explicit drain timeout is configured in code).
3. `axum::serve(...).await?` returns to `serve()` (`src/serve.rs:145-150`).
4. `serve()` closes the DB pool: `pool.close().await` (`src/serve.rs:152-154`).
5. `serve()` shuts down telemetry and returns `Ok(())` (`src/serve.rs:155-156`).
6. `main()`'s `rt.block_on(serve::serve(...))?` returns, then `main()` returns `Ok(())` (`src/main.rs:150,242`). The tokio runtime created at `main.rs:149` is dropped when `rt` goes out of scope at function end (**UNVERIFIED-RUNTIME** for exact drop timing relative to detached tasks; standard Rust scope drop applies).

### 1.4 State a job is left in

There is no code path that transitions running jobs on shutdown. The outcomes depend on where the job is when the runtime is torn down:

| Shutdown boundary | Job/side-effect state | Code evidence |
|---|---|---|
| HTTP request in webhook ingest before durable enqueue completes | Client may receive 503 on timeout/error; enqueue CTE may or may not have committed server-side if DB future was dropped mid-flight (**UNVERIFIED-RUNTIME**). | `src/bot/mod.rs:981-1063` |
| Job pending/failed in DB, not claimed | Row remains pending/failed with `run_at`/lease fields unchanged; reclaimable by next worker after startup. | `src/bot/queue.rs:245-277` claim query |
| Job claimed, heartbeat task alive, review in progress | After pool close, heartbeat DB updates fail and loop logs warnings (`src/bot/worker.rs:151`); after runtime drop, heartbeat/review tasks are aborted (**UNVERIFIED-RUNTIME**). No `mark_done`/`mark_failed`/`mark_superseded` runs. Row remains `status='running'` with `lease_id` set and `leased_until` at last successful heartbeat extension (up to 600s ahead; `src/bot/queue.rs:357-366`, `src/bot/worker.rs:147-150`). | `src/bot/worker.rs:142-155,314-389`; `src/serve.rs:152-156` |
| Job completed externally but final DB write not committed | Lease-gated finish returns false/LeaseLost on stale owner; row may be reclaimed after lease expiry. `mark_done`/`mark_superseded`/`mark_failed` require matching `id`, `lease_id`, `status='running'` (`src/bot/queue.rs:368-410,413-461`). | `src/bot/queue.rs:368-461` |

### 1.5 Observable user consequences

- **Missing review / delayed review:** A job interrupted mid-review remains `running` until its lease expires, then is reclaimed and retried by another worker. Delay is at least until `leased_until < NOW()` plus next claim cycle (`src/bot/queue.rs:248-277`, `src/bot/worker.rs:119-129`).
- **Duplicate review / duplicate external side effects:** After lease expiry reclaim, the same `(repo, pr_number, head_sha)` job can be executed again by a different worker (`src/bot/queue.rs:245-277` increments attempts and issues a new lease). The review pipeline may perform external GitHub side effects; idempotency of those side effects is **UNVERIFIED-RUNTIME** from scoped files (worker has SHA-claim defer/release and head-current checks: `src/bot/worker.rs:299-308,336-342,402-418`; external publish dedup lives under `src/bot/review/*`, outside this design read).
- **Webhook 503 ambiguity:** On enqueue timeout/error, handler returns 503 (`src/bot/mod.rs:1056-1063`). GitHub retries on 5xx; delivery dedupe exists via `webhook_deliveries`/CTE in `persist_job` (`src/bot/queue.rs:150-221`), so a retry becomes duplicate or enqueued depending on commit outcome. Server-side commit after client-visible timeout is **UNVERIFIED-RUNTIME**.

---

## 2. Lease Math

### 2.1 Actual numbers and code

| Parameter | Value | Source |
|---|---|---|
| Default review timeout | 300s | `src/bot_runtime.rs:19` (`CODASAURUS_REVIEW_TIMEOUT_SECS`, default 300) |
| Review timeout clamp | must be > 0, else default | `src/bot_runtime.rs:30-36` |
| Worker timeout used for review future | `BotRuntimeConfig::default().review_timeout_secs` at claim loop | `src/bot/worker.rs:90`, passed to `process_claimed_job(..., timeout_secs)` at `src/bot/worker.rs:113,141,264` and used by `tokio::time::timeout` at `src/bot/worker.rs:283` |
| Claim stale/lease window (`stale_secs`) | `(timeout_secs as i64).saturating_add(120).max(600)` | `src/bot/worker.rs:91-92` |
| Claim SQL lease extension | `leased_until = NOW() + ($2::bigint * INTERVAL '1 second')`, `$2 = stale_secs` | `src/bot/queue.rs:260-261,273-275` |
| Reclaim condition | `status='running' AND (leased_until IS NULL OR leased_until < NOW())` | `src/bot/queue.rs:250-251` |
| Heartbeat interval | 10s sleep before each heartbeat attempt | `src/bot/worker.rs:147` |
| Heartbeat extension | fixed `NOW() + INTERVAL '600 seconds'` | `src/bot/queue.rs:357-358` |
| Heartbeat validity | only when `id`, `lease_id` match and `status='running'` | `src/bot/queue.rs:356-366` |
| Default max attempts | 5 | `migrations/0027_review_queue_hardening.sql:4`, used by `mark_failed` caller at `src/bot/worker.rs:349-355,373-375` |

With defaults: `timeout_secs=300`, `stale_secs=(300+120).max(600)=600s`. Initial claim lease is 600s. Heartbeat extends to 600s every ~10s.

### 2.2 Two-worker ownership window

The queue uses lease-gated finalization: `mark_done`, `mark_superseded`, `defer_for_sha_claim`, and `mark_failed` update only rows where `id=$id AND lease_id::text=$lease_id AND status='running'` (`src/bot/queue.rs:368-461`). `claim_batch` atomically assigns a new `lease_id` UUID and increments attempts when reclaiming an expired running row (`src/bot/queue.rs:224-277`).

**Window A - normal healthy run (no dual ownership):** Worker A claims at `T0`, gets `lease_id=A`, `leased_until=T0+600`, `attempts+=1` (`src/bot/queue.rs:256-277`). Heartbeat runs every 10s and sets `leased_until=now+600` while lease still matches (`src/bot/worker.rs:147-153`, `src/bot/queue.rs:357-366`). Worker B cannot claim while `leased_until >= NOW()` because claim predicate requires expired/null lease for running rows (`src/bot/queue.rs:250-251`).

**Window B - lease expiry / heartbeat starvation (dual execution, single-row DB ownership at a time):** If Worker A stops heartbeating (process crash, runtime drop, DB outage longer than lease margin, or heartbeat task aborted/stuck; heartbeat errors only warn and continue at `src/bot/worker.rs:151`), `leased_until` passes. Worker B's `claim_batch` can reclaim the row, issuing `lease_id=B`, `attempts+=1`, `leased_until=now+stale_secs` (`src/bot/queue.rs:245-277`). After reclaim, Worker A cannot mutate queue state because its old lease no longer matches; finish attempts affect 0 rows / return `LeaseLost` or false (`src/bot/queue.rs:368-461`, handled at `src/bot/worker.rs:321-333,337-340,359-362,382-384`). **However, Worker A may still be executing external side effects** if it is alive but unable to heartbeat/finish. This is the real two-worker hazard: queue-row ownership is serialized by lease CAS, but side effects are not proven serialized by queue lease alone.

**Window C - configured mismatch:** `stale_secs` is derived from `review_timeout_secs` (`src/bot/worker.rs:90-92`) but heartbeat extension is fixed at 600s (`src/bot/queue.rs:357`). With defaults they are equal (600s). If `CODASAURUS_REVIEW_TIMEOUT_SECS` is set large, e.g. 3600, then `stale_secs=(3720).max(600)=3720`; initial claim gives 3720s, but first heartbeat at T+10s resets lease to T+10s+600s, shrinking the window. A heartbeat outage of >600s can then cause reclaim while the review timeout still allows the job to run for up to 3600s (`src/bot/worker.rs:283`). Conversely, a very small configured timeout is clamped by `.max(600)` for claim but review timeout itself comes from config and can be <600 only if config allowed; `env_u64` allows any >0 (`src/bot_runtime.rs:30-36`) so a 30s timeout gives `stale_secs=600` and review future timeout 30s - safer for reclaim, but means heartbeat/lease are looser than execution timeout. The mismatch is **CONFIRMED** by code.

**Concrete default timeline:**

- `T0`: Worker A claims job, `lease_id=A`, `attempts=N+1`, `leased_until=T0+600`.
- `T0+10s, +20s, ...`: heartbeat sets `leased_until=now+600` if A still owns lease.
- `T0+300s`: review future times out unless completed (`src/bot/worker.rs:283`, default 300s).
- If A dies at `T0+5s` after claim, no more heartbeats: B can reclaim at first claim after `T0+600s`.
- If A is alive but heartbeat DB updates fail from `T0+5s` onward, B can reclaim after `T0+600s`; A may continue running until review timeout or process death. B's reclaim increments attempts again.

I cannot measure actual reclaim timing, DB clock skew, or GitHub side-effect duplication without running the system (**UNVERIFIED-RUNTIME**).

---

## 3. Proposed Drain Design

### 3.1 Design goals

- Stop admitting new queue work on shutdown.
- Avoid abandoning an in-flight review mid-side-effect when it can complete safely within a bounded drain deadline.
- Make post-drain reclaim safe and explicit.
- Keep the change small: no queue rewrite, no new persistence schema required for the minimal fix.

### 3.2 Cancellation signal plumbing

**Proposed primitives (exact names/signatures are a design target; implementer should confirm idiomatic fit):**

- In `src/serve.rs`, create a shutdown broadcast/watch channel before building router/workers:
  - `let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);`
  - or `CancellationToken` if adding `tokio-util` dependency is accepted; **prefer `tokio::sync::watch<bool>` to avoid new dependency** unless the repo already uses `tokio-util` (I did not verify `tokio-util` presence; **UNVERIFIED-RUNTIME/REPO-FACT**).
- Change worker startup signatures:
  - `pub fn ensure_review_worker(pool: crate::db::DbPool, shutdown: tokio::sync::watch::Receiver<bool>)` in `src/bot/mod.rs`.
  - `pub fn start_review_worker(pool: crate::db::DbPool, shutdown: tokio::sync::watch::Receiver<bool>)` in `src/bot/worker.rs`.
  - `fn start_queue_listener(shutdown: tokio::sync::watch::Receiver<bool>)` in `src/bot/worker.rs`.
- Pass `shutdown_rx.clone()` into `build_router(...)` or a new bot-start parameter; `build_router` currently takes `(pool, redis, bot_config)` (`src/serve.rs:159-163`). Smallest change: add a fourth parameter `shutdown: watch::Receiver<bool>`, or construct and pass a bot runtime handle. I prefer adding an explicit argument over storing a global signal.

### 3.3 Listener loop change

Current: infinite loop reconnecting/listening with no shutdown check (`src/bot/worker.rs:37-69`).

Proposed:

```rust
fn start_queue_listener(shutdown: tokio::sync::watch::Receiver<bool>) { ... }
```

Inside loops, use `tokio::select!` with `shutdown.changed()` (or a borrowed watch) on:

- reconnect sleep (`worker.rs:66`)
- listener connect/listen path where feasible
- `listener.try_recv()` timeout wait (`worker.rs:49`)

On shutdown signal: break outer loop, drop listener connection, return. Listener is only a latency hint; polling is correctness path (`src/bot/worker.rs:22-24`), so dropping it before workers stop claiming is safe.

### 3.4 Worker loop change

Current: infinite `loop` claims and sleeps forever (`src/bot/worker.rs:89-136`).

Proposed worker loop contract:

1. Watch shutdown signal.
2. When shutdown is false: claim as today.
3. When shutdown becomes true: stop claiming new jobs; finish any already-claimed in-flight batch (JoinSet already awaited at `src/bot/worker.rs:118`); exit loop.
4. Optionally do one final maintenance pass only if safe; simplest is to skip maintenance during drain.

Concrete shape:

```rust
let mut shutdown = shutdown.clone();
loop {
    if *shutdown.borrow() { break; }
    // ... claim_batch ...
    match claim_batch(...).await {
        Ok(jobs) if !jobs.is_empty() => { /* process batch; batch already drains via JoinSet */ }
        Ok(_) => {
            tokio::select! {
                _ = shutdown.changed() => { if *shutdown.borrow() { break; } }
                _ = QUEUE_NOTIFY.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
        }
        Err(e) => {
            tokio::select! {
                _ = shutdown.changed() => { if *shutdown.borrow() { break; } }
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        }
    }
}
```

Batch processing remains bounded because `claim_batch` limit is clamped and the code already awaits the JoinSet before next iteration (`src/bot/worker.rs:93-118`). This preserves the existing invariant that a worker does not claim unbounded concurrent work.

### 3.5 In-flight job: complete or release?

**Option A - Release immediately for reclaim (mark failed/deferred with short backoff).**

- Mechanism: on shutdown, abort heartbeat and call `queue::mark_failed`/defer with a short `run_at` and a specific error like "worker shutting down", or add a new lease-gated `release_for_shutdown` status transition back to pending.
- Pros: fast shutdown; no waiting for long reviews.
- Failure mode: if external side effects already started (GitHub comment/check/review publish under `src/bot/review/*`), another worker may reclaim after backoff and duplicate side effects. With default review timeout 300s and reclaim window 600s, immediate release can create a large duplicate window. It also increments attempts and may dead-letter jobs during rolling deploys.
- Verdict: **reject** for in-flight jobs that may have started external side effects.

**Option B - Allow in-flight job to complete, bounded by drain deadline.**

- Mechanism: stop claiming; let the current `process_claimed_job` finish; keep heartbeat alive; wait for worker JoinHandles up to a drain deadline; if deadline expires, abort remaining worker tasks and accept lease-expiry reclaim.
- Pros: preserves at-most-once *intent* for side effects by not deliberately scheduling an immediate duplicate while work may be mid-publish. Aligns with existing lease-gated completion (`src/bot/queue.rs:368-461`).
- Failure mode: shutdown can take up to drain deadline; if deadline is too short, behavior degrades to current abandonment. If deadline is too long, deploys stall.
- Verdict: **choose B** with an explicit bounded drain deadline.

**Chosen semantics:** stop claim/admission on shutdown, drain in-flight claimed jobs to completion up to `CODASAURUS_SHUTDOWN_DRAIN_SECS` (proposed default: `min(review_timeout_secs, 120)` or a fixed 120s; exact value requires product decision, **UNVERIFIED-RUNTIME** suitability). After deadline, abandon remaining tasks and rely on lease expiry reclaim. Do not proactively requeue in-flight running jobs on shutdown because the process cannot know whether external side effects completed.

### 3.6 Ordering relative to pool close

Current ordering is `axum graceful shutdown -> pool.close() -> telemetry.shutdown()` (`src/serve.rs:145-156`). Workers still run detached.

Proposed ordering in `serve()`:

1. **Signal shutdown**: set `shutdown_tx.send(true)` (or cancel token) from `shutdown_signal()` completion path. This must happen before or concurrently with waiting for workers to drain.
2. **HTTP drain**: `axum::serve(...).with_graceful_shutdown(shutdown_signal()).await?` returns when HTTP server has stopped accepting and drained in-flight requests per axum config (`src/serve.rs:145-150`). Keep this first for webhook/request correctness.
3. **Worker drain**: await worker and listener JoinHandles with `tokio::time::timeout(Duration::from_secs(drain_secs), join_all(...))`. Workers stop claiming because they observe shutdown signal; in-flight jobs continue using the still-open pool.
4. **Pool close**: `pool.close().await` only after workers/listeners have exited or the drain deadline elapsed (`src/serve.rs:152-154` today). This ordering is required because workers and heartbeat use the pool (`src/bot/worker.rs:98,149,313-389`, `src/bot/queue.rs` all DB calls).
5. **Telemetry shutdown**: last (`src/serve.rs:155`).

Why this ordering is correct:

- Closing pool before workers drain causes heartbeat/finalization writes to fail, forcing unnecessary lease-expiry reclaim and increasing duplicate-side-effect risk. Current code already exhibits this risk.
- Draining workers before HTTP drain is unnecessary; workers are background queue consumers, not request handlers.
- Signaling before HTTP drain is safe because stopping claim does not affect in-flight HTTP handlers; enqueue path uses pool and queue functions, not worker loops.

### 3.7 Exact functions/signatures to change (minimal)

| Location | Current | Proposed |
|---|---|---|
| `src/serve.rs:42` | `pub async fn serve(host, port, database_url, env_bot_config)` | Keep signature; create `watch::channel(false)` inside `serve()` and pass receiver clones. |
| `src/serve.rs:159-163` | `build_router(pool, redis, bot_config)` | `build_router(pool, redis, bot_config, shutdown_rx: tokio::sync::watch::Receiver<bool>)` or pass a small `BotRuntimeHandles` struct. |
| `src/serve.rs:193` | `bot::ensure_review_worker(pool);` | `bot::ensure_review_worker(pool.clone(), shutdown_rx.clone());` |
| `src/serve.rs:145-156` | HTTP drain then pool close | HTTP drain, set shutdown true, await worker drain with deadline, then pool close, then telemetry shutdown. Store worker handles returned by `ensure_review_worker`/a new handle accessor. |
| `src/bot/mod.rs:159-164` | `ensure_review_worker(pool) -> ()` starts once | `ensure_review_worker(pool, shutdown_rx) -> Option<WorkerHandles>` or store handles in `OnceLock<WorkerHandles>`. |
| `src/bot/worker.rs:25-69` | `start_queue_listener()` detached, no signal | `fn start_queue_listener(shutdown: watch::Receiver<bool>) -> tokio::task::JoinHandle<()>` or keep detached but signal-aware; prefer returning JoinHandle for drain. |
| `src/bot/worker.rs:74-138` | `start_review_worker(pool)` spawns detached workers | `pub fn start_review_worker(pool: DbPool, shutdown: watch::Receiver<bool>) -> WorkerHandles` containing listener + worker `JoinHandle`s. |
| `src/bot/worker.rs:142-155` | heartbeat loop never observes shutdown | Observe shutdown only to exit early after finalization path; do **not** abort heartbeat early while review may still complete. Heartbeat should stop when process_claimed_job ends, as today. |

**Not required:** DB schema changes, queue SQL changes for drain itself, changing lease math for drain. Lease math should be fixed separately (see Risk).

### 3.8 Drain deadline and failure mode

If a job exceeds drain deadline, the process exits and runtime drops tasks (**UNVERIFIED-RUNTIME** exact abort behavior on runtime drop). The job remains `running` with a future `leased_until`; it will be reclaimed after lease expiry. This is the same failure mode as today, but bounded to a smaller, intentional window. The deadline must be observable in logs/metrics (`worker_drain_timeout`, job ids still running).

---

## 4. Proposed Backpressure

### 4.1 Where the depth check belongs

**Admission, before persist/enqueue mutation.** The check belongs in the webhook ingest path before calling `queue::enqueue_delivery(...)`, and also before any other path that creates review jobs if added later (CLI schedule/replay are operator-driven; they can be exempt or separately limited).

Concretely, in `src/bot/mod.rs::ingest_review_delivery()` after payload validation and pool acquisition (`src/bot/mod.rs:944-980`) and before the 8s timeout block that performs DB lookup + enqueue (`src/bot/mod.rs:981-1055`), add a queue-depth admission check.

Why before persist: `persist_job()`/`enqueue_delivery()` currently always inserts/upserts eligible work and notifies workers (`src/bot/queue.rs:150-221`). A post-persist check would either roll back (complicating the CTE) or leave the job enqueued, defeating backpressure.

### 4.2 What the limit should be keyed on

Key the limit on **ready/runnable backlog**, not total rows. Suggested metric:

`admission_depth = pending + failed_ready + running`

- `pending` and `failed` with `run_at <= NOW()` represent work waiting to be claimed.
- `running` represents occupied capacity and protects against accepting more work when workers are saturated/stuck.
- `dead`/`done`/`superseded` should not count.

`queue_depth()` already returns `pending,running,failed,dead,oldest_ready_age_secs` (`src/bot/queue.rs:520-541`). It is not sufficient as-is because it counts failed rows regardless of `run_at` and issues a full aggregate. For admission, add a cheap count query, e.g.:

```sql
SELECT COUNT(*)::bigint FROM review_jobs
WHERE queue_name = $1
  AND (
    status = 'running'
    OR (status IN ('pending','failed') AND run_at <= NOW())
  )
```

The limit should be configurable, e.g. `CODASAURUS_QUEUE_MAX_READY` with a safe default derived from worker capacity, for example `max(100, workers * 25)` or a fixed conservative default. The exact default needs load testing (**UNVERIFIED-RUNTIME**).

Also consider per-repo/per-installation fairness in a follow-up; global depth limit is the smallest change that closes the invariant.

### 4.3 Caller-visible behavior when tripped

Return `503 Service Unavailable` with a JSON body indicating temporary backpressure, e.g. `{"status":"unavailable","reason":"queue_backpressure"}` and include `Retry-After` header. Use 503, not 429, for webhook ingestion because GitHub webhook delivery retries on 5xx; 429 semantics are less consistent for GitHub App webhooks and would require careful handling. **UNVERIFIED-RUNTIME**: confirm GitHub retry behavior for 429 vs 503 in current GitHub Apps docs/runtime; 503 is the safer operational choice.

Do not enqueue, do not record webhook delivery as consumed before the decision if that would drop the retry. The current CTE records delivery and enqueues atomically (`src/bot/queue.rs:150-221`); the backpressure check must happen before calling it so a retry can succeed later when capacity returns.

### 4.4 Webhook path behavior so GitHub retries rather than dropping work

Current webhook handler for PR events calls `ingest_review_delivery()` and returns its response; on timeout/error it returns 503 (`src/bot/mod.rs:981-1063`). That already signals retry for transient failures.

For backpressure:

- Keep the response as 503 + `Retry-After` (short, e.g. 30-120s, configurable) so GitHub retries.
- Do **not** mark webhook delivery as duplicate/accepted.
- Do **not** write a `review_jobs` row.
- Log structured fields: repo, pr, delivery id, current depth, limit.
- Emit a metric counter `codasaurus_queue_admission_rejected_total`.

This preserves at-least-once delivery semantics: GitHub is the durable sender until Codasaurus durably admits the job.

### 4.5 Interaction with the 8s enqueue timeout

The 8s timeout wraps DB lookup + `enqueue_delivery` (`src/bot/mod.rs:981-1055`, timeout at 982, error mapping at 1056-1063`). Backpressure adds one more DB read (depth count).

Design constraints:

- Run depth check inside the same bounded admission budget, or apply its own small timeout. Do not add an unbounded query before the 8s timeout.
- Prefer a single lightweight count query with an index-friendly predicate; if it cannot be made cheap, use a cached gauge updated by workers/metrics with staleness guard (**UNVERIFIED-RUNTIME** performance).
- Total admission latency must remain comfortably under GitHub webhook expectations. Current timeout is 8s; adding depth check means the existing lookup+enqueue must share that budget. Consider making the budget configurable and separating depth-check timeout (e.g. 1s) from enqueue timeout.
- On depth-check DB error/timeout, fail open or fail closed? **Fail closed with 503** so work is not dropped; GitHub retries. This is consistent with existing 503 on DB errors (`src/bot/mod.rs:1056-1063`).

---

## 5. Failure Injection Plan

These scenarios are runnable by another engineer without asking me anything. They assume a disposable Postgres, Redis, and a test GitHub App or webhook replay fixture. Commands below are operational steps; no `cargo` build/test commands are included here because this session is design-only, but an implementer will need normal project validation.

### 5.1 Drain: SIGTERM during in-flight review

**Goal:** prove workers stop claiming, in-flight job completes or is bounded by drain deadline, and pool closes after worker drain.

1. Configure: `CODASAURUS_REVIEW_TIMEOUT_SECS=300`, `CODASAURUS_QUEUE_WORKERS=1`, proposed `CODASAURUS_SHUTDOWN_DRAIN_SECS=120`.
2. Start server against disposable DB/Redis with webhook configured.
3. Enqueue one review job (webhook delivery or CLI schedule with `run_at=NOW()`; see `src/main.rs:173-192` and queue API).
4. Instrument/pause review execution inside the review pipeline at a safe pre-publish boundary (test hook or deterministic slow fixture) so job remains `running` for >20s but <drain deadline.
5. Confirm claimed row:
   ```sql
   SELECT id,status,attempts,lease_id::text,leased_until,run_at,last_error,updated_at
   FROM review_jobs WHERE id=<id>;
   ```
   Expect `status='running'`, non-null `lease_id`, `leased_until` ~now+600s.
6. Send `SIGTERM` to the codasaurus process.
7. Observe logs: HTTP shutdown message (`src/serve.rs:599-601`), worker drain start/end, no new claim logs after shutdown signal.
8. Verify process exit occurs after in-flight job finalization, before drain deadline.
9. Verify DB row is terminal (`done`/`failed`/`superseded` per fixture) and `lease_id IS NULL`.
10. Verify no second worker reclaimed the job: `attempts` unchanged from claim, no reclaim metric increment.

**Pass criteria:** job finishes once, no reclaim, pool not closed before final DB write.

### 5.2 Drain: SIGTERM exceeds drain deadline

1. Same setup, but make review fixture block longer than `CODASAURUS_SHUTDOWN_DRAIN_SECS`.
2. Send SIGTERM.
3. Observe drain timeout log/metric; process exits.
4. Query row: expect `status='running'`, `leased_until` still in future or expired depending on timing.
5. Start a new codasaurus process.
6. Wait until `leased_until < NOW()`; observe reclaim.
7. Verify user-visible side effects (PR comment/check/review) are absent or deduped.

**Pass criteria:** no hang past drain deadline; reclaim happens only after lease expiry; side effects not duplicated (**UNVERIFIED-RUNTIME** until review pipeline dedup is validated).

### 5.3 Lease window: heartbeat starvation causes reclaim

1. Start worker with default timeout (300s).
2. Claim job and force heartbeat failure by blocking DB updates for that lease or pausing heartbeat task in a debug build.
3. Record `lease_id`, `leased_until`, `attempts`.
4. Wait >600s (default stale/heartbeat window).
5. Start/allow second worker to claim.
6. Query row: expect `attempts` incremented, new `lease_id`, `status='running'`.
7. Allow old worker to finish; verify its `mark_done/mark_failed` affects 0 rows and logs lease loss (`src/bot/worker.rs:321-333,337-340,359-362,382-384`).

**Pass criteria:** queue row has single owner; stale worker cannot finalize; duplicate external side effects inspected manually.

### 5.4 Backpressure: admission rejects when queue depth above limit

1. Set `CODASAURUS_QUEUE_MAX_READY=2`, workers paused or very slow.
2. Enqueue two eligible jobs; confirm both enqueued.
3. Send third PR webhook delivery with valid signature.
4. Expect HTTP 503, `Retry-After` present, body indicates backpressure.
5. SQL: `SELECT COUNT(*) FROM webhook_deliveries WHERE delivery_id=<third>;` expect 0 rows if admission check is before CTE.
6. SQL: `SELECT COUNT(*) FROM review_jobs WHERE head_sha=<third_sha>;` expect 0 rows.
7. Drain queue below limit; replay same webhook delivery.
8. Expect 200/enqueued JSON and one row created.

**Pass criteria:** no work dropped; GitHub can retry successfully.

### 5.5 Backpressure: DB depth-check timeout fails closed

1. Inject latency/fault into depth query path (test DB proxy or fault injection).
2. Send valid webhook.
3. Expect 503, not 200, not silent drop.
4. Verify no `review_jobs` row and no consumed delivery receipt.

### 5.6 8s ingest timeout ambiguity

1. Add delay >8s around `enqueue_delivery` DB commit/response in a test harness.
2. Send webhook delivery once.
3. Observe handler returns 503 after ~8s (`src/bot/mod.rs:981-1063`).
4. Check `webhook_deliveries` and `review_jobs` for delivery id/SHA.
5. Replay same delivery.
6. If committed: expect duplicate response. If not committed: expect enqueued.

**Pass criteria:** either outcome is acceptable only if documented; duplicate user-visible review is not acceptable. This proves the timeout boundary is **UNVERIFIED-RUNTIME** today.

---

## 6. Risk of the Change Itself

| Risk | Why it matters | Mitigation / re-test |
|---|---|---|
| Shutdown hangs deploys | Waiting for in-flight reviews can exceed orchestrator kill timeout. | Bounded drain deadline; metric/log on timeout; test with long-running fixture. |
| Pool closed while workers still draining | Causes heartbeat/finalization failures and avoidable reclaim duplicates. | Enforce ordering in `serve()`: signal -> HTTP drain -> worker drain -> pool close. Add integration test around ordering. |
| Early heartbeat abort | Aborting heartbeat before review finalization can lose lease and allow reclaim while old worker still publishes. | Do not change heartbeat lifetime semantics except process exit; heartbeat stops only after job finalization path as today. |
| Backpressure rejects legitimate bursts | Too-low limit causes unnecessary 503/retry load. | Make limit configurable; key on ready+runnable depth; expose queue depth/admission rejection metrics; load test. |
| Backpressure check adds latency | Extra DB query inside 8s ingest budget may increase timeout rate. | Keep query cheap/indexed; share budget; fail closed on timeout; measure p99 ingest latency. |
| Admission check before delivery receipt causes retry storms | Correct for durability, but repeated 503s can amplify webhook traffic. | Return `Retry-After`; alert on sustained rejection; autoscale workers/raise limit carefully. |
| New shutdown signal plumbing breaks wizard/startup | `ensure_review_worker` is called from serve and setup paths (`src/bot/mod.rs:159`, `src/serve.rs:193`, `src/api/setup.rs` per grep). | Update all call sites; keep backward-compatible wrapper only if needed. Re-test setup wizard flow. |
| Listener handle/drain deadlock | Listener uses its own DB connection and reconnect sleeps; shutdown signal must wake sleeps. | Use `select!` around sleeps/recv; test shutdown with listener disconnected and connected. |
| Lease math remains mismatched | Drain does not fix stale/heartbeat mismatch; reclaim duplicates still possible on heartbeat starvation. | Track as follow-up: derive heartbeat extension and stale_secs from same budget, or make heartbeat extend `max(stale_secs, timeout_remaining+margin)`. Re-test with large `CODASAURUS_REVIEW_TIMEOUT_SECS`. |

**Migration:** none required for the minimal drain+backpressure design. Optional follow-up: add index/supporting metric table only if depth query proves expensive (**UNVERIFIED-RUNTIME**).

**Must re-test:** webhook ingest happy path and 503 timeout path; queue claim/reclaim/lease-lost finalization; shutdown under in-flight review; worker/listener startup in wizard-first deploy; metrics/health endpoints; any setup API paths that call `ensure_review_worker`.

---

## 7. What I Could Not Determine Without Running the System

- Exact axum/hyper in-flight HTTP drain behavior and timeout semantics as configured here (**UNVERIFIED-RUNTIME**; code invokes `with_graceful_shutdown` at `src/serve.rs:145-150` but sets no explicit drain timeout).
- Exact tokio runtime drop behavior for detached tasks on `main()` return and whether any task can observe pool-close errors before abort (**UNVERIFIED-RUNTIME**).
- Whether sqlx `Pool::close()` waits for in-flight acquired connections/queries or how it interacts with running queries (**UNVERIFIED-RUNTIME**).
- Whether a dropped DB future after webhook 8s timeout can still commit server-side in Postgres/sqlx (**UNVERIFIED-RUNTIME**; failure scenario already notes ambiguity at `src/bot/mod.rs:981-1063`).
- Real duplicate user-visible side effects from reclaim after interrupted review, because publish/check/comment dedup lives in `src/bot/review/*` and was not fully audited here (**UNVERIFIED-RUNTIME**).
- Production-appropriate `CODASAURUS_QUEUE_MAX_READY` default and whether depth query is cheap enough under load (**UNVERIFIED-RUNTIME**).
- GitHub webhook retry semantics for 429 vs 503 in current deployment conditions (**UNVERIFIED-RUNTIME**; 503 is recommended defensively).
- Whether `tokio-util` is already a dependency; if not, use `tokio::sync::watch` to avoid adding dependencies (**UNVERIFIED-REPO-FACT**).
