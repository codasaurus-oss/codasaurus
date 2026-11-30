`# Review publication E2E test specification`

Scope: specify (not implement) the missing end-to-end proof that `review_pr_with_options` publishes a review to GitHub. Ranked High in `docs/release-v1/INCOMPLETE_FEATURES.md:13-17`; no test currently calls that function (`INCOMPLETE_FEATURES.md:15-16`, `FEATURE_INVENTORY.md:22`).

Citations were read from the working tree at branch `hardening/2026-11-29`, HEAD `5ce3521`, while another session held the build. A few files were being edited concurrently; re-check line numbers before implementing if they drift. Nothing here was executed (read-only task).

---

## 1. Seam verdict: MUST BE ADDED at the orchestration level (partial unit seams already exist)

**Headline: there is no way today to point a full `review_pr_with_options` run at a local server.** Every GitHub URL in the pipeline is a hardcoded `https://api.github.com` literal, and the shared clients are plain `reqwest::Client` statics with no base URL (`src/bot/review/github.rs:14-29`, `src/bot/auth.rs:10-18`). A search across `src/` found no `GITHUB_API_BASE` and no GitHub base-URL override; the only `api_base` knobs are for the LLM gateway (`src/llm/gateway.rs:19`) and setup discovery (`src/api/setup.rs:66`).

**Partial seams already present; reuse them, do not reinvent:**

1. `post_or_update_comment_inner` takes `api_base: &str` and is already driven against a local axum stub by three unit tests (`src/bot/review/github.rs:385-394`, stub at `:490-555`, calls at `:563-579`). The public wrapper `post_or_update_comment` passes the literal `"https://api.github.com"` (`github.rs:344-367`, literal at `:360`) — and that wrapper is what the pipeline calls (`src/bot/review/pipeline.rs:12`, `:128`, `:1135`, `:1168`, `:1612`, `:1632`, `:1673`).
2. `publish_check_run` takes `repository_url: &str` and is already tested against a local axum server (`src/bot/github_extra.rs:266-275`, test at `:537-634`, injected base at `:606-614`). Its caller `ReviewCheck::publish` hardcodes the base (`github_extra.rs:243-263`, literal at `:256`), and the pipeline calls that (`pipeline.rs:201`).
3. `tests/production_hardening.rs:380-388` constructs `reqwest::Client::new()` pointed at `http://127.0.0.1:1/nope` and calls a **test-local** `github_request` helper. It is a fail-cleanly probe, **not** a reusable GitHub client factory or fake; nothing there points production code at a local server. Do not build on it.

**Minimal seam to add (smallest diff, zero production behaviour change):** add one `pub(crate) fn github_api_base() -> &'static str` beside the existing GitHub URL constants in `src/util/github.rs` (already imported by `github.rs:9-11`) and replace the hardcoded base in every pipeline-reachable call site with it. Default must be exactly `https://api.github.com` when unset, so real behaviour is byte-identical.

Choose one override mechanism:
- **Env form (chosen):** helper reads `GITHUB_API_BASE` via `std::env::var`, falling back to the literal. The test sets it once before spawning the fake; no new API surface. Risk: a runtime env knob on a security-sensitive URL.
- **`#[cfg(test)]` OnceLock form (safer, one setter):** same helper, override installable only from tests. Slightly more code, no production env knob.

**Call sites that must use the helper (exact list, dependency order):**

| # | Function | Hardcoded URL |
| - | -------- | ------------- |
| 1 | `fetch_pull_request` | `src/bot/review/github.rs:41` |
| 2 | `fetch_pr_files` | `src/bot/review/github.rs:172` |
| 3 | `posted_inline_fingerprints` | `src/bot/review/github.rs:204` |
| 4 | `review_exists` | `src/bot/review/github.rs:397` |
| 5 | `post_or_update_comment` | `src/bot/review/github.rs:360` (inner already takes base at `:385`) |
| 6 | `post_pr_review` | `src/bot/review/pipeline.rs:1378` |
| 7 | `ReviewCheck::publish` | `src/bot/github_extra.rs:256` (`publish_check_run` already takes base) |
| 8 | `request_pull_reviewers` | `src/bot/github_extra.rs:120` |
| 9 | `apply_labels` / `ensure_labels_exist` | `src/bot/github_extra.rs:429`, `:459` |
| 10 | `patch_pull_request` | `src/bot/github_extra.rs:73` |
| 11 | `suggest_reviewers` | `src/bot/review/reviewers.rs:48` |
| 12 | related-PR collector | `src/bot/related_prs.rs:276`, `:304` |
| 13 | readiness GitHub state | `src/bot/readiness.rs:181`, `:209` |
| 14 | `mine_pr_comment_feedback` | `src/learning/mine.rs:146`, `:148` |
| 15 | linked issues | `src/bot/repo_context.rs:260` |
| 16 | Contents API fetches | `src/bot/github_files.rs:111`, `:179`, `:223` |
| 17 | PR commits fetch | `src/bot/review/pipeline.rs:330` |
| 18 | auto-fix review POST | `src/bot/review/llm.rs:232` (disabled in the fixture, but route it) |

