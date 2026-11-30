# Security Fix Specifications (v1 hardening)

**Scope:** `src/api/`, `src/serve.rs`, `src/db/mcp_oauth.rs`, `tests/full_backend.rs` at HEAD `5ce3521` on `hardening/2026-11-29`.
**Method:** read-only verification. Every citation below was opened in this session. No `cargo` commands were run and no code was changed.
**Audience:** the session that owns the build. Each section is a complete, implementation-ready fix: current behaviour, evidence, exact shape of the change, proving test, blast radius, and risk. No refactor is proposed where a guard suffices.

## Citation corrections

The four supplied citations were checked; two were off and one needs a reinterpretation:

| Finding | Supplied | Verified | Correction |
|---|---|---|---|
| S-1 | `src/api/errors.rs:53-84` | `src/api/errors.rs:45-84` | Range is real, but the premise needs narrowing: `internal_error` at `:53-56` is already **safe** (logs, returns fixed text). The client-facing leak is the `internal()` constructor at `:70-72` plus ~27 call sites in six other API files that interpolate raw errors into `bad_request`. See the exhaustive inventories below. |
| S-2 | `github_manifest_page` ~`:1134`, `github_manifest_url` ~`:1232`, mount `src/api/mod.rs:67` | `src/api/setup.rs:1134-1228`, `:1232-1238`, `src/api/mod.rs:67`, `src/api/setup.rs:381-382` | Correct. |
| S-3 | `callback` ~`:113-182` | `src/api/mcp_oauth.rs:130-209` | Off by ~17 lines at both ends. `:113-121` is the tail of `start`; the callback starts at `:130` and ends at `:209`. The pending record is `src/db/mcp_oauth.rs:9-16,27-47`. |
| S-4 | `src/serve.rs:239-272` | `src/serve.rs:252-286` | Off by 13 lines. `:239-240` are the webhook routes; the SPA `/api` fallback is `:252-286` (`:258-273` with `dist/`, `:275-285` without). |

## Summary (return values)

| Finding | Exploitable | Reachability in one line | Files to touch | Proving test |
|---|---|---|---:|---|
| S-1 | **Yes** | `IntoResponse` at `errors.rs:30` forwards any message; ~27 public/protected handlers interpolate raw DB/reqwest/upstream error text into `bad_request` bodies. | 8 (7 `src/api/*` + `tests/full_backend.rs`) | Unit test on the new safe helper asserting a sentinel error string never reaches `{"error": ...}`. |
| S-2 | **Yes, low** | Both endpoints are on the public router with no gate; anonymous callers write Redis state and get a manifest/auto-submit form. No secret is minted and no app is created in Codasaurus. | 2 (`setup.rs`, `tests/full_backend.rs`) | With an owner present, anonymous GET to both endpoints is 401 and operator GET is 200; pre-owner GET stays 200. |
| S-3 | **Yes** | `callback` is behind session-only auth; `consume_state` matches on `state` alone, with no comparison to the session's user id. | 2 (`mcp_oauth.rs`, `tests/full_backend.rs`) | A non-owner session completing an owner's pending state gets 403 and writes no token. |
| S-4 | **Yes, low (layer bypass only)** | Unmatched `/api/*` goes to the app-level fallback, which never enters the protected router's `route_layer` auth/rate-limit; no protected handler is reachable. | 2 (`api/mod.rs`, `tests/full_backend.rs`) | Unauthenticated unknown `/api/*` now 401; authenticated unknown `/api/*` still 404 `{"error":"not_found"}`; non-API path unchanged. |

---

## S-1 — Internal error text reaches API clients

### Current behaviour

`ApiError::IntoResponse` (`src/api/errors.rs:19-43`) puts `msg` verbatim into `{"error": msg}` for every variant (`:30`). There are two constructors with opposite safety properties:

- `internal_error` (`:53-56`) logs `error = %err` at `tracing::error!` and returns the fixed string `"Internal server error"`. **Already correct.** The default filter is `info` (`src/telemetry.rs:58-59`), so `error!` survives in production.
- `internal` (`:70-72`) forwards its argument verbatim into a 500 body. `From<sqlx::Error>` (`:45-49`) correctly goes through `internal_error`.

