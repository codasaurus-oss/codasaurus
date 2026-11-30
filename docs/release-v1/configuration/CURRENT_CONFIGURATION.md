# Current configuration ownership — evidence snapshot

Scope: `hardening/2026-11-29` @ `f60f83e`, frontend submodule `2c5d165`. Read-only inventory.
Every claim cites `file:line`. `UNKNOWN` marks what the code does not establish. This document
describes **what is**, not the target design.

---

## 1. Full environment-variable inventory

"Owner" = the process that actually consumes the value. "Derivable" = whether some other listed
variable or request data can reconstruct it. "Docs" = `.env.example` / `docker-compose.yml` status.
Backend readers were collected from every `std::env::var*`, `crate::env::*`, `util::env_flag/env_set`
call in `src/` plus the dynamic keys in `ENV_MIRROR_KEYS`, `SYNC_KEYS` and the per-setting helpers.

| Variable | Owner | Consumers (file:line) | Required | Secret | Default | Derivable | Docs |
|---|---|---|---|---|---|---|---|
| `DATABASE_URL` | codasaurus | `main.rs:117`, `db/mod.rs:218-219`, `api/setup.rs:499`, `bot/worker.rs:40` | effectively yes (fallback `DEFAULT_DATABASE_URL`, `main.rs:111`) | yes (password) | `DEFAULT_DATABASE_URL` | yes — Compose composes it from `POSTGRES_PASSWORD` (`docker-compose.yml:135`) | commented `.env.example:13-15`; compose injects |
| `REDIS_URL` | codasaurus | `serve.rs:115`, `bot/review/pipeline.rs:2231`, tests `api/setup.rs:1670,1755` | no | yes if authenticated | `redis://127.0.0.1:6379` | yes — fixed service name in compose | commented `.env.example:15`; compose injects `:138` |
| `PORT` | codasaurus | `main.rs:126,236`, `api/setup.rs:1306,1557` | no | no | `3000` | no | `.env.example:8` as `APP_PORT`; compose sets `PORT=3000` `:141` |
| `HOST` | codasaurus | `api/setup.rs:1305,1556` | no | no | `0.0.0.0` | no | **undocumented; not passed by compose** |
| `CODASAURUS_CONFIG` | codasaurus | `config.rs:790` | no | path only | auto-discover `.codasaurus.toml` | no | commented `.env.example:17` |
| `CODASAURUS_DATA_DIR` | codasaurus | `storage.rs:10` | no | path only | platform data dir | no | commented `.env.example:16`; compose `/data` `:140` |
| `CODASAURUS_TEST_DATABASE_URL` | tests | `db/mod.rs:354`, `api/github.rs:450`, `db/invites.rs:205`, `api/setup.rs:1670,1755` | test-only | yes | none | no | **undocumented** (intentionally test-only) |
| `CODASAURUS_BOOTSTRAP_SECRET` | codasaurus | `serve.rs:120-132` (armed when no owner) | yes while no owner; server bails if `<16` chars | yes | none | no | `.env.example:7` (unsafe default); compose `:137` empty |
| `CODASAURUS_BOOTSTRAP_TTL_SECS` | codasaurus | `serve.rs:130` | no | no | `900` | no | `.env.example:50` |
| `CODASAURUS_SHUTDOWN_DRAIN_SECS` | codasaurus | `serve.rs:152` | no | no | `120` | no | **undocumented** |
| `RUST_LOG` | codasaurus | `telemetry.rs:58` (`EnvFilter::try_from_default_env`) | no | no | `info` | no | **undocumented** |
| `CODASAURUS_AUTH_MODE` | codasaurus | `api/auth.rs:23` (enables provider-managed mode when OIDC also configured) | no | no | unset → local password | no | commented `.env.example:91`; compose `:157` defaults `zitadel` |
| `CODASAURUS_SECURE_COOKIES` | codasaurus | `api/auth.rs:115-120` | no | no | unset | no | `.env.example:80` |
| `CODASAURUS_INSECURE_COOKIES` | codasaurus | `api/auth.rs:121-126` | no | no | unset | no | `.env.example:81` |
| `PUBLIC_URL` | codasaurus | `api/auth.rs:127`, `serve.rs:380`, `api/users.rs:27`, `api/mcp_oauth.rs:114,178`, `oidc.rs:70-72`, `api/setup.rs:1003,1065`, `api/settings.rs:187-196`; mirror `db/config.rs:304` | no | no | `http://localhost:3000` in several readers | yes — from request Host (`api/setup.rs:1071-1087`) | `.env.example:11`; compose `:162` |
| `OIDC_ISSUER` | codasaurus | `oidc.rs:51` (DB first), mirror `db/config.rs:337` | no | no | none | no | commented `.env.example:102`; compose `:153` |
| `OIDC_CLIENT_ID` | codasaurus | `oidc.rs:56`, mirror `db/config.rs:338` | no | id | none | no | commented `.env.example:103`; compose `:154` |
| `OIDC_CLIENT_SECRET` | codasaurus | `oidc.rs:62`, mirror `db/config.rs:339` | no (unless public client) | yes | none | no | commented `.env.example:104`; compose `:155` |
| `OIDC_REDIRECT_URI` | codasaurus | `oidc.rs:66`, mirror `db/config.rs:340` | no | no | derived from `public_url` (`oidc.rs:70-74`) | **yes** | commented `.env.example:105`; compose `:156` |
| `OIDC_SCOPES` | codasaurus | `oidc.rs:76`, mirror `db/config.rs:341` | no | no | `openid email profile` | no | commented `.env.example:106`; **not passed by compose** (`:153-156`) |
| `OIDC_ALLOW_OPEN_JOIN` | codasaurus | `api/auth.rs:374` (`env_flag`), mirror `db/config.rs:342` | no | no | false | no | commented `.env.example:107`; **not passed by compose** (`:153-156`) |
| `OIDC_ALLOW_PUBLIC_CLIENT` | codasaurus | `oidc.rs:93`, mirror `db/config.rs:343` | no | no | false | no | commented `.env.example:108` |
| `ZITADEL_ISSUER` | codasaurus | fallback `oidc.rs:53` | no | no | compose default `http://host.docker.internal:8080` | no | commented `.env.example:109`; compose `:158` |
| `ZITADEL_CLIENT_ID` | codasaurus | fallback `oidc.rs:58` | no | id | none | no | commented `.env.example:110`; compose `:159` |
| `ZITADEL_CLIENT_SECRET` | codasaurus | fallback `oidc.rs:64` | no | yes | none | no | commented `.env.example:111`; compose `:160` |
| `CODASAURUS_ZITADEL_EVENT_KEY` | codasaurus | `api/zitadel.rs:38-41` (HMAC key) | only for provider events | yes | none | no | commented `.env.example:112`; compose `:161` |
| `ZITADEL_VERSION` | compose | `docker-compose.yml:49` | no | no | `v4.20.2` | no | commented `.env.example:92` |
| `ZITADEL_MASTERKEY` | zitadel | `docker-compose.yml:54` command | yes when profile enabled | yes | `codasaurus-zitadel-masterkey-32!` | no | commented `.env.example:93` |
| `ZITADEL_FIRSTINSTANCE_ORG_HUMAN_USERNAME` | zitadel | `docker-compose.yml:64` | no | id | `zitadel-admin@zitadel.localhost` | no | commented `.env.example:95` |
| `ZITADEL_FIRSTINSTANCE_ORG_HUMAN_PASSWORD` | zitadel | `docker-compose.yml:65` | no | yes | compose `LocalDevZitadel1!`, example `ChangeMe1!` | no | commented `.env.example:94` |
| `ZITADEL_FIRSTINSTANCE_ORG_NAME` | zitadel | `docker-compose.yml:66` | no | no | `Codasaurus` | no | commented `.env.example:96` |
| `ZITADEL_EXTERNALSECURE` | zitadel | `docker-compose.yml:59` | no | no | `false` | no | commented `.env.example:101` |
| `ZITADEL_EXTERNALPORT` | zitadel | `docker-compose.yml:60` | no | no | `8080` | no | commented `.env.example:100` |
| `ZITADEL_EXTERNALDOMAIN` | zitadel | `docker-compose.yml:61` | no | no | `host.docker.internal` | no | commented `.env.example:98` |
| `ZITADEL_PORT` | compose | `docker-compose.yml:68` | no | no | `8080` | no | commented `.env.example:99` |
| `ZITADEL_DATABASE_POSTGRES_DSN` | zitadel | `docker-compose.yml:58` | yes when profile enabled | yes (password) | built from `POSTGRES_PASSWORD` | **yes** | compose inline |
| `ZITADEL_DOMAIN` | — | **none** — only mentioned in a compose comment `docker-compose.yml:46` | no | no | n/a | n/a | **dead** |
| `GITHUB_APP_ID` | codasaurus | `main.rs:133`, `serve.rs:31,434`, `api/mod.rs:48`, `api/github.rs:70`, `api/settings.rs:463` | no (dashboard-only mode if absent) | id | none | no | compose `:142`; **not in `.env.example`** |
| `GITHUB_APP_PRIVATE_KEY` | codasaurus | `github_jwt.rs:13` | alternative to `_B64` | yes | none | no | compose `:144`; **not in `.env.example`** |
| `GITHUB_APP_PRIVATE_KEY_B64` | codasaurus | `github_jwt.rs:18-24` | alternative to raw PEM | yes | none | no | compose `:143`; **not in `.env.example`** |
| `GITHUB_WEBHOOK_SECRET` | codasaurus | `main.rs:141`, `bot/mod.rs:272-277`, `serve.rs:36` | no (webhooks 401 when empty, `serve.rs:182-190`) | yes | none | no | compose `:145`; **not in `.env.example`** |
| `GITHUB_APP_SLUG` | codasaurus | `api/github.rs:45`, `api/setup.rs:445`, `bot/mod.rs:429`, `bot/commands.rs:128`; mirror `db/config.rs:332` | no | no | derived via live `GET /app` (`api/github.rs:112-151`) | **yes** | **undocumented; not passed by compose** |
| `LITELLM_MASTER_KEY` | codasaurus + litellm | `llm/gateway.rs:177`, `docker-compose.yml:95`, `litellm.config.yaml:4` | yes in compose (`:95 :?required`) | yes | `sk-codasaurus-local` | no | `.env.example:21` |
| `LITELLM_SALT_KEY` | litellm | `docker-compose.yml:98` | yes in compose (`:98 :?required`) | yes | `local-dev-salt-change-me` | no | `.env.example:23`; **never read by backend** |
| `LITELLM_DATABASE_URL` | litellm containers | `docker-compose.yml:84,97` | yes in compose (`:?required`) | yes | `postgresql://codasaurus:codasaurus@postgres:5432/litellm` | no | `.env.example:24`; **never read by backend** |
| `CODASAURUS_BASE_URL` | codasaurus | `llm/config.rs:223,292`, `llm/gateway.rs:176`, `api/setup.rs:671-672` | yes for LLM | endpoint (may embed key) | none | no | commented `.env.example:25`; compose hardcodes `http://litellm:4000/v1` `:149` |
| `CODASAURUS_API_KEY` | codasaurus | `llm/config.rs:226,281`, `api/setup.rs:671,679`, `serve.rs:506`; mirror from `llm_api_key` `db/config.rs:328` | no (empty → inference fails closed) | yes | none | no | commented `.env.example:27`; **not passed by compose** |
| `CODASAURUS_MODEL` | codasaurus | `llm/config.rs:224,279`; mirror `db/config.rs:329` | yes for LLM | no | none | no | commented `.env.example` LLM section; compose `:146` |
| `CODASAURUS_MODEL_CHEAP` | codasaurus | `llm/config.rs:228,282`; mirror `db/config.rs:330` | no | no | empty | no | compose `:147` |
| `CODASAURUS_EMBEDDING_MODEL` | codasaurus | `llm/config.rs:229,285`; mirror `db/config.rs:331` | no | no | empty | no | compose `:148` |
| `CODASAURUS_LLM_DAILY_BUDGET_USD` | codasaurus | `llm/budget.rs:21`; mirror `db/config.rs:325` | no | no | `0` (unlimited) | no | **undocumented** |
| `CODASAURUS_LLM_TIMEOUT_SECS` | codasaurus | `llm/client.rs:15` | no | no | `60` | no | `.env.example:56` |
| `CODASAURUS_LLM_CONNECT_TIMEOUT_SECS` | codasaurus | `llm/client.rs:19` | no | no | `10` | no | `.env.example:57` |
| `CODASAURUS_QUEUE_WORKERS` | codasaurus | `bot/worker.rs:190`; mirror `db/config.rs:306` | no | no | `REVIEW_PERMITS` permits, clamped 1..8 | no | commented `.env.example:30`; restart required (`db/config.rs:347`) |
| `CODASAURUS_CLAIM_BATCH` | codasaurus | `bot/worker.rs:208` | no | no | `1` (clamped 1..50) | no | commented `.env.example:31` |
| `CODASAURUS_QUEUE_DEFAULT_PRIORITY` | codasaurus | `bot/queue.rs:67` | no | no | `100` (clamped ±100) | no | commented `.env.example:32` |
| `CODASAURUS_QUEUE_MAX_READY` | codasaurus | `bot/mod.rs:1070` | no | no | `10000` | no | `.env.example:35` |
| `CODASAURUS_MAX_CONCURRENT_REVIEWS` | codasaurus | `bot/mod.rs:959`; mirror `db/config.rs:308-310` | no | no | `1` on free-tier/Render else `4` (`bot/mod.rs:951-953`) | no | commented `.env.example:36`; compose `:152`; restart required (`db/config.rs:347`) |
| `CODASAURUS_FREE_TIER` | codasaurus | `db/mod.rs:179`, `bot/mod.rs:951` | no | no | unset | partly — also inferred from `RENDER`, `DATABASE_URL` host (`db/mod.rs:182-197`) | commented `.env.example:38` |
| `CODASAURUS_REVIEW_TIMEOUT_SECS` | codasaurus | `bot_runtime.rs:19`; mirror `db/config.rs:313` | no | no | `300` | no | commented `.env.example:37` |
| `CODASAURUS_AUTO_IMPROVE_MAX_FILES` | codasaurus | `bot_runtime.rs:24`; mirror `db/config.rs:319-321` | no | no | `40` | no | commented `.env.example:73` |
| `CODASAURUS_AUTO_IMPROVE_MAX_DIFF` | codasaurus | `bot_runtime.rs:25`; mirror `db/config.rs:322` | no | no | `24000` | no | commented `.env.example:74` |
| `CODASAURUS_HTTP_TIMEOUT_SECS` | codasaurus | `serve.rs:300` | no | no | `120` | no | commented `.env.example:48` |
| `CODASAURUS_MAX_BODY_BYTES` | codasaurus | `serve.rs:305` | no | no | `26214400` | no | commented `.env.example:49` |
| `CODASAURUS_AUDIT_RETENTION_DAYS` | codasaurus | `db/audit.rs:8`; mirror `db/config.rs:305` | no | no | `90` (clamped 7..730) | no | commented `.env.example:45` |
| `CODASAURUS_SESSION_MAX_AGE_SECS` | codasaurus | `db/sessions.rs:21` | no | no | `604800` | no | commented `.env.example:51` |
| `CODASAURUS_LOGIN_RATE_LIMIT` | codasaurus | `api/auth.rs:36` | no | no | `10` | no | commented `.env.example:52` |
| `CODASAURUS_LOGIN_RATE_WINDOW_SECS` | codasaurus | `api/auth.rs:40` | no | no | `900` | no | commented `.env.example:53` |
| `CODASAURUS_API_RATE_LIMIT_PER_MIN` | codasaurus | `api/rate_limit.rs:27` | no | no | `100` | no | commented `.env.example:54` |
| `CODASAURUS_WEBHOOK_RATE_LIMIT_PER_MIN` | codasaurus | `api/rate_limit.rs:33` | no | no | `300` | no | commented `.env.example:55` |
| `CODASAURUS_TRUSTED_PROXIES` | codasaurus | `api/rate_limit.rs:37` | no | CIDR list | `127.0.0.0/8,::1/128` | no | commented `.env.example:77`; compose `:139` |
| `CODASAURUS_HSTS` | codasaurus | `serve.rs:377`; mirror `db/config.rs:311` | no | no | false (but auto-on when `PUBLIC_URL` is https, `serve.rs:380-382`) | **yes** | commented `.env.example:78` |
| `CODASAURUS_METRICS_TOKEN` | codasaurus | `serve.rs:241,530`; mirror `db/config.rs:312` | no | yes | none → `/metrics` 404 | no | commented `.env.example:82` |
| `CODASAURUS_STATS_CACHE_TTL_SECS` | codasaurus | `api/stats.rs:25` | no | no | `30` | no | commented `.env.example:61` |
| `CODASAURUS_CONFIG_CACHE_TTL_SECS` | codasaurus | `db/config.rs:40` | no | no | `60` (0 disables) | no | commented `.env.example:62` |
| `CODASAURUS_GH_CACHE_MAX_ENTRIES` | codasaurus | `bot/github_files.rs:14` | no | no | `2000` | no | commented `.env.example:63` |
| `CODASAURUS_GH_CACHE_TTL_SECS` | codasaurus | `bot/github_files.rs:18` | no | no | `3600` | no | commented `.env.example:64` |
| `CODASAURUS_MCP_CACHE_TTL_SECS` | codasaurus | `mcp/cache.rs:12` | no | no | `300` | no | commented `.env.example:65` |
| `CODASAURUS_MCP_MAX_CACHED_SERVERS` | codasaurus | `mcp/cache.rs:16` | no | no | `256` | no | commented `.env.example:66` |
| `CODASAURUS_MAX_INLINE_COMMENTS` | codasaurus | `bot_runtime.rs:20`; mirror `db/config.rs:314` | no | no | `8` | no | commented `.env.example:69` |
| `CODASAURUS_MAX_REVIEWER_FILES` | codasaurus | `bot_runtime.rs:21`; mirror `db/config.rs:315` | no | no | `8` | no | commented `.env.example:70` |
| `CODASAURUS_MAX_COMMENT_BYTES` | codasaurus | `bot_runtime.rs:22`; mirror `db/config.rs:316` | no | no | `64000` | no | commented `.env.example:71` |
| `CODASAURUS_MAX_LLM_DIFF_CHARS` | codasaurus | `bot_runtime.rs:23`; mirror `db/config.rs:317` | no | no | `24000` | no | commented `.env.example:72` |
| `CODASAURUS_RETRY_MAX_ATTEMPTS` | codasaurus | `retry.rs:24` | no | no | `3` | no | commented `.env.example:58` |
| `CODASAURUS_RETRY_BASE_DELAY_MS` | codasaurus | `retry.rs:25` | no | no | `1000` | no | commented `.env.example:59` |
| `CODASAURUS_RETRY_MAX_DELAY_MS` | codasaurus | `retry.rs:42` | no | no | `30000` | no | commented `.env.example:60` |
| `CODASAURUS_OFFLINE` | codasaurus | `bot/offline.rs:58`, `registry/mod.rs:57`, `serve.rs:83`, mirror `db/config.rs:326` | no | no | false | no | **undocumented in both `.env.example` and compose** |
| `CODASAURUS_TRUST_TRACE_CONTEXT` | codasaurus | `telemetry.rs:132` | no | no | false | no | compose `:167`; **not in `.env.example`** |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | codasaurus | `telemetry.rs:62` (opt-in switch) | no | endpoint | none → no egress | no | compose `:164`; **not in `.env.example`** |
| `OTEL_TRACES_SAMPLER_ARG` | codasaurus | `telemetry.rs:66,118-128` | no | no | ratio default (see `DEFAULT_SAMPLE_RATIO`) | no | compose `:165`; **not in `.env.example`** |
| `OTEL_SERVICE_NAME` | codasaurus | `telemetry.rs:80` | no | no | `codasaurus` | no | **undocumented** |
| `OTEL_RESOURCE_ATTRIBUTES` | OpenTelemetry SDK | compose `:166` only | no | no | compose value | no | compose only |
| `JIRA_BASE_URL` | codasaurus | `bot/repo_context.rs:428`; mirror `db/config.rs:333` | no | endpoint | none | no | compose `:168`; **not in `.env.example`** |
| `JIRA_EMAIL` | codasaurus | `bot/repo_context.rs:429`; mirror `db/config.rs:334` | no | id | none | no | compose `:169`; **not in `.env.example`** |
| `JIRA_API_TOKEN` | codasaurus | `bot/repo_context.rs:430`; mirror `db/config.rs:335` | no | yes | none | no | compose `:170`; **not in `.env.example`** |
| `LINEAR_API_KEY` | codasaurus | `bot/repo_context.rs:431`; mirror `db/config.rs:336` | no | yes | none | no | compose `:171`; **not in `.env.example`** |
| `POSTGRES_USER` | postgres | `docker-compose.yml:7` | yes | no | `codasaurus` | no | compose inline |
| `POSTGRES_PASSWORD` | postgres + zitadel | `docker-compose.yml:8,58,135` | yes | yes | `codasaurus` | no | `.env.example:5` |
| `POSTGRES_DB` | postgres | `docker-compose.yml:9` | yes | no | `codasaurus` | no | compose inline |
| `POSTGRES_PORT` | compose | `docker-compose.yml:5` | no | no | `5432` | no | `.env.example:9` |
| `REDIS_PORT` | compose | `docker-compose.yml:30` | no | no | `6379` | no | `.env.example:10` |
| `APP_PORT` | compose | `docker-compose.yml:133` | no | no | `3000` | no | `.env.example:8` |
| `LITELLM_MODE` | litellm | `docker-compose.yml:94` | no | no | `PRODUCTION` | no | compose inline |
| `STORE_MODEL_IN_DB` | litellm | `docker-compose.yml:96` | no | no | `True` | no | compose inline |

