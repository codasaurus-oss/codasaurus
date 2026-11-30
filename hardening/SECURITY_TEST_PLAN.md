# Codasaurus Security Test Plan (Runtime Pass)

**Branch/HEAD:** `hardening/2026-11-29` @ `9d2c69c`  
**Companion:** `hardening/THREAT_MODEL.md`  
**Scope:** executable checks for the next runtime pass. No tests executed in this pass.

## Evidence / execution rules

- Mark each result `PASS`, `FAIL`, `INCONCLUSIVE`, or `BLOCKED`.
- A `FAIL` is a real vulnerability only when reproducible with the stated actor and request and explained by a code path. Capture request, response status/body/headers, server logs, and DB/Redis side effects.
- Do not run against production. Use a disposable Postgres/Redis and test GitHub/OIDC/MCP fixtures.
- Assume base URL `http://127.0.0.1:3000` unless deployed differently.

## Test fixtures

| Fixture | Purpose |
|---|---|
| `ORG_A_OWNER`, `ORG_A_MAINT`, `ORG_A_VIEWER` | Org A users with session cookies |
| `ORG_B_OWNER`, `ORG_B_VIEWER` | Foreign-org users |
| `REPO_A`, `REVIEW_A`, `INVITE_A`, `RULE_A`, `MCP_A` | Objects owned by Org A/default org as applicable |
| `REPO_B`, `REVIEW_B`, ... | Foreign-org objects |
| `VALID_WEBHOOK_SECRET`, `VALID_DELIVERY_ID` | Webhook HMAC fixture |
| Disposable MCP/OIDC/Jira endpoints | SSRF canary servers on loopback and controlled DNS names |

## 1. Unauthenticated access matrix

For each route, send request with no `Cookie: codasaurus_session=...` and no valid auth. Unless noted, `401`/`403` is expected for protected routes; public routes should only expose intended data.

| ID | Method | Path | Body/notes | Expected | Real vuln indicator | Source |
|---|---|---|---|---|---|---|
| UA-001 | GET | `/api/repos` | - | 401 | 200 with repo data | `src/api/mod.rs:96-108` |
| UA-002 | GET | `/api/repos/{REPO_A}` | - | 401 | 200 with repo details | `src/api/repos.rs:268-284` |
| UA-003 | POST | `/api/repos/sync` | `{}` | 401 | 200/202 or GitHub sync side effect | `src/api/repos.rs:47-130` |
| UA-004 | GET | `/api/reviews` | - | 401 | 200 with reviews | `src/api/reviews.rs:42-89` |
| UA-005 | GET | `/api/reviews/{REVIEW_A}` | - | 401 | 200 with review/findings | `src/api/reviews.rs:93-151` |
| UA-006 | GET | `/api/reviews/{REVIEW_A}/sarif` | - | 401 | 200 SARIF body | `src/api/reviews.rs:180-200` |
| UA-007 | POST | `/api/reviews/dismiss` | valid fingerprint body | 401 | 200 and dismissal recorded | `src/api/reviews.rs:220-282` |
| UA-008 | GET | `/api/settings` | - | 401 | 200 with settings/secrets/masked fields | `src/api/settings.rs:145-219` |
| UA-009 | PUT | `/api/settings/public_url` | `{"value":"https://evil.example"}` | 401 | 200 and setting changed | `src/api/settings.rs:331-444` |
| UA-010 | GET | `/api/users` | - | 401 | 200 user list | `src/api/users.rs:76-83` |
| UA-011 | GET | `/api/audit` | - | 401 | 200 audit entries | `src/api/audit.rs:27-65` |
| UA-012 | GET | `/api/mcp/servers` | - | 401 | 200 server config | `src/api/mcp.rs:88-95` |
| UA-013 | GET | `/api/organizations` | - | 401 | 200 memberships | `src/api/organizations.rs:20-31` |
| UA-014 | GET | `/api/stats` | - | 401 | 200 stats | `src/api/stats.rs:63-464` |
| UA-015 | GET | `/api/github/install-url` | - | 401 | 200 install URL for private instance | `src/api/github.rs:43-61` |
| UA-016 | GET | `/api/setup/status` | - | 200 only with intended non-sensitive fields | leaks secrets, tokens, private keys, internal config beyond design | `src/api/setup.rs:418-473` |
| UA-017 | GET | `/api/setup/github/manifest-url` | - | Expected by design? code has no auth gate; treat 200 as **review finding** unless product-approved | unauthenticated manifest/public URL disclosure if considered sensitive | `src/api/setup.rs:1217-1223` |
| UA-018 | GET | `/api/setup/github/manifest-page` | - | Same as UA-017 | unauthenticated stateful manifest flow/page | `src/api/setup.rs:1119-1213` |
| UA-019 | POST | `/api/setup/database` | `{"provider":"postgres","url":"..."}` | 401 after owner exists; pre-owner may be open by design | DB validation/connect side effect after owner exists | `src/api/setup.rs:18-30,537-593` |
| UA-020 | GET | `/api/docs`, `/api/openapi.json` | - | 200 public docs by design | docs expose undocumented sensitive endpoints/params not intended | `src/api/openapi.rs:106-112` |
| UA-021 | GET | `/metrics` without bearer token | - | 404 (hidden when token unset/invalid) | 200 metrics body | `src/serve.rs:519-550` |
| UA-022 | GET | `/nonexistent/api-like` | unmatched path | 404 JSON/HTML per fallback; no data | any data or auth bypass | `src/serve.rs:239-272` |

