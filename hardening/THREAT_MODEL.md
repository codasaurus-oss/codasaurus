# Codasaurus Threat Model (Source-Level Pass)

**Branch/HEAD:** `hardening/2026-11-29` @ `9d2c69c`  
**Scope:** `src/api/`, `src/serve.rs`, `src/ssrf.rs`, `src/oidc.rs`, `src/github_jwt.rs`, `src/redis.rs`, `src/config.rs`, `src/state.rs`, `src/mcp/`; webhook auth read in `src/bot/mod.rs`, `src/bot/verify.rs`, `src/bot/queue.rs` for scope item 4.  
**Method:** Source-level read only. No server started, no DB/Redis connected, no tests run.  

## Evidence classes

- `CODE-EVIDENCED` — code path read; file:line cited proving control presence/absence.
- `UNVERIFIED-RUNTIME` — code suggests behavior, but only a live request/runtime trace can prove it.

A control present in source is **not** proof it is correctly wired in deployment; where wiring depends on proxy/env/DB state, it is marked `UNVERIFIED-RUNTIME`.

## 1. Trust boundary enumeration

| Boundary | What crosses | Authentication / trust | Check location (file:line) | Evidence |
|---|---|---|---|---|
| Browser/SPA -> API | JSON/HTML requests, session cookie `codasaurus_session` | Session cookie, SHA-256 hashed in DB; auth middleware on protected tree; per-handler RBAC | `src/api/auth.rs:20,99-108,189-211`; `src/api/mod.rs:96-108`; `src/db` session lookup used by `require_session` | CODE-EVIDENCED |
| Browser/SPA -> public API | Setup/auth/docs/openapi requests | No session middleware; handlers self-gate | `src/api/mod.rs:65-70,108`; `src/api/setup.rs:18-40`; `src/api/openapi.rs:106-112` | CODE-EVIDENCED |
| GitHub webhooks -> `/webhook` | Signed webhook JSON, delivery id, event type | HMAC SHA-256 `x-hub-signature-256`, constant-time compare; delivery-id dedup; webhook rate limit | `src/serve.rs:199-226`; `src/api/rate_limit.rs:144-158`; `src/bot/mod.rs:491-551,944-1064`; `src/bot/verify.rs:7-27`; `src/bot/queue.rs:121-221` | CODE-EVIDENCED |
| GitHub App API <- Codasaurus | Installation tokens, PR/repo/review API calls | GitHub App JWT RS256, installation ownership check before token exchange | `src/github_jwt.rs:42-59`; `src/bot/auth.rs:27-95`; `src/api/repos.rs:64-71`; `src/api/github.rs:110-139` | CODE-EVIDENCED |
| OIDC provider <-> Codasaurus | Auth code exchange, ID token/JWKS/userinfo, backchannel logout | OIDC discovery/JWKS, RS256 ID token verification, `iss`/`aud`/`azp` checks, verified email; logout token verified | `src/oidc.rs:92-407`; `src/api/auth.rs:325-431` | CODE-EVIDENCED |
| LLM gateway <-> Codasaurus | Review/embedding/chat requests, model admin | Env-configured gateway URL/master key; SSRF guard for LLM base URLs except internal `litellm` host | `src/llm/config.rs` gate referenced by `src/llm/client.rs:104-111`, `src/index/embed.rs:30-42`; gateway `src/llm/gateway.rs:165-205` no SSRF guard, env-controlled | CODE-EVIDENCED / UNVERIFIED-RUNTIME |
| MCP servers <-> Codasaurus | JSON-RPC initialize/tools/list, OAuth metadata/token | SSRF-resolved URL check in MCP client; write-tool heuristic filter; custom server URL validated on create/test; OAuth metadata/token path missing SSRF guard | `src/mcp/client.rs:103-137`; `src/mcp/mod.rs:18-253`; `src/api/mcp.rs:116-119,241-244`; `src/api/mcp_oauth.rs:48-64,154-160` | CODE-EVIDENCED |
| Redis | Session-like transient state: rate counters, OIDC PKCE state, bootstrap secret, GitHub manifest state | Redis URL from env; keys namespaced/hashed; TTLs set atomically | `src/redis.rs:20-75`; `src/api/rate_limit.rs:101-104`; `src/oidc.rs:159-196`; `src/api/bootstrap.rs:16-40`; `src/api/setup.rs:1129-1148` | CODE-EVIDENCED |
| PostgreSQL | All persistent app data, sessions, audit, tokens metadata | SQLx parameterized queries/macros throughout; org-scoped queries in handlers/DB layer | `src/db/*` usage via macros; examples `src/api/rbac.rs:152-175`, `src/bot/queue.rs:156-221` | CODE-EVIDENCED |
| Operator CLI/env | Startup config, bootstrap secret, gateway/master keys, offline mode | Env vars / process startup; bootstrap secret must be >=16 chars when no owner | `src/serve.rs:121-137,608-645`; `src/config.rs`; `src/env.rs` | CODE-EVIDENCED |