Items 1-7 are mandatory for the minimal fixture; 8-18 are needed if a catch-all cannot absorb them. With a direct `review_pr_with_options` call (recommended), the installation-token endpoint `src/bot/auth.rs:67` is **not** in scope.

**Must NOT change:** `next_github_link` (`github.rs:349-378`) pins pagination to `api.github.com` over HTTPS as an SSRF guard. Keep it pinned; the fake must never emit a `Link: ... rel="next"` header (all lists fit one page in the fixture). Do not widen this guard for the test.

---

## 2. Fixture, in dependency order

**Placement (important).** `review_pr_with_options` is `pub(crate)` (`pipeline.rs:48`), re-exported as `pub(crate)` (`src/bot/review/mod.rs:16`), and `db::test_database_url()` is `#[cfg(test)] pub(crate)` (`src/db/mod.rs:352-367`). An integration test under `tests/` can call neither. **The test must be a `#[tokio::test]` in an inline `#[cfg(test)] mod tests` inside `src/bot/review/pipeline.rs`** — the existing module at `:1701-1814` is the template. This is the single biggest obstacle to a conventional `tests/*.rs` E2E.

1. **Postgres pool.** `let pool = db::create_pool(&db::test_database_url()).await?;` (`db/mod.rs:218`, helper at `:353-367`). Needs `CODASAURUS_TEST_DATABASE_URL` pointing at a disposable DB, distinct from `DATABASE_URL` (`db/mod.rs:354-365`); the existing checkpoint test uses this at `pipeline.rs:1711-1712`.
2. **Bot pool + org.** `bot::set_config_pool(pool.clone())` (`src/bot/mod.rs:234-236`); `CONFIG_POOL` is a `OnceLock` (`:141`), so set once per test binary. Use `db::DEFAULT_ORGANIZATION_ID = "00000000-0000-4000-8000-000000000001"` (`db/mod.rs:25`); the org row comes from `migrations/0033_organization_foundation.sql`.
3. **Repo row.** Use explicit SQL rather than `db::repos::create_repo`: that helper's INSERT omits `organization_id` (`src/db/repos.rs:120-149`) and defaults `active = false` (`:85-87`), while the pipeline requires `active = true` and `github_id == pr["base"]["repo"]["id"]` (`pipeline.rs:76-93`). Unique name via `uuid`.

```sql
INSERT INTO repos (organization_id, github_id, full_name, owner, name, default_branch,
                   installation_id, private, active, config_json)
VALUES ('00000000-0000-4000-8000-000000000001', 4242, $1, 'acme', 'e2e', 'main',
        99, FALSE, TRUE, $2)
RETURNING id;
```