The actual leak is not in `errors.rs`: six API files use `ApiError::bad_request(format!("...: {e}"))`, which returns a **400** whose body contains the raw `Display` text of a DB error, a `reqwest` error, or an upstream JSON decode error. That text can carry connection host/user/database names, request URLs, and fragments of upstream responses including OAuth/Jira/Linear/MCP bodies. The repo already contains the correct pattern in six places (`triage.rs:221-224`, `repos.rs:277-280`, `setup.rs:1471-1474`, `settings.rs:407-410`, `mcp_oauth.rs:67-70` and `:177-180`): log at `error!`/`warn!`, then return a fixed public message.

### Exhaustive evidence

**A. Every `internal_error` call site (safe by construction; no change).** 25 sites:

| File | Lines |
|---|---|
| `src/api/errors.rs` | `:47` (`From<sqlx::Error>`) |
| `src/api/auth.rs` | `:157`, `:240`, `:373`, `:529` |
| `src/api/bootstrap.rs` | `:37` |
| `src/api/learning.rs` | `:30`, `:58` |
| `src/api/rbac.rs` | `:71` |
| `src/api/repos.rs` | `:64`, `:68`, `:70`, `:215` |
| `src/api/reviews.rs` | `:199`, `:280` |
| `src/api/settings.rs` | `:523` |
| `src/api/setup.rs` | `:24`, `:332`, `:486`, `:491`, `:1154`, `:1176`, `:1480`, `:1499` |
| `src/api/triage.rs` | `:188` |

Note: several of these pass a formatted string (e.g. `setup.rs:486` `"Postgres ping failed: {e}"`), but `internal_error` only logs that string; the client sees the fixed `"Internal server error"`. Not exploitable.

**B. Every `internal()` call site (forwards verbatim, but all currently pass literals; no leak today, no change required).** Seven sites:

| File:line | Literal passed | Logging already present? |
|---|---|---|
| `src/api/setup.rs:1502` | `"Invalid GitHub manifest API endpoint"` | no, but static text, no internal detail |
| `src/api/setup.rs:1598` | `"Internal server error"` | yes, `:1597` |
| `src/api/triage.rs:186` | `"GitHub client unavailable"` | no, static text |
| `src/api/triage.rs:190` | `"Invalid GitHub API URL"` | no, static text |
| `src/api/triage.rs:223` | `"GitHub request failed. Check the installation permissions and try again."` | yes, `:222` |
| `src/api/triage.rs:306` | `"Invalid GitHub API URL"` | no, static text |
| `src/api/repos.rs:279` | `"Could not serialize repository"` | yes, `:278` |

Contract to preserve: `internal()` may only receive fixed literals. It is a footgun for future callers, but renaming/removing it is optional hardening, **not** needed to close this finding and out of scope.

**C. Raw-error → client-facing interpolations that actually leak. All 27 must be converted.** `e` below is a `Display` of a `sqlx::Error`, `reqwest::Error`, retry error, serde/JSON decode error, JWT error, or upstream-controlled value.