## 2. Middleware order and route exposure

Router construction is in `src/serve.rs:159-300`.

| Layer/route group | Order / wrapping | Auth/rate-limit | Evidence |
|---|---|---|---|
| Global outer layers | `security_headers_middleware` outermost, then `CompressionLayer`, `request_tracing_middleware`, timeout/HandleErrorLayer, `RequestBodyLimitLayer` innermost of these | None | `src/serve.rs:274-297`, middleware impls `:304-384` |
| `/api/*` protected | `protected_router().route_layer(auth_middleware).route_layer(api_rate_limit_middleware)` then merged with public | Rate limit runs before auth (Axum layer ordering) | `src/api/mod.rs:96-108`; `src/api/rate_limit.rs:108-140` |
| `/api/*` public | `public_router()` merged at root, no auth/rate-limit route layers | Handler self-gates where needed | `src/api/mod.rs:65-70,108` |
| `/webhook`, `/webhook/` | Bare `post()` closure, global layers only | No session auth; inline `check_webhook_rate_limit` then HMAC verify in handler | `src/serve.rs:199-226`; `src/bot/mod.rs:491-518` |
| `/health`, `/health/ready`, `/branding/*`, `/metrics` | Direct routes, global layers only | No session auth; `/metrics` requires Bearer metrics token, constant-time compare | `src/serve.rs:217-236,519-550` |
| SPA fallback | Fallback serves dist or 404; `/api` prefix returns JSON 404 before static probe | No auth/rate-limit route layer on unmatched `/api/*` | `src/serve.rs:239-272` |

**Bypass/fallback observations:**

- `CODE-EVIDENCED`: Unmatched `/api/*` paths bypass protected-router `route_layer` auth/rate-limit because fallback handles them after router miss (`src/serve.rs:247-253,262-268`). They return 404 JSON, so no data exposure observed in source; still an auth-boundary asymmetry. `UNVERIFIED-RUNTIME` for any future route shadowing/regression.
- `CODE-EVIDENCED`: `/api/setup/*` is public by router placement (`src/api/mod.rs:67`); mutating handlers mostly gate on `require_setup_open_or_admin/operator` (`src/api/setup.rs:18-40` and call sites). Exceptions: `github_manifest_page` and `github_manifest_url` have no setup/admin gate (`src/api/setup.rs:1119-1223`) while sibling setup routes do.
- `CODE-EVIDENCED`: No CORS middleware found in `src/` (grep showed no CORS layer; only detector regex mentions). Browser cross-origin behavior depends on default browser/CSP and absence of CORS headers. `UNVERIFIED-RUNTIME`.

## 3. Authorization model / object-ID handlers

RBAC: `MinRole` Viewer < Maintainer < Owner, legacy `admin` alias normalized (`src/api/rbac.rs:16-51`). Capabilities: `RepositoryWrite`, `ReviewWrite`; owner/maintainer implicit, viewer explicit grant only (`src/api/rbac.rs:179-216`). Auth middleware only proves session; authorization is per-handler (`src/api/mod.rs:96-108`, handlers throughout `src/api/*`).

