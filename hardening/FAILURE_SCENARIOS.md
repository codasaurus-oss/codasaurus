# Failure Scenarios - Database, Queue & Distributed Systems

**Scope (source-level only):** `src/db/` (incl. `migrations.rs`, embedded migration runner), `src/bot/queue.rs`, `src/bot/worker.rs`, `src/bot/mod.rs`, `src/state.rs`, `src/bot_runtime.rs`, `src/redis.rs`.  
**Branch/HEAD:** `hardening/2026-11-29` @ `9d2c69c`.  
**Constraints observed:** No `src/`/`tests/`/migrations/Cargo.toml edits, no cargo build/test/clippy/fmt, no server start, no PostgreSQL/Redis connections.  
**Method:** Static read of source and migrations only. Runtime behavior is marked UNVERIFIED-RUNTIME where code alone cannot prove it.

## Delivery Semantics (no EXACTLY-ONCE claims)

The code provides **at-least-once execution with best-effort deduplication** for review jobs:

- **Webhook delivery -> queue row (PR ingest path):** the handler awaits durable enqueue before returning HTTP success (`src/bot/mod.rs:541-548`, `944-1064`, `src/serve.rs:210`). The enqueue is a single SQL statement that atomically records a `webhook_deliveries` receipt and inserts/upserts `review_jobs` (`src/bot/queue.rs:156-221`). This gives *effectively-once enqueue per delivery_id* when the DB commit is observed by the handler; it is not exactly-once because timeout/drop races and crash windows exist (see below).
- **Queue execution:** `FOR UPDATE SKIP LOCKED` claim + lease ownership checks make completion at-least-once. A lease can expire while a worker is still running; another worker may reclaim and execute the same job again (`src/bot/queue.rs:224-323`, `src/bot/worker.rs:91-137,140-248,283-396`). Duplicate external side effects (GitHub comments/check runs/reviews/statuses) are possible unless downstream review/publish paths are idempotent; those publish paths are outside this scope and are UNVERIFIED-RUNTIME here.
- **External side effects:** best-effort dedup exists for SHA claims and comment IDs (`src/state.rs:110-216`), but no source-level proof in scoped files that every GitHub mutation is idempotent under duplicate job execution.

## Webhook -> Durable Row Ordering Verdict

**Verdict: Response-after-durable-enqueue on the happy path; ambiguous on 8s timeout because the dropped DB future may still commit server-side. CONTRADICTED-BY-CODE for "response before durable enqueue" in the normal success path; UNVERIFIED-RUNTIME for the timeout/drop boundary.**

| Step | Evidence (file:line) | Observation |
|---|---|---|
| Signature verification before processing | `src/bot/mod.rs:491-518` | HMAC signature checked; `401` on failure. No work enqueued before auth. |
| Missing delivery ID rejected | `src/bot/mod.rs:519-527` | Returns `400` if `X-GitHub-Delivery` missing. |
| PR ingest path bypasses generic dedup and goes straight to durable ingest | `src/bot/mod.rs:541-548` | For `pull_request` actions `opened/reopened/synchronize/ready_for_review`, returns `ingest_review_delivery(&payload, delivery_id).await`; it does **not** call `is_duplicate_delivery` first. |
| Ingest validates, then awaits DB work under 8s timeout | `src/bot/mod.rs:944-1064` | `ingest_review_delivery` validates repo/PR/SHA/installation (`944-979`), gets pool or `503` (`970`), wraps DB lookup + `queue::enqueue_delivery` in `tokio::time::timeout(Duration::from_secs(8), ...)` (`981-1055`). |
| Durable enqueue is a single SQL statement | `src/bot/queue.rs:121-221` | `enqueue_delivery` -> `persist_job` executes one CTE: verifies active installation/repo (`157-169`), inserts `webhook_deliveries` receipt `ON CONFLICT(delivery_id) DO NOTHING` (`170-173`), inserts/upserts `review_jobs` only if receipt exists or no delivery (`174-199`), returns job id/eligibility (`200`). Auto-commit per statement; no separate app-level transaction object. |
| HTTP response after handler result | `src/bot/mod.rs:1057-1064`, `src/serve.rs:199-212` | `ingest_review_delivery` returns `Ok(Json(body))` only after timeout future resolves `Ok(Ok(body))`; serve route awaits `bot::handle_webhook(...).await.into_response()`. |
| No detached spawn in PR ingest path | `src/bot/mod.rs:541-548,944-1064` | `ingest_review_delivery` is awaited; no `tokio::spawn` around it. Other event paths do spawn detached tasks after dedup (`585,695,723,759,784,797,800,806`), but those are not the PR durable review-job path. |