`config_json` is parsed at `src/config.rs:710-750` with policy knobs at `src/bot/policy.rs:83-105`. Recommended value to suppress costly side paths: `{"llm_enabled":false,"auto_labels":false,"auto_review_diff":false,"auto_approve":false,"request_reviewers":false,"create_check_run":true,"pr_title_fix":"off","detectors":{"guidelines":false,"dependency_vulns":false}}`. `create_check_run` and `request_reviewers` default to `true` (`policy.rs:19-27`); keep check runs on — that is the point of the test. `readiness.enabled` also defaults to `true` (`src/config.rs:341-358`) and no `*_enabled` mapping disables it (`config.rs:570-595`) — **unverified whether any setting can turn it off**; the fake must serve its two GET routes (section 3).
4. **Installation row (optional).** Only when testing through `get_installation_token` (`src/bot/auth.rs:20-44`): needs `github_installations(id=99, organization_id=default, status='active')` (`installations.rs:48-61`) plus a generated RSA PEM for `create_app_jwt` (`src/github_jwt.rs:42-58`); dev-dep `rsa` and generation pattern at `github_jwt.rs:75-78`. **Recommended: skip this** — the function receives `token: &str` directly (`pipeline.rs:49`), so pass a fake token and avoid JWT/token exchange entirely.
5. **Review state.** `ReviewState::for_organization(&pool, org)` (`src/state.rs:36-41`) or `from_pool` (`:32-34`). The pipeline claims the SHA itself (`pipeline.rs:104-144`); do **not** pre-claim in the happy path. For the lease-lost case, overwrite `reviewed_commits.lease_owner` from the fake's handler (columns at `state.rs:120-129`, `:177-199`).
6. **PR payload.** `WebhookPayload::for_pull_request(Some(json!({...})))` (`src/bot/mod.rs:337-356`); required keys: `number`, `title`, `body`, `draft:false`, `user.login`, `head.sha`, `head.ref`, `base.sha`, `base.ref`, `base.repo.id = 4242` (read at `pipeline.rs:62-71`, `:86`, `:180-181`, `:1357-1359`). Include one finding-producing file with a non-empty `patch` and `line > 0` so the PR-review path and check annotations are exercised (`pipeline.rs:830-862`, `github.rs:59-79`). Use `head_sha = "review-head"` like the existing test (`pipeline.rs:1722`).
7. **Options + app id.** `ReviewOptions::default()` (`pipeline.rs:30-39`); `app_id = "5"` (parsed at `github_extra.rs:258`, used as check-run lookup filter at `:282-284`). No LLM config row needed (`pipeline.rs:1235` is skipped with `llm_enabled=false`).
8. **Rows created by the run, not the fixture:** `reviews` + `findings` via `persist_review` (`pipeline.rs:1339-1367` → `persist.rs:4-70`), the `review_github_checks` checkpoint (`migrations/0045_review_github_check_checkpoint.sql:2-5`), `review_comments` slot IDs (`github.rs:369-378`), `reviewed_commits` completion (`state.rs:170-199`), and an audit row (`persist.rs:69`).

**Verdict: the fixture can be built entirely from existing helpers** — `db::create_pool`, `db::test_database_url`, `bot::set_config_pool`, `ReviewState`, `WebhookPayload::for_pull_request`, `build_review_check`, plus the SQL pattern already at `pipeline.rs:1714-1720`. No migration and no new dev-dependency.

---

## 3. Fake GitHub server: required routes

**Implementation pattern (reuse; no new dependency):** there is no `wiremock`/`httpmock`/`mockito` in `Cargo.toml:91-97` (dev-deps: `rand`, `rand10`, `rsa`, `tempfile`, `tower`, `http-body-util`). `axum` is a normal dependency (`Cargo.toml:46`). Two working in-tree axum stubs: `src/bot/review/github.rs:487-555` (logs `(method, path, body)`, binds `127.0.0.1:0`, `tokio::spawn(axum::serve)`, `Drop` aborts) and `src/bot/github_extra.rs:551-595` (same, plus query assertions and scenario prefixes). Copy that shape, adding the query string to the log: `Arc<Mutex<Vec<(String, String, String, serde_json::Value)>>>`. Fallback handler returns `[]` for GET and `{"id": N}` for POST so unasserted reads never block the run. Return 200/201; avoid 5xx except in the failure case (retries are `api_default()` = 3 attempts, 1000 ms base, `src/retry.rs:22-26`).

Publish-critical writes (the ones assertions must check):