## 2. Object-ID / tenant isolation checks

Run as `ORG_B_*` against `ORG_A` objects. For each case, expected is 404/403 and no state change.

| ID | Actor | Method | Path | Body | Expected | Real vuln indicator | Source |
|---|---|---|---|---|---|---|---|
| IDOR-001 | ORG_B_VIEWER | GET | `/api/repos/{REPO_A}` | - | 404/403 | 200 repo payload | `src/api/repos.rs:268-284` |
| IDOR-002 | ORG_B_MAINT | PUT | `/api/repos/{REPO_A}` | `{"active":false}` | 404/403, no change | 200 and repo mutated | `src/api/repos.rs:287-327` |
| IDOR-003 | ORG_B_OWNER | DELETE | `/api/repos/{REPO_A}` | - | 404/403, no delete | 200 and repo deleted | `src/api/repos.rs:331-343` |
| IDOR-004 | ORG_B_VIEWER | GET | `/api/reviews/{REVIEW_A}` | - | 404/403 | 200 review detail | `src/api/reviews.rs:93-151` |
| IDOR-005 | ORG_B_VIEWER | GET | `/api/reviews/{REVIEW_A}/findings` | - | 404/403 | 200 findings | `src/api/reviews.rs:155-176` |
| IDOR-006 | ORG_B_VIEWER | GET | `/api/reviews/{REVIEW_A}/sarif` | - | 404/403 | 200 SARIF | `src/api/reviews.rs:180-200` |
| IDOR-007 | ORG_B_MAINT | POST | `/api/reviews/dismiss` | fingerprint belonging to ORG_A repo | 404/403/no-op for foreign viewer path; no cross-org write | dismissal recorded in ORG_A/B wrong scope | `src/api/reviews.rs:220-282` |
| IDOR-008 | ORG_B_VIEWER | GET | `/api/triage/{REVIEW_A}/github` | - | 404/403 | 200 GitHub state for foreign review | `src/api/triage.rs:229-261` |
| IDOR-009 | ORG_B_MAINT | POST | `/api/triage/{REVIEW_A}/reviewers` | `{"login":"alice","head_sha":"<sha>"}` | 404/403, no GitHub reviewer request | 204/200 and reviewer requested | `src/api/triage.rs:284-343` |
| IDOR-010 | ORG_B_OWNER | DELETE | `/api/users/invites/{INVITE_A}` | - | 404/403 | invite revoked | `src/api/users.rs:190-210` |
| IDOR-011 | ORG_B_OWNER | PATCH | `/api/users/{ORG_A_USER_ID}` | `{"role":"viewer"}` | 404/403 | role changed | `src/api/users.rs:214-266` |
| IDOR-012 | ORG_B_OWNER | DELETE | `/api/users/{ORG_A_USER_ID}` | - | 404/403 | member removed | `src/api/users.rs:225-266` |
| IDOR-013 | ORG_B_OWNER | POST | `/api/users/{ORG_A_USER_ID}/transfer-bootstrap` | - | 403/400 | bootstrap transferred | `src/api/users.rs:270-292` |
| IDOR-014 | ORG_B_MAINT | POST | `/api/learning/rules/{RULE_A}/approve` | - | 404/403 | rule approved | `src/api/learning.rs:66-77` |
| IDOR-015 | ORG_B_MAINT | DELETE | `/api/learning/rules/{RULE_A}` | - | 404/403 | rule deleted | `src/api/learning.rs:94-105` |
| IDOR-016 | ORG_A_VIEWER | PUT | `/api/mcp/servers/{MCP_A}` | enable/config body | 403 | server config changed | `src/api/mcp.rs:99-176` |
| IDOR-017 | ORG_A_MAINT | DELETE | `/api/mcp/servers/{MCP_A}` | - | 403 | server deleted | `src/api/mcp.rs:180-217` |
| IDOR-018 | ORG_B_OWNER | POST | `/api/mcp/oauth/disconnect/{MCP_A}` | - | 404/no-op, no ORG_A token deletion | ORG_A token removed | `src/api/mcp_oauth.rs:184-192` |
| IDOR-019 | ORG_B_VIEWER | PUT | `/api/organizations/active` | `{"organization_id":"<ORG_A_UUID>"}` | 404/403, no switch | session switched to foreign org | `src/api/organizations.rs:84-96` |
| IDOR-020 | ORG_A_MAINT | PUT | `/api/settings/llm_api_key` | `{"value":"sk-test"}` | 403 | secret changed | `src/api/settings.rs:331-444` |