| Handler / route | Object IDs | Check | Verdict | Evidence |
|---|---|---|---|---|
| `GET/PUT/DELETE /api/repos/{id}` | repo id | `require_repo_read` org-scoped; PUT/DELETE pass org to DB update/delete | VERIFIED-CHECKED | `src/api/repos.rs:268-343`; `src/api/rbac.rs:152-162`; `src/db/repos.rs` org-filtered queries (per subagent) |
| `GET /api/reviews/{id}`, `/findings`, `/sarif` | review id | `require_review_read` org-scoped; findings org-scoped | VERIFIED-CHECKED | `src/api/reviews.rs:93-216`; `src/api/rbac.rs:165-175` |
| `GET /api/reviews?repo_id=` | repo_id query | org bound in DB query | VERIFIED-CHECKED | `src/api/reviews.rs:42-89`; `src/db/reviews.rs` (subagent) |
| `POST /api/reviews/dismiss` | fingerprint/repo/pr in body | ReviewWrite capability; viewer path re-resolves finding by org+repo+fingerprint | VERIFIED-CHECKED | `src/api/reviews.rs:220-282` |
| `GET/POST /api/triage/{id}/github`, `/reviewers` | review id | org-scoped review+repo lookup; maintainer for reviewer mutation; GitHub repo id verified | VERIFIED-CHECKED | `src/api/triage.rs:151-343` |
| `DELETE /api/users/invites/{id}` | invite id | org-scoped delete | VERIFIED-CHECKED | `src/api/users.rs:190-210`; `db/invites.rs` (subagent) |
| `PATCH/DELETE /api/users/{id}` | user id | org-scoped member change, last-owner/operator protections | VERIFIED-CHECKED | `src/api/users.rs:214-266`; `db/organizations.rs` (subagent) |
| `POST /api/users/{id}/transfer-bootstrap` | user id | instance operator required; target owner check | VERIFIED-CHECKED | `src/api/users.rs:270-292` |
| `POST/DELETE /api/learning/rules/{id}...` | rule id (string) | org-scoped store operations | VERIFIED-CHECKED | `src/api/learning.rs:66-105` |
| `PUT/DELETE/POST /api/mcp/servers/{id}...` | server id | owner/maintainer; instance-wide config; id format validated | VERIFIED-CHECKED (instance scope) | `src/api/mcp.rs:26-39,99-257` |
| `GET/POST /api/mcp/oauth/start/{id}`, `/disconnect/{id}` | server id, owner id | owner required; tokens keyed by server+owner | VERIFIED-CHECKED | `src/api/mcp_oauth.rs:32-40,66-192`; `db/mcp_oauth.rs` (subagent) |
| `GET /api/mcp/oauth/callback` | OAuth state/code | Protected by auth middleware; consumes DB state; does not verify current session == pending.owner_id | NO-OBJECT-CHECK-VISIBLE | `src/api/mcp_oauth.rs:113-182`; `src/api/mod.rs:96-108` |
| `PUT /api/organizations/active` | organization id | session switch requires membership join | VERIFIED-CHECKED | `src/api/organizations.rs:84-96`; `src/db/sessions.rs` (subagent) |
| `PUT /api/settings/{key}` | key | allowlist, role gates, OIDC operator gate, SSRF for selected URL keys | VERIFIED-CHECKED | `src/api/settings.rs:55-444` |
| `GET /api/auth/invite/{token}`, `accept` | invite token | token lookup pending invite; acceptance has rate limit and email/password checks | VERIFIED-CHECKED | `src/api/auth.rs:439-553` |
| `GET /api/github/manage-url` | none in path; picks first installation id globally | default-org viewer required; query lacks org filter | NEEDS-RUNTIME-PROOF | `src/api/github.rs:64-95`; `src/api/rbac.rs:86-88` |

## 4. Webhook authentication

| Control | Observation | Evidence | Class |
|---|---:|---|---|
| Signature algorithm | HMAC-SHA256 over raw body, `sha256=` prefix required | `src/bot/verify.rs:1-27` | CODE-EVIDENCED |
| Constant-time compare | `subtle::ConstantTimeEq` | `src/bot/verify.rs:3,26` | CODE-EVIDENCED |
| Empty/missing secret | fail closed: empty secret returns false; handler reloads config and still rejects if empty secret unresolved | `src/bot/verify.rs:8-11`; `src/bot/mod.rs:497-518` | CODE-EVIDENCED |
| Missing/invalid signature | returns 401 | `src/bot/mod.rs:512-518` | CODE-EVIDENCED |
| Missing delivery id | rejected 400 before processing | `src/bot/mod.rs:520-527` | CODE-EVIDENCED |
| Replay/dedup | `webhook_deliveries` insert ON CONFLICT; PR path uses atomic enqueue/delivery receipt in queue; duplicates return ok/duplicate | `src/bot/mod.rs:81-107,541-551`; `src/bot/queue.rs:121-221,944-1064` | CODE-EVIDENCED |
| Malformed payload | JSON parse failure -> 400 | `src/bot/mod.rs:538-539` | CODE-EVIDENCED |
| Ping event | acknowledged without action processing | `src/bot/mod.rs:532-536` | CODE-EVIDENCED |
| Repository identity binding | PR ingest verifies connected org/repo github_id/installation and active status before enqueue | `src/bot/mod.rs:823-836,944-1051` | CODE-EVIDENCED |

