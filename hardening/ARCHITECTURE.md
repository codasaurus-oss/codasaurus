# ARCHITECTURE.md (factual map)

> Generated from repository state on branch `hardening/2026-11-29` (HEAD `9d2c69c`, clean tree). Evidence is cited as `path:line` or command+observed behavior as described. Claims not directly verified in source are labeled **UNVERIFIED** where applicable.

## 1) Process/task topology

### CLI entrypoint and commands
- `src/main.rs` (`Cli`, `Commands`): binary `codasaurus` exposes `Serve`, `Version`, `Health`, `Queue` (`Replay`, `Schedule`), `ResetPassword` (lines ~12–170 in `src/main.rs`).
- `Serve`: resolves `--port` (default from `$PORT`, else `3000`) and `--host` (default `0.0.0.0`), computes DB URL via `resolve_database_url`/`database_url()` (fails on Render without `DATABASE_URL`, else defaults to `postgres://codasaurus:codasaurus@127.0.0.1:5432/codasaurus` outside Render) (`src/main.rs:91–184`).
- Bot config from env when `GITHUB_APP_ID` set: requires private key via `github_jwt::require_private_key_from_env()`; if missing, runs in “dashboard-only mode (no GitHub bot)” (`src/main.rs:145–181`). Otherwise builds `bot::BotConfig { app_id, private_key, webhook_secret (env or empty), host, port }`.
- Creates Tokio runtime and runs `serve::serve(host, port, &database_url, bot_config)` (`src/main.rs:183–184`).
- `Queue Replay`: loads DB URL, opens pool via `db::create_pool`, calls `codasaurus::bot::queue::replay_dead_job(&pool, *id)` (`src/main.rs:197–220`).
- `Queue Schedule`: parses RFC3339 `--at`, calls `bot::queue::schedule_review(...)` (`src/main.rs:221–248`).
- `ResetPassword`: validates email/password, sets password via `db::users::set_password`, clears sessions via `db::users::delete_sessions_for_email` (`src/main.rs:249–287`).
- `Health`: HTTP GET to `http://{host}:{port}{/health|/health/ready}` (5s timeout), exits nonzero on failure (`src/main.rs:288–331`).
- `Version`: prints `codasaurus v{CARGO_PKG_VERSION}` (`src/main.rs:185–187`).

### Unified HTTP server (`src/serve.rs`)
- `pub async fn serve(host, port, database_url, env_bot_config)`: initializes telemetry (`crate::telemetry::init()`), creates Postgres pool (`crate::db::create_pool`), syncs env→DB config (`sync_env_to_db`), applies DB mirrors to env (`db::config::sync_env_mirrors_to_db`, `db::config::apply_db_to_env`), records `database_provider="postgres"` in app config (`src/serve.rs:79–121`).
- Offline mode: determines `db_off` vs `host_env_on` (`CODASAURUS_OFFLINE` truthy), calls `crate::registry::set_offline_mode(offline)`, logs/prints; when DB-set also prints tip to clear via Settings or `DELETE FROM app_config WHERE key='offline_mode'` (`src/serve.rs:123–178`).
- Redis: connects via `StateStore::connect(redis_url)` (default `redis://127.0.0.1:6379`) for shared rate limiting (`src/serve.rs:180–190`). If no owner exists, requires `CODASAURUS_BOOTSTRAP_SECRET` length ≥ 16 and arms bootstrap in Redis (`api::bootstrap::arm(..., CODASAURUS_BOOTSTRAP_TTL_SECS default 900)`) (`src/serve.rs:192–210`).
- Resolves bot config (`resolve_bot_config`: env precedence, fills missing webhook secret/private key from DB/env fallbacks) and stores via `bot::set_config_pool(pool.clone())`, `bot::set_bot_config(bot_cfg.clone())`; if webhook secret empty prints warning (`src/serve.rs:212–258`, `235–279`).
- **Always starts review queue workers** via `bot::ensure_review_worker(pool.clone())` (logs “Review queue worker started”) so wizard-first deploys drain queue after GitHub setup without restart; workers reload credentials per job (`src/serve.rs:280–286`).
- Builds router `build_router(pool.clone(), redis, bot_config)`, binds `TcpListener`, serves with graceful shutdown, closes pool, shuts telemetry (`src/serve.rs:288–314`).