| # | File:line | Current message | Internal detail that can reach the client | Fixed public message (log `e` at `error!` first) |
|---:|---|---|---|---|
| 1 | `src/api/setup.rs:552` | `Live Postgres ping failed: {e}` | sqlx connection error: host, port, user, database name, possibly the connection URL | `Could not connect to the database with the supplied settings` |
| 2 | `src/api/setup.rs:570` | `Cannot connect: {e}` | same DB connection detail | `Could not connect to the database` |
| 3 | `src/api/setup.rs:574` | `Test query failed: {e}` | DB error text including the failing SQL/schema detail | `Database connection test failed` |
| 4 | `src/api/setup.rs:1251` | `Invalid GitHub App credentials: {e}` | JWT/RS256 signing error internals | `Invalid GitHub App credentials` |
| 5 | `src/api/setup.rs:1261` | `GitHub API request failed: {e}` | reqwest error: full URL, redirect chain, TLS detail | `Could not reach the GitHub API` |
| 6 | `src/api/setup.rs:1510` | `GitHub API request failed: {e}` | same, on the manifest-conversion POST | `Could not reach the GitHub API` |
| 7 | `src/api/setup.rs:1519` | `Invalid GitHub response: {e}` | JSON decode error can embed a fragment of GitHub's response body — this response contains `id`, `pem` (private key) and `webhook_secret` (`:1521-1532`) | `GitHub returned an unexpected response` |
| 8 | `src/api/mcp.rs:247` | `MCP initialize failed: {e}` | upstream MCP error text/body, base URL, API-key failure detail | `Could not initialize the MCP server` |
| 9 | `src/api/mcp.rs:250` | `MCP tools/list failed: {e}` | upstream MCP error text/body | `Could not list MCP tools` |
| 10 | `src/api/repos.rs:209` | `Token request: {e}` | reqwest/retry error on the installation-token endpoint, may include response body | `Could not obtain a GitHub installation token` |
| 11 | `src/api/repos.rs:257` | `GitHub request failed: {error}` | reqwest/retry error with URL and query parameters | `GitHub request failed` |
| 12 | `src/api/repos.rs:262` | `Invalid GitHub response: {error}` | JSON decode error may embed the upstream response body | `GitHub returned an unexpected response` |
| 13 | `src/api/settings.rs:544` | `Invalid GitHub App credentials: {e}` | JWT signing error internals | `Invalid GitHub App credentials` |
| 14 | `src/api/settings.rs:554` | `GitHub API request failed: {e}` | reqwest URL/TLS detail | `Could not reach the GitHub API` |
| 15 | `src/api/settings.rs:619` | `OIDC discovery request failed: {e}` | issuer URL, DNS/TLS detail | `Could not reach the OIDC provider` |
| 16 | `src/api/settings.rs:631` | `Invalid OIDC discovery JSON: {e}` | decode error may embed provider response body | `OIDC provider returned an unexpected response` |
| 17 | `src/api/settings.rs:704` | `Jira request failed: {e}` | Jira base URL, TLS/authentication detail | `Could not reach Jira` |
| 18 | `src/api/settings.rs:747` | `Linear request failed: {e}` | Linear endpoint/request detail | `Could not reach Linear` |
| 19 | `src/api/settings.rs:759` | `Invalid Linear response: {e}` | decode error may embed response body (token-shaped data) | `Linear returned an unexpected response` |
| 20 | `src/api/settings.rs:765` | `Linear API error: {msg}` where `msg = body["errors"][0]["message"]` | upstream GraphQL response body verbatim | `Linear rejected the request` |
| 21 | `src/api/mcp_oauth.rs:75` | `OAuth discovery failed: {e}` | reqwest error on discovery URL (URL/TLS detail) | `Could not reach the OAuth provider` |
| 22 | `src/api/mcp_oauth.rs:78` | `Invalid OAuth metadata: {e}` | decode error may embed provider metadata body | `OAuth provider returned invalid metadata` |
| 23 | `src/api/mcp_oauth.rs:80` | `Invalid OAuth endpoints: {e}` | serde error with offending field/value content | `OAuth provider returned invalid endpoints` |
| 24 | `src/api/mcp_oauth.rs:186` | `Token exchange failed: {e}` | reqwest error on the token endpoint (which is posted with `client_secret` in the form, `:169-171`) | `OAuth token exchange failed` |
| 25 | `src/api/mcp_oauth.rs:193` | `Invalid token response: {e}` | decode error may embed a response body containing `access_token`/`refresh_token` (`:194-197`) | `OAuth provider returned an invalid token response` |
| 26 | `src/api/auth.rs:349` | `OIDC error: {err}`, `err = params.error` | attacker/provider-controlled query param reflected into the 400 body | `OIDC sign-in was rejected` |
| 27 | `src/api/auth.rs:526` | `ApiError::bad_request(msg.clone())`, `msg` from `sqlx::Error::Protocol` | server-generated protocol text reflected into the 400 body | fixed `Invalid or expired invite` / `Account already belongs to another user`, chosen by the existing `starts_with` branches at `:525` |