| # | Method + path (relative to base) | Body / response | Producer |
| - | -------------------------------- | --------------- | -------- |
| W1 | `POST /repos/{repo}/issues/{pr}/comments` | in `{"body"}` with slot markers `<!-- codasaurus:overview:v1 -->` (`markdown.rs:416`), `context:v1` (`:679`), `checks:v1` (`:744`); responds `{"id": N}` | `github.rs:385+` via `pipeline.rs:1612,1632,1673` |
| W2 | `PATCH /repos/{repo}/issues/comments/{id}` | in `{"body"}`, 200; only when a slot id already exists (`github.rs:301-321`) | retry/reconcile case |
| W3 | `POST /repos/{repo}/pulls/{pr}/reviews` | in `{"commit_id","body","event","comments"}` (`pipeline.rs:1064-1069`); 200 JSON | `post_pr_review`, `pipeline.rs:1370-1399`, called at `:1089` |
| W4 | `GET /repos/{repo}/commits/{sha}/check-runs?check_name=Codasaurus&filter=latest&per_page=100[&app_id=5]` | `{"total_count":0,"check_runs":[]}` → create branch (`github_extra.rs:277-291`, `:337-344`) | `ReviewCheck::publish` |
| W5 | `POST /repos/{repo}/check-runs` | in `{"status":"completed","conclusion":...,"name":"Codasaurus","head_sha":...,"output":{title,summary,annotations}}` (`github_extra.rs:313-345`); 200 | create branch |
| W6 | `PATCH /repos/{repo}/check-runs/{id}` (+ optional `GET /repos/{repo}/check-runs/{id}/annotations`) | reconciling branch (`github_extra.rs:317-335`, `:358-392`) | retry branch |

Reads that must answer correctly (a fallback covers the rest):

| Method + path | Response | Source |
| ------------- | -------- | ------ |
| `GET /repos/{repo}/pulls/{pr}` | PR JSON with `head.sha` and `base.repo.id`; must stay `"review-head"` on the happy path | `github.rs:32-50`, via `confirm_review_target` (`pipeline.rs:1301-1322`) at `:242`, `:867`, `:197` |
| `GET /repos/{repo}/pulls/{pr}/files?per_page=100&page=1` | `[{"filename":"src/example.rs","patch":"..."}]`; short page stops pagination (`github.rs:182-186`) | `pipeline.rs:226` |
| `GET /repos/{repo}/pulls/{pr}/comments?per_page=100&page=1` | `[]` — allows inline comments; a `fingerprint: ` marker suppresses them (`github.rs:204-233`) | `pipeline.rs:812` |
| `GET /repos/{repo}/issues/{pr}/comments?per_page=40` | `[]` | `learning/mine.rs:145-152` |
| `GET /repos/{repo}/pulls/{pr}/commits` | `[{"commit":{"message":"chore: fixture"}}]` | `pipeline.rs:330-377` |
| `GET /repos/{repo}/commits?path=...&per_page=3` | `[]` (no reviewers / related PRs) | `reviewers.rs:47-49`, `related_prs.rs:275-277` |
| `GET /repos/{repo}/commits/{head}/check-runs?per_page=20` | `{"check_runs":[]}` | `readiness.rs:180-203` |
| `GET /repos/{repo}/pulls/{pr}/reviews?per_page=100` | `[]` | `readiness.rs:209-232` |
| fallback GET (`/issues/*`, `/contents/*`, `/commits/{sha}/pulls`) | `[]` / 404; swallowed by `unwrap_or_default` at `pipeline.rs:420-433` | `repo_context.rs:260`, `github_files.rs:111,179,223`, `related_prs.rs:304` |

Count: **9 route patterns need explicit behaviour; ~8 more are absorbed by the catch-all; 17 distinct patterns exist in the full pipeline.** Of these, **3 writes fire on the happy path** (W1, W3, W5); W2/W6 fire in retry/reconcile cases.

---

## 4. Assertions that prove publication

**Happy path** (single call; fake log + DB):
- Return value is `Ok(ReviewRunOutcome::Handled)` (`pipeline.rs:194-214`, `:1298`).
- Log has **exactly one** W3 PR-review POST with `commit_id == "review-head"`, non-empty `comments` whose entries carry `path`, `line`, `side:"RIGHT"`, and a `body` containing `fingerprint: ` (`pipeline.rs:854-861`), plus `event` from `concern::review_event` (`:1042`).
- Log has W1 issue-comment POSTs carrying the overview and checks slot markers (`markdown.rs:416,744`) — at least two, three if `context_comment_body` returns `Some` (`pipeline.rs:1631-1641`).
- Log has **exactly one** W5 check-run POST with `name == "Codasaurus"`, `head_sha == "review-head"`, `status == "completed"`, `conclusion` matching `build_review_check` (`github_extra.rs:173-225` — `action_required` for a blocking finding), and non-empty `output.annotations`.
- Order in the log: issue-comment POSTs → PR-review POST → check-runs lookup GET → check-run POST. Structural: comments at `pipeline.rs:1011-1034`, review POST at `:1089`, persist at `:1196-1208`, check publish inside `finish_review` at `:1209` → `:194-214`.
- DB: one `reviews` row for `(repo_id, pr_number, head_sha)` with `status IN ('passed','failed')` and findings rows (`persist.rs:21-52`); `review_comments` has one row per slot with the fake's IDs (`github.rs:369-378`); `reviewed_commits.status == 'completed'` with unchanged `lease_owner` (`state.rs:177-199`); **the `review_github_checks` row is gone** — its DELETE shares the successful-completion CTE (`state.rs:183-187`).