**Crash/retry matrix (PR ingest path):**

| Window | Durable state | GitHub retry effect | Verdict |
|---|---|---|---|
| Crash before CTE commits | No `webhook_deliveries` receipt, no `review_jobs` row | Retry re-runs CTE; receipt inserted, job enqueued | VERIFIED-BY-CODE |
| Crash after CTE commits, before HTTP response sent | Receipt + job committed | Retry hits CTE; `webhook_deliveries` conflict means no receipt row returned, `eligible` true -> `DeliveryOutcome::Duplicate` (`queue.rs:170-173,186,200,143-147`); handler returns `{"status":"ok","duplicate":true}` (`mod.rs:1045-1047`) | VERIFIED-BY-CODE |
| 8s timeout fires while DB statement still in flight / commits server-side after future dropped | Ambiguous: commit may or may not happen | Handler returns `503` (`mod.rs:1062`); GitHub retries. If committed, retry becomes Duplicate; if not, retry enqueues. Possible duplicate *attempt*, not duplicate receipt/job by design. | UNVERIFIED-RUNTIME |
| Handler returns 503 due DB error after CTE? | CTE is one statement; error means statement failed/rolled back | Retry can succeed later | VERIFIED-BY-CODE (single-statement atomicity), UNVERIFIED-RUNTIME for driver edge cases |

## Invariants

### 1. Webhook delivery -> durable review_jobs row

- **Invariant:** A PR review webhook is durably recorded only by committing the `enqueue_delivery` CTE; success response is returned after that commit in the normal path.
- **Enforcing code:** `src/serve.rs:199-212`; `src/bot/mod.rs:491-548,944-1064`; `src/bot/queue.rs:121-221`.
- **Failure mode if wrong:** Lost review delivery (response before commit), duplicate jobs on retry, or 503/retry storm on timeout ambiguity.
- **Failure-injection scenario:** 
  1. Set breakpoint/kill point at `src/bot/queue.rs:211` fetch completion (after DB returns) and before `src/bot/mod.rs:1057` returns response; kill process.
  2. Inspect DB: `SELECT delivery_id, organization_id FROM webhook_deliveries WHERE delivery_id = '<X-GitHub-Delivery>';` and `SELECT id,status,repo,pr_number,head_sha FROM review_jobs WHERE repo='<repo>' AND pr_number=<pr> AND head_sha='<sha>';`
  3. Replay same webhook delivery. Expect `duplicate:true` and no second job row for same unique key.
  4. Timeout case: inject 8s+ delay in DB/network before CTE completes; observe handler 503 (`mod.rs:1062`); check whether row/receipt committed; replay delivery.
- **Status:** VERIFIED-BY-CODE for happy path and receipt-dedup; UNVERIFIED-RUNTIME for timeout/drop commit ambiguity.

### 2. Claim/lease with FOR UPDATE SKIP LOCKED

- **Invariant:** Only one worker claims a due job at a time; claim sets `running`, increments attempts, assigns `lease_id` and `leased_until`; exhausted attempts become `dead`.
- **Enforcing code:** `src/bot/queue.rs:224-323`. Claim CTE selects due `pending`/`failed` or stale/null-leased `running` rows ordered by `priority ASC, run_at ASC, id ASC` with `FOR UPDATE SKIP LOCKED LIMIT $3` (`244-255`), then updates status/attempts/lease/last_error (`256-271`). Dead rows (no lease) are filtered out and counted (`298-304`).
- **Failure mode if wrong:** Double claim, stuck pending jobs, lost lease ownership, or premature dead-lettering.
- **Failure-injection scenario:**
  1. Insert two pending jobs with same `run_at`; run two workers with `CODASAURUS_CLAIM_BATCH=1`.
  2. Concurrently call claim logic (runtime) and verify `SELECT id,status,lease_id,leased_until,attempts FROM review_jobs WHERE id IN (...);` shows distinct lease IDs, no double claim.
  3. Set `max_attempts=1`, `attempts=1`, status pending; claim and verify row becomes `dead` with `lease_id NULL`.
- **Status:** VERIFIED-BY-CODE.

### 3. Lease expiry during execution (duplicate execution window)