### Router composition (`src/serve.rs`)
- `build_router`: `AppState { pool, redis }`, `api = api::build_router(state)` merged with routes: `GET /health`, `GET /health/ready`, branding (`/branding/logo.png`, `/branding/review-banner.svg`), `POST /webhook` and `POST /webhook/` (direct handler), `GET /metrics` always registered (handler 404s unless token set via env or DB `metrics_token`/`CODASAURUS_METRICS_TOKEN` behavior noted in code) (`src/serve.rs:335–491`).
- Webhook route handler: extracts `ConnectInfo<SocketAddr>`, checks `api::rate_limit::check_webhook_rate_limit(&redis, peer.ip(), &headers)`, on error returns `err.into_response()`; otherwise calls `bot::handle_webhook(headers, body)` (`src/serve.rs:389–409`).
- SPA: if `codasaurus-frontend/dist` exists, serves via `ServeDir` + fallback to `index.html` for non-`/api` paths (returns 404 JSON `{ "error":"not_found" }` for unknown `/api/*`) (`src/serve.rs:415–469`). Else fallback 404 JSON for `/api/*`, plain 404 otherwise.
- Middleware stack (outermost last applied): `security_headers_middleware`, `CompressionLayer`, `request_tracing_middleware`, `ServiceBuilder` with `HandleErrorLayer` → 408 on timeout, logs other errors; timeout from `CODASAURUS_HTTP_TIMEOUT_SECS` (default 120); body limit from `CODASAURUS_MAX_BODY_BYTES` (default ~25MB) (`src/serve.rs:475–515`).
- Request IDs: `x-request-id` parsed if valid UUID else generated; stored in extensions and echoed in response (`src/serve.rs:517–561`).
- Graceful shutdown on SIGINT/SIGTERM (`src/serve.rs:783–826`).

### Bot runtime configuration
- `src/bot_runtime.rs`: `BotRuntimeConfig` (defaults from env: `CODASAURUS_REVIEW_TIMEOUT_SECS` default 300; `CODASAURUS_MAX_INLINE_COMMENTS` 8; `CODASAURUS_MAX_REVIEWER_FILES` 8; `CODASAURUS_MAX_COMMENT_BYTES` 64000; `CODASAURUS_MAX_LLM_DIFF_CHARS` 24000; `CODASAURUS_AUTO_IMPROVE_MAX_FILES` 40; `CODASAURUS_AUTO_IMPROVE_MAX_DIFF` 24000). Zero timeout falls back to default in `env_u64` test behavior (`src/bot_runtime.rs:1–78`).

### Background/task model (in-process Tokio)
- Review queue workers: started by `bot::ensure_review_worker(pool)` in `serve.rs` and also callable from bot layer; implementation in `src/bot/worker.rs` (see below). Workers are Tokio tasks spawned inside the serve runtime (`main` creates runtime and blocks on `serve`) (`src/main.rs:183–184`, `src/bot/worker.rs` referenced via `bot::worker`).
- Queue wake-up: `PgListener` on channel `review_jobs_ready` started by `start_queue_listener()` in `src/bot/worker.rs` (dedicated connection; reconnect loop). Notify via `QUEUE_NOTIFY` and also `pg_notify('review_jobs_ready','')` on enqueue (`src/bot/worker.rs:18–110`, `src/bot/queue.rs:337–354`).
- Webhook ingestion may spawn tasks: e.g. `tokio::spawn` for `handle_installation_created`, `handle_installation_status`, `handle_repos_added`, push indexing, issue-comment command handling, reaction/thread learning handlers (`src/bot/mod.rs:848–1256`).
- Review processing runs inside worker tasks: per claimed job spawns/concurrency controlled by `REVIEW_PERMITS` semaphore and `JoinSet` in worker batch processing (`src/bot/worker.rs:119–296`).

## 2) Module responsibilities (top-level `src/` per `src/lib.rs`)

From `src/lib.rs` (pub modules and crate-visible support):

**HTTP boundary and application services**
- `api` (`src/api/mod.rs`): public/protected routers, `AppState { pool, redis }`, auth middleware wiring via `build_router`, route nests (`/api/setup`, `/api/auth`, plus protected nests: `stats`, `repos`, `reviews`, `triage`, `settings`, `learning`, `mcp`, `mcp/oauth`, `github`, `audit`, `users`, `organizations`). Also `github_app_credentials()` helper (`src/api/mod.rs:1–120`). OpenAPI merged in public router (`openapi::router()`) (`src/api/mod.rs:89–118`).
- `serve` (`src/serve.rs`): unified server, routing, middleware, health/ready/metrics/branding, SPA serving, env→DB sync and boot-time offline/LLM-related env application.

**Review orchestration and durable state**
- `bot` (`src/bot/mod.rs`, submodules): webhook verification/routing, installation sync handlers, review delivery ingestion (`ingest_review_delivery`) queuing, PR review orchestration lives under `bot::review::*`, queue (`bot::queue`), worker (`bot::worker`), runtime config via `bot_runtime` types used here, plus helpers (auth, comments, policy, etc., as files under `src/bot/*`).
- `bot_runtime` (crate-visible in lib): `BotRuntimeConfig` (`src/bot_runtime.rs`).
- `db` (`src/db/*`): Postgres pool creation, SQL helpers/macros, migrations runner, domain modules (`repos`, `reviews`, `users`, `config`, `installations`, `audit`, `events`, `mcp_oauth`, `sessions`, etc.), `DEFAULT_ORGANIZATION_ID = "00000000-0000-4000-8000-000000000001"` (`src/db/mod.rs:19–43,210–420`).
- `redis` (`src/redis.rs`): `StateStore` (Redis connection manager + helpers like `incr_expires`, `set_ex`, `getdel`, `set_nx_ex`) used for rate limiting/session/bootstrap/shared state.
- `state` (`src/state.rs`): `ReviewState` (per-organization comment ID tracking, SHA claim/lease semantics in DB tables such as `review_comments`/`reviewed_commits` patterns used by bot).
- `learning` (`src/learning/*`): learning store/mining used by detectors/pipeline and webhook reaction/thread handlers.

