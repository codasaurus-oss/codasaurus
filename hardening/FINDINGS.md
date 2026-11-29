# Hardening Findings

Target: `/Users/lohit/Developer/codasaurus`  
Branch: `hardening/2026-11-29`  
HEAD: `9d2c69c`

## F-001: issue-tracker redirect policy

- **Severity:** P2 (latent SSRF / redirect-handling gap; exploitability constrained by role, redirect target behavior, and limited observable output)
- **Confidence:** STRONGLY SUPPORTED

### Summary

The Jira issue-tracker fetch path in `src/bot/repo_context.rs` builds a reqwest client with an 8s timeout but **no explicit redirect policy** (`src/bot/repo_context.rs:378-383`). It therefore inherits reqwest 0.12.28's default `Policy::limited(10)`. The initial Jira base URL is validated with `crate::ssrf::validate_http_url(...)` before the request (`src/bot/repo_context.rs:442-444`), but that guard validates only the initial URL string/literal host; it does not revalidate redirect targets. The settings save path does perform `validate_http_url_resolved(...)` for `jira_base_url` (`src/api/settings.rs:311-325`, `:366-368`), which reduces DNS-rebinding risk at save time, but does not cover redirects at fetch time.

This is not by itself a full credential-exfiltration vulnerability: pinned reqwest 0.12.28 strips sensitive headers on cross-host redirects (`Authorization`, `Cookie`, `cookie2`, `Proxy-Authorization`, `WWW-Authenticate`) but preserves them on same-host same-effective-port redirects (`~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/reqwest-0.12.28/src/redirect.rs:239-251`). Jira credentials are attached as HTTP Basic Auth (`src/bot/repo_context.rs:483`), so same-host redirects can forward credentials; cross-host redirects do not forward those stripped headers. Internal-target reachability via redirect remains possible; observable reflection is limited because non-success/error responses are swallowed (`src/bot/repo_context.rs:486-490`), and successful parsed issue content is surfaced into review context as untrusted linked-issue data (`src/bot/repo_context.rs:491-500`, `:694`, `src/llm/prompts.rs:92-102` per prior audit note; prompt-surface not re-executed).

### Lead citation verification

| Citation | Verdict | Evidence |
|---|---|---|
| `src/llm/client.rs:25` — `Policy::none()` | **Correct** | `src/llm/client.rs:22-25` sets `.redirect(reqwest::redirect::Policy::none())` with comment explaining redirect/token risk. |
| `src/llm/gateway.rs:167` — `Policy::none()` | **Correct** | `src/llm/gateway.rs:165-168` builds client with `.timeout(Duration::from_secs(15)).redirect(reqwest::redirect::Policy::none())`. |
| `src/mcp/client.rs:21` — `Policy::none()` | **Correct** | `src/mcp/client.rs:18-22` builds client with timeout/connect_timeout and `.redirect(reqwest::redirect::Policy::none())`. |
| `src/bot/repo_context.rs:378-383` — suspected default redirect policy, used at `:445-465` and `:452-507` | **Correct** | `issue_tracker_client()` at `:378-383` sets only `.timeout(8s)` and builds/fallbacks to `Client::new()`; no `.redirect(...)`. Used at `:445` (Jira) and `:452` (Linear). Fetch spans `:465-504` and `:506-562`. |

### Outbound reqwest client inventory

Scope: every `Client::builder`, `Client::new`, `reqwest::Client::new`, and `reqwest::blocking::Client::builder` in repo (src + tests). "SSRF-guarded?" refers to whether the request target is validated by `src/ssrf.rs` before use; "redirect target revalidated?" is no in all cases because `src/ssrf.rs` has no redirect callback and no reqwest custom redirect policy.

