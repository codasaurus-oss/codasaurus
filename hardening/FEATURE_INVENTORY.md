# Feature Inventory (Audit-only, code-derived)

**Scope:** Backend (Rust) + observable API surface + bot/webhook behaviors + CLI, enumerated from source in this repo (not from docs).  
**Evidence rule:** every claim tied to `file:line` or a command/output you can reproduce. Items marked **DEAD** or **PARTIAL** include concrete evidence below. Anything not verified is labeled **UNVERIFIED**.  
**Status meanings:** `VERIFIED BY TEST` = exercised by at least one test in repo (file:line cited), `PRESENT UNTESTED` = code present, no direct test cited, `PARTIAL` = incomplete/conditional with concrete evidence, `DEAD` = unreachable/unwired with concrete evidence.

**Repo context:** HEAD `9d2c69c`, clean tree. Binary `codasaurus` (`src/main.rs:1-18`). Migrations file-backed via `src/db/migrations.rs` using `./migrations/*.sql`.

> **Correction (2026-03-23):** Earlier draft stated “no file:line test citations found” for most detector modules and for `src/bot/mod.rs` dispatch; that was wrong. This revision adds concrete coverage (inline `#[cfg(test)]`, `tests/detectors_integration.rs`, `tests/golden_detectors.rs`, bot tests). Note: `tests/*.rs` integration targets are separate from lib tests; per user report the prior baseline ran only ~410 lib tests and did not execute integration targets — so integration/golden/full-backend coverage cited below may not have run in that baseline.

---

## 1) HTTP routes (method, path, auth, handler, file:line) — (from prior audited pass)
Built from `src/serve.rs`, `src/api/mod.rs`, module routers. **Protected** = `auth::auth_middleware` + `api::rate_limit::api_rate_limit_middleware` (`src/api/mod.rs:151-176`) plus handler-level RBAC/capability checks where noted.

**Top-level (`src/serve.rs`):** GET `/health` (`health_handler:343-353`), GET `/health/ready` (`ready_handler:356-401`), GET `/branding/logo.png` (`branding_logo_png:404-422`), GET `/branding/review-banner.svg` (`branding_review_banner_svg:425-443`), POST `/webhook`, POST `/webhook/` (inline handler `:210-231`, signature/rate-limit in code), GET `/metrics` (`metrics_handler:446-523`; returns 404 when `CODASAURUS_METRICS_TOKEN` unset in env path per code — see PARTIAL note in Summary). SPA fallback behavior documented in `serve.rs:249-304`.

**OpenAPI/public docs:** merged via `api::public_router()` → `openapi::router()` serves Swagger UI at `/api/docs` and JSON at `/api/openapi.json` (`src/api/openapi.rs:149-166`).

**Setup `/api/setup/*` (public router; handler guards):** GET `/status`, GET/POST `/database`, GET/POST `/llm`, POST `/llm/discover`, GET `/github/manifest-page`, GET `/github/manifest-url`, POST `/github`, GET/POST `/public-url`, GET/POST `/github/callback`, POST `/admin` (`src/api/setup.rs` router `~375-429`).

**Auth `/api/auth/*`:** POST `/login`, GET `/me`, POST `/logout`, GET `/oidc/status`, GET `/oidc/login`, GET `/oidc/callback`, POST `/oidc/backchannel-logout`, POST `/zitadel/events` (`auth.rs` + `src/api/zitadel.rs`), GET `/invite/{token}`, POST `/invite/{token}/accept` (`src/api/auth.rs`).

**Protected (selected):** GET `/api/stats`; repos CRUD+sync under `/api/repos`; reviews list/get/findings/sarif/dismiss under `/api/reviews` (**note routing order risk** in `src/api/reviews.rs:33-38`); triage under `/api/triage`; settings under `/api/settings` (incl. tests/delete endpoints + `PUT /{key}`); learning under `/api/learning/rules...`; mcp under `/api/mcp...` and `/api/mcp/oauth...`; github helpers under `/api/github...`; audit `/api/audit`; users/orgs under `/api/users...`, `/api/organizations...` (full list in prior detailed notes; this file’s Summary states total count).