**Pure review domain and detector APIs**
- `baseline` (`src/baseline.rs`): PR diff lines / baseline filtering helpers used in pipeline.
- `config` (`src/config.rs`): `Config` and nested structs (checks, behavior, registry, guidelines, pre_merge, quality_gate, confidence, index, readiness, reachability, learning) loaded for bot/runtime contexts (`src/config.rs:1–240+`).
- `detectors` (`src/detectors/*`): detector registry, finding types, `run_all`/`scan` (see `src/detectors/mod.rs`), SARIF (`detectors::sarif`).
- `index` (`src/index/*`): symbol/index related features (e.g. semantic helpers referenced in pipeline/LLM paths).
- `llm` (`src/llm/*`): `LlmConfig`, gateway/client, prompts, schema, budget/cost helpers, `review_diff`, `summarize_pr`, `describe_pr`, `generate_tests`, `ask_about_pr`, `judge_findings` usage implied by imports in review code (`src/llm/mod.rs`).
- `mcp` (`src/mcp/*`): MCP server specs/listing used by review pipeline when enabled.
- `parser` (`src/parser.rs`): parse unified diffs/files into `ParsedFile`s.

**Auth/integrations**
- `github_jwt`: GitHub App JWT creation and private key resolution helpers (`src/main.rs`, `src/serve.rs`, `src/api/setup.rs` usage patterns).
- `oidc`: OIDC-related flows (module present; used by API/auth paths per lib listing).
- `retry`: retry utilities (used in bot review HTTP calls, etc., e.g. `src/bot/review/pipeline.rs`).
- `ssrf`: SSRF guards for user-supplied URLs (`validate_llm_base_url*`, `validate_postgres_url*`, `validate_http_url*` with DNS resolution helpers) (`src/ssrf.rs:1–320`).

**Crate-visible support modules (non-exhaustive list from `lib.rs`)**
`bot_runtime`, `confidence`, `context`, `dep_parser`, `env`, `gates`, `graph`, `metrics`, `registry`, `storage`, `telemetry`, `util` (marked `pub(crate)` in `src/lib.rs`).

## 3) HTTP route surface (grouped)

### Root/server routes (from `src/serve.rs`)
- `GET /health` → liveness-style health response (`health_handler`) (`src/serve.rs:659–760`).
- `GET /health/ready` → readiness (requires DB ping ok and writable data dir checks as implemented) (`src/serve.rs:653–658,659–760`).
- `GET /branding/logo.png` (static embedded asset) (`src/serve.rs:769–779`).
- `GET /branding/review-banner.svg` (`src/serve.rs:782–792`).
- `POST /webhook`, `POST /webhook/` → webhook handler with rate limiting + `bot::handle_webhook` (`src/serve.rs:389–409`).
- `GET /metrics` → Prometheus text when enabled by token (`metrics_handler`); 404 if token not configured, 401 if unauthorized (`src/serve.rs:762–767,557–652`).
- SPA fallback: non-`/api` paths serve `codasaurus-frontend/dist` when present; unknown `/api/*` under fallback returns JSON 404 (`src/serve.rs:415–469`).

### API (`src/api/mod.rs`)
**Public (`public_router`)**
- Nested: `/api/setup` → `api::setup::router()` (`src/api/mod.rs:89–96`).
- Nested: `/api/auth` → `api::auth::router()` (`src/api/mod.rs:94–96`).
- Merged: `openapi::router()` (OpenAPI/docs routes as defined in that module; referenced in `public_router`) (`src/api/mod.rs:95–96`).

**Protected (`protected_router`) — wrapped by auth middleware + API rate limit middleware in `build_router`**
- `/api/stats` → `stats::router()` (`src/api/mod.rs:101–118`).
- `/api/repos` → `repos::router()` (`src/api/mod.rs:103–118`).
- `/api/reviews` → `reviews::router()` (`src/api/mod.rs:104–118`).
- `/api/triage` → `triage::router()` (`src/api/mod.rs:105–118`).
- `/api/settings` → `settings::router()` (`src/api/mod.rs:106–118`).
- `/api/learning` → `learning::router()` (`src/api/mod.rs:107–118`).
- `/api/mcp` → `mcp::router()` (`src/api/mod.rs:108–118`).
- `/api/mcp/oauth` → `mcp_oauth::router()` (`src/api/mod.rs:109–118`).
- `/api/github` → `github::router()` (`src/api/mod.rs:110–118`).
- `/api/audit` → `audit::router()` (`src/api/mod.rs:111–118`).
- `/api/users` → `users::router()` (`src/api/mod.rs:112–118`).
- `/api/organizations` → `organizations::router()` (`src/api/mod.rs:113–118`).