Reviewed and **not** leaking, so no change: status-code-only interpolations `setup.rs:1265-1268`, `setup.rs:1473`, `settings.rs:622-625`, `settings.rs:707-710`, `settings.rs:750-753`; and `not_found(format!("Repo {id} ..."))` at `repos.rs:324,340` / `rbac.rs:160,173`, where `id` is the caller's own path parameter.

### Minimal correct fix

1. `src/api/errors.rs`: add one guard constructor, e.g. `ApiError::upstream(public_msg: &'static str, err: impl std::fmt::Display) -> Self`, that does `tracing::error!(error = %err, "upstream/DB operation failed")` and returns `Self::BadRequest(public_msg.into())`. This is the same log-then-fixed shape already used six times in the repo; it is a guard, not a new layer.
2. Replace the 27 sites in table C with `ApiError::upstream("<fixed message from the last column>", e)`. Each becomes one line; no control-flow, status-code, or signature changes. The 400 status contract is preserved.
3. Leave `internal_error` and the seven `internal()` call sites unchanged. Keep triage/reviews/learning/users/rbac/bootstrap untouched.

No new dependency, no trait, no middleware, no change to `IntoResponse`.

### Test that proves it

Add a `#[cfg(test)]` unit test in `src/api/errors.rs`: construct `ApiError::upstream("Could not reach Jira", "SENTINEL_DO_NOT_LEAK github_pat_abc")`, call `into_response()`, read the body, and assert (a) status 400, (b) body equals `{"error":"Could not reach Jira"}`, (c) body does not contain `SENTINEL_DO_NOT_LEAK`. Reverting the helper to the old `format!`-in-`bad_request` behaviour must make (c) fail. Additionally keep the existing `assert_clean_error` checks (`tests/full_backend.rs:137-155`) passing across the full suite; repo-wide, no `bad_request(format!("...{e}"))` may remain in the six affected files (grep gate, not a test).

### Blast radius

`ApiError` is used by every API handler, but only the constructor is added; response shapes and status codes are unchanged. Affected user-visible behaviour is exclusively the text of 27 error messages. The DB setup wizard (`setup.rs:542-575`) still reports a failed connection, just without the connection string; the GitHub/Jira/Linear/OIDC/MCP connection testers still report failure. No persistence, queue, auth or webhook path changes.

### Risk of the fix

Low. Operators lose diagnostic detail in the browser; that detail is retained in server logs at `error!`, which survives the default `info` filter (`telemetry.rs:58-59`). Two call sites (`setup.rs:552-574`, `auth.rs:526`) distinguish failure kinds today; the fixed messages must remain distinct enough for the wizard to tell "cannot connect" from "query failed", which the proposed messages do. No functional path depends on parsing these strings — verify with a grep for the old message prefixes in `codasaurus-frontend/` before merging (submodule, read-only here).

---

## S-2 — Setup GitHub manifest endpoints lack a handler gate

### Current behaviour

`setup::router()` (`src/api/setup.rs:375-390`) registers `/github/manifest-page` (`:381`) and `/github/manifest-url` (`:382`), and `public_router()` mounts the whole setup router at `/api/setup` (`src/api/mod.rs:67`). `build_router` applies auth and rate-limit only to `protected_router()` (`mod.rs:97-105`); the public router gets no middleware.

- `github_manifest_page` (`:1134-1228`) computes a public URL via `resolve_public_url` (`:1058-1089`), builds the manifest via `build_manifest` (`:1091-1128`), writes a Redis key `github_manifest_state_key(flow, browser) = "pending"` with a TTL (`:1146-1154`), sets an HttpOnly browser cookie scoped to `/api/setup/github` (`:1160-1163`), and returns HTML that auto-submits the manifest to `https://github.com/settings/apps/new` (or the org variant, `:1167-1173`).
- `github_manifest_url` (`:1232-1238`) just returns `Json(build_manifest(&public_url))`.
- Neither handler calls a gate. The sibling mutating handlers do: `setup_github` calls `require_setup_open_or_operator` at `:1247`; `github_callback` calls it at `:1490`.

