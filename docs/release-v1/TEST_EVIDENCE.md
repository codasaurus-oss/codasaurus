# Real-backend end-to-end testing: feasibility and design

Date: 2026-11-29. Branch: `hardening/2026-11-29`. Backend HEAD: `a543c13`. Frontend submodule: `1323909e`.

This document answers whether real-backend end-to-end testing is achievable in this repository and designs the smallest useful addition. It is read-only analysis; no `src/`, `tests/`, or `codasaurus-frontend/` code was changed.

## Auth verdict

**Possible, with no real IdP required for local password auth.** There is no test-only login bypass, and none is needed.

The local password path is active unless provider-managed auth is both selected and actually configured:

- `src/api/auth.rs:22-33` defines the gate:
  - `zitadel_managed()` is true only when `CODASAURUS_AUTH_MODE` is `zitadel` (case-insensitive).
  - `provider_managed()` is `zitadel_managed() && crate::oidc::OidcConfig::enabled()`. The comment states the intent: "keeps a fresh/local install recoverable when the optional ZITADEL mode is selected before its client credentials exist."
- `src/api/auth.rs:214-265` `POST /api/auth/login` rejects only when `provider_managed()` is true (`ApiError::gone("Local password sign-in is disabled; use the configured ZITADEL sign-in")`, line 222-224). Otherwise it rate-limits, verifies password via `db::users::verify_password`, creates a DB session via `db::sessions::create_session`, audits the login, sets the `codasaurus_session` cookie, and returns the user.
- `src/oidc.rs:48-80` makes OIDC "enabled" only when issuer and client id are present (`OIDC_ISSUER`/`ZITADEL_ISSUER` and `OIDC_CLIENT_ID`/`ZITADEL_CLIENT_ID`). Missing credentials mean `OidcConfig::from_env()` returns `None` and `enabled()` is false.
- `src/api/auth.rs:110-152` cookie security is compatible with local HTTP E2E: `cookie_should_be_secure()` returns false when `CODASAURUS_INSECURE_COOKIES=1`/true, or when `PUBLIC_URL` does not start with `https://` (line 127-131); it defaults secure otherwise. For local Playwright over `http://127.0.0.1:*`, set `PUBLIC_URL=http://127.0.0.1:<port>` or `CODASAURUS_INSECURE_COOKIES=1` so the browser keeps the cookie.
- `src/api/auth.rs:438-553` invite acceptance is also a real local-auth path when the invite does not require OIDC (`invite_requires_oidc` returns true only for non-default orgs or provider_managed, line 433-435). It validates password policy, creates/verifies the local account, accepts the invite, creates a session, sets cookie.

**No test-only auth bypass exists.** I searched `src` for test/dev auth bypass patterns and found none. The existing integration harness authenticates by seeding a user and creating a session directly in the DB (`tests/full_backend.rs:158-176` `seed_user`/`seed_operator` use `db::users::create_user`/`create_bootstrap_owner` and `db::sessions::create_session`), then passing `Cookie: codasaurus_session=<token>` (`tests/full_backend.rs:73-96`). That is appropriate for Rust integration tests; browser E2E should prefer the real login or invite flow so it exercises the auth path.

**Bootstrap/operator caveat for a fresh database:** `src/serve.rs:123-137` refuses to start when no owner exists and `CODASAURUS_BOOTSTRAP_SECRET` is shorter than 16 chars; with a valid secret it arms the bootstrap secret in Redis. For E2E, either pre-seed an owner in the DB before starting the server, or provide a valid `CODASAURUS_BOOTSTRAP_SECRET` and use the bootstrap/setup path. Pre-seeding is simpler and does not weaken production auth.

## Current test reality

### Layer 1: Rust unit/integration tests (real DB/Redis, no browser)

- `cargo test --locked` is the CI gate (`.github/workflows/ci.yml:35-80`). It runs with Postgres (`pgvector/pgvector:0.8.7-pg19-trixie`) and Redis services, `CODASAURUS_TEST_DATABASE_URL` and `REDIS_URL` set. CI also runs fmt, clippy, audit, cargo-deny, build, Docker build.
- `tests/full_backend.rs:1-6` describes itself as "End-to-end HTTP harness: every backend route against real Postgres + Redis". It builds the real router with `codasaurus::serve::build_router(pool, redis, Some(test_bot_config())).layer(MockConnectInfo(...))` (`tests/full_backend.rs:64-71`), seeds data directly in DB, and issues HTTP requests through the router via `tower::ServiceExt::oneshot`. It covers auth, setup, repos, reviews, triage, webhooks, orgs, settings, RBAC, pagination, malformed input, metrics, branding, SPA/API 404 behavior (`tests/full_backend.rs` is 3166 lines; sampled through the file shows broad route coverage).
- `tests/production_hardening.rs:1-6` covers auth/OIDC identity linking, session behavior, config overlay, webhook dedup, review state SHA claims, SSRF, RBAC, invite acceptance, owner invariants, policy revision, SQL error redaction, and existence-leak checks. It uses `api::build_router(...)` directly (line 112-119) for many auth/RBAC tests and a real DB pool.
- DB tests refuse to use `DATABASE_URL` and require a dedicated `CODASAURUS_TEST_DATABASE_URL` (`tests/common/mod.rs:1-29`).

**Proven by this layer:** route contracts, RBAC, DB invariants, webhook signature/dedup logic, session/auth semantics, many security edge cases. **Not proven:** browser rendering, JS client behavior, cookie handling in a browser, real SPA routing, CSS/layout, frontend-backend field-shape agreement as experienced by the UI.

### Layer 2: Frontend unit tests (Vitest/jsdom, mocked fetch)

- `codasaurus-frontend/package.json:10` runs `vitest run`. CI dashboard job runs lint, `npm test`, build (`.github/workflows/ci.yml:193-220`), Node 26, `npm ci`.
- `codasaurus-frontend/src/tests/setup.ts:1-13` installs jsdom test shims (ResizeObserver, scrollIntoView, getAnimations).
- `codasaurus-frontend/src/tests/api.test.ts:1-163` unit-tests the API client: schema parsing, credentials/content-type, timeout, 401 handler/cache clear/redirect, 429 Retry-After, summary JSON parsing. It stubs `globalThis.fetch`.

**Proven:** client utility behavior in isolation. **Not proven:** real backend responses, real browser navigation/cookies, end-user flows.

### Layer 3: Frontend Playwright E2E (mocked API, no backend)

- `codasaurus-frontend/playwright.config.ts:1-24`: `testDir: "./src/tests/e2e"`, `baseURL: http://127.0.0.1:4173`, Chromium only, trace on first retry, CI retries 1. `webServer` runs `npm run build && npm run preview -- --host 127.0.0.1 --port 4173 --strictPort`, `timeout: 120_000`, `reuseExistingServer: !process.env.CI`. No backend process is started.
- `codasaurus-frontend/src/tests/e2e/critical.spec.ts:1-482` is the only e2e spec. It defines a `mockApi` helper (lines 86-102) that intercepts `**/api/**` and fulfills with stubbed JSON/status/headers; unhandled API paths return `404 {error:"not_found"}`. It also stubs `**/health`. Every test uses this mock.
- The 8 tests cover: sign-in stores session cookie and opens dashboard / setup recovery (parameterized, lines 108-156); org switching refreshes navigation (158-192); OIDC invite sends member to provider sign-in (194-211); invite acceptance signs in and opens dashboard (213-262); setup wizard completes (264-303); reviews render data and empty state (305-340); theme persists across reload (342-373); first-review guidance handoff (375-412); triage filters and GitHub PR status dialog/reviewer request (414-482).

**Proven:** UI rendering, routing, component behavior, and that the frontend can consume the *mocked* shapes the test author wrote. **Not proven:** that any real backend endpoint exists at those paths, returns those fields/status codes, sets cookies the browser accepts, enforces RBAC, or agrees with the frontend contracts. If the backend were deleted entirely, this suite would still pass because it never contacts a backend; the webServer only serves the built frontend preview.

### Layer 4: Real-backend browser E2E

**None.** No Playwright config, test, or CI job runs the browser against a live Codasaurus backend.

## Seeding: what a meaningful screen needs

The DB schema is embedded in `migrations/` and applied by SQLx (`src/db/migrations.rs:1-18`, `FILE_MIGRATOR = sqlx::migrate!("./migrations")`). Default organization is created by migration `0033_organization_foundation.sql:6-11` as UUID `00000000-0000-4000-8000-000000000001` (`src/db/mod.rs:25`).

Key seeding facts, with evidence:

| Need | How | Evidence |
|---|---|---|
| User with local password | `db::users::create_user(pool, email, password, role)` or `create_bootstrap_owner` | `src/db/users.rs:52-82`; owner variant sets `is_bootstrap` and owner role. |
| Default-org membership | Automatic on user insert via trigger `users_sync_dashboard_membership` | `migrations/0034_dashboard_membership_sessions.sql:10-35` inserts into `organization_memberships` on user INSERT/role/capability UPDATE. |
| Session for API/Rust harness | `db::sessions::create_session(pool, email)` returns raw token; only SHA-256 stored; requires membership row | `src/db/sessions.rs:24-109`; joins `organization_memberships` and fails `RowNotFound` if missing. |
| Browser-authenticated session | Prefer real `POST /api/auth/login` with seeded user; cookie is `codasaurus_session` | `src/api/auth.rs:214-265`, cookie name line 20. |
| Repository | `db::repos::create_repo(pool, &RepoCreate{...})` | `src/db/repos.rs:74-99` (inserts repo; install status joined from `github_installations` in reads). `tests/full_backend.rs:175-190` seeds a repo. |
| Review | `db::reviews::create_review(pool, &ReviewCreate{...})` | `src/db/reviews.rs`/`src/db/models.rs:39-60`; `tests/full_backend.rs:192-207` seeds a review. |
| Finding for review detail | Insert into `findings` or use review/finding helpers | `tests/full_backend.rs:1522-1531` inserts a finding row directly for review-detail assertions. |
| Invite | `db::invites::create_invite(...)` | `tests/full_backend.rs:1119-1125`, `tests/production_hardening.rs:47-57`. |
| Organization | `POST /api/organizations` (authenticated) or DB helpers | `tests/full_backend.rs:1475-1496` creates and switches org via API. |

For a realistic UI screen, minimum seed is: one owner user + session/login, one repo, one review (optionally findings). The `tests/full_backend.rs` helpers already model this shape; they can be extracted into a shared test-support module or reimplemented in a thin E2E seed binary/fixture.

## Driving the backend: reusable seams

1. **Rust integration harness as seed/act reference.** `tests/full_backend.rs` already proves the HTTP contract against the real router and DB. Its helper pattern is the right seam: build app, seed DB rows, make HTTP requests. For browser E2E, keep Rust/DB as seed + optional assertion side, let Playwright assert UI. Do not duplicate business logic in Playwright fixtures.
2. **`codasaurus::serve::build_router(pool, redis, Some(bot_config))`** is the reusable in-process router (`src/serve.rs:159-300`, `tests/full_backend.rs:64-71`). It wires auth, protected routes, webhook, health, branding, SPA fallback, security headers, body limit, request timeout, and starts the review queue worker (`src/serve.rs:193-197`).
3. **`serve()` is the full process entry** (`src/serve.rs:43-157`): connects DB, syncs env/DB config, resolves bot config, applies offline mode, connects Redis, arms bootstrap secret when no owner exists, binds listener, graceful shutdown. Use this for process-level E2E that wants startup behavior; use `build_router` for in-process harnesses.
4. **DB module helpers are stable seams** for seeding: `db::users`, `db::sessions`, `db::repos`, `db::reviews`, `db::invites`, `db::config`, `db::organizations` (`src/db/mod.rs` module list). Rust integration tests already use them directly.
5. **Playwright seam.** Current config always builds/previews frontend with no backend (`codasaurus-frontend/playwright.config.ts:17-23`). A real-backend suite should be a separate Playwright config/project (e.g. `playwright.real.config.ts`) that points `baseURL` at a running Codasaurus server and does not mock `**/api/**`. Keep mocked `critical.spec.ts` intact.

## Webhook realism without GitHub

**Partially possible, with clear limits.**

- Signature check is HMAC-SHA256 over raw body with `X-Hub-Signature-256: sha256=<hex>`, constant-time compare, and empty secret fails closed (`src/bot/verify.rs:7-24`). `handle_webhook` reads `x-hub-signature-256`, verifies it, requires `x-github-delivery`, acknowledges `ping`, parses JSON payload (`src/bot/mod.rs:491-543`).
- A local test can set the webhook secret in bot config and send a correctly signed payload. `tests/full_backend.rs:53-62` constructs a `BotConfig` with `webhook_secret = TEST_WEBHOOK_SECRET`; `tests/full_backend.rs:335-384` signs payloads with HMAC-SHA256 and exercises bad signature, missing delivery, and ping through the real app.
- Pull request deliveries go through `ingest_review_delivery` (`src/bot/mod.rs:944+`): validates repo/pr/head sha, resolves/stores repo connection state, checks installation identity, and enqueues durable review jobs via `src/bot/queue.rs` (`enqueue_delivery`/`persist_job`, lines 109-193). The queue is real Postgres-backed work.
- **Limit:** producing an actual completed review usually requires GitHub API access (fetch PR files/diff, post comments/checks, installation token exchange). `src/serve.rs:193-197` starts the review worker in `build_router`; with fake GitHub credentials and no network, jobs will fail/retry rather than produce a realistic reviewed PR. Therefore webhook realism is feasible for ingestion, dedupe, signature, queueing, and DB state transitions that do not call GitHub; it is not feasible for full review completion without a GitHub API fake/stub boundary.

## What is proven today, per layer

| Layer | Proven | Not proven |
|---|---:|---|
| Rust unit tests | Pure logic, parsers, guards, small components as covered by `cargo test` | Browser, real HTTP stack composition in browser, frontend contract |
| Rust integration (real Postgres+Redis, router/oneshot) | Route behavior, auth/RBAC, DB invariants, webhook signature/dedup/ingestion edges, serialization, security hardening, many error paths | Real browser, JS client, cookie behavior in browser, SPA assets, visual/accessibility behavior, frontend field wiring |
| Frontend Vitest (jsdom) | API client helpers, schema/error handling, component behavior as unit-tested | Real backend, real network, browser navigation/cookies |
| Frontend Playwright mocked | UI flows against stubbed API responses; routing; cookie/localStorage UI effects in browser | Any real backend contract; any real auth/DB/RBAC; any end-to-end correctness |
| Real-backend browser E2E | Nothing | Everything this layer would cover |

Blunt statement: today there is **no proof** that the shipped frontend and shipped backend work together in a browser against real state. The mocked Playwright suite is useful fast feedback, but it is contract theater unless paired with real-backend coverage.

## Smallest real-backend E2E design

Add a second Playwright suite, do not replace the mocked one. Keep it small, deterministic, and DB-seeded. Run against a real Codasaurus server (Rust backend + built frontend) with Postgres and Redis; no real GitHub App, no real ZITADEL.

### Five critical journeys (ranked by user impact)

1. **Local sign-in opens an authenticated dashboard (P0).**
   - Seed: insert owner user in DB (`db::users::create_user`/`create_bootstrap_owner` equivalent) with known password; ensure default-org membership exists (triggered by user insert, migration 0034). DB otherwise empty of reviews.
   - Action: open `/#/login`, fill email/password, submit.
   - Assertion: browser navigates to `/#/app/dashboard`; `codasaurus_session` cookie exists; `/api/auth/me` response through UI shows authenticated user; dashboard renders without auth error. This proves real cookie, real login endpoint, real session, real SPA routing.

2. **Setup wizard creates first owner on a fresh instance (P0).**
   - Seed: empty DB (migrations applied), no users, `CODASAURUS_BOOTSTRAP_SECRET` set to >=16 chars, server started so bootstrap is armed (or test harness arms it). Public URL is http localhost.
   - Action: visit `/#/setup`, complete owner/setup-admin step with email, password, bootstrap secret as required by UI/API.
   - Assertion: setup status advances; owner row exists; subsequent login works; dashboard/settings reachable. This proves the first-run path that every new deployment depends on.

3. **Seeded repo + review renders in reviews list and detail (P0).**
   - Seed: authenticated owner session or login; one repo via DB insert/API; one completed/passed review with at least one finding via DB insert.
   - Action: navigate to Reviews, open the review.
   - Assertion: review row shows PR number/title/repo/status from real API; detail page renders finding/message/severity; no "not found"/schema error. This proves the core read path and frontend-backend response shape.

4. **Invite acceptance creates a real local session (P1).**
   - Seed: owner user; create invite through real API (`POST /api/users/invites`) or DB helper; capture raw invite token.
   - Action: open `/#/invite/<token>`, set password, accept.
   - Assertion: redirected/authenticated to app; session cookie set; invited user can load authenticated page; invite cannot be reused as appropriate. This proves invite token flow, password policy, session issuance.

