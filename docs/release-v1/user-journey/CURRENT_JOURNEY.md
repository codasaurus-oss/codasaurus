# Current user journey (auth + onboarding) — evidence snapshot

Scope: `hardening/2026-11-29` @ `f60f83e`, frontend submodule `2c5d165`. Read-only inventory.
Every claim cites `file:line`. Where the code does not establish an answer, the text says `UNKNOWN`.
This document describes **what is**, not the target design.

---

## 1. Authentication routes (`src/api/auth.rs`, `src/api/setup.rs`)

All `/api/auth/*` routes are in the **public** router (`src/api/mod.rs:67-73`); none is wrapped in
`auth_middleware` (`src/api/mod.rs:104-118`). Their "who may call" column therefore describes
per-handler gates, not router-level session checks.

| Route | Handler | Who may call it | What it returns / does |
|---|---|---|---|
| `POST /api/auth/login` | `auth.rs:215-265` (router `77-96`) | Anyone **only while local password auth is enabled**. `provider_managed(pool)` = `CODASAURUS_AUTH_MODE=zitadel` **and** OIDC config enabled (`auth.rs:22-33`); when true, returns `410 Gone` (`221-225`). Rate-limited per IP+email (`167-187`). | Verifies local password (`228-231`), creates a session row (`235-237`), audits `user.login` (`242-250`), returns `Set-Cookie: codasaurus_session=…` plus `{"user":{email,role,auth_provider,is_bootstrap,capabilities}}` (`253-264`). |
| `GET /api/auth/me` | `auth.rs:269-292` | Anyone; deliberately never 401s. | `{"authenticated":bool,"user":UserInfo|null}`; `UserInfo` = email, normalized role, `auth_provider`, `is_bootstrap`, effective capabilities (`61-69`, `274-291`). |
| `POST /api/auth/logout` | `auth.rs:296-307` | Anyone (best-effort token delete). | Deletes the session row (`300-302`), clears the cookie, `{"status":"ok"}` (`303-306`). |
| `GET /api/auth/oidc/status` | `auth.rs:310-319` | Anyone. | `{enabled, provider:"zitadel"|"oidc", managed_by_provider, local_password_enabled}`; drives the login form (`login.tsx:23-38`). |
| `GET /api/auth/oidc/login` | `auth.rs:327-337` | Anyone; `400` when no OIDC config. | `302` redirect to the provider authorization URL; PKCE state stored in Redis (`330-336`). |
| `GET /api/auth/oidc/callback` | `auth.rs:347-411` | Anyone with a valid `code`+`state`; `400` for missing/invalid state (`354-362`). | Exchanges code (`366-368`), resolves/creates local user (`369-380`), creates an OIDC-bound session (`381-390`), audits login (`394-402`), then **`303 SEE_OTHER` to `/#/app/dashboard` with the session cookie** (`403-410`). `403` if no linked account/invite and open-join off (`378-380`). |
| `POST /api/auth/oidc/backchannel-logout` | `auth.rs:421-436` | Public route; authorized by a verified signed logout token (`431-433`) + webhook rate limit (`430`). | Revokes sessions by `sid`/`sub` (`434`), `200` + `Cache-Control: no-store`. |
| `POST /api/auth/zitadel/events` | mounted at `auth.rs:89-93`, implemented `src/api/zitadel.rs:33-55` | Public route; authorized by HMAC signature over `CODASAURUS_ZITADEL_EVENT_KEY` (`zitadel.rs:38-41`, `65-69`). | Updates `oidc_account_lifecycle`; `204` (`zitadel.rs:42-55`). Deactivation deletes sessions (`src/db/identities.rs:73-85`). |
| `GET /api/auth/invite/{token}` | `auth.rs:444-458` | Anyone holding the token. | `{email, role, expires_at, email_locked, requires_oidc}`; `404` if missing/expired (`448-450`). |
| `POST /api/auth/invite/{token}/accept` | `auth.rs:462-562` | Anyone holding the token, but `410 Gone` when `invite_requires_oidc` (`472-476`; rule at `438-440`). | Validates locked/email/password (`478-514`), accepts invite (`515-538`), creates a session (`540-542`), returns `Set-Cookie` + `{"user":{email,role}}` (`553-561`). |