Dead / undocumented summary:
- **Dead:** `ZITADEL_DOMAIN` appears only in a comment (`docker-compose.yml:46`), in no container
  environment and in no backend reader. `CODASAURUS_INSTANCE_ID` does not appear anywhere in the
  repository (the 2026-11-25 env audit's claim about it is stale).
- **Read by backend but undocumented in `.env.example`:** `HOST`, `CODASAURUS_SHUTDOWN_DRAIN_SECS`,
  `RUST_LOG`, `CODASAURUS_OFFLINE`, `CODASAURUS_LLM_DAILY_BUDGET_USD`, `GITHUB_APP_SLUG`,
  `OTEL_SERVICE_NAME`, and the test-only `CODASAURUS_TEST_DATABASE_URL`.
- **Passed by compose but absent from `.env.example`:** `GITHUB_APP_ID`,
  `GITHUB_APP_PRIVATE_KEY(_B64)`, `GITHUB_WEBHOOK_SECRET`, `CODASAURUS_MODEL(_CHEAP)`,
  `CODASAURUS_EMBEDDING_MODEL`, `CODASAURUS_TRUST_TRACE_CONTEXT`, `OTEL_*`, `JIRA_*`,
  `LINEAR_API_KEY`.
- **Documented in `.env.example` but never read by backend:** `LITELLM_SALT_KEY`,
  `LITELLM_DATABASE_URL` (both are consumed only by the LiteLLM containers at
  `docker-compose.yml:84,95,97-98`), plus the compose-only `APP_PORT`/`POSTGRES_PORT`/`REDIS_PORT`
  and `ZITADEL_*` knobs. These are legitimately service-owned, not backend reads.

---

## 2. Duplicate / alias pairs — which wins today

**`OIDC_*` vs `ZITADEL_*`.** `OidcConfig::from_config` (`oidc.rs:49-86`) resolves each field as
`config_or_env(db_key, OIDC_*)` **then** `.or_else(ZITADEL_* env)`: issuer `oidc.rs:51-55`, client id
`56-58`, secret `62-65`. `config_or_env` prefers a non-empty DB value, then a non-empty env value
(`db/config.rs:227-235`). So effective order is
**DB `oidc_*` > env `OIDC_*` > env `ZITADEL_*`**. `ZITADEL_*` can never override an OIDC/DB value;
they are only fallbacks. They also are **not** in `ENV_MIRROR_KEYS` (`db/config.rs:303-344`), so a
dashboard-saved `oidc_*` value never writes them. `OIDC_REDIRECT_URI` can be omitted and is then
derived from `public_url` + `/api/auth/oidc/callback` (`oidc.rs:66-74`). Compose sets
`OIDC_ISSUER=${OIDC_ISSUER:-}` (empty) and `ZITADEL_ISSUER` to a local default
(`docker-compose.yml:153,158`), so on a fresh compose boot the ZITADEL fallback is what actually
enables OIDC; `CODASAURUS_AUTH_MODE=zitadel` (`157`) alone does not disable local password login
until OIDC config resolves (`api/auth.rs:22-33`).

**`PUBLIC_URL` vs derived callbacks.** Three different resolvers exist:
- Manifest: `resolve_public_url` checks DB `public_url` → env `PUBLIC_URL` → validated `Host`
  header → `http://localhost:3000` (`api/setup.rs:1057-1087`). **DB wins here.**
- OIDC redirect: `config_or_env("oidc_redirect_uri","OIDC_REDIRECT_URI")` first, else derived from
  `config_or_env("public_url","PUBLIC_URL")` (`oidc.rs:66-74`). **DB wins**, env second.
- MCP OAuth redirect and invite links use raw env only:
  `std::env::var("PUBLIC_URL")` at `api/mcp_oauth.rs:114,178` and `api/users.rs:26-32`. A dashboard
  `public_url` reaches these only if `apply_db_to_env` mirrored it (`db/config.rs:304,375-395`),
  which it **skips whenever the env var is already set** (`385-387`). Compose always sets
  `PUBLIC_URL` (`docker-compose.yml:162`), so **in Compose, env wins for MCP/invite/cookie/HSTS
  even when the dashboard saved a different public_url**. `GET /api/setup/public-url` reports
  `source:"dashboard"` from the DB row regardless (`api/setup.rs:999-1011`) — the report and the
  effective MCP callback can disagree.

**`DATABASE_URL` vs `POSTGRES_*`.** Backend reads only `DATABASE_URL` (`main.rs:117`,
`db/mod.rs:218-219`, `bot/worker.rs:40`, `api/setup.rs:499`). Compose derives it from
`POSTGRES_PASSWORD` with hard-coded user/db (`docker-compose.yml:135`, `:7`, `:9`). The setup
wizard validates a submitted URL but refuses to store it (`api/setup.rs:577-579`, hint at `:508`).
**`DATABASE_URL` wins unconditionally.** The DB key `database_url` is only listed as sensitive /
hidden for display (`api/settings.rs:47,160-167`), never as a writable mirror key
(`db/config.rs:303-344`).

**LiteLLM key/url duplication.** Three distinct credentials:
- `LITELLM_MASTER_KEY` — gateway **admin** key; read by `llm/gateway.rs:177` and by the gateway
  container via `litellm.config.yaml:4` / `docker-compose.yml:95`.
- `CODASAURUS_API_KEY` — model-scoped **inference** key; `llm/config.rs:226,281`; mirrored from DB
  `llm_api_key` (`db/config.rs:328`). Compose does not pass it
  (`docker-compose.yml:134-172`), so at runtime it comes from `apply_db_to_env` after the wizard
  saves the virtual key (`api/setup.rs:888-896`). `GatewayClient::from_env` deliberately refuses
  to use it for management (`llm/gateway.rs:173-183`).
- `CODASAURUS_BASE_URL` — gateway endpoint, read at `llm/config.rs:223,292` and `llm/gateway.rs:176`;
  compose hardcodes `http://litellm:4000/v1` (`:149`), so a host value is ignored in Compose.
  It is deliberately **not** a DB key (`llm/config.rs:291-292`), so the dashboard cannot change it.

**GitHub App identifiers.** DB keys `github_app_id`, `github_private_key`, `github_webhook_secret`,
`github_app_slug` coexist with env `GITHUB_APP_ID`, `GITHUB_APP_PRIVATE_KEY(_B64)`,
`GITHUB_WEBHOOK_SECRET`, `GITHUB_APP_SLUG`. Precedence is **not uniform**:
- At boot, `sync_env_to_db` seeds only `github_app_id`, `github_webhook_secret`, `github_app_slug`
  from env when the DB key is absent; the private key is deliberately excluded to avoid writing
  base64 into a PEM column (`serve.rs:30-39`, `:54`).
- Bot config built in `main.rs:133-152` from env wins wholesale at `serve.rs:406-423`; without an
  env config, `resolve_bot_config` reads DB first for app id (`serve.rs:431-434`), DB then env for
  the private key (`436-439`), and `resolve_github_webhook_secret` prefers the **DB** value over
  env (`bot/mod.rs:272-277`, called at `serve.rs:441-442`).
- API/webhook calls use `github_app_credentials`, which prefers DB for both id and key
  (`api/mod.rs:36-57`).
- Slug resolution prefers DB then env then a live `GET /app` (`api/github.rs:35-49`, `112-151`).
So an operator who changes `GITHUB_WEBHOOK_SECRET` in `.env` after the wizard saved a secret will
still have the **old DB secret** used by webhook verification (`bot/mod.rs:272-277`), while
`GITHUB_APP_ID` from env can win at bot startup (`serve.rs:406-423`) yet lose for API calls
(`api/mod.rs:43-51`).

**Cookie flags.** `CODASAURUS_SECURE_COOKIES` wins over `CODASAURUS_INSECURE_COOKIES`; if neither
is set, `PUBLIC_URL` not starting with `https://` disables `Secure` (`api/auth.rs:114-133`).

---

## 3. `src/db/config.rs` DB → env mirror: precise behaviour

`ENV_MIRROR_KEYS` (`db/config.rs:303-344`) contains these 33 `(db_key, env_key)` pairs:

| DB key (`app_config`) | Process env var |
|---|---|
| `public_url` | `PUBLIC_URL` |
| `audit_retention_days` | `CODASAURUS_AUDIT_RETENTION_DAYS` |
| `queue_workers` | `CODASAURUS_QUEUE_WORKERS` |
| `max_concurrent_reviews` | `CODASAURUS_MAX_CONCURRENT_REVIEWS` |
| `hsts` | `CODASAURUS_HSTS` |
| `metrics_token` | `CODASAURUS_METRICS_TOKEN` |
| `review_timeout_secs` | `CODASAURUS_REVIEW_TIMEOUT_SECS` |
| `max_inline_comments` | `CODASAURUS_MAX_INLINE_COMMENTS` |
| `max_reviewer_files` | `CODASAURUS_MAX_REVIEWER_FILES` |
| `max_comment_bytes` | `CODASAURUS_MAX_COMMENT_BYTES` |
| `max_llm_diff_chars` | `CODASAURUS_MAX_LLM_DIFF_CHARS` |
| `auto_improve_max_files` | `CODASAURUS_AUTO_IMPROVE_MAX_FILES` |
| `auto_improve_max_diff` | `CODASAURUS_AUTO_IMPROVE_MAX_DIFF` |
| `insecure_cookies` | `CODASAURUS_INSECURE_COOKIES` |
| `secure_cookies` | `CODASAURUS_SECURE_COOKIES` |
| `llm_daily_budget_usd` | `CODASAURUS_LLM_DAILY_BUDGET_USD` |
| `offline_mode` | `CODASAURUS_OFFLINE` |
| `llm_api_key` | `CODASAURUS_API_KEY` |
| `llm_model` | `CODASAURUS_MODEL` |
| `llm_model_cheap` | `CODASAURUS_MODEL_CHEAP` |
| `llm_embedding_model` | `CODASAURUS_EMBEDDING_MODEL` |
| `github_app_slug` | `GITHUB_APP_SLUG` |
| `jira_base_url` | `JIRA_BASE_URL` |
| `jira_email` | `JIRA_EMAIL` |
| `jira_api_token` | `JIRA_API_TOKEN` |
| `linear_api_key` | `LINEAR_API_KEY` |
| `oidc_issuer` | `OIDC_ISSUER` |
| `oidc_client_id` | `OIDC_CLIENT_ID` |
| `oidc_client_secret` | `OIDC_CLIENT_SECRET` |
| `oidc_redirect_uri` | `OIDC_REDIRECT_URI` |
| `oidc_scopes` | `OIDC_SCOPES` |
| `oidc_allow_open_join` | `OIDC_ALLOW_OPEN_JOIN` |
| `oidc_allow_public_client` | `OIDC_ALLOW_PUBLIC_CLIENT` |

**When it runs, in order** (`serve.rs:50-58`):
1. `sync_env_to_db(&pool)` (`serve.rs:54`, implemented `:618-645`) seeds DB keys from `SYNC_KEYS`
   (`serve.rs:30-39`: `GITHUB_APP_ID→github_app_id`, `GITHUB_WEBHOOK_SECRET→github_webhook_secret`,
   `GITHUB_APP_SLUG→github_app_slug`, `CODASAURUS_API_KEY→llm_api_key`) **only when the DB key is
   absent** (`:647-653`).
2. `db::config::sync_env_mirrors_to_db(&pool)` (`serve.rs:57`, implemented
   `db/config.rs:410-435`) seeds the remaining `ENV_MIRROR_KEYS` from env **only when the DB key is
   absent** (`:417-425`).
3. `db::config::apply_db_to_env(&pool)` (`serve.rs:58`, implemented `db/config.rs:375-395`)
   writes DB values into `std::env` **only when the env var is unset/empty**
   (`crate::util::env_set`, `385-387`; `set_var`, `391`). No reverse sync on shutdown.

**Effective precedence.** The source's own comment states it: "At boot: env wins when set;
otherwise DB is applied into the process env. On dashboard save: DB is updated and the process env
is updated so the change takes effect immediately (until the next restart, when env from the
host/compose again wins if set)" (`db/config.rs:298-302`). Concretely:

- **At boot: host/compose env wins** for every mirror variable (step 3 skips set vars). Compose
  therefore freezes `PUBLIC_URL`, `CODASAURUS_BASE_URL`, `GITHUB_*`, `JIRA_*`, `LINEAR_*`,
  `OIDC_*`/`ZITADEL_*` for the life of the process.
- **After a dashboard save: DB wins for the rest of that process**, because
  `apply_setting_to_env` unconditionally calls `set_var`/`remove_var` (`db/config.rs:397-407`),
  invoked from `api/settings.rs:419`, `api/setup.rs:834,888-908,1042,1298,1552`. The overwrite is
  explicitly acknowledged in `api/settings.rs:432-435` ("Platform dashboard env vars still win on
  the next deploy — remove them there") — after a restart the host value is back in control.
- **Direct DB-first readers bypass the mirror entirely**, so they show DB winning even at boot:
  `config_or_env` for OIDC/public_url (`oidc.rs:51-76`), `LlmConfig::from_db_or_env`
  (`llm/config.rs:262-300`), ticket settings (`bot/repo_context.rs:406-431`), GitHub app credentials
  (`api/mod.rs:36-57`), `resolve_app_slug` (`api/github.rs:35-49`), and webhook-secret resolution
  (`bot/mod.rs:272-277`). This is the ownership ambiguity: two callers can read different
  authorities for the same setting.
- **`RESTART_REQUIRED_KEYS`** (`db/config.rs:347`) flags `queue_workers` and
  `max_concurrent_reviews`: their env readers are cached in `LazyLock`s / worker startup
  (`bot/mod.rs:949-964`, `bot/worker.rs:188-196`), so a save cannot take effect without a restart.
- **Offline is special-cased** at boot to label the source correctly (`serve.rs:70-113`) and on
  dashboard clear (`api/settings.rs:429-437`), because the mirror can make a DB flag look like a
  host env var (`bot/offline.rs:48-64`).
- `ticket_mcp_key` / `mcp_ticket_key` (`db/config.rs:349-365`) write Jira/Linear credentials into
  two DB keys at once (`api/settings.rs:416-418`); the MCP copies are **not** mirrored to env.

---

## 4. How config reaches each container

- **postgres** (`docker-compose.yml:2-25`): `POSTGRES_USER=codasaurus`, `POSTGRES_DB=codasaurus`
  hard-coded (`:7,9`), `POSTGRES_PASSWORD` interpolated with default `codasaurus` (`:8`). Mounts
  `docker/litellm-init.sql` at `:14`, which creates the `litellm` database and conditionally the
  `zitadel` database (`docker/litellm-init.sql:1-3`). Host port from `POSTGRES_PORT` (`:5`).
- **redis** (`:27-42`): no config env; persistence disabled via command (`:31`); host port from
  `REDIS_PORT` (`:30`).
- **zitadel**, profile `identity` (`:48-76`): `ZITADEL_VERSION` in the image tag (`:49`),
  master key passed on the CLI (`:53-54`), DSN built from `POSTGRES_PASSWORD` (`:58`),
  `ZITADEL_EXTERNALSECURE/EXTERNALPORT/EXTERNALDOMAIN` (`:59-61`), first-instance human user
  (`:64-66`), host port `ZITADEL_PORT` (`:68`). It does **not** receive `ZITADEL_DOMAIN`,
  `ZITADEL_ISSUER`, `ZITADEL_CLIENT_ID`, or `ZITADEL_CLIENT_SECRET` — those names are
  codasaurus-side variables.
- **litellm-migrate** (`:78-88`): `DATABASE_URL=${LITELLM_DATABASE_URL:?required}` only (`:84`).
- **litellm** (`:90-126`): `LITELLM_MODE`, `LITELLM_MASTER_KEY`, `STORE_MODEL_IN_DB`,
  `DATABASE_URL` (from `LITELLM_DATABASE_URL`), `LITELLM_SALT_KEY` (`:94-98`). Mounts
  `litellm.config.yaml` read-only at `:102`; that YAML takes the master key from
  `os.environ/LITELLM_MASTER_KEY` (`litellm.config.yaml:4`) and contains **no `model_list`** —
  models and virtual keys are registered at runtime through the management API by
  `api/setup.rs:86-242` / `777-800`. No provider credentials are in the mounted config.
- **codasaurus** (`:128-211`): receives `DATABASE_URL` (derived from `POSTGRES_PASSWORD`, `:135`),
  `CODASAURUS_BOOTSTRAP_SECRET` (`:137`), `REDIS_URL` (`:138`), trusted proxies, data dir, `PORT`
  (`:139-141`), GitHub App id/private key/secret (`:142-145`), LLM model aliases and hard-coded
  `CODASAURUS_BASE_URL` (`:146-149`), `LITELLM_MASTER_KEY` (`:151`),
  `CODASAURUS_MAX_CONCURRENT_REVIEWS` (`:152`), all `OIDC_*`/`ZITADEL_*` (`:153-161`), `PUBLIC_URL`
  (`:162`), OTLP knobs (`:164-167`), and Jira/Linear credentials (`:168-171`). `HOST`,
  `GITHUB_APP_SLUG`, `CODASAURUS_API_KEY`, `CODASAURUS_OFFLINE`, `OTEL_SERVICE_NAME` are **not**
  passed. Compose `.env` interpolation supplies every `${…}`; variables not listed in `.env.example`
  fall back to the inline defaults or to empty strings.

---

## 5. Unsafe defaults in the repo

| Value | Where | Consumed by | Risk |
|---|---|---|---|
| `POSTGRES_PASSWORD=codasaurus` | `.env.example:5`, compose default `docker-compose.yml:8` | Postgres (`:8`), ZITADEL DSN (`:58`), codasaurus `DATABASE_URL` (`:135`) | Known password on any publicly exposed DB port (bound to `127.0.0.1` at `:5`, but still a copy-paste default). |
| `CODASAURUS_BOOTSTRAP_SECRET=local-dev-bootstrap-change-me` | `.env.example:7` (35 chars — passes the `>=16` check) | `serve.rs:120-132`, consumed at `api/setup.rs:1620-1626` | A known value lets anyone create the first owner on a fresh database. Compose's own default is empty (`:137`), so copying `.env.example` is what arms it. |
| `LITELLM_MASTER_KEY=sk-codasaurus-local` | `.env.example:21`, compose `:95`, `litellm.config.yaml:4` | `llm/gateway.rs:177` + LiteLLM admin API | Known gateway admin key: model registration, virtual-key issuance and budget changes. |
| `LITELLM_SALT_KEY=local-dev-salt-change-me` | `.env.example:23`, compose `:98` | LiteLLM provider-key encryption | Known salt weakens encryption of stored provider keys. |
| `ZITADEL_MASTERKEY=codasaurus-zitadel-masterkey-32!` | `.env.example:93`, compose `:54` | ZITADEL CLI | Known master key for the optional identity container. |
| `ZITADEL_FIRSTINSTANCE_ORG_HUMAN_PASSWORD=ChangeMe1!` / compose `LocalDevZitadel1!` | `.env.example:94`, `docker-compose.yml:65` | ZITADEL initial admin | Two different known defaults; either yields a guessable IdP admin. |
| `PUBLIC_URL=http://localhost:3000` | `.env.example:11`, compose `:162` | cookie `Secure` opt-out (`api/auth.rs:127-131`), HSTS off (`serve.rs:380-382`), GitHub webhook warning (`api/setup.rs:1045-1047`) | Not secret, but shipping this to production silently disables Secure cookies and leaves GitHub webhooks unreachable. |
| Empty `GITHUB_WEBHOOK_SECRET` | compose `:145` default empty | `serve.rs:182-190` warns; webhooks fail closed with 401 (`bot/mod.rs:272-277`) | Fail-closed, so not an auth bypass; noted because a "successful boot" can still have zero working reviews. |

---

## 6. Operator-owned vs customer-owned today

**Operator-owned (deployment facts):** `DATABASE_URL`/`POSTGRES_*`, `REDIS_URL`, `PORT`/`HOST`,
`APP_PORT`/`POSTGRES_PORT`/`REDIS_PORT`, `CODASAURUS_DATA_DIR`, `CODASAURUS_CONFIG`,
`RUST_LOG`, `CODASAURUS_BOOTSTRAP_SECRET`/`TTL`, `CODASAURUS_SHUTDOWN_DRAIN_SECS`,
`CODASAURUS_TRUSTED_PROXIES`, `CODASAURUS_HSTS`, cookie flags, `CODASAURUS_FREE_TIER`, `RENDER*`,
pool/limits/timeout knobs, `OTEL_*`, `LITELLM_MASTER_KEY`/`SALT_KEY`/`DATABASE_URL`,
`CODASAURUS_BASE_URL`, `ZITADEL_*` container knobs.

**Customer/workspace-owned (set in the wizard or Settings):** `public_url`, LLM provider/key/model
aliases/budget, GitHub App credentials/slug, Jira/Linear credentials, OIDC client credentials,
offline mode, review caps (`max_inline_comments`, `max_reviewer_files`, `max_comment_bytes`,
`max_llm_diff_chars`, `auto_improve_*`), `queue_workers`, `max_concurrent_reviews`,
`audit_retention_days`, `metrics_token`. Writable-key allow-list is `api/settings.rs:55-118`.

**Customer settings wrongly stored in env or mirrored:**
- All 33 mirror pairs in `db/config.rs:303-344` put customer values into process env, where compose
  or a host `.env` can silently outrank the dashboard on the next boot (`385-387`).
- `llm_api_key`/`llm_model`/`llm_model_cheap`/`llm_embedding_model` are written to env by the setup
  wizard (`api/setup.rs:888-908`) so that workers and `@codasaurus ask` see them; the inference key
  is also injected as `CODASAURUS_API_KEY` by the mirror and used via `llm/config.rs:226,281`.
- `github_app_slug` is mirrored (`db/config.rs:332`) even though the manifest callback already
  persists it (`api/setup.rs:1552`); two authorities for one value.
- `oidc_*` are customer/dashboard-editable but only visible to `is_bootstrap` users
  (`api/settings.rs:172,188`), while compose always injects `OIDC_*` and `ZITADEL_*`
  (`docker-compose.yml:153-160`) — a tenant can edit a value that the deployment overrides at boot.
- `public_url` is a wizard field (`api/setup.rs:1030-1053`) but MCP OAuth, invite links, cookies and
  HSTS read raw env (`api/mcp_oauth.rs:114,178`, `api/users.rs:27`, `api/auth.rs:127`,
  `serve.rs:380`) — so a customer edit does not consistently take effect in Compose.

---

## 7. Ranked defect list (what this mission must fix)

Ranked by risk; each item states the concrete wrong behaviour with evidence.

1. **CRITICAL — duplicated ownership of auth configuration.** Dashboard writes `oidc_*` to
   `app_config` (`api/settings.rs:415-419`) while Compose injects `OIDC_*`/`ZITADEL_*` on every boot
   (`docker-compose.yml:153-160`) and `apply_db_to_env` refuses to overwrite set env vars
   (`db/config.rs:385-387`). The DB-first readers (`oidc.rs:51-76`) and raw-env readers
   (`api/mcp_oauth.rs:114,178`, `api/users.rs:27`) disagree about which public URL/OIDC client is
   authoritative. One root `.env` plus one owner must replace this.
2. **CRITICAL — inconsistent GitHub App credential precedence.** Boot bot config can take
   `GITHUB_APP_ID` from env (`serve.rs:406-423`, `main.rs:133-152`), webhook verification prefers the
   DB secret (`bot/mod.rs:272-277`), and API calls prefer both DB values (`api/mod.rs:36-57`).
   Changing one location does not change the other; reviews can silently stop with 401s
   (`serve.rs:182-190`).
3. **CRITICAL — setup-before-auth entry.** Both SPA guards bounce any visitor to `/setup` while
   `setup.data.admin` is false (`codasaurus-frontend/src/routes/router.tsx:73-75`, `98-100`),
   where `admin = owner_exists` (`api/setup.rs:430`). Signup/signin/SaaS onboarding cannot happen
   first; the wizard gates LLM, GitHub and owner creation before the dashboard
   (`routes/setup.tsx:111-165`, `features/setup/steps`).
4. **CRITICAL — no GitHub social login.** No GitHub OAuth user route exists (`api/auth.rs:77-96`);
   the login form offers only password + generic OIDC (`components/login-form.tsx:104-160`), and the
   manifest explicitly disables OAuth user login (`api/setup.rs:1090,1097,1103-1107`). The only
   GitHub integration is App installation; a GitHub-as-IdP path must be built separately.
5. **HIGH — wizard install link cannot bind an installation to an org.** The pre-auth install URL
   carries no claim state (`api/setup.rs:450,1571`), so `installation.created` finds no owner row and
   `sync_installation_repos` returns `Ok(None)` without syncing repos (`bot/mod.rs:968-978`,
   `1000-1030`; `db/installations.rs:158-171`). Post-login `install-claim` is the only binding path
   (`api/github.rs:383-438`) and requires a session + org, which the wizard phase cannot have.
6. **HIGH — unsafe, copy-paste secrets.** Known bootstrap secret (` .env.example:7`) arms first-owner
   creation (`serve.rs:120-132`); known LiteLLM master/salt keys (`:21,23`) and ZITADEL master/admin
   password (`:93-94`) are used by the gateway and identity container (`docker-compose.yml:54,65,95,98`).
7. **HIGH — restart-dependent precedence.** `apply_setting_to_env` overwrites env for the current
   process (`db/config.rs:397-407`), but a restart restores host/compose values (`298-302`), and
   `queue_workers`/`max_concurrent_reviews` are cached at startup (`db/config.rs:347`,
   `bot/mod.rs:949-964`, `bot/worker.rs:188-196`). Operators see settings revert or never apply.
8. **MEDIUM — `public_url` has three resolvers with different winners.** DB-first for the manifest
   (`api/setup.rs:1057-1087`) and OIDC (`oidc.rs:66-74`), env-only for MCP/invite/cookies/HSTS
   (`api/mcp_oauth.rs:114,178`, `api/users.rs:27`, `api/auth.rs:127`, `serve.rs:380`). `GET
   /api/setup/public-url` claims `source:"dashboard"` (`api/setup.rs:999-1011`) even when env wins
   elsewhere.
9. **MEDIUM — dead and undocumented variables.** `ZITADEL_DOMAIN` is referenced only in a comment
   (`docker-compose.yml:46`); `CODASAURUS_INSTANCE_ID` appears nowhere. Backend reads
   `CODASAURUS_OFFLINE`, `HOST`, `RUST_LOG`, `CODASAURUS_LLM_DAILY_BUDGET_USD`, `GITHUB_APP_SLUG`,
   `OTEL_SERVICE_NAME`, `CODASAURUS_SHUTDOWN_DRAIN_SECS` without documenting them in `.env.example`,
   while compose passes ~12 more undocumented variables (`docker-compose.yml:142-171`).
10. **MEDIUM — DB wizard step is a no-op.** `POST /api/setup/database` validates a URL and refuses
    to persist it (`api/setup.rs:577-579`); runtime always uses `DATABASE_URL` (`api/setup.rs:508`,
    `main.rs:117`). Operators can "complete" a step that changes nothing.
11. **LOW — stale/duplicated settings surface.** `HIDDEN_KEYS` lists retired keys still present on
    upgraded installs (`api/settings.rs:160-167`); Jira/Linear credentials are duplicated into MCP
    DB keys (`db/config.rs:349-365`, `api/settings.rs:416-418`) while the env mirror keeps a third
    copy alive. `UNKNOWN`: no migration was found that removes the retired keys.