Residual risk: dedup correctness depends on DB constraints/transaction semantics and retention window; `UNVERIFIED-RUNTIME`.

## 5. SSRF guard

`src/ssrf.rs` blocks localhost names, `.internal`/`.local`, metadata hostnames, private/link-local/loopback/CGNAT/benchmark/documentation v4 ranges, v6 ULA/link-local/loopback, v4-mapped blocked v4 (`src/ssrf.rs:6-199`). Resolved variants perform DNS lookup and check all answers (`:79-161`). Gaps: no connect-time IP pinning after DNS check (TOCTOU/rebinding window), and no redirect revalidation in `ssrf.rs`; redirect policy is caller-controlled.

| Outbound call site | URL source | Guard | Redirect policy | Evidence | Verdict |
|---|---|---|---|---|---|
| `src/mcp/client.rs:103-137` | MCP server base_url (DB/config) | `validate_http_url_resolved` | `Policy::none` | CODE-EVIDENCED | OK |
| `src/llm/client.rs:104-111` via `llm/config.rs` | LLM base URL env/DB | `validate_llm_base_url_resolved`, except internal `litellm` host | `Policy::none` | CODE-EVIDENCED | OK with deployment-trust assumption for `litellm` |
| `src/index/embed.rs:30-42` | embedding endpoint config | same LLM config gate | shared LLM client none | CODE-EVIDENCED | OK |
| `src/llm/gateway.rs:165-205` | `CODASAURUS_BASE_URL` env | no SSRF guard | `Policy::none` | CODE-EVIDENCED | Operator-env trusted boundary; low external risk |
| `src/api/setup.rs:565` | user-supplied Postgres URL | `validate_postgres_url_resolved` | N/A (sqlx connect) | CODE-EVIDENCED | OK |
| `src/api/mcp.rs:116-119,241-244` | custom MCP base URL / test | `validate_http_url_resolved` | test uses MCP client none | CODE-EVIDENCED | OK |
| `src/api/settings.rs:608-618,692-702` | OIDC issuer/Jira base URL | `validate_http_url_resolved` before request | client follows redirects default | CODE-EVIDENCED | Partial: SSRF checked at save/test, redirect target not revalidated |
| `src/api/mcp_oauth.rs:48-64` | server base_url from DB | **none** | default redirects | CODE-EVIDENCED | **Finding** |
| `src/api/mcp_oauth.rs:154-160` | token endpoint from OAuth metadata response | **none** | default redirects | CODE-EVIDENCED | **Finding** |
| `src/oidc.rs:209-246,256-266,299-309` | discovery/token/userinfo/jwks endpoints from OIDC discovery/env issuer | issuer validated on settings save; runtime discovery/endpoints not SSRF-validated | default redirects | CODE-EVIDENCED | Operator-configured; residual DNS/rebinding/redirect risk UNVERIFIED-RUNTIME |
| `src/bot/repo_context.rs:442,480` | Jira base URL config | sync `validate_http_url` only (no DNS resolution) | default redirects | CODE-EVIDENCED | Weaker than settings save-time resolved check |
| `src/registry/*` and GitHub fixed hosts | fixed public hosts / validated GitHub pagination | fixed host or GitHub host validation | mostly default redirects | CODE-EVIDENCED | Low; fixed-host trust |
| `src/main.rs:220-225` | CLI host/port | none | blocking client | CODE-EVIDENCED | Local operator CLI boundary |

## 6. Secrets handling