Setup routes, also public at the router level (`src/api/mod.rs:67-73`), with two handler guards:
`require_setup_open_or_admin` = open while **no owner exists**, else requires an owner-role session
(`setup.rs:17-30`; `rbac.rs:129-131`); `require_setup_open_or_operator` = open while no owner exists,
else requires `is_bootstrap` (`setup.rs:32-40`; `rbac.rs:133-142`).

| Route | Handler | Who may call it | What it returns / does |
|---|---|---|---|
| `GET /api/setup/status` | `setup.rs:418-473` | Anyone. | `{database,llm,github,admin,complete,github_install_url?,public_url}`; `admin = owner_exists` (`430`, `438-439`), `complete = database && llm && github && admin` (`439`). |
| `GET /api/setup/database` | `setup.rs:477-510` | `require_setup_open_or_admin` (`481`). | `connected`, provider, redacted host/db, server version, and the hint "Runtime always uses DATABASE_URL from the Codasaurus process" (`499-509`). |
| `POST /api/setup/database` | `setup.rs:537-592` | Same (`542`). | Validates Postgres URL and connection with SSRF check (`557-576`); **does not persist it** — message says "not stored; set DATABASE_URL for the server" (`577-579`). |
| `GET /api/setup/llm` | `setup.rs:596-696` | Same (`601`). | Effective LLM config (DB first, then env: `611-622`) plus gateway model/provider catalog (`630-667`). |
| `POST /api/setup/llm` | `setup.rs:735-957` | Same (`741`). | Optionally registers models + issues a scoped virtual key in LiteLLM (`777-800`, `86-242`), stores keys in `app_config` and mirrors them into process env (`838-911`). `?test=true` probes the gateway (`933-985`). |
| `POST /api/setup/llm/discover` | `setup.rs:700-731` | Same (`705`). | Lists provider models through the gateway; requires `LITELLM_MASTER_KEY` + `CODASAURUS_BASE_URL` (`713-717`). |
| `GET /api/setup/github/manifest-page` | `setup.rs:1133-1228` | `require_setup_open_or_operator` (`1138`). | HTML page auto-POSTing a GitHub App manifest; sets a one-time browser-bound state cookie (`1144-1165`, `297-340`). |
| `GET /api/setup/github/manifest-url` | `setup.rs:1232-1239` | Same (`1236`). | Same manifest as JSON. |
| `POST /api/setup/github` | `setup.rs:1243-1324` | Same (`1248`). | Validates App credentials via `GET /app` (`1251-1269`), persists `github_app_id / private_key / webhook_secret / slug / name` (`1291-1303`), hot-swaps in-memory bot config and starts the worker (`1310-1317`). |
| `GET /api/setup/github/callback` | `setup.rs:1331-1470` | Public; code charset and UUID `state` validated (`1365-1385`). | Plain HTML page that exchanges the manifest code via `POST` in an inline script (`1417-1449`); sets **no login session**. |
| `POST /api/setup/github/callback` | `setup.rs:1486-1580` | `require_setup_open_or_operator` (`1491`) + one-time state (`1496`). | Converts the manifest code, persists App credentials (`1522-1552`), hot-swaps bot config (`1561-1569`), returns `{status,app_id,app_name,slug,install_url}` (`1571-1579`). |
| `GET /api/setup/public-url` | `setup.rs:994-1017` | `require_setup_open_or_admin` (`998`). | `{url, source:"dashboard"|"env"|"auto", localhost}` (`1005-1016`). |
| `POST /api/setup/public-url` | `setup.rs:1030-1053` | Same (`1035`). | Saves `app_config.public_url` and mirrors it into `PUBLIC_URL` (`1041-1042`); warns that GitHub cannot reach localhost (`1045-1047`). |
| `POST /api/setup/admin` | `setup.rs:1630-1658` | No owner: requires a single-use `x-bootstrap-secret` consumed from Redis (`1602-1626`, `1645`; `src/api/bootstrap.rs:12`, `28-40`). Owner exists: requires instance operator (`1641-1643`). | Creates the first owner (`create_first_owner`, `1652-1654`) or an additional owner (`1648-1650`); `{"status":"ok"}`. **It does not sign the caller in** (`setup-complete.tsx:86-87`). |