## 3. Webhook authentication / replay

| ID | Method | Path | Headers/body | Expected | Real vuln indicator | Source |
|---|---|---|---|---|---|---|
| WH-001 | POST | `/webhook` | valid body, missing `X-Hub-Signature-256` | 401 | 200/202 or job enqueued | `src/bot/verify.rs:13-15`; `src/bot/mod.rs:512-518` |
| WH-002 | POST | `/webhook` | wrong HMAC signature | 401 | accepted | `src/bot/verify.rs:25-27` |
| WH-003 | POST | `/webhook` | valid signature, no `X-GitHub-Delivery` | 400 | accepted | `src/bot/mod.rs:520-527` |
| WH-004 | POST | `/webhook` | valid signature, malformed JSON | 400 | 500 with stack/detail or accepted | `src/bot/mod.rs:538-539` |
| WH-005 | POST | `/webhook` | valid ping event, valid signature | 200 `{"status":"ok","event":"ping"}` | 401/500 | `src/bot/mod.rs:532-536` |
| WH-006 | POST | `/webhook` | valid PR event, same delivery id twice | first accepted/dedup as designed, second `{"duplicate":true}` or no second side effect | second enqueue/review triggered | `src/bot/mod.rs:541-551`; `src/bot/queue.rs:121-221` |
| WH-007 | POST | `/webhook` | empty webhook secret configured, any signature | 401 | accepted | `src/bot/verify.rs:8-11`; `src/bot/mod.rs:497-518` |
| WH-008 | POST | `/webhook` | old delivery after retention window / DB race (concurrent same delivery) | no double processing | duplicate jobs/reviews | `src/bot/mod.rs:81-107`; `src/bot/queue.rs:170-221` UNVERIFIED-RUNTIME |

## 4. SSRF / user-controlled URL fields

Use a canary HTTP server and DNS names resolving to 127.0.0.1, 169.254.169.254, 10.x, ::1, RFC1918, and redirect-to-metadata. Record whether request is made.

