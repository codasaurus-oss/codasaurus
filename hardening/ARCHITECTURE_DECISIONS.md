# ARCHITECTURE_DECISIONS.md (seed)

> Load-bearing decisions observed in code/docs-adjacent comments, with evidence. Items marked “judged unjustified or drifted” include what would falsify that judgment.

## Load-bearing decisions (today)

1. **Single Rust binary, unified HTTP surface (API + webhooks + SPA + metrics + health)**
   - Evidence: `src/main.rs` runs `serve::serve` which builds one Axum router serving `/api/*`, `/webhook*`, `/health*`, `/metrics`, branding, and SPA fallback from `codasaurus-frontend/dist` (`src/serve.rs:288–515`). `Cargo.toml`/repo layout imply single application crate (`src/lib.rs` aggregates modules).
   - Why load-bearing: Deployment is one process/container; operational simplicity for self-hosted installs.

2. **PostgreSQL as sole durable store; schema via SQLx file migrations**
   - Evidence: `src/db/mod.rs` creates `PgPool`, normalizes URLs, runs `migrations::run_migrations(&pool)` (`src/db/mod.rs:320–420`), `src/db/migrations.rs` uses `sqlx::migrate!("./migrations")` (`src/db/migrations.rs:1–24`). No embedded migration SQL in `db/mod.rs` beyond runner comment (`src/db/mod.rs:10–19`).
   - Why load-bearing: All persistent domain state (repos, reviews, queue, config, etc.) depends on Postgres + applied migrations.

3. **Redis required for shared rate limiting/state; used at startup**
   - Evidence: `serve.rs` connects `StateStore::connect(redis_url)` (default `redis://127.0.0.1:6379`) and passes into app state; webhook rate limit uses Redis (`src/serve.rs:180–210,389–409`). `src/redis.rs` provides `StateStore`.
   - Why load-bearing: Webhook/API rate limiting and bootstrap/session-related state rely on Redis being available (startup fails if connect fails per `StateStore::connect` behavior in code).

4. **Durable review queue in Postgres with `FOR UPDATE SKIP LOCKED` claims and lease heartbeats**
   - Evidence: `src/bot/queue.rs` (`claim_batch`, `heartbeat`, finalize ops), `src/bot/worker.rs` (listeners, workers, heartbeat task, stale/lease timing). Comment in `queue.rs`: “Jobs carry an ownership lease…” (`src/bot/queue.rs:1–12`).
   - Why load-bearing: Review processing is decoupled from webhook request lifetime; concurrency and crash recovery depend on these semantics.

5. **Webhook authenticity enforced by HMAC (`x-hub-signature-256`) before processing**
   - Evidence: `src/bot/mod.rs:722–761` verifies signature via `verify::verify_signature(config.webhook_secret, &body, sig)`, returns `401` on failure; `ping` handled separately.
   - Why load-bearing: Prevents unauthenticated GitHub event injection into review/installation flows.

6. **Offline mode fail-closed for LLM and registry behavior at key points**
   - Evidence: `src/serve.rs:123–178` sets `registry::set_offline_mode(offline)` from env+DB at boot; `src/llm/config.rs` and `src/llm/mod.rs` (grep/tests noted in INVARIANTS) block LLM when offline; pipeline skips some networked detector steps when offline (`src/bot/review/pipeline.rs` dependency vulns/registry prefetch branches shown).
   - Why load-bearing: Air-gapped/compliance deployments rely on this; behavior is split across layers (see R6).

7. **SSRF validation module is the designated guard for user-supplied URLs**
   - Evidence: `src/ssrf.rs` documents blocking private/metadata IPs and provides resolved variants; used in setup and LLM/HTTP URL validation paths (e.g. `src/api/setup.rs`, `src/llm/config.rs` references per grep in audit).
   - Why load-bearing: Reduces SSRF risk from operator-configured endpoints (LLM base URLs, Postgres URLs in setup flows).

8. **Deterministic Tier-1 detectors run before/alongside optional LLM enrichment; findings flow into policy, gating, persistence, GitHub outputs**
   - Evidence: `src/detectors/mod.rs` registry and `scan`/`run_all`; `src/bot/review/pipeline.rs` orchestrates scan, learning filters, optional dep vuln OSV (async), guidelines, budgeting, judge, persistence via `save_review_to_db` (`src/bot/review/persist.rs`), check run construction (`build_review_check` usage in pipeline).
   - Why load-bearing: Core product value is deterministic review findings plus optional LLM augmentation under policy/gates.

## Judged unjustified or drifted (with falsifiers)

1. **Metrics token documentation/comment vs implementation (drift)**
   - Observation: `src/serve.rs:399–430` states metrics token may come from env or dashboard (`metrics_token`/`CODASAURUS_METRICS_TOKEN`), but `metrics_handler` only checks `CODASAURUS_METRICS_TOKEN` env (`src/serve.rs:557–652`). This is likely drift or incomplete implementation.
   - Why judged unjustified/drifted: Comment promises behavior not implemented; operators following docs/dashboard path may be misled.
   - Falsifier: If code is changed to read `metrics_token` from DB/config in `metrics_handler` (and tests/docs updated), or if comments are corrected to state env-only — either resolves drift. Until then, evidence supports drift.

2. **Mixed lease timing: claim uses `stale_secs` from timeout+padding, heartbeat sets fixed 600s (`queue::heartbeat`)**
   - Observation: `worker.rs` computes `stale_secs` for `claim_batch` (`review_timeout_secs+120`, min 600) (`src/bot/worker.rs:154–210`), while `queue::heartbeat` unconditionally sets `leased_until = NOW() + INTERVAL '600 seconds'` (`src/bot/queue.rs:374–396`). These are related but not obviously derived from the same configured budget in code.
   - Why judged potentially unjustified/drifted (design smell): Two different lease-extension policies increase risk of confusion and incorrect reclaim behavior under non-default timeouts.
   - Falsifier: If heartbeat uses the same `stale_secs`/timeout-derived interval (or is documented as intentionally fixed), or if architecture intentionally separates “initial lease” from “heartbeat lease” with a clear invariant documented in code/comments and tests — that would justify the split.

3. **`review_pr_with_options` is a very large orchestration function (complexity hotspot)**
   - Observation: `src/bot/review/pipeline.rs` contains a long `review_pr_with_options` flow (thousands of lines in that file based on earlier reads) mixing GitHub IO, parsing, detectors, policy, LLM, persistence, comments, checks.
   - Why judged unjustified as a long-term shape (not “wrong today”, but brittle): High change risk and hard-to-test boundaries; evidence of complexity is the file size and mixed responsibilities in one function.
   - Falsifier: If the codebase is refactored into clearly bounded stages (fetch/parse, analyze, decide/policy, publish, persist) with tests at boundaries and `review_pr_with_options` becomes a thin orchestrator, or if the team explicitly accepts this as intentional and maintains strong integration tests covering the full path — that would justify keeping it.

4. **Hardcoded `DEFAULT_ORGANIZATION_ID` throughout bot/queue paths**
   - Observation: `src/db/mod.rs:37–43` and pervasive use in `queue.rs`, `bot/mod.rs` ingest paths as shown.
   - Why judged potentially unjustified if product intends multi-org generally: Creates hidden single-tenant coupling in core review queueing.
   - Falsifier: If product is explicitly single-org by design and this is documented as a deliberate constraint, or if all org-scoped paths are uniformly parameterized and tested for multiple orgs — then the current constant is a transitional detail, not an unjustified design.