Bootstrap secret is armed at boot only while no owner exists and must be >=16 chars
(`src/serve.rs:119-133`).

---

## 2. The rule that forces setup before login (the behaviour to remove)

Two client-side guards make the decision. Both fetch `/api/setup/status` and use only its `admin`
flag (which is `owner_exists`, `setup.rs:430`); `complete` is **not** used by either guard:

```tsx
// codasaurus-frontend/src/routes/router.tsx:73-75  (RootRedirect, index route)
if (setup.data && !setup.data.admin) {
  return <Navigate to="/setup" replace />
}
```
```tsx
// codasaurus-frontend/src/routes/router.tsx:98-100  (RequireAuth, wraps /app/*)
if (setup.data && !setup.data.admin) {
  return <Navigate to="/setup" replace />
}
```

Full control flow: `RootRedirect` (`router.tsx:60-82`) checks auth `loading`/`error` first
(`64-69`), setup pending (`70-72`), then the setup gate (`73-75`), then sends authenticated users
to `/app/dashboard` and everyone else to `/login` (`76-81`). `RequireAuth` (`84-117`) applies the
same setup gate *before* the anonymous → `/login` redirect (`98-109`). Login itself is reachable by
direct URL, but any `/app/*` attempt while no owner exists bounces to `/setup`.

Consequences on the setup side: `setup.tsx:78-80` redirects a complete wizard to the dashboard;
`setup.tsx:82-109` shows a "Setup is locked" card with a Sign-in link once an owner exists;
`setup-complete.tsx:68-70` bounces to `/setup` unless `complete`. There is **no backend
setup-first middleware**: the API public/protected split is static (`src/api/mod.rs:67-118`) and
setup handlers gate themselves (section 1). The force-to-setup behaviour is therefore entirely in
the SPA.

---

## 3. Sessions and OIDC → local user mapping

**Session creation.** Cookie name is `codasaurus_session` (`auth.rs:20`); `set_cookie` emits
`HttpOnly; Path=/; Max-Age=<max_age_secs>; SameSite=Lax`, with `Secure` added when
`cookie_should_be_secure()` (`auth.rs:114-144`). Max age comes from
`CODASAURUS_SESSION_MAX_AGE_SECS`, default 604800 (`src/db/sessions.rs:20-22`).

`create_session` → `issue_session` (`sessions.rs:27-30`, `84-124`):
- 32 random bytes, hex-encoded; only the SHA-256 hash is stored (`89-91`, `15-18`, `109`).
- One `INSERT … SELECT` joins `users` to `organization_memberships`, orders so the default org wins
  (`105`), and returns `RowNotFound` when the user has **no membership** (`93-121`). A session row
  carries `organization_id`, `oidc_issuer`, `oidc_subject`, `oidc_session_id`, `oidc_token_issued_at`
  (`96-99`).
- OIDC sessions additionally lock the identity, require an active lifecycle row, check logout
  watermarks and lock the `sid` (`sessions.rs:32-75`; `identities.rs:5-35`).

**Session reads.** `get_session` / `get_session_user` query the DB view
`dashboard_session_memberships` (`sessions.rs:199-207`, `235-247`), defined at
`migrations/0046_active_organization_sessions.sql:8-14`: it joins the session to the user and to a
membership for the session's **active** `organization_id`. Deleting that membership deletes the
session (`0046:16-31`). `switch_organization` rewrites the active org only to an authorized one
(`sessions.rs:209-232`). `require_session`/`auth_middleware` turn any miss into `401`
(`auth.rs:189-211`).

**OIDC identity mapping.** `resolve_oidc_sign_in` (`src/db/identities.rs:89-227`):
1. Serialize on `(issuer, subject)` and require an active lifecycle row (`100-103`).
2. Link by `(issuer, subject)` only — find existing `users.id`/email via `oidc_identities`
   (`105-112`). A matching **email alone is insufficient** (`161-164`).
3. For a new identity, require a verified email and either an outstanding invite or
   `OIDC_ALLOW_OPEN_JOIN` (`113-138`; flag read at `auth.rs:374`).
4. Default role is the default-org invite's role if present, otherwise `viewer` (`139-144`); create
   the user (`150-160`), insert `oidc_identities` (`165-170`), add a default-org membership when
   there was no invite (`171-180`).
