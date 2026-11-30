# INVARIANTS.md

> Evidence-based invariants (“must hold”) with enforcing code and plausible violation points. All citations refer to repository paths at HEAD `9d2c69c` (branch `hardening/2026-11-29`).

## I1 — Webhook ack vs durable enqueue (PR review path)

**Invariant (intended):** For `pull_request` actions `opened|reopened|synchronize|ready_for_review`, the handler performs fast validation and attempts durable enqueue via `queue::enqueue_delivery` inside a bounded timeout; GitHub receives a JSON response (including duplicates/skips) or an error status on timeout/persistence failure — it does **not** guarantee background work beyond what is persisted/enqueued according to that path.

**Enforcing code:**
- `src/serve.rs:389–409`: `/webhook` and `/webhook/` route applies `api::rate_limit::check_webhook_rate_limit(...)`; on error returns early; else calls `bot::handle_webhook(headers, body)`.
- `src/bot/mod.rs:774–786`: when `event == "pull_request"` and action in `{opened,reopened,synchronize,ready_for_review}`, calls `ingest_review_delivery(&payload, delivery_id)` and returns its result.
- `src/bot/mod.rs:1190–1387` (`ingest_review_delivery`): validates repo/PR/sha and installation context, requires `bot_db_pool()` (returns `503` if none), uses `tokio::time::timeout(Duration::from_secs(8), ...)` around DB lookups + `queue::enqueue_delivery(...)`, returns JSON for outcomes (`Enqueued` → `{"status":"ok","job_id":...}`, `Duplicate`, skips like `repository_paused`/`connection_unavailable`/etc.), on error/timeout returns `StatusCode::SERVICE_UNAVAILABLE` (`src/bot/mod.rs:1375–1387`).
- `src/bot/queue.rs:224–318` (`enqueue_delivery`): wraps `persist_job` with `VerifiedDelivery{id, github_id}`, returns `DeliveryOutcome::{Enqueued,Duplicate,ConnectionChanged}`.

**What would violate it (examples):** Enqueueing work only in-memory without calling `enqueue_delivery`/`persist_job` in that path; removing the 8s timeout and allowing long synchronous work inside `ingest_review_delivery`; returning success before durable persistence in a modified flow.

## I2 — Queue claim/lease exclusivity (single worker owns a running job)

**Invariant:** A job moves to `running` only via `claim_batch` with `FOR UPDATE SKIP LOCKED` and a generated `lease_id`; `leased_until` is set; progress/finalization (`mark_done`, `mark_superseded`, `defer_for_sha_claim`, `mark_failed`, `finish_job`) require matching `lease_id` and `status='running'`. Heartbeats extend lease only while owned.

**Enforcing code:**
- `src/bot/queue.rs:521–649` (`claim_batch`): CTE selects due/failed-due/running-stale jobs ordered by priority/run/id, `FOR UPDATE SKIP LOCKED`, updates to `running` or `dead`, sets `lease_id`, `leased_until = NOW() + ($2 seconds * interval)`, manages attempts/last_error; returns `ReviewJob` including `lease_id` (None filtered → treated as dead in that mapping) (`src/bot/queue.rs:627–649`).
- `src/bot/queue.rs:374–396` (`heartbeat`): `UPDATE review_jobs SET leased_until = NOW() + INTERVAL '600 seconds' WHERE id=$1 AND lease_id::text=$2 AND status='running'`, returns false if not owned.
- `src/bot/queue.rs:398–520`: `mark_done`/`mark_superseded` via `finish_job` set terminal/running→done/superseded only if `id, lease_id, status='running'`; `defer_for_sha_claim` requires same ownership; `mark_failed` requires ownership to schedule/dead-letter updates (`src/bot/queue.rs:520–650+` region shown in file tail). `Outcome::LeaseLost` is returned when ownership lost.
- `src/bot/worker.rs:119–296`: computes `stale_secs = (review_timeout_secs + 120).max(600)`, passes to `claim_batch`; heartbeat task runs every 10s while job processed (`src/bot/worker.rs:298–420` in shown section).
- `src/bot/worker.rs:298–420`: on incomplete/empty config or missing credentials may requeue/delay via `mark_failed`/sleep patterns (explicit in code) to avoid running without valid GitHub creds.