| File:line | Purpose | Redirect policy | Timeout | SSRF-guarded? | Creds attached? | Notes |
|---|---|---|---|---|---|---|
| `src/llm/client.rs:13` | LLM chat completions | `Policy::none()` (`:25`) | 60s / connect 10s | Endpoint safety asserted via `assert_endpoint_safe` in LLM config path (`:5` imports; runtime call not fully traced here) | Bearer/API key in request headers (LLM config) | Explicit redirect disable. |
| `src/llm/gateway.rs:165` | LiteLLM admin gateway | `Policy::none()` (`:167`) | 15s | No SSRF guard observed in constructor; base from env `CODASAURUS_BASE_URL` (`:176`) | `LITELLM_MASTER_KEY` admin key (`:177`, request method) | Env-configured endpoint. |
| `src/mcp/client.rs:18` | MCP JSON-RPC over HTTP | `Policy::none()` (`:21`) | 20s / connect 10s | **Yes, initial URL**: `validate_http_url_resolved(base_url, false)` at `:103-105` before request | Optional bearer `api_key` at `:120-122` | Redirect disabled; good baseline. |
| `src/bot/repo_context.rs:379` | Issue tracker fetch (Jira/Linear) | **Default `Policy::limited(10)`** (no `.redirect`) | 8s | **Initial URL only for Jira**: `validate_http_url(base.trim(), false)` at `:442-444`; no DNS-resolved check at fetch, no redirect-target check. Linear fixed endpoint `https://api.linear.app/graphql` (`:524`) not SSRF-guarded but fixed host. | Jira basic auth (`:483`); Linear `Authorization` header (`:525`) | **F-001 subject.** |
| `src/bot/review/github.rs:15` | GitHub API review client | **Default** (no `.redirect`) | 60s / connect 10s | No SSRF guard; fixed GitHub API host usage | Bearer token | Fixed-host, trusted API. |
| `src/bot/auth.rs:11` | GitHub App auth | **Default** | 30s / connect 10s | No; fixed GitHub host | JWT/bearer | Fixed-host. |
| `src/registry/mod.rs:78` | npm/PyPI/crates.io/OSV registry lookups | **Default** | 8s / connect 5s | No; fixed registry hosts | None | Fixed-host public registries. |
| `src/oidc.rs:209` | OIDC code exchange token request | **Default** | 20s | Issuer validated on settings save (`src/api/settings.rs:608` resolved check observed by grep); no runtime redirect-target check | `client_secret` in form (`:218-220`), access token to userinfo | Endpoints come from discovery; owner-configured issuer. |
| `src/oidc.rs:256` | OIDC discovery | **Default** | 15s | Issuer validated at settings save; no runtime redirect-target check | None | Discovery URL derived from configured issuer. |
| `src/oidc.rs:299` | OIDC JWKS fetch | **Default** | 15s | No runtime SSRF guard observed; JWKS URI from discovery | None | Discovery-controlled endpoint. |
| `src/api/settings.rs:520` | Settings test HTTP client (`http_client`) | **Default** | caller-supplied (10s in observed uses) | Depends on caller; Jira test does resolved SSRF check before request (`:692-694`); GitHub test uses fixed host | Jira basic auth in Jira test (`:700`); GitHub bearer in GitHub test (`:549`) | Reused helper; no redirect policy. |
| `src/api/setup.rs:1462` | Setup HTTP client (`http_client`) | **Default** | caller-supplied (10s/30s observed) | Not observed in this slice; setup flows should be reviewed separately | Depends on use | Used by setup/github callback flows. |
| `src/api/github.rs:112` | Resolve GitHub App slug via `GET /app` | **Default** | 10s | No; fixed GitHub host | Bearer JWT (`:118`) | Fixed-host. |
| `src/api/mcp_oauth.rs:53` | MCP OAuth metadata discovery | **Default** | **None set** (`Client::new()`) | **No SSRF guard observed** in metadata fetch; base URL comes from configured MCP server (`:48-64`) | None | Server-controlled metadata endpoint; no timeout. |
| `src/api/mcp_oauth.rs:154` | MCP OAuth token exchange | **Default** | **None set** (`Client::new()`) | **No SSRF guard observed**; posts to `meta.token_endpoint` from discovery (`:125`, `:155`) | `client_secret` in form when present (`:151-153`); auth code/verifier | Credential-bearing request to discovery-supplied endpoint. |
| `src/main.rs:220` | CLI health check (blocking) | **Default** | 5s / connect 3s | N/A (local CLI to configured host/port) | None | Local health probe. |
| `src/bot/readiness.rs:333` | Test helper (sync readiness evaluation) | **Default** | None (`Client::new()`) | N/A (test) | None | Test-only. |
| `src/bot/github_extra.rs:596` | Test client | **Default** | None | N/A (test) | None | Test-only. |
| `tests/production_hardening.rs:382` | Test client | **Default** | None | N/A (test) | None | Test-only. |