5. **Repository settings/read path reflects real RBAC and persistence (P1).**
   - Seed: owner and viewer users; one repo. Login as owner, change a repo setting (e.g. active/config) through UI; login as viewer.
   - Assertion: owner change persists after reload and is visible via API/DB; viewer can read but cannot mutate (UI hides or action fails cleanly). This proves settings wiring, RBAC, and real persistence.

**Deferred/not first wave:** real GitHub sync, real review execution, OIDC/ZITADEL login (needs IdP), webhook-to-completed-review (needs GitHub API fake), MCP/external provider flows.

## Exact commands, env vars, and services

### Services

- PostgreSQL 16+ with pgvector image as CI uses: `pgvector/pgvector:0.8.7-pg19-trixie` (or compatible).
- Redis 7.
- No ZITADEL, no GitHub, no LiteLLM required for the 5 journeys above.

### Environment (local E2E)

```bash
# Services (from repo root)
docker compose up -d postgres redis

# Backend
export DATABASE_URL='postgres://codasaurus:codasaurus@127.0.0.1:5432/codasaurus_e2e'
export CODASAURUS_TEST_DATABASE_URL='postgres://codasaurus:codasaurus@127.0.0.1:5432/codasaurus_e2e' # for Rust seed/helper tests only; never equal to a live DATABASE_URL
export REDIS_URL='redis://127.0.0.1:6379'
export PUBLIC_URL='http://127.0.0.1:3000'
export CODASAURUS_INSECURE_COOKIES=1
export CODASAURUS_BOOTSTRAP_SECRET='e2e-bootstrap-secret-at-least-16'
# Optional: isolate data dir
export CODASAURUS_DATA_DIR="$(mktemp -d /tmp/codasaurus-e2e.XXXXXX)"
```

Notes:
- `PUBLIC_URL` is http, so `cookie_should_be_secure()` allows non-Secure cookies (`src/api/auth.rs:127-131`). `CODASAURUS_INSECURE_COOKIES=1` also forces it off (line 121-125).
- `CODASAURUS_BOOTSTRAP_SECRET` must be >=16 chars when no owner exists (`src/serve.rs:125-129`).
- DB tests must use `CODASAURUS_TEST_DATABASE_URL` and it must not equal `DATABASE_URL` (`tests/common/mod.rs:1-17`).

### Build and run

```bash
# From repo root
git submodule update --init --recursive
cd codasaurus-frontend && npm ci && npm run build && cd ..
cargo build --locked

# Start backend (serves API + built SPA from codasaurus-frontend/dist)
CODASAURUS_BOOTSTRAP_SECRET='e2e-bootstrap-secret-at-least-16' \
PUBLIC_URL='http://127.0.0.1:3000' \
CODASAURUS_INSECURE_COOKIES=1 \
DATABASE_URL='postgres://codasaurus:codasaurus@127.0.0.1:5432/codasaurus_e2e' \
REDIS_URL='redis://127.0.0.1:6379' \
./target/debug/codasaurus serve --host 127.0.0.1 --port 3000
```

`src/serve.rs:239-272` serves `codasaurus-frontend/dist` if present and falls back SPA routes to `index.html`, while preserving `/api` 404 JSON. This makes a single-process E2E target possible.

### Seed strategy

Preferred: a small Rust helper binary/test-fixture or SQL seed script invoked before Playwright, using existing DB helpers/patterns from `tests/full_backend.rs:158-207`. It should create deterministic users/repos/reviews and print any needed IDs/tokens to stdout or a JSON fixture file. Avoid seeding by clicking through every prerequisite in the browser except where the journey itself is the point.

### Playwright real-backend config

Create a separate config, e.g. `codasaurus-frontend/playwright.real.config.ts`:

```ts
import { defineConfig, devices } from "@playwright/test";
export default defineConfig({
  testDir: "./src/tests/e2e-real",
  use: { baseURL: "http://127.0.0.1:3000", trace: "on-first-retry" },
  webServer: {
    command: "cd .. && ./target/debug/codasaurus serve --host 127.0.0.1 --port 3000",
    url: "http://127.0.0.1:3000/health/ready",
    reuseExistingServer: !process.env.CI,
    timeout: 120_000,
  },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"] } }],
});
```

Do not copy `mockApi` from `critical.spec.ts`. Every request should hit the real backend. The only acceptable route interception is for external third-party assets if any appear; there should be none for `/api/**`.

### CI shape (addition, not replacement)

Add a new job, e.g. `dashboard-e2e-real`:

- services: postgres + redis (same as Rust `test` job).
- steps: checkout submodules; setup Rust; setup Node 22/26 matching repo policy; `npm ci`; `npm run build` in frontend; `cargo build --locked`; apply migrations/start server or let Playwright webServer start it; run seed; `npx playwright install --with-deps chromium`; run `npm run test:e2e:real`.
- env: `DATABASE_URL`, `REDIS_URL`, `PUBLIC_URL=http://127.0.0.1:3000`, `CODASAURUS_INSECURE_COOKIES=1`, `CODASAURUS_BOOTSTRAP_SECRET`.

Keep existing `dashboard` job and existing mocked e2e as-is.

## What remains impossible or impractical in CI

- **Real GitHub App review execution.** Completing a review requires GitHub installation tokens/API calls and repo/PR data. Without a GitHub fake or recorded cassette boundary, CI cannot prove "PR opened -> Codasaurus reviewed it -> comment posted". Webhook ingestion/signature/queueing is testable; full review is not.
- **Real ZITADEL/OIDC login.** The code supports OIDC (`src/oidc.rs`, `src/api/auth.rs:310-431`), but a real IdP needs deployment/config/secrets and is brittle in CI. Local password login covers the auth path; OIDC should be covered by Rust tests and a dedicated optional integration environment, not the default CI E2E.
- **External LLM/provider behavior.** LLM calls go through LiteLLM/providers; CI should keep these mocked or disabled. Offline/disabled modes are already part of config/runtime.
- **Visual pixel-perfect cross-browser coverage.** Start with Chromium only, as current Playwright config does.
- **Production TLS/cookie Secure behavior over HTTPS.** Local E2E uses HTTP with insecure cookies; HTTPS cookie behavior needs a separate staging/prod smoke.
- **Kubernetes/Compose deployment topology.** This design proves app correctness, not ingress/proxy/TLS/secret-manager wiring.

## Minimum work to close the gap

1. **Add a real-backend Playwright config + test dir** (`playwright.real.config.ts`, `src/tests/e2e-real/`) that does not mock `/api/**`; keep `critical.spec.ts` unchanged.
2. **Add a deterministic DB seed helper** (Rust test-support binary or script using `db::*` helpers) for owner/repo/review/invite fixtures. Reuse patterns from `tests/full_backend.rs:158-207`.
3. **Add a CI job** with Postgres+Redis that builds frontend+backend, seeds DB, starts server, runs the 5 journeys on Chromium.
4. **Document local run commands** in `CONTRIBUTING.md` or `docs/` once implemented (this report is the design; implementation should update docs).
5. **Optional but valuable:** add a GitHub API fake boundary for webhook->review completion later. Do not block the first real-backend E2E wave on it.

## Rules check

- Mocked tests are not replaced; real-backend E2E is additive.
- No fake session is proposed as a substitute for the real auth path. DB seeding is allowed for prerequisites; journeys that claim to test auth use login/invite/setup flows.
- Every claim above cites file:line evidence.

## Final gate

Date: 2026-11-30. Branch: `hardening/2026-11-29`. Base: `9703a30344130bb69c463b4ccbbf7f6bee069526`; dependency fix: `d0a6b616b02a9398a1a4f832d79ff0e0f5ba8840`.

This gate verifies the release blocker `RUSTSEC-2026-0620` (Scalar Multiplication Arithmetic Bug in the AVX-512 backend of `curve25519-dalek` 5.0.0). The fix is a lockfile-only bump to patched `curve25519-dalek` 5.1.0: `ed25519-dalek` 3.0.0 already accepts 5.1.x, so no `Cargo.toml` or source change was needed. No RUSTSEC ignore was added and `.github/workflows/ci.yml` was not touched. The resolver also retargeted `tempfile` 3.27.0's `getrandom` dependency edge from 0.4.3 to 0.3.4; no crate version other than `curve25519-dalek` changed, and all three `getrandom` versions remain in the lockfile.

Environment: fresh disposable database `codasaurus_finalgate_rustsec0620` on `127.0.0.1:55432` (password from ignored `.env`, not recorded here), `REDIS_URL=redis://127.0.0.1:6379`. Node v26.13.1, npm 11.20.0, cargo 1.90.0, cargo-audit 0.23.0.