**What would violate it:** Finalizing a job without checking `lease_id`/`status`; setting `leased_until` from untrusted client input inappropriately; claiming without `SKIP LOCKED` in concurrent workers; worker continuing to publish results after heartbeat failure is not enforced to abort publication in all code paths (see `process_queued_review`: heartbeat is aborted after processing in normal paths shown, but publication happens inside `review_pr_with_options`/pipeline; **UNVERIFIED** whether pipeline re-checks lease before GitHub side effects beyond SHA/claim checks in that layer alone).

## I3 — Idempotency of GitHub side effects (webhook deliveries, review SHA claims, comments/checks)

**Invariant (intended):**
- Duplicate webhook deliveries are detected via `webhook_deliveries` (by `delivery_id`) to avoid reprocessing the same delivery (`is_duplicate_delivery`).
- Review work is keyed/idempotent per `(organization/repo identity, pr, head_sha)` in queue semantics (`ON CONFLICT ... (pr_number, head_sha)` behavior in `persist_job`) and workers use SHA/current-head checks.
- In-review SHA claim uses `ReviewState::claim_sha` / `reviewed_commits` semantics to avoid duplicate completed work for the same SHA (see `src/state.rs`, `src/bot/worker.rs` `is_queued_head_current`, `release_claim_best_effort`).
- Posting comments/checks attempts idempotency patterns (e.g. `post_or_update_comment`, check existence checks like `review_exists*` in pipeline paths referenced in `src/bot/review/*` and `src/bot/mod.rs` usage). **UNVERIFIED** completeness for every GitHub mutation site.

**Enforcing code:**
- `src/bot/mod.rs:238–270` (`is_duplicate_delivery`): inserts `delivery_id` into `webhook_deliveries` with `ON CONFLICT DO NOTHING`; returns `r == 0` (already seen) when insert affected 0 rows; prunes old rows (`received_at < NOW() - INTERVAL '14 days'`).
- `src/bot/queue.rs:200–354` (`persist_job`, `enqueue_delivery`): records delivery receipt in CTE when `delivery_id` provided and enqueues/reuses job keyed by conflict target including `head_sha`/repo identity fields per SQL shown.
- `src/bot/worker.rs:690–820`: `is_queued_head_current` compares PR head to queued SHA (`src/bot/worker.rs:815–820`); `process_queued_review` may mark `Superseded`/`Deferred`/release claims on mismatch or errors (`src/bot/worker.rs:650–814`).
- `src/state.rs` (reviewed commits / comment tracking): `claim_sha`, `force_claim_sha`, `try_claim_sha`, comment ID helpers (`src/state.rs:1–200+`).
- Pipeline: uses `ReviewState` and checks like “already reviewed this SHA” patterns in `review_pr_with_options` flow (see `src/bot/review/pipeline.rs` and `worker.rs` integration). Example: `force_rereview` flag flows from options/policy (`src/bot/review/pipeline.rs` early in reviewed snippet).

**What would violate it:** Removing delivery dedup; changing conflict keys so the same SHA can be enqueued twice without coalescing; skipping `is_queued_head_current` before publishing; posting new review comments on every retry without update logic.

## I4 — Tenant/org isolation (database and webhook scoping)

**Invariant (intended):** Most review/queue/repo operations are scoped by organization (commonly `DEFAULT_ORGANIZATION_ID` in current code paths) and by repository/installation ownership checks. Webhook PR ingestion verifies repo identity/connection and installation claims before enqueue.