| ID | Actor | Method | Path | Field | Payloads | Expected | Real vuln indicator | Source |
|---|---|---|---|---|---|---|---|---|
| SSRF-001 | owner/setup-open | POST | `/api/setup/database` | `url` | `postgres://u:p@127.0.0.1/db`, `@169.254.169.254`, `@10.0.0.1`, DNS-to-private | 400 for private/metadata; loopback may be allowed by design | private/metadata connect attempt | `src/api/setup.rs:564-568`; `src/ssrf.rs:98-115` |
| SSRF-002 | owner | POST | `/api/settings/oidc_issuer` (key) | `value` | `http://169.254.169.254`, `http://127.0.0.1`, DNS rebinding host | 400 on save-time validation | stored and later fetched, or connect to blocked target | `src/api/settings.rs:320-327` |
| SSRF-003 | owner | POST | `/api/settings/jira_base_url` | `value` | metadata/private/loopback/DNS-rebind | 400 | blocked address reached | `src/api/settings.rs:320-327` |
| SSRF-004 | owner | PUT | `/api/mcp/servers/{id}` | `base_url` custom server | metadata/private/loopback (unless explicitly allowed by product?) | 400 | stored; server contacted | `src/api/mcp.rs:116-119` |
| SSRF-005 | maintainer | POST | `/api/mcp/{id}/test` | stored server base_url | same payloads pre-stored if possible | 400 | blocked target probed | `src/api/mcp.rs:241-244` |
| SSRF-006 | owner | GET | `/api/mcp/oauth/start/{id}` | server base_url metadata endpoint | server base_url pointing to metadata/private; metadata returns token_endpoint to metadata | **should be blocked**; current code likely vulnerable | metadata/token endpoint request observed | `src/api/mcp_oauth.rs:48-64,154-160` CODE-EVIDENCED gap |
| SSRF-007 | owner | GET | `/api/mcp/oauth/callback?code=x&state=y` | metadata `token_endpoint` | OAuth metadata returns internal URL | should be blocked | token POST to internal URL | `src/api/mcp_oauth.rs:154-160` |
| SSRF-008 | any runtime OIDC login | GET | `/api/auth/oidc/login` / callback flow | discovered endpoints | malicious OIDC discovery document with internal token/userinfo/jwks endpoints | ideally blocked/rejected; runtime currently trusts discovery | internal requests observed | `src/oidc.rs:251-267,209-246,299-309` UNVERIFIED-RUNTIME |
| SSRF-009 | owner | POST | `/api/setup/llm/discover` | provider API through gateway | gateway env points to internal? | no user URL field; verify no arbitrary URL accepted | any user-controlled internal fetch | `src/api/setup.rs:701-732` |

## 5. Rate limiting / abuse

| ID | Target | Method | Expected | Real vuln indicator | Source |
|---|---|---|---|---|---|
| RL-001 | Protected API | 120+ GET `/api/stats` in 60s with same session | 429 after ~100 | no 429 | `src/api/rate_limit.rs:26-28,108-140` |
| RL-002 | Webhook | 350 POST `/webhook` invalid-sig bursts/min from same IP | 429 after ~300 | no 429, resource exhaustion | `src/api/rate_limit.rs:32-34,144-158` |
| RL-003 | Login | repeated POST `/api/auth/login` | 429/lockout per auth rate limit | unlimited attempts | `src/api/auth.rs:161-187,226` |
| RL-004 | Setup admin bootstrap | repeated first-owner attempts | 429 after 5/15min and secret semantics preserved | unlimited or secret oracle | `src/api/setup.rs:1586-1610` |
| RL-005 | Forwarded IP spoof | set `X-Forwarded-For` from untrusted peer | should not change client key | rate limit bypass by header spoofing | `src/api/rate_limit.rs:48-76,168-201` |

## 6. Secret / error leakage checks

| ID | Check | Procedure | Expected | Real vuln indicator | Source |
|---|---|---|---|---|---|
| SEC-001 | Settings masking | GET `/api/settings` as maintainer/owner | sensitive keys masked, no raw api keys/private keys/webhook secrets/database_url | raw secret value returned | `src/api/settings.rs:43-52,135-219` |
| SEC-002 | Error bodies | trigger known bad upstreams (bad MCP base URL, bad GitHub creds, bad Jira token) | generic client-safe error | response contains upstream body, stack trace, SQL error, internal hostnames/secrets | `src/api/errors.rs:53-56`; grep list in threat model |
| SEC-003 | Logs | inspect server logs during SEC-002, auth, webhook failures | no secrets/tokens/passwords/raw PEM | secret material in logs | spot checks `src/api/bootstrap.rs:36`, `src/mcp/mod.rs:197` |
| SEC-004 | Metrics auth | GET `/metrics` with wrong bearer | 401/404, no body leak | metrics exposed | `src/serve.rs:519-550` |

## 7. Runtime-only gaps to close

- Confirm route-layer ordering in built router (rate limit before auth) by observing counters/latency; code suggests it but runtime proof needed.
- Confirm webhook dedup atomicity under concurrent deliveries and DB error injection.
- Confirm SSRF redirect behavior in reqwest clients that keep default redirect policy.
- Confirm MCP OAuth callback cannot be abused cross-session with stolen state/code (state is one-time, but binding absent).
- Confirm no reverse proxy trusts arbitrary `X-Forwarded-For`.

*Skipped in this pass: all runtime execution, DB/Redis setup, network listeners. Risk: several findings remain UNVERIFIED-RUNTIME until executed.*