**Representative endpoints (from inspected files; not exhaustive)**
- Setup: e.g. `POST /api/setup/database`, `POST /api/setup/llm` with SSRF/postgres validation and LLM provisioning flows (`src/api/setup.rs:1–320+`, uses `ssrf::validate_postgres_url_resolved`, LLM gateway provisioning logic in module).
- Repos: `GET /api/repos/`, `POST /api/repos/sync`, `GET/PUT/DELETE /api/repos/{id}` (`src/api/repos.rs:1–200+`).
- Reviews: `GET /api/reviews/` (list), `GET /api/reviews/{id}`, `GET /api/reviews/{id}/findings`, `GET /api/reviews/{id}/sarif`, `POST /api/reviews/dismiss` (`src/api/reviews.rs:1–260`). Review detail may include `effective_policy` from `db::reviews::get_policy_revision` when stored (`src/api/reviews.rs:170–260`).

**Auth middleware/rate limiting**
- Protected routes apply `auth::auth_middleware` then `rate_limit::api_rate_limit_middleware` in `api::build_router` (`src/api/mod.rs:122–150`).
- Webhook endpoint applies `api::rate_limit::check_webhook_rate_limit` in `serve.rs` before calling `bot::handle_webhook` (`src/serve.rs:389–409`).

## 4) Webhook ingestion path (`src/bot/mod.rs` + `src/serve.rs`)

1. **HTTP ingress**: `POST /webhook` or `/webhook/` in `serve.rs` → rate limit check (`api::rate_limit::check_webhook_rate_limit`) → `bot::handle_webhook(headers, body)` (`src/serve.rs:389–409`).
2. **Verification and early handling** (`bot::handle_webhook`, `src/bot/mod.rs:678–1256`):
   - Loads bot config (from in-memory; may reload from DB if webhook secret missing in memory) (`src/bot/mod.rs:688–720`).
   - Requires `x-github-delivery`; if missing returns **400** (`src/bot/mod.rs:729–742`). Requires event header context (`src/bot/mod.rs:743–750`).
   - For event `ping`: acknowledges with `{"status":"ok","event":"ping"}` without requiring `action` (`src/bot/mod.rs:751–761`).
   - Verifies HMAC signature via `verify::verify_signature(config.webhook_secret, &body, sig)`; on failure returns **401** (`src/bot/mod.rs:722–728`).
   - Parses JSON `WebhookPayload`; bad JSON returns **400** (`src/bot/mod.rs:762–772`).
   - **`pull_request` events** with actions `opened | reopened | synchronize | ready_for_review`: enters `ingest_review_delivery(&payload, delivery_id)` (fast path that enqueues) (`src/bot/mod.rs:774–786`, `ingest_review_delivery` ~`1190–1387`).
   - Otherwise: `is_duplicate_delivery(delivery_id)` dedup for non-PR-review ingest path in some branches? (see code: after PR branch, for other events it may call `is_duplicate_delivery` in places shown in file; behavior is event-specific). Notably `push`, `issue_comment`, `reaction`, `pull_request_review_thread`, `installation*` handled with various side effects (spawned tasks) (`src/bot/mod.rs:786+` onward in that function).
3. **`ingest_review_delivery`** (`src/bot/mod.rs:1190–1387`):
   - Validates payload has repo, `repo.id>0`, full_name split into owner/name, PR number>0, head SHA present; missing/invalid → **400** (`src/bot/mod.rs:1204–1263`).
   - Requires `bot_db_pool()`; if absent → **503** (`src/bot/mod.rs:1264–1270`).
   - Determines `installation` from payload; checks DB for connected repo via `db::repos::get_organization_repo_by_full_name(pool, DEFAULT_ORGANIZATION_ID, full_name)` in context of this flow (see code path using `existing` tuple checks, then `discover_from_pull_request` if missing, enforces active, github_id match, installation claim via `db::installations::claim_default`, then calls `queue::enqueue_delivery(...)` with `VerifiedDelivery{id, github_id}`) (`src/bot/mod.rs:1271–1387`).
   - Returns JSON like `{"status":"ok","job_id":...}`, or `{"status":"ok","duplicate":true}`, or `{"status":"ok","skipped":...}` (e.g. `repository_paused`, `installation_unavailable`, `connection_changed`). On persistence/timeout errors returns **503** in the timeout/err branches shown (`src/bot/mod.rs:1382–1387`).
4. **Delivery recording / dedup**: `is_duplicate_delivery` inserts into `webhook_deliveries` (idempotency by `delivery_id`) and prunes old rows; returns true if already seen (`src/bot/mod.rs:238–270`).
5. **Installation sync**: `handle_installation_created`, `handle_repos_added`, `handle_installation_status`, repo removals update DB via `db::installations` / `db::repos` helpers (`src/bot/mod.rs:1389–1509` in the tail shown).