| Command | Exit code | Key output | Result |
| --- | ---: | --- | --- |
| `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` | 0 | 1589 advisories loaded, 410 crate dependencies scanned; only `warning: 1 allowed warning found` — chrono 0.4.45 unmaintained (RUSTSEC-2026-0543). RUSTSEC-2026-0620 absent. | PASS |
| `cargo fmt --check` | 0 | No output. | PASS |
| `cargo check --all-targets --locked` | 0 | `Finished dev profile ... in 27.65s`, compiling `curve25519-dalek v5.1.0`. | PASS |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | `Finished dev profile ... in 41.23s`, no warnings. | PASS |
| `cargo test --locked` | 0 | 12 `test result:` lines, 554 tests passed, 0 failed (all lines below). | PASS |
| `cargo build --release --locked` | 0 | `Finished release profile [optimized] ... in 4m 51s`. | PASS |
| `npm test` (in `codasaurus-frontend`) | 0 | Vitest v5.1.1: `Test Files 15 passed (15)`, `Tests 155 passed (155)`. | PASS |
| `npm run build` (in `codasaurus-frontend`) | 0 | `built in 787ms`. | PASS |
| `cargo-deny check licenses bans sources` | 127 | `zsh:1: command not found: cargo-deny`; `command -v cargo-deny` empty. CI installs it via `taiki-e/install-action`; it is not installed on this host. | BLOCKED |

Full `cargo test --locked` results:

```
test result: ok. 445 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.06s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.15s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 33 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 50.85s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.16s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.33s
test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.72s
test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.24s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.84s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

Crypto verification: the JWT signing path exercised by the crypto dependency is `github_jwt::tests::creates_a_signed_jwt_with_a_valid_key` (`src/github_jwt.rs:71-83`), which generates an RSA key at test time, calls `create_app_jwt`, and asserts a three-part JWT. It ran in the full suite as `test github_jwt::tests::creates_a_signed_jwt_with_a_valid_key ... ok`. Negative cases `rejects_invalid_pem` and `rejects_placeholder_pem` also ran green in the same lib target.

Only gate not executable here is `cargo-deny`: the binary is absent, so licenses/bans/sources policy was not checked locally. This is a tooling gap, not a policy violation; CI installs `cargo-deny` in its own job.

## Real-backend browser E2E: live proof and full gate

Date: 2026-11-30. Backend parent HEAD `cb1b7b5`; frontend submodule pin `937c91f`. This section supersedes the "Layer 4: Real-backend browser E2E — **None**" claim at :52-54 and the design-only config sketch at :190-207. Those paragraphs are historical and are not edited here.

### What exists

- Spec: `codasaurus-frontend/src/tests/e2e-real/critical-journey.real.spec.ts` — two tests, at `:16` (owner sign-in) and `:59` (wrong-password negative control).
- Config: `codasaurus-frontend/playwright.real.config.ts` — one chromium project, starts the real backend via `webServer`, never mocks `**/api/**`.
- Commands, env and scope limits: `codasaurus-frontend/docs/E2E.md:52-72`.
- **Not wired into CI.** `.github/workflows/ci.yml` contains no job, step or script that invokes `playwright.real.config.ts`; the suite runs only when invoked by hand as in `E2E.md`.

### Assertions proven

1. **Owner sign-in (positive).** The browser reaches `/#/login`, submits the seeded owner credentials, and a real `POST /api/auth/login` returns 200. The `codasaurus_session` cookie is present, the dashboard renders, and `GET /api/auth/me` reports `authenticated=true` with the seeded owner email.
2. **Wrong password (negative control).** The wrong-password login returns 401, the UI shows `Sign-in failed`, the URL stays at `/#/login`, and the test asserts **no** `codasaurus_session` cookie is set — so a green run cannot come from a permissive cookie or a stubbed 200.

### Live run (server up)

Environment: fresh disposable database on `127.0.0.1:55432` (`codasaurus_e2e_real_1796006107`, password from the ignored `.env`, not recorded), Redis at `127.0.0.1:6379`, backend built with `cargo build --locked`, SPA built with `npm run build`. The database was dropped after both runs; parent and submodule were clean.

- Command: `npx playwright test --config playwright.real.config.ts` (from `codasaurus-frontend`).
- Result: exit **0**, `Running 2 tests using 1 worker`, `2 passed (7.3s)`; test 1 `2.4s`, test 2 `613ms`.
- Real traffic is counted, not mocked. Verbatim:

```
REAL_HTTP_CALLS count=36
```

  The 36 lines comprise 24 JS/CSS/woff2 assets, `/codasaurus-logo.svg`, `GET /` and `GET /theme-init.js`, `GET /api/auth/me` twice, `GET /api/auth/oidc/status`, `POST /api/auth/login`, and authenticated UI reads `GET /api/setup/status`, `GET /api/organizations`, `GET /api/stats`, `GET /health`, `GET /api/repos`. Both logins-the-real-endpoint and the authenticated reads are observable server-side.

### Server-down control (proves it is not mocked)

Command:

```bash
SKIP_E2E_WEBSERVER=1 E2E_BASE_URL=http://127.0.0.1:3199 npx playwright test --config playwright.real.config.ts
```

Result: exit **1**, `2 failed`; both tests report

```
Error: page.goto: net::ERR_CONNECTION_REFUSED at http://127.0.0.1:3199/#/login
```

and the log contains **no** `REAL_HTTP_CALLS` lines. A suite that still mocked `**/api/**` would pass here; this one cannot reach a page at all.

### Full gate on the integrated tree at `cb1b7b5`

Nine commands, all exit 0:

| Command | Exit | Key output |
| --- | ---: | --- |
| `cargo fmt --check` | 0 | No output. |
| `cargo check --all-targets --locked` | 0 | `Finished dev profile ... in 13.93s`. No `CODASAURUS_SKIP_FRONTEND_BUILD`, so `build.rs` built the SPA for real; its build-script output at `target/debug/build/codasaurus-*/output` logged `✓ 3442 modules transformed`. |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | `Finished dev profile ... in 14.69s`, no warnings. |
| `cargo test --locked` | 0 | 12 `test result:` lines, 554 passed, 0 failed, 0 ignored (below). |
| `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` | 0 | 1590 advisories loaded; `warning: 1 allowed warning found` — chrono 0.4.45 unmaintained (`RUSTSEC-2026-0543`). Non-failing. |
| `cargo build --release --locked` | 0 | `Finished release profile [optimized] target(s) in 2m 33s`. |
| `npm test` (frontend) | 0 | `Test Files 15 passed (15)`, `Tests 155 passed (155)`. |
| `npm run build` (frontend) | 0 | `✓ 3442 modules transformed.`, `✓ built in 474ms`. |
| `npm run lint` (frontend) | 0 | Warnings only (react `only-export-components`, `set-state-in-effect`), no errors. |

`cargo test --locked` per target:

```
src/lib.rs                         test result: ok. 445 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.15s
src/main.rs                        test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tests/detectors_integration.rs     test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.45s
tests/docs_links.rs                test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tests/full_backend.rs              test result: ok. 33 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 31.09s
tests/golden_detectors.rs          test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s
tests/organization_migration.rs    test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.45s
tests/postgres_smoke.rs            test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.78s
tests/production_hardening.rs      test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.73s
tests/redis_state.rs               test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
tests/user_journey_qa.rs           test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.76s
Doc-tests codasaurus               test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

Caveat: `cargo-audit` fetches the advisory database over the network (`Fetching advisory database from https://github.com/RustSec/advisory-db.git`), so the audit verdict is time-of-check — a new advisory after this run is not covered. `cargo-deny` remains BLOCKED on this host (binary absent), as recorded above. Raw logs: `/private/var/folders/g9/0vx7hgvx6j14dnsbyk32dy2w0000gn/T/opencode/ci-gate-cb1b7b5` (gate) and `e2e_run1_live.log` / `e2e_run2_serverdown.log` (E2E).

### PROPOSED CI wiring

PROPOSED — NOT APPLIED; `.github/workflows/ci.yml` was deliberately not edited. No such job exists today. Action versions and the Postgres image must be matched to the existing `test` job in `ci.yml` when this is applied. The service password below is a throwaway value for a disposable CI container, not a credential from `.env`.