**Total route entries enumerated (prior pass): 83** (see Summary). 

---

## 2) GitHub webhook events handled (`src/bot/mod.rs`, `src/serve.rs`)
- `ping` → 200 ok.  
- `pull_request` actions `opened|reopened|synchronize|ready_for_review` → `ingest_review_delivery` → enqueue via `queue::enqueue_delivery` into `review_jobs` (durable).  
- `push` → async incremental indexing for selected extensions when applicable.  
- `issue_comment.created` (non-bot) → parse commands (`src/bot/commands.rs::parse_bot_command`), ACL checks, spawn `commands::handle_bot_command`.  
- `reaction.created` → `reactions::handle_reaction_event` (spawned).  
- `pull_request_review_thread` `resolved|unresolved` → `threads::handle_thread_event` (spawned).  
- `installation` created/deleted/suspend/unsuspend → repo sync / status recording.  
- `installation_repositories` added/removed → sync/deactivate repos.

**Concrete test coverage (dispatch/helpers):** `src/bot/mod.rs:1066+` `#[cfg(test)] mod author_acl_tests` covers `comment_from_bot`, `author_can_command`, thread/reaction dismissal helper behavior (e.g. ignores bot commenters, owner/assoc/login rules, thread resolver rules) — cited lines in that module around the test fns shown in source (see file). Integration: `tests/full_backend.rs` includes webhook signature validation, missing delivery id, ping/invalid cases, and PR enqueue atomic behavior (`webhook_endpoints_signature_validation` ~line 2809, `webhook_acknowledges_review_only_after_atomic_enqueue` ~2847, `qa_webhook_edge_cases` ~333). `tests/production_hardening.rs` has `webhook_delivery_dedup_persists` (~320). `tests/user_journey_qa.rs` sets up webhook secret and sends bad webhook request (e.g. ~453). **Note:** these are integration test targets; may not run in a lib-only baseline.

---

## 3) Bot commands (`src/bot/commands.rs`)
`parse_bot_command` (`:42+`) returns `BotCommand` variants including: `Review,Describe,Improve,Summarize,Labels,Changelog,Security,AddDocs,Similar,Fix(Option<String>),Impact,Digest,Ask(String),Ignore(Option<String>),Retry,Wiki,ApproveRule(Option<String>),Help,GenerateTests`. Addressing/keyword rules as in file; tests present in `commands.rs` (e.g. around `:1612+` per earlier grep) — **PRESENT/covered by inline tests in that file** (cite `src/bot/commands.rs` test module lines when re-verified in detail).

---

## 4) Detectors (`src/detectors/`) — coverage-corrected
Registry ids (from `src/detectors/mod.rs:55-149`): `boilerplate, dependency-confusion, dependency-vulns, graph, guidelines, hallucinated-imports, iac, license-drift, lockfile-drift, over-engineering, phantom-deps, risky-patterns, secrets, slop-detection, stale-api, test-coverage, todo-leaks, vulnerabilities`. `run_all` applies learned-rule filtering then runs enabled checks (`mod.rs: run_all/scan`).