5. Consume invites/audits (`184-217`) and return the email **only if the user has at least one
   membership** (`219-226`). Failure becomes `403` at `auth.rs:378-380`.

Local password login never creates an `oidc_identities` row (`auth.rs:228-237`), so a pre-existing
local account cannot be linked to OIDC by email (`identities.rs:161-164`). The OIDC callback jumps
straight to `/#/app/dashboard` (`auth.rs:408`) with no organization selection step.

---

## 4. Frontend route tree and every guard/redirect

`createHashRouter` tree: `codasaurus-frontend/src/routes/router.tsx:119-170`.

- Index `→ RootRedirect` (`124`); `login` (`125`); `invite/:token` (`126`); `setup` (`127`);
  `setup/github` (`128-131`); `setup/complete` (`132-135`); `*` → `NotFound` (`167`).
- `/app` is the only guarded branch (`136-166`): `RequireAuth` wraps an `AppShell` + per-path
  `ErrorBoundary` (`110-116`), with children `dashboard`, `triage`, `reviews`, `reviews/:id`,
  `repos`, `settings`, `users`, `audit`, `learning`, `mcp` (`140-165`).

Guards/redirects, quoted:

```tsx
// router.tsx:73-75 and 98-100 — setup before auth, in BOTH guards
if (setup.data && !setup.data.admin) { return <Navigate to="/setup" replace /> }
```
```tsx
// router.tsx:101-109 — anonymous guard
if (status === "anonymous") {
  return <Navigate to="/login" replace
    state={{ from: location.pathname + location.search }} />
}
```
```tsx
// router.tsx:76-81 — root dispatch after setup gate
to={status === "authenticated" ? "/app/dashboard" : "/login"}
```
```tsx
// routes/setup.tsx:78-80, 82-89 — wizard exit
if (status.complete && !finishing) { return <Navigate to="/app/dashboard" replace /> }
if (status.admin) { /* authenticated → /app/settings for owners, else /app/dashboard */ }
```
```tsx
// routes/setup-complete.tsx:68-70
if (!setup.data.complete) { return <Navigate to="/setup" replace /> }
```
`setup/github` has **no guard** (`routes/setup-github.tsx:17-75`); it only invalidates the cached
setup status (`23-25`). `login.tsx:7-19` defaults to `/app/dashboard` when no `state.from` is
present; `invite.tsx:121` navigates to `/app/dashboard` after accepting. The backend OIDC callback
hard-codes `/#/app/dashboard` (`auth.rs:408`). `setup.tsx:124-131` fakes `admin:true,complete:true`
in the React Query cache before navigating to `/setup/complete` so that guard does not bounce back.

**There is no `/onboarding` route anywhere in the router** (`router.tsx:119-170`). The only
"onboarding" UI is the `FirstReview` card rendered inside the dashboard when there is no recent
activity (`routes/dashboard.tsx:225-229`), implemented at
`features/onboarding/first-review.tsx:15-77`.

---

## 5. Authenticated user with no organization

No dedicated onboarding route, no no-org error screen, and no redirect loop was found.
`UNKNOWN`: no code path deliberately routes an orgless authenticated user to onboarding; the only
onboarding behaviour is advisory UI.

The state is largely made unreachable by construction:

- Session issuance requires a membership row (`sessions.rs:93-121`); the read view requires a
  membership for the session's active org (`migrations/0046_active_organization_sessions.sql:8-14`);
  membership deletion deletes the session (`0046:16-31`). Therefore an orgless user cannot obtain
  or keep a valid session. On the next `/api/auth/me` the session resolves to anonymous
  (`auth-context.tsx:55-62`) and `RequireAuth` sends them to `/login` (`router.tsx:101-109`).
- OIDC first sign-in returns `None` (→ `403`, `auth.rs:378-380`) when the resulting user has no
  membership (`identities.rs:219-226`).
- Once signed in with some org, the dashboard renders `FirstReview` when there is no recent
  activity (`dashboard.tsx:225-229`); its guidance branches on repos and on
  `instance_workspace` (`first-review.tsx:19-63`). The header offers "New organization"
  (`components/layout/organization-picker.tsx:76`) and switching does a full reload
  (`14-16`, `29-35`). No guard inspects `organizations.data.length === 0`.