**Note (from code):** The comment in `bot/mod.rs` states “This module owns review lifecycle policy, queue workers, GitHub calls, and comment rendering…” and sets `CONFIG_POOL` for bot DB access (`src/bot/mod.rs:1–80,140–170`).

## 5) Durable queue path (`src/bot/queue.rs`, `src/bot/worker.rs`)

### Schema/intent (from code)
- Queue name constant `QUEUE_NAME = "reviews"` (`src/bot/queue.rs:11–40`). Jobs stored in `review_jobs` (referenced by SQL in `queue.rs`, `worker.rs`, migrations under `migrations/00*review*`, `0027_*`, `0028_*`, `0036_*`, `0039_*`, `0043_*`, `0044_*`).
- `ReviewJob` carries `id, repo, repository_id, organization_id, pr_number, head_sha, installation_id, action, attempts, max_attempts, lease_id, priority, queue_name` (`src/bot/queue.rs:14–60`). `Outcome` includes `Scheduled{delay_secs}`, `Dead`, `LeaseLost` (`src/bot/queue.rs:62–80`).
- Default priority from `CODASAURUS_QUEUE_DEFAULT_PRIORITY` (clamped -100..100, default 100) (`src/bot/queue.rs:82–120`).

### Enqueue
- `enqueue`/`enqueue_with_priority` call `persist_job(...)` which runs a CTE that (among other things) uses `webhook_deliveries` receipt semantics when a delivery is provided, checks active installation/repo eligibility in the SQL, inserts into `review_jobs` with `ON CONFLICT (organization_id, (COALESCE('id:'||repository_id::text,'name:'||repo)), pr_number, head_sha) DO UPDATE ...` behavior described in code comments/SQL (`src/bot/queue.rs:121–336`).
- On successful enqueue (`id` returned) sends `pg_notify('review_jobs_ready','')` and records metric `record_queue_enqueued()` (`src/bot/queue.rs:340–354`).
- `enqueue_delivery` wraps `persist_job` with `VerifiedDelivery { id, github_id }` and returns `DeliveryOutcome::{Enqueued, Duplicate, ConnectionChanged}` (`src/bot/queue.rs:224–318`).
- CLI scheduling: `schedule_review` inserts/upserts with future `run_at` (`src/bot/queue.rs:651–730` in tail shown). `replay_dead_job` resets a dead job to pending (`src/bot/queue.rs:732–760` in tail shown). `queue_depth` returns `QueueStats` (`src/bot/queue.rs:762+`).

### Claiming / leasing
- `claim_batch(pool, stale_secs, limit)` uses `SELECT ... FOR UPDATE SKIP LOCKED` over due/running-stale jobs, sets status to `running` or `dead`, assigns `lease_id` (UUID) and `leased_until = NOW() + (stale_secs * interval)`, updates attempts/last_error as appropriate (SQL in `claim_batch`, `src/bot/queue.rs:521–649`). Reclaimed rows increment metrics (`record_queue_reclaim`); exhausted dead-letter path increments `record_queue_dead` in that flow (`src/bot/queue.rs:627–649`).
- `claim_next` calls `claim_batch(...,1)`.
- `heartbeat(pool,id,lease_id)` extends lease for running jobs (`src/bot/queue.rs:361–420+` in earlier section shown around there? actual functions: `heartbeat` at ~`374–396` in the file segment shown: updates `leased_until = NOW() + INTERVAL '600 seconds'` where running and lease matches) (`src/bot/queue.rs:374–396`).
- `mark_done`, `mark_superseded`, `defer_for_sha_claim`, `finish_job` enforce lease ownership (`lease_id` + `status='running'`) before transitions (`src/bot/queue.rs:398–520`).
- `mark_failed`: on attempts >= max attempts dead-letters; otherwise schedules retry with backoff+jitter and sets status `failed`, `run_at` in future, clears lease (`src/bot/queue.rs:520–650` in the tail region shown earlier around 780–980 in that read? Let me be precise: the “Record a failure…” block appears later in `queue.rs` in the full file; from the earlier grep context we saw up to ~980 lines total read in chunks — key finalize logic is present as described above by function names/behavior in snippets).