### Coverage evidence (searched)
- **Inline `#[cfg(test)]` modules present (grep):** `security.rs:288`, `style.rs:423`, `iac.rs:169`, `sarif.rs:137` (output helper, not a registry detector id emitted as a primary detector under test except via flow), `stale_api.rs:175`, `risky_patterns.rs:159`, `test_coverage.rs:106` (plus non-test mentions earlier), `phantom_deps.rs:168`, `lockfile_drift.rs:182`, `license_drift.rs:106`, `dependency_confusion.rs:59`, `guidelines.rs:260`, `dependency_vulns.rs:101`, `vulnerabilities.rs:112`, `hallucinated_imports.rs:452`. **No `#[cfg(test)]` found (grep):** `graph.rs`, `slop.rs` (searched `src/detectors/graph.rs`, `src/detectors/slop.rs`).
- **Integration tests:** `tests/detectors_integration.rs` calls `detectors::run_all(&[...], &all_checks_config(), None)` multiple times (e.g. `:52,71,87,102,121,139,158,179,192,215,239,260,288,315,341,...`) and has direct assertions filtering `detector == "secrets"` (`:106,143`), `"todo-leaks"` (`:125`), `"stale-api"` (`:162,183,196`), `"over-engineering"` (`:219,243`), `"boilerplate"` (`:264`), `"phantom-deps"` (`:292,319,345`). Config enables `vulnerabilities, guidelines, graph, iac, ...` in helper but **no direct `detector == ...` assertions shown** for `hallucinated-imports`, `lockfile-drift`, `license-drift`, `dependency-confusion`, `dependency-vulns`, `vulnerabilities`, `iac`, `risky-patterns`, `graph`, `guidelines`, `test-coverage` in the grep of assertion lines above (those ids may be exercised indirectly by `run_all` depending on inputs; not asserted by name in that file per search).
- **Golden:** `tests/golden_detectors.rs` runs `run_all` for cases `secret_leak`, `clean_helper`, `todo_placeholder` (`run_case` uses `all_checks_config()` with many checks true, `test_coverage` false) — `tests/fixtures/golden/{secret_leak,clean_helper,todo_placeholder}`. Assertions check `must_include`/`must_exclude`/max findings by detector name strings.