---

## 6. GitHub social login vs GitHub App installation

**GitHub-as-IdP does not exist.** Evidence:

- The auth router has no GitHub OAuth route (`auth.rs:77-96`); the login form offers only local
  password and an SSO button pointing at `/api/auth/oidc/login`
  (`components/login-form.tsx:104-160`).
- The App manifest explicitly says "Dashboard auth is password + OIDC only (no GitHub OAuth user
  login)" and sets `request_oauth_on_install: false`; its `callback_urls` point only at
  `/api/setup/github/callback` (`setup.rs:1090`, `1097`, `1103-1107`).
- `src/github_api.rs:1-36` fixes the API base to `api.github.com` and exposes only a test override;
  there are no user-OAuth authorize/token endpoints. A repo-wide search for GitHub OAuth user login
  in `src/` returns only `setup.rs:350`, `399`, `1090`.
- The only cookie any GitHub route sets is the manifest-state cookie
  (`setup.rs:297`, `1160-1165`); the manifest callback returns App credentials, never a dashboard
  session (`setup.rs:1522-1579`).

**GitHub App installation does exist** (App JWT + manifest + installation webhooks/claim), fully
described in section 7. These are separate integrations; only the second is implemented.

---

## 7. GitHub App install flow and organization binding

**Install URL construction.** `https://github.com/apps/{slug}/installations/new` is built in:
`setup.rs:450` (from setup status), `setup.rs:1571` (manifest callback response),
`src/api/github.rs:65-67` (`GET /api/github/install-url`), `api/github.rs:183-185`
(`claim_url`, appends `?state=<one-time token>`), `api/github.rs:165` (resolve).
Slug resolution order: DB `github_app_slug` → env `GITHUB_APP_SLUG` → live `GET /app` with the
App's own JWT (which then persists the slug/name) (`api/github.rs:35-49`, `112-151`;
`setup.rs:441-450`).

**Binding an installation to an organization.**
- Post-login claim flow: `POST /api/github/install-claim` requires an owner session and the
  session's `organization_id` (`api/github.rs:383-400`; `rbac.rs:104-127`), creates a 10-minute
  claim token bound to that org and requester (`db/installations.rs:64-80`), and returns an install
  URL carrying it as `state` (`api/github.rs:173-186`). The callback requires the same owner
  session (`api/github.rs:402-408`), verifies the installation belongs to this App using an App JWT
  (`245-275`, `329`), calls `claim_with_token` (`331-351`), which atomically inserts
  `github_installations(id, organization_id, 'active')` with first-owner-wins semantics and refuses
  tombstones/other orgs (`db/installations.rs:99-156`; rejection mapping `api/github.rs:201-243`),
  then syncs repositories into that org (`api/github.rs:353-380`).
- Webhook path: `installation.created` spawns `handle_installation_created`
  (`bot/mod.rs:893-897`, `1000-1031`) → `sync_installation_repos`, which **first requires an
  existing owner row** (`bot/mod.rs:968-978`) and only then calls `claim_for_organization`
  (`bot/mod.rs:976`; `db/installations.rs:34-60`). Review deliveries also try
  `claim_for_organization` against the repo's org (`bot/mod.rs:1199-1209`).

**If the user has no org yet.** Before an owner exists there is no user and no session, so
`install_claim` / `install_claim_callback` cannot be called (they require a session + org,
`api/github.rs:388`, `408`). The only pre-auth path is the setup wizard's GitHub step: it creates
the App via manifest and hands out a plain install URL with **no claim token**
(`setup.rs:441-450`, `1571`; shown at `setup-complete.tsx:123-132`; step held open at
`setup.tsx:133-138`). Because that install URL has no `state`, the subsequent `installation.created`
webhook finds no `github_installations` row, `owner_organization` returns `None` and
`sync_installation_repos` returns `Ok(None)` without syncing any repos
(`bot/mod.rs:968-978`, `1000-1030`; `db/installations.rs:158-171`). Binding then depends on the
user returning and using the post-login claim flow. `UNKNOWN`: whether any UI reliably leads an
installer from the wizard's install link back into `install-claim`; no such path was found in the
router (`router.tsx:119-170`) or in `setup-complete.tsx:104-133`.