### Pinned reqwest redirect/header behavior (verified)

- **Version:** `reqwest 0.12.28` (`Cargo.lock:2370-2373`, checksum `eddd3ca599c698c8ca3cfa0098a1f4053f7725e4e022fd7f3711945d7bcd1147`; `Cargo.toml:30` requests `0.12` with `blocking,gzip,http2,json,rustls-tls`).
- **Default policy:** `Policy::default()` is `limited(10)` (`reqwest-0.12.28/src/redirect.rs:160-165`, per source read by subagent; not re-read here). 
- **Sensitive header stripping:** `remove_sensitive_headers` strips only on cross-host redirect, where cross-host means different `host_str()` or different `port_or_known_default()` (`reqwest-0.12.28/src/redirect.rs:239-251`, verified directly). Stripped headers: `AUTHORIZATION`, `COOKIE`, `cookie2`, `PROXY_AUTHORIZATION`, `WWW_AUTHENTICATE`. Same-host same-effective-port redirects do **not** strip these headers.
- **Implication:** Jira basic auth is sent in `Authorization`; cross-host redirect would drop it, same-host redirect would keep it. SSRF reachability is not prevented by header stripping.

### Exploit path assessment (F-001)

**Established links:**

1. **URL is owner-configurable.** `jira_base_url` is in `ALLOWED_KEYS` (`src/api/settings.rs:37,106,311`) and setting it requires `require_owner` (`:366-368`). Save-time validation uses `validate_http_url_resolved(..., false)` (`:321-325`). Runtime fetch also reads env `JIRA_BASE_URL` fallback (`src/bot/repo_context.rs:423`). Not any authenticated user; owner/instance-admin class, or env control.
2. **Request is made by server.** `fetch_external_tickets` builds URL `{base}/rest/api/3/issue/{key}` and sends GET with basic auth (`src/bot/repo_context.rs:480-487`).
3. **Initial URL is SSRF-checked, but only as initial non-resolved URL.** `validate_http_url(base.trim(), false)` at `:442-444` rejects bad schemes/metadata/literal blocked IPs per `src/ssrf.rs:18-54,85-87`; it does not resolve DNS and does not validate redirect targets.
4. **Redirects are followed by default client policy.** No `Policy::none()` in `issue_tracker_client()` (`:378-383`); reqwest default allows up to 10 redirects.
5. **Redirect target can be internal.** Because no redirect-target revalidation exists, a redirect from an allowed initial host to an internal/metadata address is not blocked by `ssrf.rs` in this path.

**Partially established / constrained links:**