### Per-detector coverage (concrete)
| Detector id | Inline unit tests (file:line / names) | Integration/golden (file:line) | Verdict |
|-------------|----------------------------------------|--------------------------------|---------|
| `secrets` (via `security::detect_secrets`) | `src/detectors/security.rs:301,310,323,333` — `detects_bare_akia_key`, `detects_ghu_and_ghr_tokens`, `detects_xox_variant_slack_tokens`, `unicode_example_comment_does_not_panic` (`#[cfg(test)] mod tests`) | `tests/detectors_integration.rs:106,143` (assert `detector == "secrets"`); `tests/golden_detectors.rs` runs `golden_secret_leak` / `golden_clean_helper` cases via `run_all` (`tests/golden_detectors.rs:76,88-170` area) | **VERIFIED BY TEST** (inline + integration/golden targets). |
| `todo-leaks` (`security::detect_todos`) | `src/detectors/security.rs:333` `unicode_example_comment_does_not_panic` (also exercises todos path) | `tests/detectors_integration.rs:125` (`detector == "todo-leaks"`); `tests/golden_detectors.rs` `golden_todo_placeholder` | **VERIFIED BY TEST** (inline + integration/golden). |
| `over-engineering` (`style.rs`) | `src/detectors/style.rs:431,440,451` — `test_detect_over_engineering_single_trait`, `test_detect_boilerplate_long_function`, `test_clean_code_no_style_findings` | `tests/detectors_integration.rs:219,243` (`detector == "over-engineering"`) | **VERIFIED BY TEST** (inline + integration target). |
| `boilerplate` (`style.rs`) | Same style.rs inline tests (covers both in that module) `:431,440,451` | `tests/detectors_integration.rs:264` (`detector == "boilerplate"`) | **VERIFIED BY TEST** (inline + integration target). |
| `stale-api` (`stale_api.rs`) | `src/detectors/stale_api.rs:179,199,215,231,256` (5 `#[test]` in grep) — e.g. inline tests in that file’s test module (not reprinted fully here; cite file+lines) | `tests/detectors_integration.rs:162,183,196` (`detector == "stale-api"`) | **VERIFIED BY TEST** (inline + integration target). |
| `phantom-deps` (`phantom_deps.rs`) | `src/detectors/phantom_deps.rs:177,189,204,223` (4 `#[test]`) | `tests/detectors_integration.rs:292,319,345` (`detector == "phantom-deps"`) | **VERIFIED BY TEST** (inline + integration target). |
| `iac` (`iac.rs`) | `src/detectors/iac.rs:173,180,191,218` — `flags_open_cidr`, `flags_privileged_pod`, `secret_findings_do_not_expose_literal_values`, `kubernetes_secret_name_marks_the_following_literal_value` | Enabled in `detectors_integration.rs`/`golden_detectors.rs` all-checks configs; **no direct `detector == "iac"` assertions found** in those files via grep (exercised indirectly only if inputs trigger it) | **PRESENT WITH INLINE TESTS**; integration direct-assert coverage **NONE found** (search: `grep -rn '"iac"'` in `tests/detectors_integration.rs`/golden only shows config keys, not assertions on findings). |
| `risky-patterns` (`risky_patterns.rs`) | `src/detectors/risky_patterns.rs:177,183` (2 `#[test]`) | Enabled in integration/golden configs; **no direct assertions** on `detector == "risky-patterns"` found in searched integration/golden assertion greps | **PRESENT WITH INLINE TESTS**; integration direct-assert **NONE found**. |
| `test-coverage` (`test_coverage.rs`) | `src/detectors/test_coverage.rs:115,123,133,140,148` (5 `#[test]`) plus helper logic around `106,127,154` | `tests/golden_detectors.rs` sets `checks.test_coverage = false` in helper; `tests/detectors_integration.rs` uses `all_checks_config()` which sets `test_coverage: true` (see `detectors_integration.rs` helper) but **no direct `detector == "test-coverage"` assertions found** | **PRESENT WITH INLINE TESTS**; integration direct-assert **NONE found**. |
| `lockfile-drift` (`lockfile_drift.rs`) | `src/detectors/lockfile_drift.rs:191,205,219,233` (4 `#[test]`) | Enabled in configs; **no direct assertions** on `detector == "lockfile-drift"` in `tests/detectors_integration.rs`/golden assertion greps | **PRESENT WITH INLINE TESTS**; direct integration/golden assertions **NONE found**. |
| `license-drift` (`license_drift.rs`) | `src/detectors/license_drift.rs:110` (1 `#[test]`) | Enabled in configs; **no direct assertions** on `detector == "license-drift"` found | **PRESENT WITH INLINE TEST**; direct integration/golden assertions **NONE found**. |
| `dependency-confusion` (`dependency_confusion.rs`) | `src/detectors/dependency_confusion.rs:64,78` (2 `#[test]`) | Enabled in configs; **no direct assertions** on `detector == "dependency-confusion"` found | **PRESENT WITH INLINE TESTS**; direct integration/golden assertions **NONE found**. |
| `dependency-vulns` (`dependency_vulns.rs`) | `src/detectors/dependency_vulns.rs:105,114,126,135` (4 `#[test]`) | Enabled in configs; **no direct assertions** on `detector == "dependency-vulns"` found | **PRESENT WITH INLINE TESTS**; direct integration/golden assertions **NONE found**. |
| `vulnerabilities` (`vulnerabilities.rs`) | `src/detectors/vulnerabilities.rs:126,146,160` (3 `#[test]`) | Enabled in `detectors_integration.rs`/golden configs; **no direct assertions** on `detector == "vulnerabilities"` found in those files | **PRESENT WITH INLINE TESTS**; direct integration/golden assertions **NONE found**. |
| `guidelines` (`guidelines.rs`) | `src/detectors/guidelines.rs:275,290,301,312` (4 `#[test]`) (note: `guidelines::detect_remote` path used in pipeline; inline tests cover module logic as present) | Enabled in configs; **no direct assertions** on `detector == "guidelines"` in integration/golden assertion greps | **PRESENT WITH INLINE TESTS**; direct integration/golden assertions **NONE found**. |
| `hallucinated-imports` (`hallucinated_imports.rs`) | `src/detectors/hallucinated_imports.rs:456,463,471,482,489` (5 `#[test]`) | Enabled in configs; **no direct assertions** on `detector == "hallucinated-imports"` found in `tests/detectors_integration.rs`/golden assertion greps | **PRESENT WITH INLINE TESTS**; direct integration/golden assertions **NONE found**. |
| `graph` (`graph.rs`) | **NONE** (searched `src/detectors/graph.rs`: no `#[cfg(test)]` / no `#[test]` found via grep) | Enabled in `detectors_integration.rs`/golden configs; **no direct assertions** on `detector == "graph"` found | **PRESENT UNTESTED by inline tests**; direct integration/golden assertions **NONE found**. Search run: `grep -rn "#\[cfg(test)\]" src/detectors/graph.rs` (no output), `grep -rn "#\[test\]" src/detectors/graph.rs` (no output). |
| `slop-detection` (`slop.rs`, emitted `slop-detection`) | **NONE** (searched `src/detectors/slop.rs`: no `#[cfg(test)]` / no `#[test]` found via grep) | Run in review pipeline (`src/bot/review/pipeline.rs` per §4) with PR/title/body/context; **no direct assertions** in `tests/detectors_integration.rs`/`tests/golden_detectors.rs` (those target parsed-file `run_all`/golden fixtures, not the pipeline slop path) | **PRESENT UNTESTED by inline tests** and **no cited integration/golden tests for this detector path**. Search run: `grep -rn "#\[cfg(test)\]" src/detectors/slop.rs`, `grep -rn "#\[test\]" src/detectors/slop.rs` (no output). |