| Area | Observation | Evidence | Class |
|---|---|---|---|
| API error bodies | `ApiError::internal_error` logs cause, returns generic message; `From<sqlx::Error>` uses it | `src/api/errors.rs:45-56` | CODE-EVIDENCED |
| Internal detail leakage | Many handlers return `ApiError::bad_request(format!(..., {e}))`, exposing upstream/DB/client error strings | grep in `src/api/*`: `settings.rs:544,554,619,631,704,747,759,765`, `setup.rs:552,570,574,1236,1246,1495,1504`, `mcp.rs:247,250`, `mcp_oauth.rs:58,61,63,159,166`, `repos.rs:209,257,262`, `auth.rs:349` | CODE-EVIDENCED |
| Secret logging | No tracing macro in `src/api/` logs raw secrets/tokens/passwords by argument name; MCP OAuth token read warning logs error only | grep scan; `src/mcp/mod.rs:197`; `src/api/bootstrap.rs:36` | CODE-EVIDENCED (not exhaustive for all formats) |
| Sensitive settings masking | `SENSITIVE_KEYS` masked in GET settings; placeholders not persisted | `src/api/settings.rs:43-52,135-141,371-395` | CODE-EVIDENCED |
| OIDC client secret debug redaction | `OidcConfig` Debug redacts `client_secret` | `src/oidc.rs:34-44` tests `:430-437` | CODE-EVIDENCED |
| Session/bootstrap secret storage | raw session/bootstrap secrets hashed before DB/Redis key use | `src/db/sessions.rs` per auth subagent; `src/api/rate_limit.rs:101-104`; `src/api/bootstrap.rs:16-19` | CODE-EVIDENCED |
| GitHub private key / webhook secret | stored in DB config and env; webhook secret used in-memory; no response echo observed | `src/api/setup.rs:1275-1307,1525-1553`; `src/bot/mod.rs:110-114,200-229` | CODE-EVIDENCED / UNVERIFIED-RUNTIME |

## 7. MCP controls

| Control | Observation | Evidence | Class |
|---|---|---|---|
| Server ID validation | custom id restricted to 1-64 `[A-Za-z0-9_-]` | `src/api/mcp.rs:26-39` | CODE-EVIDENCED |
| URL validation on upsert/test | `validate_http_url_resolved` for custom base_url and test | `src/api/mcp.rs:116-119,241-244` | CODE-EVIDENCED |
| MCP JSON-RPC client SSRF + body limit | validates resolved URL, no redirects, 256KB response cap, SSE parsing bounded | `src/mcp/client.rs:13-137` | CODE-EVIDENCED |
| Tool allowlist/write-tool filter | write-looking tool names filtered out before exposure | `src/mcp/mod.rs:18-76,218-226` | CODE-EVIDENCED (heuristic) |
| OAuth callback auth | route is in protected router; callback consumes one-time state but does not bind current session to pending owner | `src/api/mod.rs:81,96-108`; `src/api/mcp_oauth.rs:113-182` | CODE-EVIDENCED |
| OAuth metadata/token SSRF | no URL validation on metadata fetch or metadata-returned token endpoint | `src/api/mcp_oauth.rs:48-64,154-160` | CODE-EVIDENCED |

## 8. Rate limiting

| Surface | Limit/key | Notes | Evidence | Class |
|---|---|---|---|---|
| Authenticated/protected API | 100/min per valid session hash, else per client IP | invalid cookie falls back to IP, not session budget | `src/api/rate_limit.rs:26-28,108-140` | CODE-EVIDENCED |
| Webhook | 300/min per client IP | called before webhook handling in serve closure | `src/api/rate_limit.rs:32-34,144-158`; `src/serve.rs:205-210` | CODE-EVIDENCED |
| Auth/login/setup-admin bootstrap | endpoint-specific checks (`check_auth_rate_limit`, first-owner gate) | Redis-backed counters with TTL | `src/api/auth.rs:161-187,226,495`; `src/api/setup.rs:1586-1610` | CODE-EVIDENCED |
| Public unauthenticated endpoints | no global rate limit except handler-specific; setup/manifest/docs/health/branding/metrics paths vary | public router has no rate-limit middleware | `src/api/mod.rs:65-70,108`; `src/serve.rs:217-236` | CODE-EVIDENCED / UNVERIFIED-RUNTIME |
| Trust in forwarded IP | only when peer in `CODASAURUS_TRUSTED_PROXIES`; otherwise socket peer used | misconfigured trusted proxies can allow spoofed IP budgets | `src/api/rate_limit.rs:37-76` | CODE-EVIDENCED |

## 9. Error responses / detail leakage

`CODE-EVIDENCED`: `ApiError::Internal`/`internal_error` return `"Internal server error"` (`src/api/errors.rs:53-56`). `From<sqlx::Error>` maps to generic internal (`:45-49`). However, many paths return `ApiError::bad_request(format!(...{e}...))`, leaking upstream/library error strings (see grep results in section 6). This is information disclosure, not full stack trace/DB dump in the normal sqlx path, but can expose upstream status/body fragments, DNS names, parser errors, or provider behavior. `UNVERIFIED-RUNTIME` for exact bodies.

## Findings