6. **Credential forwarding:** Jira uses basic auth (`Authorization` header). reqwest 0.12.28 keeps it on same-host same-port redirects, strips it on cross-host redirects. Therefore credential forwarding to an attacker-controlled *different host* is unlikely through normal cross-host redirect; same-host redirect can forward creds. This limits credential exfil but not SSRF.
7. **Observable output:** On success, Jira response is parsed and issue summary/description are included in `IssueContext` (`:491-500`) and flow into `RemoteRepoContext.linked_issues` (`:694`), then into LLM prompt context as untrusted linked issues (`src/llm/prompts.rs:92-102`, per prior audit note). On non-success, fetch returns `None` (`:488-490`); errors are swallowed (`:486-487 .ok()?`). Thus reflection is **conditional**: an internal target must return HTTP success and JSON parseable in the expected Jira shape to be reflected. Blind SSRF/request-forgery remains possible even without reflection.

### What was verified

- Lead citations at HEAD `9d2c69c` by direct file read/grep.
- `issue_tracker_client` construction, Jira/Linear fetch paths, credential attachment, initial URL validation, response handling, and context flow by direct read (`src/bot/repo_context.rs`).
- `ssrf.rs` guard behavior by direct read: string/literal validation and DNS-resolved variants exist; no redirect-target validation/callback.
- `jira_base_url` settings write path requires owner/instance-operator as coded (`src/api/settings.rs:360-368`) and uses `validate_http_url_resolved` at save (`:321-325`).
- Jira settings test endpoint uses resolved SSRF check but still uses default-redirect `http_client` (`src/api/settings.rs:519-524,692-704`).
- All reqwest client constructions located by repo grep for `Client::builder|Client::new|reqwest::Client::new`.
- Pinned reqwest version from `Cargo.lock` and sensitive-header stripping behavior from vendored `reqwest-0.12.28/src/redirect.rs:239-251`.

### What could not be verified (read-only constraints)

- No runtime PoC executed (no server, no DB, no cargo test/build). Exploitability of redirect-to-internal-target was not demonstrated end-to-end.
- Did not fully trace every client table row's request destinations/credential semantics beyond nearby code; some rows are marked from construction + local context and should be treated as STRONGLY SUPPORTED, not runtime-proven.
- Did not confirm `src/llm/prompts.rs:92-102` in this pass; that citation is carried from the prior audit/subagent report and should be rechecked before external reporting.
- Did not assess network egress filters, Kubernetes/network policies, or deployed SSRF mitigations outside repo code.
- Did not confirm whether any upstream proxy/gateway blocks private IP redirects.

### Minimal later fix direction (do not implement)

1. **Disable redirects for issue-tracker client** in `src/bot/repo_context.rs:378-383`: add `.redirect(reqwest::redirect::Policy::none())`, matching LLM/MCP/Gateway hardening. If redirects are required, use a custom policy that revalidates every hop target with `crate::ssrf::validate_http_url_resolved(..., false)` and caps hops tightly.
2. **Revalidate resolved target at fetch time**: replace or supplement `validate_http_url` at `src/bot/repo_context.rs:442-444` with `validate_http_url_resolved` (async) before request, as done in settings test/save paths.
3. **Apply same policy to settings test clients** where user-configured URLs are fetched (`src/api/settings.rs:519-524`, Jira/other URL-based tests) — either `Policy::none()` or redirect-target validation.
4. **Audit MCP OAuth clients** (`src/api/mcp_oauth.rs:53,154`): add timeout, redirect policy, and SSRF validation for metadata/token endpoints; treat discovery-supplied `token_endpoint` as untrusted input before posting `client_secret`.
5. **Add regression tests** proving redirects to loopback/private/metadata targets are rejected for issue-tracker URL fetch path and settings URL tests.

### Verdict

**F-001 is STRONGLY SUPPORTED as a real redirect/SSRF-hardening gap, not a confirmed credential-exfiltration bug.** The missing `Policy::none()` on the issue-tracker client is a concrete regression-hardening gap because the initial URL is owner-configurable, only initially validated, and the client follows default redirects. The strongest provable risk is server-side request forgery via redirect to an internal target with conditional/limited response reflection; credential forwarding to a cross-host attacker is mitigated by reqwest 0.12.28 header stripping, while same-host redirects remain a narrower concern.