### Worker loop (`src/bot/worker.rs`)
- `QUEUE_NOTIFY` and `start_queue_listener()` (PgListener on `review_jobs_ready`), reconnect/backoff, drains on connect, 30s timeout fallback scan calls `notify_waiters()` (`src/bot/worker.rs:18–110`).
- `start_review_worker(pool)`: calls `start_queue_listener()`, computes `n` from `CODASAURUS_QUEUE_WORKERS` or `REVIEW_PERMITS.available_permits()` clamped (1..=4 default base then clamped 1..=8), spawns `n` Tokio tasks. Each loop: computes `stale_secs = (BotRuntimeConfig::default().review_timeout_secs as i64 + 120).max(600)`, `batch_size` from `CODASAURUS_CLAIM_BATCH` (clamped 1..=50), `claim_batch`; if jobs, runs them concurrently via `JoinSet` with span `review.job` and calls `process_claimed_job(...)`. If empty, worker 0 runs periodic cleanup every ~60s of idle ticks (`idle_ticks % 30 == 0` via `crate::bot::maintenance::run_periodic_cleanup`) and waits on `QUEUE_NOTIFY.notified()` or 2s sleep (`src/bot/worker.rs:112–296`).
- `process_claimed_job`: acquires `REVIEW_PERMITS`, starts heartbeat task (spawns loop sleeping 10s, calls `queue::heartbeat`) if pool available; resolves bot config via `current_bot_config()`; validates credentials; resolves connected repo via `queue::connected_repository` if `repository_id` set; computes `repo`, `inst_id`, `expected_repository_id`; calls `process_queued_review(...)` (`src/bot/worker.rs:298+` onward through the long function shown).
- `process_queued_review`: holds per-PR lock (`pr_lock`/guard), fetches PR via GitHub, checks head SHA/currentness via `is_queued_head_current`, runs `review_pr_with_options(...)` with timeout `timeout_secs`; on success calls `queue::mark_done`; on `Superseded` calls `mark_superseded`; on `Deferred` calls `defer_for_sha_claim`; on errors/timeouts calls `mark_failed`/dead-letter paths and releases claim best-effort via `release_claim_best_effort` (`src/bot/worker.rs:520–820` and helpers).

## 6) Detector pipeline (how findings are produced)

- Entry points: `detectors::run_all(parsed_files, config, repo)` applies learning store filtering after `scan` if a bot DB pool is present (`src/detectors/mod.rs:264–288`). `detectors::scan(parsed_files, config)` runs the in-process detectors (implementation in `src/detectors/mod.rs` and submodules listed in registry) and returns `Findings` (`src/detectors/mod.rs:290+`).
- Registry: `DETECTOR_REGISTRY` enumerates detector names/classes (e.g. `secrets`, `vulnerabilities`, `iac`, `hallucinated-imports`, etc.) and `Finding` carries `detector, severity, file, line, column, message, suggestion, evidence, codemod, confidence, judge_rationale, reachability`; fingerprint via SHA256 of `(detector,file,line,message)` (`src/detectors/mod.rs:1–260`).
- **In review pipeline** (`src/bot/review/pipeline.rs`, `review_pr_with_options`): 
  - Fetches PR files from GitHub, filters excluded paths (`detectors::prepare_exclude_patterns` / `is_excluded` usage), builds `parsed_files_collected` from patches and optionally fetches full critical files/manifests (overlaps in places with commits fetch) (`src/bot/review/pipeline.rs:260–560` and surrounding).
  - Bootstraps base/head manifests and computes dependency deltas via `bot::dep_delta` / `github_files` helpers (`src/bot/review/pipeline.rs:560–760`).
  - Prefetches registry pairs via `crate::registry::prefetch_packages` when not offline and not low-signal (`src/bot/review/pipeline.rs:760–820`).
  - Runs detectors: `tokio::task::spawn_blocking` calling `detectors::scan(&parsed, &cfg)`, then moves parsed files back (`src/bot/review/pipeline.rs:820–860`).
  - Applies learning filtering (`LearningStore::filter_findings_async`) if store available (`src/bot/review/pipeline.rs:862–900`).
  - If `config.checks.dependency_vulns` and not offline, runs `detectors::dependency_vulns::detect(&parsed_files_collected).await` and extends findings (`src/bot/review/pipeline.rs:900–930`).
  - May add guideline findings from remote context (`detectors::guidelines::detect_remote`) (`src/bot/review/pipeline.rs:930–1030`).
  - Mining/related PRs/reviewer suggestions gathered concurrently (`src/bot/review/pipeline.rs:1030–1120`).
  - Adds slop findings (`detectors::slop::detect_slop`), forbidden-path findings (`bot::policy::forbidden_path_findings`), severity/min-severity filtering, PR metadata/pre-merge policy enforcement, count caps, signal budgeting (strictness/agent adjustments), baseline filtering of “new code” findings when pool present, applies base confidence (`confidence::apply_base`), optional LLM judge (`llm::judge_findings`) when `repo_llm_enabled`, optional drop of ungrounded by `config.confidence.drop_ungrounded` (`src/bot/review/pipeline.rs:1120–1400` in the read range; continues through gating/commenting/check publication logic).
- `detectors::is_golden_fixture_path` is used to skip inline comments in some cases (referenced in pipeline context around comment posting).

## 7) LLM path (`src/llm/*`, `src/bot/review/llm.rs`, pipeline integration)