| ID | Severity | Threat | Control/status | Code location | Evidence class | Residual risk |
|---|---|---|---|---|---|---|
| TM-001 | P1 | MCP OAuth metadata/token SSRF: owner-configured MCP base URL fetched without SSRF validation; token endpoint taken from metadata and POSTed without SSRF validation. | Missing guard in OAuth flow despite guard existing in MCP client/upsert. | `src/api/mcp_oauth.rs:48-64,154-160`; compare `src/api/mcp.rs:116-119,241-244`, `src/mcp/client.rs:103-137` | CODE-EVIDENCED | Attacker needs owner ability to configure malicious MCP server or compromise metadata response; can target internal HTTP services from Codasaurus network. |
| TM-002 | P1 | Upstream/internal error detail leakage to clients via formatted `bad_request`/internal messages. | Partial: generic internal helper exists but bypassed widely. | `src/api/errors.rs:53-84`; examples `src/api/settings.rs:544,619,704,747,759,765`; `src/api/setup.rs:552,570,1236,1495,1504`; `src/api/mcp.rs:247,250`; `src/api/mcp_oauth.rs:58,159,166`; `src/api/repos.rs:209,257,262`; `src/api/auth.rs:349` | CODE-EVIDENCED | Leaks implementation details; may aid recon or expose upstream responses. |
| TM-003 | P2 | Public setup manifest endpoints expose manifest generation without setup/admin gate, unlike sibling setup routes. | Missing handler gate. | `src/api/setup.rs:1119-1223,1216-1223`; public router `src/api/mod.rs:67` | CODE-EVIDENCED | Unauthenticated caller can obtain generated manifest/public URL details and trigger manifest-page flow; impact depends on deployment. |
| TM-004 | P2 | MCP OAuth callback does not verify current session user matches pending OAuth state owner; any authenticated session can complete callback if it has valid one-time state/code. | State is single-use, DB-backed; session binding absent. | `src/api/mcp_oauth.rs:113-182`; protected route `src/api/mod.rs:96-108` | CODE-EVIDENCED | Exploitability low (needs valid state/code), but violates least-privilege object binding. |
| TM-005 | P2 | SSRF DNS-rebinding/redirect TOCTOU: resolved checks do not pin IPs; many guarded HTTP clients follow redirects by default. | Partial guard. | `src/ssrf.rs:79-161`; redirect-following clients e.g. `src/api/settings.rs:519-524`, `src/bot/repo_context.rs:378-383`, `src/oidc.rs:209,256,299`, `src/api/mcp_oauth.rs:52,154` | CODE-EVIDENCED / UNVERIFIED-RUNTIME | Possible rebinding/redirect bypass in specific client/runtime conditions. |
| TM-006 | P3 | Unmatched `/api/*` fallback returns 404 without protected-router auth/rate-limit layers. | No data exposure observed; boundary asymmetry. | `src/serve.rs:239-272`; `src/api/mod.rs:96-108` | CODE-EVIDENCED | Future routes/fallback changes could accidentally weaken auth expectations. |
| TM-007 | P3 | OIDC runtime discovery/JWKS/token/userinfo endpoints are fetched from configured/discovered URLs without SSRF revalidation at request time. | Save-time validation exists for issuer setting; runtime fetches trust config/discovery. | `src/api/settings.rs:320-327`; `src/oidc.rs:251-267,299-309,209-246` | CODE-EVIDENCED | Operator-controlled config; residual if config store compromised or DNS changes. |
| TM-008 | P3 | Webhook replay protection depends on DB delivery receipt/unique constraints and retention; no cryptographic replay window beyond delivery id. | Good dedup design, runtime-dependent. | `src/bot/mod.rs:81-107,520-551`; `src/bot/queue.rs:121-221` | UNVERIFIED-RUNTIME | Duplicate delivery handling under DB contention/failures needs runtime validation. |

## What could not be determined without running the server

- Actual runtime route reachability behind reverse proxies, TLS termination, and trusted proxy config (`CODASAURUS_TRUSTED_PROXIES`) affecting client IP/rate limiting.
- Whether any deployment puts Redis/Postgres/admin endpoints on reachable networks.
- Real SSRF exploitability given container/network egress filters, DNS behavior, and reqwest redirect credential handling.
- OAuth/OIDC provider behavior with malformed discovery documents, redirect chains, and mixed-session browser flows.
- DB constraint behavior for webhook delivery dedup/replay under concurrent inserts/failures.
- Whether SPA/static assets or docs UI expose sensitive data in browser runtime.

*Skipped: live HTTP tests, DB/Redis connectivity, cargo tests, and src edits per task constraints. Risk: runtime wiring may invalidate or elevate some CODE-EVIDENCED observations.*