```yaml
dashboard-e2e-real:
  runs-on: ubuntu-latest
  services:
    postgres:
      image: postgres:19  # match the image used by the existing CI test job
      env:
        POSTGRES_USER: codasaurus
        POSTGRES_PASSWORD: ci-only
        POSTGRES_DB: codasaurus_e2e_real
      ports: ["55432:5432"]
      options: >-
        --health-cmd pg_isready --health-interval 10s --health-timeout 5s --health-retries 5
    redis:
      image: redis:7
      ports: ["6379:6379"]
      options: >-
        --health-cmd "redis-cli ping" --health-interval 10s --health-timeout 5s --health-retries 5
  steps:
    - uses: actions/checkout@v4
      with:
        submodules: recursive
    - uses: actions/setup-node@v4
      with:
        node-version: 22
    - uses: dtolnay/rust-toolchain@stable
    - run: cargo build --locked
    - run: npm ci && npm run build
      working-directory: codasaurus-frontend
    - run: npx playwright install --with-deps chromium
      working-directory: codasaurus-frontend
    - run: npx playwright test --config playwright.real.config.ts
      working-directory: codasaurus-frontend
      env:
        DATABASE_URL: postgres://codasaurus:ci-only@127.0.0.1:55432/codasaurus_e2e_real
        REDIS_URL: redis://127.0.0.1:6379
```

A fresh database per run is what makes the seed deterministic; the job must not point `DATABASE_URL` at a shared instance.

## Final gate at `7293b13` (2026-11-30)

Backend HEAD `7293b1313dc12815026fb82b31125fe67fcb7755`, frontend submodule pin `b713aec`, branch
`hardening/2026-11-29`. Fresh disposable database `codasaurus_finalgate_20261130` for the Rust
suite and a second fresh database `codasaurus_e2e_final_20261130` for E2E, both on
`127.0.0.1:55432` with the password from the ignored `.env`; Redis `redis://127.0.0.1:6379`.
`DATABASE_URL` was deliberately **unset** for `cargo test` so `tests/common/mod.rs:1-15` could not
trip the dedicated-DB assertion. Raw logs:
`/private/var/folders/g9/0vx7hgvx6j14dnsbyk32dy2w0000gn/T/opencode/finalgate-7293b13/`.

### Gate table (exact commands as run)

| Command | Exit | Key output |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | No output |
| `cargo sort --check` | 0 | `Checking codasaurus...` |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.79s``; no warnings |
| `cargo check --all-targets --locked` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.22s`` |
| `cargo test --locked` | 0 | 13 `test result:` lines, **581 passed**, 0 failed, 0 ignored (all lines below) |
| `cargo machete` | 0 | `cargo-machete didn't find any unused dependencies in this directory. Good job!` |
| `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` | 0 | `Loaded 1590 security advisories`, `Scanning Cargo.lock for vulnerabilities (410 crate dependencies)`, `error: couldn't check if the package is yanked: registry: request could not be completed in the allotted timeframe`, `warning: 1 allowed warning found` (chrono 0.4.45, RUSTSEC-2026-0543). Exit still 0. |
| `cargo build --release --locked` | 0 | ``Finished `release` profile [optimized] target(s) in 2m 47s`` |
| `cargo build --locked` (debug binary for E2E) | 0 | ``Finished `dev` profile ... in 20.30s`` |
| `npm run lint` (in `codasaurus-frontend`) | 0 | Warnings only, no errors |
| `npm test` (in `codasaurus-frontend`) | 0 | `Test Files 15 passed (15)`, `Tests 155 passed (155)`, `Duration 6.59s` |
| `npm run build` (in `codasaurus-frontend`) | 0 | `✓ built in 488ms` |
| `npx playwright test --config playwright.real.config.ts` | 0 | `Running 3 tests using 2 workers`, `3 passed (7.5s)`, `REAL_HTTP_CALLS count=36` |
| `SKIP_E2E_WEBSERVER=1 E2E_BASE_URL=http://127.0.0.1:3199 npx playwright test --config playwright.real.config.ts` | 1 (expected) | `3 failed`, every failure `net::ERR_CONNECTION_REFUSED`, no `REAL_HTTP_CALLS` lines |
| `cargo-deny check licenses bans sources` | NOT RUN | `cargo-deny: error: no such command: deny` — binary absent locally; CI installs it |

`npm run lint` warnings (no errors): react `only-export-components` and `set-state-in-effect`
across UI files; `react(purity)` `Math.random` at `src/routes/mcp.tsx:407`; `eslint(no-unused-vars)`
unused `baseURL` at `src/tests/e2e-real/workspace-lifecycle.real.spec.ts:5`.

### Every `cargo test --locked` result line (run 1)

```
     Running unittests src/lib.rs (target/debug/deps/codasaurus-2c0c6565b657d6a6)
test result: ok. 461 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.62s
     Running unittests src/main.rs (target/debug/deps/codasaurus-99d325bbf25f6f05)
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running tests/cross_tenant_isolation.rs (target/debug/deps/cross_tenant_isolation-0003638360235a0a)
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.61s
     Running tests/detectors_integration.rs (target/debug/deps/detectors_integration-83c5eec01075a0cf)
test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.52s
     Running tests/docs_links.rs (target/debug/deps/docs_links-56f9b2513e21f686)
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running tests/full_backend.rs (target/debug/deps/full_backend-4bada8b4650eb531)
test result: ok. 34 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 30.85s
     Running tests/golden_detectors.rs (target/debug/deps/golden_detectors-986b58d480037df9)
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s
     Running tests/organization_migration.rs (target/debug/deps/organization_migration-ec85abdb866d40f1)
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.25s
     Running tests/postgres_smoke.rs (target/debug/deps/postgres_smoke-05d5c18bbf949b2f)
test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.28s
     Running tests/production_hardening.rs (target/debug/deps/production_hardening-fc61bb4d1fc417d1)
test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.72s
     Running tests/redis_state.rs (target/debug/deps/redis_state-6663e426d200a77d)
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
     Running tests/user_journey_qa.rs (target/debug/deps/user_journey_qa-4a675e9ade68bf38)
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.63s
   Doc-tests codasaurus
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

Total: 461+3+10+19+1+34+3+1+20+24+4+1+0 = **581 passed**, 0 failed, 0 ignored.

### Reused-DB check

The full suite was run a **second time against the same database**: exit 0, all 13 targets again
`0 failed; 0 ignored`, again 581 passed. The containing test
`full_user_journey_bootstrap_auth_config_sync_review_teardown` (`tests/full_backend.rs:3350`) was
also run twice in isolation with `--exact`: exit 0 both times (33 filtered out). The historical
claim that `tests/full_backend.rs:3431` fails on a reused DB was therefore **not reproduced** at
this HEAD.

### Real-backend browser E2E (server up)

Exit 0. Verbatim key output:

```
[WebServer]   ⚠ Webhook secret is empty — all GitHub events will return 401
[WebServer]   → Run the setup wizard to configure your GitHub App

Running 3 tests using 2 workers

REAL_HTTP_CALLS count=36
REAL_HTTP_CALLS GET /
REAL_HTTP_CALLS GET /theme-init.js
...
REAL_HTTP_CALLS POST /api/auth/login
REAL_HTTP_CALLS GET /api/auth/me
REAL_HTTP_CALLS GET /api/setup/status
REAL_HTTP_CALLS GET /api/organizations
REAL_HTTP_CALLS GET /api/stats
REAL_HTTP_CALLS GET /health
REAL_HTTP_CALLS GET /api/repos
  ✓  2 [chromium] › src/tests/e2e-real/critical-journey.real.spec.ts:16:1 › an owner signs in to the real backend and reaches the dashboard (2.7s)
REAL_WORKSPACE_JOURNEY second_org=996c452b-98d5-4ce5-81e1-d72d887e665a repo=e2e/tenant-mx310kuv
  ✓  1 [chromium] › src/tests/e2e-real/workspace-lifecycle.real.spec.ts:50:1 › an owner creates and switches workspaces through the browser and the data view follows (3.0s)
  ✓  3 [chromium] › src/tests/e2e-real/critical-journey.real.spec.ts:59:1 › a wrong password is rejected without a session cookie (680ms)

  3 passed (7.5s)
```

The 36 `REAL_HTTP_CALLS` lines comprise 24 JS/CSS/woff2 assets, `/codasaurus-logo.svg`, `GET /`,
`GET /theme-init.js`, `/api/auth/me` twice, `/api/auth/oidc/status`, `POST /api/auth/login`, and
authenticated reads `/api/setup/status`, `/api/organizations`, `/api/stats`, `/health`, `/api/repos`.
Real traffic is counted, not mocked.

### Server-down control

Exit 1 (expected). Every journey fails at navigation:

```
Error: page.goto: net::ERR_CONNECTION_REFUSED at http://127.0.0.1:3199/#/login
  3 failed