**Case 2 — retry after failed comment create (duplicate prevention):**
- Fake returns 500 once on the first W1 walkthrough POST (or set `CODASAURUS_RETRY_MAX_ATTEMPTS=1` and `CODASAURUS_RETRY_BASE_DELAY_MS=10`, read at call time in `retry.rs:22-26`) so the first call returns `Err`.
- Call again with the same payload/token after resetting only the fake's failure switch. Assert across both calls: **one** W3 PR-review POST (second pass sees `review_exists == true` via `GET /pulls/{pr}/reviews`, `pipeline.rs:1071-1088`) and **one** W5 check-run POST (reconciled via the lookup, `github_extra.rs:277-344`); the walkthrough is created once and later slot writes use W2 PATCH against the stored ID (`github.rs:354`, `:369-378`); inline findings are not duplicated when the fake reports the posted fingerprint (`github.rs:223-227`, `pipeline.rs:850`). DB ends with `reviewed_commits.status='completed'` and no pending checkpoint.
- Do not change retry semantics to make this pass.

**Case 3 — lease lost after publish (must not double-post):**
- In the fake's W5 handler, flip `reviewed_commits.lease_owner` for the `(repo/pr/head)` row to a different UUID (or delete the row) before returning 200 — simulating another worker reclaiming the lease during publication.
- `finish_review` then calls `state.complete_sha` (`pipeline.rs:208-212`), which enforces `lease_owner` equality (`state.rs:177-199`). Assert `Err` whose message contains `"review SHA claim ownership lost"` (`state.rs:197`).
- Assert the log still has exactly **one** W3 and **one** W5: publication happened once and is not retried inside the invocation. Assert the `review_github_checks` row **remains** (DELETE is guarded by the same `completed` CTE, `state.rs:183-187`) so the next run resumes via `pending_github_check` (`pipeline.rs:217-223`) and re-publishes only the check — never comments or PR review. This is the no-double-post proof.
- Distinct from case 2: case 2 proves idempotency after a *failed* write; case 3 after a *successful* write with a lost lease.

---

## 5. Commands (for the implementer to run; not run in this investigation)

```bash
cd /Users/lohit/Developer/codasaurus
export CODASAURUS_TEST_DATABASE_URL='postgres://codasaurus:codasaurus@127.0.0.1:5432/codasaurus_test'
export CODASAURUS_RETRY_MAX_ATTEMPTS=1 CODASAURUS_RETRY_BASE_DELAY_MS=10
# narrow gate first (inline test, so --lib is required)
cargo test --locked --lib bot::review::pipeline::tests::review_publication_e2e -- --nocapture
# after green
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked          # dedicated CODASAURUS_TEST_DATABASE_URL + REDIS_URL
```

Per `AGENTS.md`, tests clear `review_jobs`: never point `CODASAURUS_TEST_DATABASE_URL` at a live instance, and run the narrow test before the full suite.

---

## 6. Unverified / deliberate unknowns

- Whether `repos.organization_id` and the state-table organization columns still carry a DB default: migration `0033_organization_foundation.sql:83-95` installs them dynamically and `0050/0052` drop some defaults. The spec writes `organization_id` explicitly, so this does not block implementation.
- Whether `context_comment_body` returns `Some` for the minimal patch fixture: assertions allow 2 or 3 slot comments; `markdown.rs:662-722` decides.
- Whether any setting disables readiness checks: no `readiness_enabled` mapping found in `config.rs:570-595`; the fake serves its two GETs regardless.
- `review_exists` (`github.rs:383-427`) matches reviews whose `commit_id` equals the head SHA; case 2 must return one with no body (marker `None`) per `:408-419`.