**What is revealed:** the manifest — public URL, webhook URL, callback/setup URLs, requested permission set and events, and a random app name (`build_manifest`, `:1096-1127`). No stored secret, no app id, no private key, no webhook secret, no configuration state beyond what `/api/setup/status` already exposes publicly.

**Can an anonymous caller create a GitHub App or mint a secret?** Not in Codasaurus. Creating the app happens on GitHub's side when the returned form is submitted under the caller's own GitHub account; the endpoint cannot authenticate to GitHub on the caller's behalf. Minting instance credentials happens only in `github_callback` (`:1485-1579`), which converts a GitHub manifest code and stores `github_private_key`/`github_webhook_secret` at `:1525-1550` — and that handler is gated at `:1490`. So the concrete anonymous capabilities are: obtain the manifest/auto-submit page, and write attacker-chosen Redis `pending` state keys under a random UUID (`:1146-1154`), with a TTL.

### Minimal correct fix

Add one line at the top of each handler:

- `src/api/setup.rs:1134` `github_manifest_page`: `require_setup_open_or_operator(&state, &headers).await?;`
- `src/api/setup.rs:1232` `github_manifest_url`: same.

No new guard, no router change, no change to `build_manifest`, cookie handling, or Redis state.

**Which guard, and why:** `require_setup_open_or_operator` (`:32-40`), not `require_setup_open_or_admin` (`:18-30`). Both helpers allow the request when no owner exists, so the first-run wizard is untouched. Once an owner exists, `operator` requires a session plus `is_bootstrap` (`rbac.rs:133-142`: 401 without session, 403 for a non-bootstrap user); `admin` would require role Owner instead. The operator variant is correct because it is the exact gate already used by `setup_github` (`:1247`) and `github_callback` (`:1490`), which consume the same manifest flow and are the only endpoints that can mint credentials. Gating the *page* with owner-only while the *callback* allows the bootstrap operator would produce an inconsistent state where an operator can finish GitHub setup but cannot start it. After setup completes, the intended effect is: anonymous callers can no longer write Redis state or generate manifests; only the instance operator can re-run that step, which matches who can complete it.

### Test that proves it

Extend `tests/full_backend.rs::public_endpoints_setup_status_and_github_manifest` (`:486-589`), which currently asserts unauthenticated 200 for both endpoints (`:547-589`). Added assertions: after `seed_operator(&pool)` (`:166-172`) creates an owner, an unauthenticated GET to `/api/setup/github/manifest-page` and `/api/setup/github/manifest-url` returns 401; an authenticated non-bootstrap session from `seed_user(&pool, "Viewer")` (`:157-164`) returns 403; the operator token returns 200. Keep the pre-owner 200 assertions (the wizard path) by running them before the owner is seeded, or in a dedicated test with a fresh pool. Do not change the existing status/manifest content assertions.

### Blast radius

The setup wizard, specifically the GitHub App creation step, before an owner exists. `setup/status`, `/api/setup/github/callback`, `/api/setup/github` and all protected routes are unaffected. No change to the wizard's HTML, cookie, Redis TTL, or org-login handling (`:1165-1173`).

### Risk of the fix

Low. The only behaviour lost is anonymous manifest generation after setup, which has no legitimate use. `require_instance_operator` is stricter than `require_owner` in that only the bootstrap user passes (non-bootstrap Owners get 403); this is not a new restriction in practice because those Owners are already denied by `github_callback` at `:1490`. If the team wants any Owner to be able to regenerate a manifest post-setup, both `:1247` and `:1490` must change too — that is a product decision, not part of this fix.

---

## S-3 — MCP OAuth callback not bound to the initiating session

### Current behaviour

`mcp_oauth::router()` is mounted on the **protected** router (`src/api/mod.rs:82` → `:97-105`), so `auth_middleware` requires a valid session cookie (`src/api/auth.rs:202-211`) but performs no role or owner check.