- **Invariant:** A running job is reclaimable when `leased_until IS NULL OR leased_until < NOW()` (`queue.rs:250-251`). This is intentional at-least-once behavior, not exactly-once.
- **Enforcing code:** Claim selection includes stale running (`src/bot/queue.rs:248-251`); heartbeat refreshes lease (`src/bot/queue.rs:355-366`, `src/bot/worker.rs:142-155`); completion/failure are lease-gated (`src/bot/queue.rs:370-461`).
- **Failure mode if wrong:** Duplicate execution and duplicate GitHub side effects if lease expires early; or stuck jobs if never reclaimed.
- **Failure-injection scenario:**
  1. Start worker processing a job; pause/stop heartbeat task (kill process after claim, before completion) and set `UPDATE review_jobs SET leased_until = NOW() - INTERVAL '1 second' WHERE id=<id>;`
  2. Start second worker; observe reclaim (`record_queue_reclaim`, row gets new lease/attempts increment).
  3. Let old worker continue; verify its final `mark_done/mark_failed` affects 0 rows (`LeaseLost`/false) but external side effects may already have occurred.
- **Status:** VERIFIED-BY-CODE for reclaim/lease-gated finalization; UNVERIFIED-RUNTIME for duplicate external side-effect impact.

### 4. Heartbeat interval vs lease TTL

- **Invariant:** Heartbeat should keep `leased_until` ahead of expiry while a job is healthy. Claim uses `stale_secs = (review_timeout_secs + 120).max(600)` (`worker.rs:91-92`); claim sets lease to `NOW()+stale_secs` (`queue.rs:260-261`); heartbeat sleeps 10s then extends by fixed 600s (`worker.rs:147`, `queue.rs:357`).
- **Enforcing code:** `src/bot/worker.rs:90-155`; `src/bot/queue.rs:355-366`.
- **Failure mode if wrong:** Lease lost while job still legitimately running -> duplicate reclaim. Also heartbeat failure with error only logs and continues (`worker.rs:151`), so transient DB errors can outlast margin if prolonged.
- **Failure-injection scenario:**
  1. Set `CODASAURUS_REVIEW_TIMEOUT_SECS=300` (default). Claim lease; confirm `leased_until - now` ~600s.
  2. Block heartbeat DB updates for >600s while review job still runs. Verify another worker reclaims the row.
  3. Cause heartbeat query errors for >600s; confirm heartbeat loop keeps retrying but ownership can still be lost.
- **Status:** VERIFIED-BY-CODE for intervals/TTL values; UNVERIFIED-RUNTIME for starvation/blocking scenarios in real runtime.

### 5. Retry/backoff, max attempts, dead-letter

- **Invariant:** Failed attempts are rescheduled with exponential backoff+jitter until attempts reach `max_attempts`, then dead-lettered.
- **Enforcing code:** `src/bot/queue.rs:413-461`. `attempts >= max_attempts` -> `status='dead'`, clear lease (`422-439`). Otherwise `base = 2^min(attempts,10).min(3600)`, jitter `((id%41)-20)/100`, `delay_secs=max(round(base*(1+jitter)),1)`, status `failed`, `run_at=NOW()+delay` (`440-460`). Default `max_attempts=5` (`migrations/0027_review_queue_hardening.sql:4`). Claim increments attempts on each claim (`queue.rs:258`).
- **Failure mode if wrong:** Infinite retries, hot-loop retries, premature dead-letter, or lost failures.
- **Failure-injection scenario:**
  1. Force `review_pr_with_options` to fail; observe attempts increment and `run_at` move forward with backoff.
  2. Set `max_attempts=5`; fail 5 times; verify `status='dead'`, `lease_id IS NULL`.
  3. Kill worker between claim and mark_failed; verify lease expiry allows reclaim and eventual retry/dead-letter.
- **Status:** VERIFIED-BY-CODE.

### 6. Idempotency of external side effects