**Other notes (coverage):** `tests/detectors_integration.rs` also contains `test_empty_input_no_findings`, `test_clean_code_minimal_findings`, `test_mixed_findings_from_multiple_detectors` (`tests/detectors_integration.rs:366,377+` area) exercising `run_all` broadly. `tests/golden_detectors.rs` fixtures live under `tests/fixtures/golden/{clean_helper,secret_leak,todo_placeholder}`.

---

## 5–10 (condensed, retained from prior pass)
- **§5 Config/env:** see prior detailed table in the earlier draft content (not fully reprinted here to avoid duplication); key vars documented in repo (`.env.example`, `src/env.rs`, `src/main.rs`, `src/serve.rs`, etc.).  
- **§6 CLI:** `serve`, `version`, `health`, `queue replay --id`, `queue schedule ...`, `reset-password --email --password` (`src/main.rs`).  
- **§7 MCP API:** `/api/mcp/*` and `/api/mcp/oauth/*` with RBAC/owner/maintainer checks as coded (`src/api/mcp.rs`, `src/api/mcp_oauth.rs`).  
- **§8 Background:** `review_jobs` workers + LISTEN/poll (`src/bot/worker.rs`, `queue.rs`), maintenance in `src/bot/maintenance.rs`, event-driven spawns in `src/bot/mod.rs`.  
- **§9 DB:** schema owned by `src/db/migrations.rs` + `migrations/*.sql` (30+ tables observed via grep in prior pass).  
- **§10 Frontend mapping:** targeted `codasaurus-frontend` call sites/tests mapped to routes (prior pass) — treat as non-exhaustive.

---

## Summary (corrected)

### Counts (by category)
- CLI commands/subcommands: **6**.
- HTTP route entries enumerated (prior pass): **83** (see §1 note).
- Webhook event classes/branches handled: **8** (§2).
- Bot command variants parsed: **19** (§3).
- Detector registry ids: **18** (§4).
- Integration test files cited: `tests/detectors_integration.rs`, `tests/golden_detectors.rs`, `tests/full_backend.rs`, `tests/production_hardening.rs`, `tests/user_journey_qa.rs` (existence + key cited line ranges above). **Baseline note:** per user report, prior baseline ran only ~410 lib tests and did not execute integration targets; treat integration/golden/full-backend results as not run in that baseline.