- `start` (`src/api/mcp_oauth.rs:83-122`) resolves `owner` with `owner_id` (`:32-40`, which calls `rbac::require_owner`), creates `oauth_state`, `verifier` and `challenge` (`:99-102`), and persists the pending record via `db::mcp_oauth::save_state(&pool, &oauth_state, owner, &id, &verifier)` (`:103`).
- Pending record: `OAuthState { state, owner_id, server_id, code_verifier, created_at }` (`src/db/mcp_oauth.rs:9-16`), written by `save_state` (`:27-47`) to `mcp_oauth_states` with a ten-minute TTL enforced on read; `consume_state` (`:50-58`) does `DELETE ... WHERE state = $1 AND created_at > now() - interval '10 minutes' RETURNING *`. The row contains no session id, cookie, or nonce tying it to the browser that initiated it.
- `callback` (`src/api/mcp_oauth.rs:130-209`) takes only `Query<CallbackQuery>` (`:124-128`), consumes the state by `query.state` alone (`:134-136`), looks up the server by `pending.server_id` (`:137-141`), performs the token exchange with `pending.code_verifier` (`:167`), and stores the resulting token under `pending.owner_id` (`:199-207`). There is no comparison between the completing session's user and `pending.owner_id`.

Reachability: any authenticated session, including a Viewer, can call `/api/mcp/oauth/callback` if it learns a pending `state` value (the state appears in the `authorize_url` returned by `start` at `:121`, which is logged/browser-history/referrer material). `consume_state` deletes the row on that call, so the attacker can force completion of, or simply burn, an owner's flow. PKCE and the server-held verifier prevent the attacker from substituting their own authorization code, and the token is written under the initiator's `owner_id`, so the attacker does not directly obtain the token. The concrete impact is cross-user state consumption / flow hijack, not token theft.

### Minimal correct fix

In `src/api/mcp_oauth.rs`:

1. Add `headers: axum::http::HeaderMap` to `callback`'s extractors (`:130-133`).
2. After `consume_state` succeeds (`:134-136`), resolve the completing user with the existing helper: `let current_owner = owner_id(&state, &headers).await?;` (`:32-40`). This is a reuse, not a new helper, and it enforces the same Owner role that `start` already requires.
3. Compare exact ids: `if current_owner != pending.owner_id { return Err(ApiError::forbidden("OAuth state belongs to a different user")); }` — 403, before the token exchange at `:181-186` and before `save_token` at `:199-207`.

No DB migration, no change to `db/mcp_oauth.rs`, no change to `start`, `disconnect`, PKCE, or token storage. Note that `consume_state` is destructive, so a rejected attempt still burns the state; avoiding that would require a non-destructive lookup-then-delete and is deliberately out of scope.

### Test that proves it

In `tests/full_backend.rs`, add a test that seeds two users: `let (_email, owner_token, owner_id) = seed_user(&pool, "Owner")` (`:157-164`) and `let (_e, attacker_token, _) = seed_user(&pool, "Viewer")`; inserts a pending row with `db::mcp_oauth::save_state(&pool, &state_value, owner_id, "server-x", "verifier")`, then calls `GET /api/mcp/oauth/callback?code=c&state=<state_value>` with `attacker_token` via `req`/`call` (`:73-...`). Assert 403 and `{"error":"OAuth state belongs to a different user"}`, and assert no row exists in `mcp_oauth_tokens` for `("server-x", owner_id)` via `db::mcp_oauth::get_token`. Reverting the comparison must turn the 403 into a later failure (unknown server / upstream metadata error), so the test fails. A second assertion that the owner's own token does not get 403 is optional (it will proceed to upstream I/O).

### Blast radius

Only the MCP OAuth completion path. `start`, `disconnect`, token storage, reviews that consume `token_for_server` (`src/db/mcp_oauth.rs:123-134`), and instance settings are untouched. One additional DB user lookup per callback.

### Risk of the fix

The comparison is on **user id**, not on browser session, so the legitimate case "owner starts in browser A and completes the redirect in browser B under the same owner account" still works: SameSite=Lax top-level GET navigation sends the session cookie (`auth.rs:137`), and the ids match. Cross-user completion is presumably unintended given tokens are owner-scoped (`db/mcp_oauth.rs:70-82`); if the product actually intends delegation to another authenticated user, that is an unresolved product decision and the fix must be revisited. Adding `owner_id()` also makes callback Owner-only, matching `start` (`:33`); a non-owner completer could previously proceed, which is the behaviour being closed.