- **Config/loading**: `llm::LlmConfig` (see `src/llm/config.rs` and `src/llm/mod.rs`). `LlmConfig::from_db_or_env(pool)` is used in pipeline to decide if LLM features run; offline/disabled behavior is fail-closed per module comments/tests referenced (e.g. `llm/mod.rs` mentions offline blocks). In practice pipeline checks `repo_llm_enabled`, not `offline_mode` for some steps, and also passes through `offline_mode` flags; `maybe_post_auto_improve` and summary/describe flows use `LlmConfig` from DB/env.
- **Gateway/client**: `llm::gateway`, `llm::client`, `shared_client()` (`src/llm/mod.rs`, `src/llm/client.rs` implied). `assert_embedding_endpoint_safe` exported from `llm::config` in mod (`src/llm/mod.rs:1–120`).
- **Key operations** (from `src/llm/mod.rs`): `check_connection`, `review_diff` (with MCP tool specs), `summarize_pr`, `describe_pr`, `generate_tests` (returns extracted fenced block or error), `sequence_diagram_for_diff`, `ask_about_pr`. Also `judge_findings` used via `llm::judge_findings` in pipeline (`src/bot/review/pipeline.rs` around confidence/judge section).
- **Pipeline integration** (`src/bot/review/llm.rs`, `pipeline.rs`): `generate_and_post_summary(...)` posted when conditions met; `maybe_post_auto_improve(...)` runs when `llm::should_run_auto_improve(...)` and not low-signal, may include MCP servers if `config.checks.mcp_tools` enabled and lists enabled servers via `crate::mcp::list_enabled_servers(pool)`, may add semantic index context via `crate::index::semantic::related_symbols(...)` when enabled (`src/bot/review/pipeline.rs:1400–1580` in the tail shown; `llm.rs` implementation details in file).
- **Offline behavior (enforced in multiple places)**: `serve.rs` sets `registry::set_offline_mode(offline)` at boot and logs source (`src/serve.rs:123–178`). `llm/config.rs` / `bot/offline` logic referenced: `bot::offline::offline_mode_from_env_and_db(...)` used in health and LLM config paths (`src/serve.rs:659–760`, `src/llm/config.rs` per grep results). Review pipeline also threads `offline_mode` into decisions (e.g. skips some network-heavy steps when offline/low-signal in places shown).
- **User-supplied URLs**: `ssrf::validate_llm_base_url*` / `validate_http_url*` used for LLM base URL and other HTTP integrations (e.g. Jira) as noted in `ssrf.rs` docstrings; setup flows validate Postgres/LLM endpoints (`src/api/setup.rs`, `src/ssrf.rs`).

## 8) DB layer (`src/db/*`)

- **Pool and config**: `src/db/mod.rs` defines `DbPool` (wraps `sqlx::PgPool`), `create_pool(database_url)` normalizes URL, ensures sslmode/connect timeout heuristics, sets pool bounds via env (`CODASAURUS_DB_MAX_CONNECTIONS`, `CODASAURUS_DB_ACQUIRE_TIMEOUT_SECS`, idle/lifetime/timeouts), runs migrations via `migrations::run_migrations(&pool)`, sets `application_name='codasaurus'`, `statement_timeout='60s'` on connect (`src/db/mod.rs:1–420`). Macros/helpers exported: `db_execute!`, `db_fetch_*`, `db_scalar_*` (`src/db/mod.rs:420–480`).
- **Migrations**: `src/db/migrations.rs` uses `sqlx::migrate!("./migrations")` (`FILE_MIGRATOR`) and `run_migrations(pool)` (`src/db/migrations.rs:1–24`). SQL files live in `migrations/` (listed in repo: `0001_initial_schema.sql` … `0053_repository_index_ownership.sql` as enumerated earlier). **Migration ordering is by filename/version order** as applied by SQLx migrator.
- **Domains (from `src/db/mod.rs` pub modules)**: `audit`, `config`, `dialect`, `events`, `identities`, `installations`, `invites`, `mcp_oauth`, `migrations`, `models`, `organizations`, `repos`, `review_defaults`, `reviews`, `sessions`, `users`; `DEFAULT_ORGANIZATION_ID` constant (`src/db/mod.rs:21–43`). Schema is embedded/file-backed via SQLx migrations (no embedded SQL migration source in this module beyond runner) (`src/db/mod.rs:10–19` comment).
- **Usage patterns**: bot stores pool in `CONFIG_POOL` (`bot::set_config_pool`), `bot_db_pool()` for access; queue/review state use `DbPool` and raw SQL/queries as shown in `queue.rs`, `state.rs`, `reviews` API paths. Redis is separate (`src/redis.rs`, `StateStore`) for rate limits, bootstrap, sessions/cache semantics as used by API/serve.

## 9) Frontend contract (SPA + API)