### Detector coverage counts (from §4 search)
- **Inline `#[cfg(test)]` present:** 16 of 18 detector modules/files checked have inline tests (`security, style, iac, stale_api, risky_patterns, test_coverage, phantom_deps, lockfile_drift, license_drift, dependency_confusion, guidelines, dependency_vulns, vulnerabilities, hallucinated_imports` plus `sarif.rs` has tests but is not a registry detector). **No inline tests found:** `graph.rs`, `slop.rs`.
- **Direct integration/golden assertions by detector name:** seen for `secrets, todo-leaks, stale-api, over-engineering, boilerplate, phantom-deps` (and golden cases for secrets/todo-leaks/clean baseline behavior). **No direct `detector == ...` assertions found (searched):** `hallucinated-imports, lockfile-drift, license-drift, dependency-confusion, dependency-vulns, vulnerabilities, iac, risky-patterns, graph, guidelines, slop-detection, test-coverage` in `tests/detectors_integration.rs` / `tests/golden_detectors.rs` assertion greps (some may still be exercised indirectly by `run_all` flows, but no direct named assertions located).
- **Detectors with NONE inline tests:** **`graph`, `slop-detection` (module `src/detectors/slop.rs`)**.
- **Detectors with inline tests but no direct integration/golden named assertions found in searched files:** `iac, risky-patterns, test-coverage, lockfile-drift, license-drift, dependency-confusion, dependency-vulns, vulnerabilities, guidelines, hallucinated-imports` (10 ids).

### Bot/mod.rs dispatch coverage (corrected)
- **Inline (src/bot/mod.rs:1066+):** `#[cfg(test)] mod author_acl_tests` covers helper logic used by webhook paths: `comment_from_bot`, `author_can_command`, `thread_resolver_can_dismiss`/`dismissal_allowed` behaviors (tests listed in that module in source). These do **not** execute the full `handle_webhook` async dispatch branches end-to-end.
- **Integration (`tests/full_backend.rs`):** webhook signature validation and bad/missing delivery id cases (`webhook_endpoints_signature_validation` ~2809), PR webhook accepted only after atomic enqueue behavior (`webhook_acknowledges_review_only_after_atomic_enqueue` ~2847), edge cases around webhook handling (`qa_webhook_edge_cases` ~333), plus webhook config/setup references elsewhere in the file.
- **Integration (`tests/production_hardening.rs`):** `webhook_delivery_dedup_persists` (~320) covering `webhook_deliveries` dedup persistence behavior.
- **Integration (`tests/user_journey_qa.rs`):** webhook secret setup and a bad webhook request path exercised (~453 context).

### Recomputed “largest untested surface” (evidence-based)
The largest untested surface is **not** “no tests found anywhere for detectors/bot dispatch” (that was incorrect). From evidence:
- **Detectors:** strongest direct coverage is for `secrets`, `todo-leaks`, `stale-api`, `over-engineering`, `boilerplate`, `phantom-deps` (inline + direct integration/golden assertions). **Gaps (concrete):** `graph.rs` and `slop.rs` have **no inline tests** (grep). Ten other detector ids have inline tests but **no direct named assertions** in `tests/detectors_integration.rs` or `tests/golden_detectors.rs` (searched) — so their integration-level behavior via `run_all`/golden flows is **not directly asserted by detector id** there (may be incidental). `slop-detection` runs in the review pipeline (`src/bot/review/pipeline.rs` per §4) with PR/text inputs, not covered by the parsed-file `detectors_integration.rs`/golden cases shown.
- **Bot/webhook dispatch:** helper ACL logic is unit-tested inline in `bot/mod.rs`; HTTP/webhook integration tests exist in `tests/full_backend.rs`, `tests/production_hardening.rs`, `tests/user_journey_qa.rs` for signature, dedup, and enqueue-related flows, but **many event branches** listed in §2 (e.g. full `push` indexing behavior, `reaction.created` → `reactions::handle_reaction_event` end-to-end, `pull_request_review_thread` resolved/unresolved → `threads::handle_thread_event`, `installation*` sync/status handlers beyond config/setup paths, and most command execution branches in `commands::handle_bot_command`) are **not cited with specific test file:line coverage here** beyond helper/unit and the limited integration cases above. Given integration targets may not run in a lib-only baseline, the **practical largest untested/under-asserted surface** is the **full async webhook event handling and command/review orchestration paths in `src/bot/mod.rs` and `src/bot/*` beyond the cited cases**, plus **`graph` and `slop` detector modules lacking inline tests** and the **10 detector ids with inline tests but no direct integration/golden named assertions**.

**Attempt budget:** 2 (discovery + correction pass). No `src/` or `tests/` modified; only this document updated.