---

## S-4 — `/api/*` unmatched fallback bypasses protected layers

### Current behaviour

`src/serve.rs:252-286` installs an app-level fallback. For any request whose path starts with `/api`, it returns `404` with `{"error":"not_found"}` (`:261-266` when `codasaurus-frontend/dist` exists, `:276-281` otherwise); everything else is served by `ServeDir`/404 as appropriate.

`src/api/mod.rs:96-108` applies `auth_middleware` and `api_rate_limit_middleware` with `.route_layer(...)` on `protected_router()` only (`:97-105`). Axum 0.8 (`Cargo.toml:46`) `route_layer` applies only to requests that **match a route**; an unmatched request that reaches a fallback does not pass through the layer. This was confirmed against the official axum v0.8.4 `route_layer` docs, whose example states `GET /not-found` with an invalid token still receives `404`, not `401`.

**Can an `/api/*` path reach the fallback before the protected router matches?** Yes: any path not registered in either `public_router()` (`mod.rs:65-70`) or `protected_router()` (`mod.rs:73-87`) — e.g. `/api/some/unknown/path`. It falls through the merged API router to the app-level fallback and returns 404 without entering auth or rate limiting. No registered protected handler is reachable this way: matched routes are layered first. `tests/full_backend.rs:442-458` currently codifies the unauthenticated 404 JSON contract.

Impact is limited to unauthenticated, unmetered 404 responses for unknown API paths (a rate-limit bypass / cheap request-flood surface). No data exposure, no auth bypass to a real handler, and no secret in the body.

### Minimal correct fix

In `src/api/mod.rs`, register a catch-all on the protected router inside `protected_router()` (`:73-87`), before the layers are applied in `build_router` (`:97-105`):

- `.route("/api/{*rest}", any(api_not_found))` where `api_not_found` returns `ApiError::not_found("not_found")`.

Because the route belongs to `protected` and is added before `route_layer`, it gets both `auth_middleware` and `api_rate_limit_middleware`. `IntoResponse` (`errors.rs:22,30`) already produces exactly `404` + `{"error":"not_found"}`, so the JSON contract is preserved for authenticated callers. Keep `serve.rs:252-286` unchanged: its `/api` branch becomes a harmless defensive duplicate, and non-API SPA/404 behaviour is untouched.

Do **not** switch the two middlewares from `route_layer` to `layer` and move the fallback into the merged API router: `layer` wraps the router's fallback, but a fallback on the merged API router would shadow the SPA fallback in `serve.rs` for all unmatched paths — a larger change with no benefit.

Verify during implementation that the wildcard coexists with the nested `/api/...` routes (axum/matchit prefers static segments over wildcards) and that method handling for unknown paths (404 vs 405) is acceptable.

### Test that proves it

Rewrite `tests/full_backend.rs::public_endpoints_spa_fallback_and_api_404` (`:442-458`) so that: (a) unauthenticated `GET /api/some/unknown/path` returns **401** `{"error":"Authentication required"}`; (b) the same request with a session from `seed_user` (`:157-164`) still returns **404** with `{"error":"not_found"}`; (c) unauthenticated `GET /some/unknown/path` is unchanged. This one test proves both the layer application and the preserved contract.

### Blast radius

Only unmatched `/api/*` requests. All 12 nested protected route groups (`mod.rs:75-86`) and all public setup/auth routes (`:67-69`) keep their current matching and layers. `serve.rs`, `errors.rs`, and every handler are unchanged. Rate-limit accounting now also applies to unknown API paths.

### Risk of the fix

Low. Unauthenticated API probes change from 404 to 401, which is the intended consistent behaviour, but any client that relies on 404 for API discovery will see 401. A wildcard route could in principle alter 405 handling for wrong methods on unknown paths; the full HTTP suite must be run to confirm no existing route is shadowed. No response body for a *valid* endpoint changes.