- **Invariant:** Duplicate job execution should not produce duplicate user-visible side effects. Code shows *some* dedup primitives, not a full proof.
- **Enforcing code:** SHA claim lease in `src/state.rs:110-216` (`reviewed_commits` upsert with stale/in-progress/completed rules, owner-checked completion, release on failure `worker.rs:402-418`). Comment ID tracking in `src/state.rs:52-99` (`review_comments` per org+repo_pr kind). Worker checks current head before review and marks superseded if stale (`worker.rs:299-308,398-400`). Queue has `defer_for_sha_claim` (`queue.rs:382-396`). Review publishing/check-run/comment posting implementation is in `src/bot/review/*` (outside scope).
- **Failure mode if wrong:** Duplicate PR comments/reviews/check runs/labels/statuses after lease loss, timeout, or retry.
- **Failure-injection scenario:**
  1. Cause lease loss after review pipeline posts comments but before `mark_done`; allow reclaim.
  2. Compare PR timeline/check runs/comments before/after second run. Expected for at-least-once: no user-visible duplicates; actual requires runtime verification.
  3. SQL check: `SELECT repo_pr, head_sha, status, lease_owner, created_at FROM reviewed_commits WHERE repo_pr='<repo>/<pr>';` and `SELECT repo_pr, comment_id FROM review_comments WHERE repo_pr LIKE '<repo>/<pr>%';`
- **Status:** UNVERIFIED-RUNTIME (partial code evidence; external side-effect idempotency not fully provable from scoped files).

### 7. Shutdown behavior

- **Invariant:** On shutdown, in-flight work should drain or be safely resumable. Current code provides resumability by lease expiry, not graceful drain of worker tasks.
- **Enforcing code:** `src/serve.rs:145-156` uses axum graceful shutdown for HTTP server, then closes DB pool and telemetry. `src/bot/worker.rs:74-138` spawns detached worker loops and listener; no cancellation token, no JoinHandles stored, no shutdown signal. Heartbeat task is aborted only at end of `process_claimed_job` (`worker.rs:391-393`).
- **Failure mode if wrong:** In-flight review interrupted mid-side-effect; job remains `running` until lease expires; reclaim causes duplicate execution/side effects. Listener/worker tasks dropped abruptly on runtime exit.
- **Failure-injection scenario:**
  1. Start a long-running review job; send SIGTERM during GitHub publish.
  2. Observe process exits after axum graceful shutdown; check `review_jobs` row remains `running` with `leased_until` in future.
  3. Wait until `leased_until < NOW()`; start new worker; confirm reclaim and observe any duplicate PR side effects.
- **Status:** CONTRADICTED-BY-CODE for graceful worker drain; VERIFIED-BY-CODE for eventual reclaim-after-lease-expiry.

### 8. Backpressure

- **Invariant:** Worker concurrency is bounded; queue ingress is not bounded by queue depth.
- **Enforcing code:** Worker count bounded by `CODASAURUS_QUEUE_WORKERS` clamped 1-8, default `min(REVIEW_PERMITS.available_permits(),4)` (`worker.rs:76-82`). Global review permits semaphore (`bot/mod.rs:839-854`, used by worker `266-269`). Claim batch size clamped 1-50 (`worker.rs:94-98`). Webhook ingest has 8s timeout (`mod.rs:981`) but no queue-depth check before enqueue; `persist_job` always inserts/upserts when eligible (`queue.rs:174-199`).
- **Failure mode if wrong:** Unbounded `review_jobs` growth, DB bloat/contention, delayed reviews, webhook 503s from DB saturation.
- **Failure-injection scenario:**
  1. Generate many PR synchronize deliveries faster than workers can process; monitor `SELECT status, COUNT(*) FROM review_jobs GROUP BY status;`
  2. Confirm webhook handler still returns enqueued/duplicate while table grows.
  3. Saturate DB connections; observe ingest 503 timeouts and queue claim failures.
- **Status:** VERIFIED-BY-CODE for bounded workers; CONTRADICTED-BY-CODE for queue-depth/backpressure on ingest.

### 9. Connection pool behavior

- **Invariant:** Pool has bounded size/timeouts and validates connections; exhaustion surfaces as acquire/connect errors.
- **Enforcing code:** `src/db/mod.rs:218-344`. Max connections default 3 (free tier) or 16, env `CODASAURUS_DB_MAX_CONNECTIONS` clamped 2-64 (`239-243`). Acquire timeout default 60s/30s, env clamped 5-120 (`245-249`). Connect timeout 15-60 (`252`). `test_before_acquire(true)` (`285`), `min_connections(0)` (`274`), idle/lifetime timeouts (`276-283`), after_connect sets `application_name` and `statement_timeout='60s'` (`286-297`).
- **Failure mode if wrong:** Connection storms, long hangs, stale connections, or cascading 503s under load.
- **Failure-injection scenario:**
  1. Set `CODASAURUS_DB_MAX_CONNECTIONS=2` and acquire timeout low; run concurrent ingest+claim+review operations.
  2. Observe acquire timeout errors in logs and 503 from ingest/claim paths.
  3. Kill DB-side connections idle in pool; verify `test_before_acquire` discards bad connections.