```

No `REAL_HTTP_CALLS` lines appear. A suite that mocked `**/api/**` would still pass here; this one
cannot reach a page at all. Both databases were dropped after the runs; parent and submodule were
clean. `cargo audit` is a time-of-check result (advisory DB fetched over the network) and its yank
check timed out in this run; neither `cargo-deny` nor CI has evidence at this HEAD.

## Settings round-trip browser E2E: fourth journey (2026-11-30)

Date 2026-11-30, branch `hardening/2026-11-29`, backend HEAD `0fbf14f`, frontend submodule
cbf6350dae1fbd85b55c18c506c2d525f3dcde18. **This supersedes the earlier report that the real-backend E2E covered only
three journeys** (the 3-test run recorded above): the suite now has four tests in three specs.

### Setting chosen: `max_warnings`

`max_warnings` (dashboard label "Max warnings", Settings → Advanced tab → Review policy, number
input) is in `ALLOWED_KEYS` (`src/api/settings.rs:55-118`), written through
`PUT /api/settings/max_warnings` (`src/api/settings.rs:397-415`), returned by `GET /api/settings`
(`src/api/settings.rs:145-218`), and validated as a non-negative integer before any write
(`src/api/settings.rs:237-246`, `:285-286`). It is not sensitive, needs no restart, and triggers no
GitHub or outbound network call. That makes it representative of the owner-only settings
write → persist → read path without dragging in a credential or an external dependency.

### Spec and config

New spec `codasaurus-frontend/src/tests/e2e-real/settings-persistence.real.spec.ts:43` (43:1). The
config `codasaurus-frontend/playwright.real.config.ts` is unchanged; the existing three journeys are
untouched.

### What it asserts

1. Real login through the form returns 200 (`POST /api/auth/login`, asserted via `waitForResponse`).
2. The `PUT /api/settings/max_warnings` response status is 200, also asserted via `waitForResponse`.
3. A full `page.reload()` leaves the new value in the "Max warnings" field.
4. The value reads back through an authenticated `GET /api/settings` and matches.
5. Submitting `-1` returns 400 with visible `Something went wrong` and
   `max_warnings must be a non-negative integer`, and the stored value is unchanged.
6. The original value is restored with a `PUT` that returns 200, so the run is repeatable.

No `page.route` intercepts `/api/**`, no cookie is injected, no auth bypass is added.

### Live run (server up)

`npx playwright test --config playwright.real.config.ts` from `codasaurus-frontend`, exit 0. Fresh
database `codasaurus_e2e_settings_20261130_160409` on `127.0.0.1:55432` (password from the ignored
`.env`, never recorded), Redis `redis://127.0.0.1:6379`, backend built with `cargo build --locked`,
SPA built with `npm run build`. Verbatim key output:

```
[WebServer]   ⚠ Webhook secret is empty — all GitHub events will return 401
[WebServer]   → Run the setup wizard to configure your GitHub App

Running 4 tests using 3 workers

REAL_WORKSPACE_JOURNEY second_org=33da4017-2f81-4fb8-8a3a-250f1cb014b3 repo=e2e/tenant-mx34s7pg
  ✓  2 [chromium] › src/tests/e2e-real/workspace-lifecycle.real.spec.ts:50:1 › an owner creates and switches workspaces through the browser and the data view follows (2.6s)
REAL_SETTINGS_JOURNEY original=<unset> saved=7
  ✓  3 [chromium] › src/tests/e2e-real/settings-persistence.real.spec.ts:43:1 › max warnings persists through the real backend, rejects invalid input and restores (2.8s)
REAL_HTTP_CALLS count=36
...
  ✓  1 [chromium] › src/tests/e2e-real/critical-journey.real.spec.ts:16:1 › an owner signs in to the real backend and reaches the dashboard (3.0s)
  ✓  4 [chromium] › src/tests/e2e-real/critical-journey.real.spec.ts:59:1 › a wrong password is rejected without a session cookie (592ms)

  4 passed (7.7s)
```

The 36 `REAL_HTTP_CALLS` lines are the fixed post-login asset/API window logged by the sign-in spec,
not the whole session. The database was dropped after both runs.

### Server-down control

`SKIP_E2E_WEBSERVER=1 E2E_BASE_URL=http://127.0.0.1:3199 npx playwright test --config
playwright.real.config.ts`, exit 1, `4 failed`. Every failure is
`Error: page.goto: net::ERR_CONNECTION_REFUSED at http://127.0.0.1:3199/#/login`, with zero
`REAL_HTTP_CALLS` and zero `REAL_SETTINGS_JOURNEY` lines. A mocked suite would still pass here.

### Gates

| Command | Exit | Result |
| --- | --- | --- |
| `npm run build` (frontend) | 0 | `✓ built in 619ms` |
| `npm test` (frontend) | 0 | `Test Files 15 passed (15)`, `Tests 156 passed (156)`, `Duration 5.24s` |
| `npm run lint` (frontend) | 0 | warnings only, 0 errors |
| `cargo build --locked` | 0 | Finished dev profile |
| `cargo fmt --check` | 0 | no output |
| `cargo sort --check` | 0 | `Checking codasaurus...` |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | no warnings (cache hit, unchanged tree) |
| `cargo test --locked` | 0 | 13 result lines, 585 passed, 0 failed (fresh DB `codasaurus_backend_gate_20261130_153909`, dropped) |

Every `cargo test --locked` result line, verbatim:

```
Running unittests src/lib.rs
test result: ok. 465 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.49s
Running unittests src/main.rs
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
Running tests/cross_tenant_isolation.rs
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.49s
Running tests/detectors_integration.rs
test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.90s
Running tests/docs_links.rs
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
Running tests/full_backend.rs
test result: ok. 34 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 31.03s
Running tests/golden_detectors.rs
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s
Running tests/organization_migration.rs
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.23s
Running tests/postgres_smoke.rs
test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.25s
Running tests/production_hardening.rs
test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.74s
Running tests/redis_state.rs
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
Running tests/user_journey_qa.rs
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.58s
Doc-tests codasaurus
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

### Caveats

- Both databases were dropped after their runs. Parent and submodule carried only the intended
  changes.
- The backend's listening banner is not relayed by the installed Playwright: `webServer` stdout is not
  piped. Startup is proven by `url: ${baseURL}/health/ready` in `playwright.real.config.ts:43` and by
  the database state, not by a banner line.
- `npm run lint` warnings are pre-existing, including an unused `baseURL` import in the unchanged
  workspace spec.
- When `max_warnings` was originally unset, restoring it writes an empty-string row rather than
  deleting it. Behaviour is unchanged.
- Clippy was a cache hit on an unchanged tree.
- No CI wiring for this suite was added.

## Final gate at `79ddbfb` (2026-11-30) — severity ordering

Three commits: `333503ec94bb6ce87831ae2c3d2ff6d5d57d4d45` (severity priority ordering in the three
finding readers), `d18bd92eda5ab36d547c273a63b1371238460c91` (`critical` folded into `blocking` at the
LLM/Tier-1 boundary) and `79ddbfbbb72bd5e2bc63d76721f9d07acd199b87` (one `severity_rank` shared by the
sort and merge sites).

O-30 changes what users see, deliberately. Findings used to be ordered by the severity string itself,
so `info` sorted before `warning`; they now order by tier priority, `blocking, warning, info`, with
the same `file_path` tie-break and the same rows. That also fixes the 25-item prior-review LLM memory,
where `info` could displace `warning`. The proof is fail-then-pass on the same test: before the fix
`finding_severity_orders_blocking_warning_info` failed with `left: ["blocking", "info", "warning"]` /
`right: ["blocking", "warning", "info"]` (exit 101); after it the same test passes (exit 0).

| Command | Exit code | Key output | Result |
| --- | --- | --- | --- |
| `cargo fmt --all -- --check` | 0 | no output | PASS |
| `cargo fmt --check` | 0 | no output | PASS |
| `cargo sort --check` | 0 | `Checking codasaurus...` (cargo-sort 2.1.5) | PASS |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | 0 warnings, 0 errors | PASS |
| `cargo test --locked` | 0 | 13 binaries, 596 passed, 0 failed, 0 ignored | PASS |
| `npm run lint` | 0 | 15 pre-existing warnings, 0 errors | PASS |
| `npm test` | 0 | 15 files / 156 tests | PASS |
| `npm run build` | 0 | built in 470ms | PASS |
| `npm ci` | — | node_modules already present | NOT RUN |

Every `cargo test --locked` result line, verbatim:

```
test result: ok. 475 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.90s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.26s
test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.81s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 34 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 31.00s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.17s
test result: ok. 21 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.53s
test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.77s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.94s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

Total 596. The database was a fresh disposable `severity_gates_80286` on `127.0.0.1:55432`, dropped
after the run; no shared database was used, and the password came from `.env` and is not recorded
here.

## Review visibility browser E2E: fifth journey (2026-11-30)

Branch `hardening/2026-11-29`. Before these commits the backend parent was `bcf206b`
and the frontend pin `0598aa8`. The frontend submodule commit is
`64399c95e83464c49cfa48bf8f5b56960cb511de`; the parent pointer bump is
`cd916eaaade4d67432b9e1cccc3568d462bb5430`. No production code changed and no CI
job was added.

### Gap closed

The browser suite proved sign-in, workspace switching and settings persistence,
while `src/bot/worker.rs` proved the review pipeline. Nothing proved that a
produced review is *visible*. The new spec
`codasaurus-frontend/src/tests/e2e-real/review-visibility.real.spec.ts:80:1` connects
the two: it seeds a review and its findings as a prerequisite, signs in through
the real form, uses the real sidebar navigation, opens the review, asserts the
severity rendering and order, and reads the same review back through the real API.
The suite is now five tests; the existing four are untouched.

The comment at `:28-31` states explicitly that the seed writes real rows to the
disposable database and that no `/api/**` stub, cookie injection or auth bypass
is used. The `test.beforeAll` guard at `:32-40` copies the workspace journey's
style, including refusing to seed a database named `codasaurus`. It inserts one
unique repo, one `passed` review with a `pr_number`, `pr_title`, author, head SHA
and timestamps, and three findings (`blocking`, `warning`, `info`) in the same
file, with unique fingerprints. The `info` finding is deliberate: the fixed SQL
bug was lexical severity order (`blocking, info, warning`), so blocking+warning
alone would pass both before and after the fix.

### Selectors derived from components

| Selector | Derived from |
| --- | --- |
| `getByRole("button", { name: "Toggle Sidebar" })` then `getByRole("link", { name: "Reviews" })` | `src/components/ui/sidebar.tsx:252-274` (`Toggle Sidebar` sr-only label) and `:497-549` (menu button tooltip); `src/components/layout/navigation.ts:25` (`Reviews`, `#/app/reviews`) |
| `getByRole("combobox", { name: "Filter by repository" })` → `getByRole("option", { name: seededRepo })`, then the row scoped by repo | `src/routes/reviews.tsx:166-185,122-151` (repo filter + row cells); keeps the seeded review on page 1 of a reused DB |
| `getByRole("heading", { name: "Reviews" })` | `src/routes/reviews.tsx:161-164` (`PageHeader title`) |
| `getByRole("link", { name: "#<pr_number>" })`, row text `<repo>` and `passed` | `src/routes/reviews.tsx:122-151` (PR link, repo cell, `StatusBadge`) |
| Detail heading `#<pr_number> <pr_title>` | `src/routes/review-detail.tsx:194-196` |
| `[data-slot="badge"][data-variant="destructive"]` with text `blocking`; `[data-slot="badge"][data-variant="outline"]` with text `warning` and class `text-warning` | `src/features/reviews/findings-by-file.tsx:32-40,58-64` (`severityTone`), `src/components/common/status-badge.tsx:5-27` (tone → variant/class), `src/components/ui/badge.tsx:29-48` (`data-slot`, `data-variant`) |
| Web-first `expect(...).toHaveText(["blocking","warning","info"])` on `tbody tr td:first-child`; API severities compared to the same literal | `src/features/reviews/findings-by-file.tsx:156-178` (Severity is the first column) |

### Gap closed: `pr_title` in the Reviews list (2026-11-30)

The finding above is fixed. The list endpoint already returned a nullable `pr_title`
(`src/db/reviews.rs:95` `SELECT r.*`; `codasaurus-frontend/src/lib/api/schemas.ts:234`), so no backend
or `src/` file changed. Frontend submodule `2c5d165b82b74e9b0b3dc9a70185d33601574bd8` (parent pointer
`55c654ccf722a9411e47d1f9792c81260ad574a3`, branch `hardening/2026-11-29`) renders it at
`codasaurus-frontend/src/routes/reviews.tsx:129-135` as a muted second line inside the existing PR
link, class `block max-w-64 truncate text-muted-foreground` (copied from `learning.tsx:123-128`), with
the `title` attribute only for a real title and the fallback `Untitled pull request` from
`review-detail.tsx:195`. The title renders inside the existing link, so row and link structure is
unchanged; the PR number stays in the link's accessible name (three existing exact link-name
assertions were updated for the added text).

Unit coverage: `src/tests/reviews.test.tsx:325-333` (title, tooltip, truncate class — the class
assertion was added after review flagged it unpinned) and `:334-355` (`pr_title` null and `""`).

Fail-then-pass on the same assertion, fresh disposable database each time
(`src/tests/e2e-real/review-visibility.real.spec.ts:103`, `await expect(row).toContainText(prTitle)`):

| Run | Database | Exit | Evidence |
| --- | --- | ---: | --- |
| before | `codasaurus_title_list_1796046077` | 1 | row text `#46148e2e/review-mx3bi5bfe2e-reviewerpassed11/30/2026, 7:10:28 PM11/30/2026, 7:12:28 PM` — no title |
| after | `codasaurus_title_final_1796046354` | 0 | `5 passed (6.5s)`, incl. `REAL_REVIEW_JOURNEY review=1 pr=#46362 page=blocking,warning,info api=blocking,warning,info` |

Gates on the final tree — frontend only, because no `src/` file changed and no cargo gate was rerun:

| Command | Exit | Key output | Result |
| --- | ---: | --- | --- |
| `npm run build` | 0 | `✓ built in 690ms` | PASS |
| `npm test` | 0 | 15 files / 159 tests | PASS |
| `npm run lint` | 0 | 14 pre-existing warnings, 0 errors | PASS |
| `npx playwright test --config playwright.config.ts` (mocked) | 0 | `10 passed (7.0s)` | PASS |

The live run and the frontend rows of the Gates table that follow are the pre-fix pass at pin
`64399c9`; the numbers above are the final tree. The password came from the ignored `.env` and is not
recorded; both databases were disposable, never the shared `codasaurus` database.

### Live run (server up)

Fresh disposable database `codasaurus_review_visibility_1796041802` on
`127.0.0.1:55432` (password from the ignored `.env`, never recorded), Redis
`127.0.0.1:6379`, backend built with `cargo build --locked`, SPA built with
`npm run build`. Command: `npx playwright test --config playwright.real.config.ts`
from `codasaurus-frontend`. Exit **0**. Verbatim key output:

```
[WebServer]   ⚠ Webhook secret is empty — all GitHub events will return 401
[WebServer]   → Run the setup wizard to configure your GitHub App

Running 5 tests using 4 workers

REAL_HTTP_CALLS count=35
  ✓  1 [chromium] › src/tests/e2e-real/critical-journey.real.spec.ts:16:1 › an owner signs in to the real backend and reaches the dashboard (2.6s)
REAL_REVIEW_JOURNEY review=1 pr=#41807 page=blocking,warning,info api=blocking,warning,info
REAL_SETTINGS_JOURNEY original=<unset> saved=7
  ✓  4 [chromium] › src/tests/e2e-real/review-visibility.real.spec.ts:80:1 › a produced review and its severity-ordered findings are visible through the browser and the real API (3.5s)
  ✓  3 [chromium] › src/tests/e2e-real/settings-persistence.real.spec.ts:43:1 › max warnings persists through the real backend, rejects invalid input and restores (3.6s)
REAL_WORKSPACE_JOURNEY second_org=109ba296-38ea-43d9-bb72-27754747663e repo=e2e/tenant-mx38x3yx
  ✓  5 [chromium] › src/tests/e2e-real/critical-journey.real.spec.ts:59:1 › a wrong password is rejected without a session cookie (1.1s)
  ✓  2 [chromium] › src/tests/e2e-real/workspace-lifecycle.real.spec.ts:50:1 › an owner creates and switches workspaces through the browser and the data view follows (3.9s)
  5 passed (8.1s)
```

Real traffic is counted, not mocked: `REAL_HTTP_CALLS` includes
`POST /api/auth/login`, `GET /api/auth/me` and the authenticated SPA reads; the
review journey logs its API-observed order under `REAL_REVIEW_JOURNEY`.

### Server-down control

`SKIP_E2E_WEBSERVER=1 E2E_BASE_URL=http://127.0.0.1:3199 npx playwright test
--config playwright.real.config.ts`, exit **1**, `5 failed`. All five failures are
`Error: page.goto: net::ERR_CONNECTION_REFUSED at http://127.0.0.1:3199/#/login`.
The output contains zero `REAL_HTTP_CALLS` and zero `REAL_REVIEW_JOURNEY` lines.
A suite that still mocked `/api/**` would pass here; this one cannot even load
the page.

### Independent review

A read-only review of the spec found no correctness or security defect. Two low-severity hardening items were applied before the final runs: the PR link is now scoped to the row selected by the seeded repository (`:98-106`), and the severity order uses a web-first `toHaveText` with the API compared to the same literal rather than to a one-shot snapshot (`:132-145`). The repository filter also removes the pagination dependency on reused databases. The reviewer's optional items (shared seed helper, `afterAll` cleanup, info-tone assertion) were not applied.

### Ordering assertion was meaningful

Against the same seeded database, the regressed lexical order and the fixed
priority order were compared directly:

```
$ SELECT severity FROM findings WHERE review_id = 1 ORDER BY severity, file_path
blocking
info
warning
$ SELECT severity FROM findings WHERE review_id = 1 ORDER BY CASE severity WHEN 'blocking' THEN 0 WHEN 'warning' THEN 1 WHEN 'info' THEN 2 ELSE 3 END, file_path
blocking
warning
info
```

The spec asserts `blocking, warning, info` on the page and requires the API order
to equal the page order, so it fails under the old sort and passes under the new
one. It would not have discriminated the bug with only two findings.

### Gates

| Command | Exit | Key output | Result |
| --- | ---: | --- | --- |
| `npm run build` (frontend) | 0 | `✓ built in 519ms` | PASS |
| `npm test` (frontend) | 0 | `Test Files 15 passed (15)`, `Tests 156 passed (156)`, `Duration 5.24s` | PASS |
| `npm run lint` (frontend) | 0 | 14 pre-existing warnings, 0 errors | PASS |
| `cargo build --locked` | 0 | `Finished \`dev\` profile ... in 18.58s` | PASS |
| `cargo fmt --check` | 0 | no output | PASS |
| `cargo sort --check` | 0 | `Checking codasaurus...` (cargo-sort 2.1.5) | PASS |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | `Finished \`dev\` profile ... in 0.79s`, no warnings | PASS |
| `cargo test --locked` | 0 | 13 `test result:` lines, 596 passed, 0 failed, 0 ignored (below) | PASS |
| `npx playwright test --config playwright.real.config.ts` | 0 | `Running 5 tests using 4 workers`, `5 passed (8.1s)` | PASS |
| `SKIP_E2E_WEBSERVER=1 E2E_BASE_URL=http://127.0.0.1:3199 npx playwright test --config playwright.real.config.ts` | 1 (expected) | `5 failed`, all `net::ERR_CONNECTION_REFUSED` | PASS |

`cargo test --locked` ran with `DATABASE_URL` unset and `CODASAURUS_TEST_DATABASE_URL`
pointing at a fresh disposable `codasaurus_review_gate_1796041436` on
`127.0.0.1:55432`. Every result line, verbatim:

```
test result: ok. 475 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.63s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.51s
test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.25s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 34 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 31.00s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.18s
test result: ok. 21 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.36s
test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.73s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.59s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

Total 596. Both disposable databases were dropped after their runs; parent and
submodule carry only the intended commits. Raw logs:
`/private/var/folders/g9/0vx7hgvx6j14dnsbyk32dy2w0000gn/T/opencode/review-e2e/`.
`cargo audit`, `cargo-deny` and `cargo build --release` were not rerun here; the
last recorded results are in the preceding gate sections.

## Final gate at `d221b39` (2026-11-30)

Backend HEAD `d221b39`, frontend pin `64399c9`, branch `hardening/2026-11-29`. No source changes
were made for this pass. Both disposable Postgres databases were on `127.0.0.1:55432` and were
dropped after their runs; Redis was the local `redis://127.0.0.1:6379` (no `FLUSHDB`/`FLUSHALL`; test
keys are UUID-suffixed).

| Command | Exit code | Key output |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | no diff |
| `cargo sort --check` | 0 | `Checking codasaurus...` |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | `Finished dev profile` |
| `cargo check --all-targets --locked` | 0 | `Finished dev profile` in 10.23s |
| `cargo test --locked` | 0 | 13 binaries, 596 passed, 0 failed |
| `cargo machete` | 0 | `didn't find any unused dependencies` |
| `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` | 0 | 1590 advisories; `warning: 1 allowed warning found` (chrono `RUSTSEC-2026-0543`, unmaintained, not a vulnerability) |
| `cargo build --release --locked` | 0 | `Finished release profile` in 2m 59s |
| `npm ci` | SKIPPED | `node_modules` already present |
| `npm run lint` | 0 | warnings only (`only-export-components`, `set-state-in-effect`) |
| `npm test` | 0 | `Test Files 15 passed (15)`; `Tests 156 passed (156)` |
| `npm run build` | 0 | `✓ built in 653ms` |
| `npx playwright test --config playwright.real.config.ts` | 0 | `5 passed (8.0s)` |
| `SKIP_E2E_WEBSERVER=1 npx playwright test --config playwright.real.config.ts` | 1 | `5 failed`; backend unreachable at `http://127.0.0.1:3123` |
| `cargo-deny check licenses bans sources` | NOT RUN | binary absent locally (`error: no such command: deny`) |

`cargo audit` is time-of-check: the yank check was degraded in earlier runs (timed out while still
exiting 0); the current run reports 1590 advisories and 1 allowed warning.

Every `cargo test --locked` result line, verbatim:

```
test result: ok. 475 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.45s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.43s
test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.86s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 34 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 32.53s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.19s
test result: ok. 21 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.39s
test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.74s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.69s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

Total 596 across 13 binaries, in order: lib, main, cross_tenant_isolation, detectors_integration,
docs_links, full_backend, golden_detectors, organization_migration, postgres_smoke,
production_hardening, redis_state, user_journey_qa, doc-tests.

Playwright, server up — the five journeys are the sign-in dashboard reach, the wrong-password
control, the workspace lifecycle, settings persistence, and review visibility:

```
5 passed (8.0s)
```

Playwright, server down (`SKIP_E2E_WEBSERVER=1`):

```
5 failed
backend unreachable at http://127.0.0.1:3123
```

Harness note: the first E2E attempt reused the database `cargo test` had used, which already held 19
`owner` rows. `/api/setup/status` therefore returned `admin:true`, so global-setup's
`ownerExists()` skipped `createOwner()` and logins got 401. Re-running against a second fresh
disposable database gave 5/5. CI uses a fresh test database, so this was local-only. Local Node is
v26.13.1 while `AGENTS.md` states Node 22; lint, test and build passed, but the drift is recorded
here.


## Auto-improve publication fix — gate evidence (2026-11-30)

Backend HEAD `9cfe3de` (fix + regression test), `aa0e3ad` (test-only guard). Branch
`hardening/2026-11-29`. Gates run on a fresh disposable database
`codasaurus_h1796044873` at `127.0.0.1:55432` (password from `.env`, never the shared
`codasaurus` DB) with `REDIS_URL=redis://127.0.0.1:6379`.

| Gate | Exit code | Evidence |
|---|---:|---|
| `cargo fmt --all -- --check` | 0 | no diff |
| `cargo sort --check` | 0 | `Checking codasaurus...` |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | `Finished dev profile` |
| `cargo test --locked` | 0 | 596 passed / 0 failed across 13 binaries |

Full-suite result lines, in binary order (lib, main, cross_tenant_isolation,
detectors_integration, docs_links, full_backend, golden_detectors,
organization_migration, postgres_smoke, production_hardening, redis_state,
user_journey_qa, doc-tests):

```
test result: ok. 476 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.65s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.59s
test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 9.13s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 34 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 30.89s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.17s
test result: ok. 21 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.44s
test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.76s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.65s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

Fail-then-pass proof for `auto_improve_posts_fix_review_despite_main_review_on_same_sha`
(`src/bot/review/pipeline.rs:1822`):

```
# before fix (exit 101)
assertion `left == right` failed: main review + auto-fix review: [Object {"body": String("### Codasaurus\n\nTier-1 findings\n<!-- codasaurus:review:auto-fix-pipeline-head:findings -->"), "commit_id": String("auto-fix-pipeline-head"), "event": String("COMMENT")}]
  left: 1
 right: 2
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 475 filtered out; finished in 0.13s

# after fix (exit 0)
test bot::review::pipeline::tests::auto_improve_posts_fix_review_despite_main_review_on_same_sha ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 475 filtered out; finished in 0.04s
```

Pipeline behaviour changed: the auto-fix suggestion review is now posted alongside
the main review. Its idempotency check matches only the `AUTO_FIX_MARKER` body
marker (`src/bot/review/github.rs:565`, used at `src/bot/review/llm.rs:209` and `:251`);
Tier-1 dedup keeps its marker-OR-SHA predicate (`src/bot/review/github.rs:515`) and
its existing test passes.