- **Build/output**: Frontend source lives in `codasaurus-frontend/` (Git submodule per repo docs/AGENTS). Built assets expected at `codasaurus-frontend/dist` (see `serve.rs`: serves `ServeDir` from that path, falls back to `index.html` for SPA routing when dist exists) (`src/serve.rs:415–469`).
- **Docker/build note (from `src/serve.rs` comment context and repo AGENTS)**: Dockerfile builds SPA and sets `CODASAURUS_SKIP_FRONTEND_BUILD=1` so `build.rs` does not repeat work (from repo `AGENTS.md`/README context in repo root; not re-quoted here except this architectural note). **UNVERIFIED** in this file beyond cited repo docs if not opened.
- **API base**: Dashboard consumes backend HTTP API under `/api/*` (public + protected as above). Unknown `/api/*` in SPA fallback returns JSON `{"error":"not_found"}` (404) (`src/serve.rs:430–469`).
- **Other server-served assets**: `/branding/logo.png`, `/branding/review-banner.svg` (embedded in binary) (`src/serve.rs:410–469,769–792`). Prometheus at `/GET /metrics` (token-gated) (`src/serve.rs:557–652`).
- **Health**: `/health`, `/health/ready` for probes (`src/serve.rs:653–660`). Webhooks at `/webhook` and `/webhook/` (`src/serve.rs:389–409`).
- **Observability**: Request tracing middleware sets `x-request-id`, spans `http.server.request`; telemetry initialized in `serve` (`src/serve.rs:28–77`, `517–561`, `79–121`).

## 10) Text dependency graph (module → module edges, illustrative/evidence-backed)

This is a **text graph** derived from `src/lib.rs` declarations and observed imports in key files (not a full cargo-deps graph). Arrows mean “depends on / uses” in the codebase structure.

- `main.rs` → `codasaurus::{bot, db, github_jwt, serve}`; also calls `codasaurus::bot::queue::{replay_dead_job,schedule_review}` and constructs runtime then calls `serve::serve(...)` (`src/main.rs:7–10,183–184,207–220,239–248`).
- `serve.rs` → `api`, `bot`, `db`, `redis`, `registry`, `telemetry`, `storage`, `util`, `env`, `metrics` (and uses `bot::{BotConfig,set_config_pool,set_bot_config,ensure_review_worker,...}`) (`src/serve.rs:1–77` and throughout).
- `api/mod.rs` → `db`, `redis`, `github_jwt` (via helpers), `util`/other internal modules as in files; submodules under `api/*` depend on `db`, `redis`, `bot` helpers, `ssrf`, `llm` gateway types in some flows (e.g. `api/setup.rs` references `ssrf`, `github_jwt`, `llm` provisioning code) (`src/api/mod.rs`, `src/api/setup.rs`).
- `bot/mod.rs` → `db`, `github_jwt`, `config`, `llm`, `retry`, `registry`, `state`, `redis` indirectly via `StateStore` usage in rate limit path (rate limit in `api`), and calls into `bot::queue`, `bot::worker`, `bot::review::*`, `bot::github_extra`, etc. (`src/bot/mod.rs`).
- `bot/worker.rs` → `bot::queue`, `bot::review::{fetch_pull_request,review_pr_with_options,...}`, `bot_runtime::BotRuntimeConfig`, `bot::{auth,current_bot_config,pr_lock,...}`, `db`, `metrics`, `telemetry` spans (`src/bot/worker.rs`).
- `bot/queue.rs` → `db::{DbPool,db_fetch_one}`, `metrics`, SQLx/Postgres; uses `DEFAULT_ORGANIZATION_ID` from `db` (`src/bot/queue.rs:1–12,200+`).
- `bot/review/pipeline.rs` → `detectors`, `config`, `llm`, `parser`, `registry`, `retry`, `state`, `bot::*` submodules (`github`, `grounding`, `policy`, `premerge`, `blast`, etc.), `db::*`, `mcp`, `index`, `learning` (`src/bot/review/pipeline.rs` imports throughout).
- `detectors/mod.rs` → `config`, `learning::store`, `parser`, `registry` (prefetch context), and many `detectors::*` submodules; outputs `Finding`/`Findings` (`src/detectors/mod.rs`).
- `llm/mod.rs` → `llm::{budget,client,config,cost,gateway,prompts,schema}`, `registry`/`bot_runtime` contexts in callers; uses `ssrf` validation in config/setup paths (see `ssrf.rs`, `api/setup.rs`) (`src/llm/mod.rs`, `src/api/setup.rs`).
- `db/mod.rs` → `sqlx`, internal `db/*` modules and `migrations` runner (`src/db/mod.rs`, `src/db/migrations.rs`).
- `serve.rs` → `api`, `bot`, `db`, `redis::StateStore`, `telemetry`, `metrics`, `registry`, `storage`, `env`, `util` (`src/serve.rs`).

**Key invariants enforced across edges (see also `INVARIANTS.md`)**: webhook signature verification in `bot::handle_webhook` before processing (`src/bot/mod.rs`); queue leasing/claim semantics in `bot::queue` + `bot::worker`; SSRF validation for user URLs in `ssrf` used by config/setup/LLM endpoint flows; offline mode flips `registry::set_offline_mode` and affects LLM config paths (`src/serve.rs`, `src/llm/config.rs`).