- **Status:** VERIFIED-BY-CODE for configuration; UNVERIFIED-RUNTIME for exhaustion behavior under production load.

### 10. Migrations ordering/initialization/failure behavior

- **Invariant:** Schema is initialized by file-backed SQLx migrator in filename/version order during pool creation.
- **Enforcing code:** `src/db/migrations.rs:10-18` defines `sqlx::migrate!("./migrations")` and runs it. `src/db/mod.rs:342-343` runs migrations before returning pool. Migration files present in `migrations/` (0001...0053).
- **Failure mode if wrong:** Startup with incompatible schema, partial schema on failed migration, or divergent environments.
- **Failure-injection scenario:**
  1. Start app against empty DB; verify migrations apply in order and `_sqlx_migrations` records them.
  2. Inject a failing migration in a disposable DB; verify startup fails at `run_migrations` and pool not returned.
  3. Check whether failed migration left partial objects (depends on SQLx transactional behavior for Postgres and migration contents).
- **Status:** VERIFIED-BY-CODE for runner wiring/order source; UNVERIFIED-RUNTIME for partial-schema-on-failure semantics.

### 11. Redis usage and loss impact

- **Invariant:** Redis is used for shared state/rate limiting/token/state helpers, not for durable review queue correctness.
- **Enforcing code:** `src/redis.rs:1-76` provides `StateStore` (connect, `incr_expires` Lua script, `set_ex`, `getdel`, `set_nx_ex`). Queue/worker use Postgres (`src/bot/queue.rs`, `src/bot/worker.rs`), not Redis. Webhook route applies Redis-backed rate limit before handler (`src/serve.rs:205-210`). AGENTS states Redis backs rate limiting and session/OIDC/bootstrap state.
- **Failure mode if wrong:** If Redis is unavailable, rate limiting/session/OIDC/bootstrap flows degrade or fail depending on callers; durable queue should continue if Postgres is healthy. If any queue correctness were moved to Redis, loss would break durability.
- **Failure-injection scenario:**
  1. Stop Redis while keeping Postgres up; send webhook PR event.
  2. Observe webhook route behavior at rate-limit check; if request reaches ingest, confirm job row can still be enqueued in Postgres.
  3. Verify login/session/OIDC/bootstrap flows fail or degrade as designed.
- **Status:** VERIFIED-BY-CODE for queue not depending on Redis; UNVERIFIED-RUNTIME for exact Redis-loss behavior across all API paths.

## Top 3 Runtime Failure Injections Worth Executing First

1. **Timeout/commit ambiguity on PR ingest (highest value):** Inject a DB delay >8s around `queue::enqueue_delivery` (`bot/mod.rs:981-1055`). Observe whether `webhook_deliveries`/`review_jobs` committed despite handler 503. Replay same delivery ID and confirm Duplicate vs Enqueued. This proves the real delivery semantics at the boundary.
2. **Lease expiry during side effects (duplicate execution):** Claim a job, block heartbeat/expire `leased_until`, allow a second worker to reclaim while first still runs (`queue.rs:250-251,355-366`, `worker.rs:142-155,283-396`). Inspect PR for duplicate comments/reviews/check runs and verify finalization rows affected.
3. **Shutdown mid-review (no drain):** Send SIGTERM while a job is in `process_queued_review` after external side effects begin (`serve.rs:145-156`, `worker.rs:74-138,391-396`). Verify job remains `running` then is reclaimed after lease expiry; check for duplicate side effects.

## Could Not Determine Without a Database/Runtime

- Whether a dropped/timed-out sqlx future can leave a server-side committed CTE for `enqueue_delivery` (timeout ambiguity).
- Actual duplicate external side-effect behavior of `bot::review::review_pr_with_options` and GitHub publishing/check/comment APIs under reclaimed jobs.
- Real shutdown behavior under Kubernetes/systemd signal timing, in-flight tokio task abortion, and Postgres connection state.
- SQLx migration transactionality in practice for this migration set and partial-schema state after an injected failure.
- Connection-pool exhaustion behavior under concurrent webhook ingest + queue claim + review workloads.
- Redis-loss behavior for all API/auth/rate-limit paths; only queue non-dependency was established by code.

## Scope Notes

- `hardening/FINDINGS.md` was not written (owned by another session). Existing `hardening/*` files were read only as context where relevant.
- No tracked files were modified; no commands/builds/tests/server/DB connections were run.