**Enforcing code (key points):**
- `src/db/mod.rs:25,28–29`: `pub const DEFAULT_ORGANIZATION_ID: &str = "00000000-0000-4000-8000-000000000001";` (see `src/db/mod.rs`).
- `src/bot/queue.rs`: `persist_job` binds `DEFAULT_ORGANIZATION_ID` and queries/constraints include `organization_id` (see SQL around `bind(crate::db::DEFAULT_ORGANIZATION_ID)`, conflict on `(organization_id, ...)`) (`src/bot/queue.rs:200–336`). `connected_repository` requires matching org, repo active, installation active (`src/bot/queue.rs:358–420` region shown earlier).
- `src/bot/mod.rs:1190–1387` (`ingest_review_delivery`): looks up repo by `DEFAULT_ORGANIZATION_ID` and `full_name`, checks `active`, `github_id` match, calls `db::installations::claim_default(pool, installation)`, then enqueues with `VerifiedDelivery{github_id,...}` (`src/bot/mod.rs:1271–1387`).
- `src/bot/mod.rs`: `webhook_repository_organization` / ownership checks used in some handlers (e.g. issue comments ignore if not connected org as shown in snippet: `if organization.as_deref() != Some(db::DEFAULT_ORGANIZATION_ID) { ... ignored ... }`) (`src/bot/mod.rs:1054–1128`).
- API layer: `api::rbac` used to require organization context in protected routes (e.g. `repos::list_repos` requires org viewer) (`src/api/repos.rs:80–120`, `src/api/reviews.rs:80–150`).

**What would violate it:** Accepting webhooks for repos not verified against `github_id`/installation mapping; dropping `organization_id` predicates in queue/repo queries; using a global pool without org scoping in multi-tenant assumptions (current default org is explicit). **UNVERIFIED** whether all legacy code paths fully enforce org scoping outside inspected files.

## I5 — Offline mode never opens an LLM connection (fail-closed)

**Invariant:** When offline mode is enabled (env `CODASAURUS_OFFLINE` truthy or DB `offline_mode` truthy per resolution logic), the system must not initiate outbound LLM inference calls; LLM configuration/loading must be treated as unavailable/fail-closed in those paths.

**Enforcing code (re-verified):**
- `src/serve.rs:123–178`: boot computes `db_off` from `db::config::get_config("offline_mode")` and `host_env_on` from `CODASAURUS_OFFLINE`, then calls `crate::registry::set_offline_mode(offline)` (logs source). Registry offline is set at boot from that snapshot (not re-applied from DB in the inspected serve paths after boot).
- `src/llm/config.rs:121–200` (`block_reason`): if no pool, returns `Some(LlmBlock::Offline)` when `bot::offline::offline_mode_from_env_and_db(None)` is true; if pool, loads `get_all_config(pool)` and checks `offline_mode_from_env_and_db(value("offline_mode"))` → `LlmBlock::Offline` (logs `offline_mode: skipping LLM config (fail-closed)`), else checks `llm_provider` disabled → `LlmBlock::Disabled`. `src/llm/config.rs:234–303` (`LlmConfig::from_db_or_env`): returns `None` if `block_reason(...)` is `Some(...)` (so callers do not get an LLM config). `src/llm/config.rs:303+` shows env/DB resolution for base URL/model/key only after passing the block check.
- `src/serve.rs:659–760` (`health_response`): recomputes offline via `bot::offline::offline_mode_from_env_and_db(config.get("offline_mode").map(String::as_str))` when DB config is read for health, and reports egress accordingly (per-request/health computation path).
- `src/bot/review/pipeline.rs:900–930`: runs `detectors::dependency_vulns::detect(&parsed_files_collected).await` only when `config.checks.dependency_vulns && !offline_mode` (pipeline uses its run-scoped `offline_mode` variable).

**What would violate it:** Calling `llm::review_diff`/using `LlmConfig` from `from_db_or_env` without honoring `None`; setting registry offline only at boot and then changing DB/env without any reapply path while other layers recheck (split behavior noted); constructing LLM clients outside these gates. (See R6 in `hardening/RISK_REGISTER.md` for the split-risk note.)

## I6 — SSRF guard is the only intended path for user-supplied URLs (to external HTTP targets)

**Invariant:** User-supplied URLs for LLM endpoints, Postgres URLs (setup), and general HTTP integrations must pass SSRF validation (`validate_*`/`validate_*_resolved`) that blocks private/metadata/link-local/loopback in disallowed cases and uses DNS resolution checks where provided; code should not make arbitrary outbound requests to raw user URLs without these guards.

**Enforcing code:**
- `src/ssrf.rs`: `validate_llm_base_url`, `validate_llm_base_url_resolved`, `validate_http_url`, `validate_http_url_resolved`, `validate_postgres_url`, `validate_postgres_url_resolved`; blocks localhost/metadata hosts and blocked IP ranges (RFC1918, link-local, metadata IPs like `169.254.169.254`, etc.), supports allowing loopback only for specific cases (`src/ssrf.rs:1–320`).
- Usage examples:
  - `src/api/setup.rs`: imports/uses `ssrf` for database URL validation (`validate_postgres_url_resolved`) and LLM base URL validation in setup flows (seen in `src/api/setup.rs` imports and logic around lines shown earlier: `use crate::ssrf; ... validate_postgres_url_resolved(&body.url)` patterns in that file).
  - `src/llm/config.rs` / gateway paths: validate LLM endpoint URLs before use (grep showed references in `llm/config.rs` context; **UNVERIFIED** exact line numbers beyond grep, but module is the designated boundary).

**What would violate it:** Adding a new feature that fetches a user-provided `base_url`/`api_base`/webhook-like external URL via `reqwest` without calling `ssrf::validate_*_resolved` (or equivalent); parsing URLs but skipping DNS rebinding checks where required; allowing `file://` or other schemes by bypassing `validate_url` scheme allowlists.

## I7 — Secrets never logged (policy + mitigations in code)

**Invariant:** Secrets (tokens, private keys, API keys, webhook secrets, DB passwords in URLs) must not be written to logs/traces in plaintext. Code includes redaction helpers and explicit non-logging choices in sensitive paths; however, this is partially a discipline invariant (no grep-proof guarantee).

**Enforcing/mitigating code:**
- `src/bot/markdown.rs`: `redact_secrets` used to scrub messages/suggestions/code snippets before persisting findings judge rationale/snippets in some paths (see `src/bot/review/persist.rs`: calls `crate::bot::markdown::redact_secrets(...)` for message/suggested_fix/code_snippet/judge_rationale) (`src/bot/review/persist.rs:60–150`).
- Webhook signature verification uses HMAC over raw body and compares via `verify::verify_signature` (`src/bot/mod.rs:722–728`) — does not log the secret.
- GitHub App private key loaded via `github_jwt::require_private_key_from_env()` / resolution helpers; logs on failure are generic messages (e.g. `src/main.rs:168–181` warns about missing private key but does not print key).
- `src/serve.rs` health/boot logs avoid printing full DB URLs in plain form in some messages? `db::safe_db_target` is used conceptually in pool connect logging (`src/db/mod.rs:160–210` shows `safe_db_target`/logs host:port/db). Pool connect logs include target via `safe_db_target` (`src/db/mod.rs:320–420`).
- `src/api/setup.rs` and config flows store keys in DB/config; API responses typically mask secrets in UI-facing fields (pattern seen in setup/settings flows in codebase) — **UNVERIFIED** for every endpoint without full scan.

**What would violate it:** Logging request bodies containing webhook secrets or GitHub payloads at debug without redaction in new code; printing `DATABASE_URL`/private key contents in errors; adding `tracing::debug!(..., api_key = %key, ...)` in LLM/client code. (No such direct logging observed in the inspected snippets above.)

## I8 — Migration ordering

**Invariant:** Database schema changes are applied in filename/version order by SQLx’s file migrator; the embedded runner is the single path used at startup.

**Enforcing code:**
- `src/db/migrations.rs`: `pub static FILE_MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");` and `run_migrations(pool)` runs `FILE_MIGRATOR.run(pool)` (`src/db/migrations.rs:1–24`). Comment states migrations live in `migrations/` applied in filename/version order.
- `src/db/mod.rs:394–420`: `create_pool` calls `migrations::run_migrations(&pool).await?` after establishing pool (or after connect attempts succeed) (`src/db/mod.rs:394–420`).
- `migrations/` directory contains ordered files from `0001_initial_schema.sql` through `0053_repository_index_ownership.sql` (listed in repo). Example includes `0027_queue_lease_recovery.sql`, `0033_organization_foundation.sql`, etc., consistent with queue/org/lease features described in code.

**What would violate it:** Manually mutating schema in production without a new migration file; adding a migration with a lexicographically out-of-order name that breaks expected ordering; bypassing `run_migrations` on startup in a new deploy path; embedding destructive changes without matching code rollout strategy (operational risk; code enforces ordering, not safety of content).
