# Release Readiness — status: PARTIAL

**One-line status:** PARTIAL — at backend HEAD `7293b13` (frontend pin `b713aec`) every locally runnable gate exited 0 on 2026-11-30: `cargo fmt --all -- --check`, `cargo sort --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo check --all-targets --locked`, `cargo test --locked` (13 targets, **581 passed**, 0 failed), `cargo machete`, `cargo audit` with the three documented ignores (1 allowed warning: chrono unmaintained), `cargo build --release --locked`, frontend `npm run lint` / `npm test` (155 passed) / `npm run build`, and real-backend browser E2E 3/3 live with 36 real HTTP calls plus 3/3 `ERR_CONNECTION_REFUSED` with the server down. `cargo-deny` is BLOCKED locally (binary absent); the E2E suite is not in CI and the branch has no upstream, so CI has never run on this tree. RLS (`0059`) is deliberately unshipped and its ADR preconditions remain open. This is not a release-ready declaration. See `RELEASE_READINESS_REPORT.md` for the full decision record.

Scope of evidence: final gate executed on 2026-11-30 against backend HEAD `7293b13` and frontend pin `b713aec`, on a fresh disposable database at `127.0.0.1:55432` (never the shared `codasaurus` DB). Exact commands, exit codes and every test result line are in `TEST_EVIDENCE.md` ("Final gate at 7293b13") and `RELEASE_READINESS_REPORT.md`. The per-fix table below retains its historical code-read evidence; those named tests were executed as part of the full suite, not re-run individually in the documentation pass.

## Verified in code (proving test identified; not executed here)

| Fix | What is in code | Proving test (exists at file:line) | Command to prove it |
|---|---|---|---|
| O-01 offline probe | `src/llm/mod.rs:46-48`, `src/api/setup.rs:980` | `check_connection_refuses_when_offline_without_network` — `src/llm/mod.rs:419` | `cargo test --locked check_connection_refuses_when_offline_without_network` |
| O-02 MCP OAuth SSRF/timeout | `src/api/mcp_oauth.rs:48-70,155,184-192` | `metadata_url_loopback_is_rejected_before_request`, `token_endpoint_guard_rejects_loopback` — `src/api/mcp_oauth.rs:238,263` | `cargo test --locked token_endpoint_guard` |
| O-03 registry honesty | `src/registry/mod.rs:36-38,247-290`; detectors | `lookup_error_emits_unverified_info` — `src/detectors/license_drift.rs:191`; `lookup_error_emits_unverified_info` — `src/detectors/dependency_confusion.rs` | `cargo test --locked lookup_error_emits_unverified_info` |
| O-04 duplicate PR reviews | `src/bot/review/pipeline.rs:1322-1399`, `src/bot/review/github.rs:531-570` | `review_publish_posts_once_and_reconciles_after_ambiguous_failure` — `src/bot/review/pipeline.rs:1940` (local stub) | `cargo test --locked review_publish_posts_once_and_reconciles_after_ambiguous_failure` |
| O-04 duplicate issue comments | `src/bot/review/github.rs:281-317,347-384,430-474` | `failed_stored_patch_reconciles_to_marked_comment_without_creating` — `github.rs:736`; `missing_stored_id_reconciles_to_marked_comment_without_creating` — `:751`; `no_markered_comment_creates_once_with_marker` — `:766` | `cargo test --locked reconciles_to_marked_comment` |
| O-05 graceful drain | `src/serve.rs:139-158`, `src/bot/mod.rs:191-227`, `src/bot/worker.rs:22-25,118-180` | `worker_exits_promptly_on_signal_and_stops_claiming` — `worker.rs:616`; `in_flight_job_completes_during_shutdown` — `:660` | `cargo test --locked in_flight_job_completes_during_shutdown` |
| O-06 lease horizon | `src/bot/queue.rs:355-366`, `src/bot/worker.rs:106-110,150` | `heartbeat_extension_matches_claim_for_large_timeout` — `worker.rs:550`; `heartbeat_extends_lease_by_requested_horizon` — `queue.rs:758` (DB-gated) | `cargo test --locked heartbeat_extension_matches_claim_for_large_timeout` |
| O-08 error leakage | `src/api/errors.rs:58-62`; no `.internal(` remains in `src/api/` | `upstream_error_never_echoes_internal_detail` — `src/api/errors.rs:98` | `cargo test --locked upstream_error_never_echoes_internal_detail` |
| O-09 Jira redirect SSRF | `src/bot/repo_context.rs:378-384` | `issue_tracker_client_does_not_follow_redirects` — `src/bot/repo_context.rs:790` (local stub) | `cargo test --locked issue_tracker_client_does_not_follow_redirects` |
| O-10 manifest gate | `src/api/setup.rs:1140,1238` | `public_endpoints_setup_status_and_github_manifest` — `tests/full_backend.rs:510` (DB-gated) | `cargo test --locked --test full_backend public_endpoints_setup_status_and_github_manifest` |
| O-11 OAuth owner binding | `src/api/mcp_oauth.rs:137-148`, `src/db/mcp_oauth.rs:49-59` | `mcp_oauth_callback_rejects_another_users_pending_state` — `tests/full_backend.rs:3222` (DB-gated) | `cargo test --locked --test full_backend mcp_oauth_callback_rejects_another_users_pending_state` |
| O-12 `/api` catch-all | `src/api/mod.rs:90-96` | `public_endpoints_spa_fallback_and_api_404` — `tests/full_backend.rs:443` (DB-gated) | `cargo test --locked --test full_backend public_endpoints_spa_fallback_and_api_404` |

## Not verified

- **No test was run in this pass** (documentation-only scope; cargo not invoked). Every command above is a command to run, not a recorded PASS.
- DB-gated tests in `tests/full_backend.rs` and `tests/postgres_smoke.rs` require a dedicated `CODASAURUS_TEST_DATABASE_URL`; none were executed here. Per repository instructions they clear `review_jobs`, so they must not target a live database.
- **Full `review_pr_with_options` E2E**: no test calls that function (`src/bot/review/pipeline.rs:48`). The idempotency proof covers only `publish_pr_review`; comments, checks and persistence in one run are unproven (`INCOMPLETE_FEATURES.md` item 2, `REVIEW_E2E_SPEC.md` is still a spec, not an implementation).
- **Real GitHub publication**: check-run creation has no idempotency key and is reconciled on the next execution (`src/bot/github_extra.rs:347-348`); inline finding comments still fail open to a possible duplicate when the comment list fails (`src/bot/review/github.rs:237-243`).
- **Live OIDC/ZITADEL**, semantic retrieval effectiveness, learning-rule effect on emitted findings, readiness fail-closed branches, detector named assertions for 10 inline-only detectors, and `graph.rs`/`slop.rs` tests: see `INCOMPLETE_FEATURES.md` items 6, 8, 9, 10, 11.
- **Live cross-tenant negative suite**: no longer uncovered — `tests/cross_tenant_isolation.rs` exists and passed 10/10 on a fresh database (`MULTI_ORG_CONTRACT_PLAN.md` §10). The `/api/v1` + OpenAPI compatibility-diff gate is still uncovered (`INCOMPLETE_FEATURES.md` items 3, 16); items 3's multi-org gap is superseded by item 1 above.

## Head moved during this pass

Another session committed `9546a98` (O-09 Jira redirect fix) after the dispatch-time HEAD `626c6bf`; it is verified and folded into the tables above. The O-07 backpressure work then landed as `07b6c93`, the tracker redirect fallback was closed in `ef03940`, and the frontend pointer moved in `6d9965d` to pin `9704884`; the issue register was reconciled at `dcb63bb`. O-07 is now FIXED there with in-tree tests identified by name, not executed in this documentation pass.

## Open blockers

1. **No CI run on this tree.** The branch has no upstream and nothing was pushed; every PASS above is local. `actionlint`, the Docker build, the DCO job and `cargo-deny` have no evidence at HEAD `7293b13`.
2. **`cargo-deny` is BLOCKED locally** (binary absent, exit 127 on version probe). Licenses/bans/sources policy is unverified at this HEAD; CI installs it.
3. **Real-backend E2E is not a gate.** It is Chromium-only, has 3 journeys (sign-in, wrong-password control, workspace lifecycle), covers neither the full dashboard nor real GitHub/OIDC, and is not wired into `.github/workflows/ci.yml`. The backend review lifecycle is covered by Rust tests, not the browser suite.
4. **RLS (migration `0059`) is unshipped.** ADR-0002:25-26 preconditions (non-owner application role, per-transaction GUC, RLS negative test) remain open. See `MULTI_ORG_CONTRACT_PLAN.md` §10.
5. **Multi-org installation-claiming is verified only against the `cfg(test)` fake** (`src/api/github.rs:539,589`, `"test-jwt"`), never a real GitHub App.
6. **MCP tool-name gate is a prefix heuristic with no operator allowlist** (`src/mcp/mod.rs:20-76`, `:219`, `src/llm/mod.rs:38`). CAP-10 is unmet; no issue register row covers it.
7. **O-13, O-16, O-18 and O-19 remain OPEN** in `ISSUE_REGISTER.md`; see `RELEASE_READINESS_REPORT.md` §5 for unfixed audit findings and live-integration gaps.

## Known unshipped items (explicitly out of this release)

1. **Multi-org contract — implemented; only RLS stays out of scope.** `MULTI_ORG_CONTRACT_PLAN.md` is now an implementation record, superseding the earlier "remains a plan / hardcodes `DEFAULT_ORGANIZATION_ID`" text (which described HEAD `5ce3521`). Landed: `0054_tenant_contract_expand.sql` (nullable `review_github_checks.organization_id`, `installation_claim_tokens`, `installation_tombstones`, `organization_config`), `0055_tenant_contract_backfill.sql` (checkpoint org from `reviews`), `0056_review_checkpoint_ownership.sql` (NOT NULL plus composite PK/FK `(organization_id, review_id)`), `0057_membership_trigger_cutover.sql` (per-transaction `codasaurus.explicit_membership = 'on'` opt-out so a second-org user is not auto-enrolled into bootstrap — the rehearsal proved the `0034:13-35`/`0048:7-29` trigger made org B sessions default to the instance workspace, `src/db/sessions.rs:105,113`), and `0058_drop_bootstrap_constraints.sql` (13 `legacy_bootstrap_organization` CHECKs and 23 `organization_id` DEFAULTs dropped, `to_regclass`-guarded). The installation claim flow and second-org settings/invites are in the same tree. Targeted DB tests on fresh disposable databases passed with 0 failed: `organization_migration` 1, `cross_tenant_isolation` 10, `api::github::tests` 4, `db::invites::tests` 2; an earlier rehearsal with the CHECKs temporarily absent proved `cross_tenant_isolation` 9/9. **Row-level security is deliberately not shipped**: `0059` was not written, the ADR-0002:25-26 preconditions (non-owner application role, per-transaction GUC, test #9) remain open, and no RLS exists in `migrations/` or `src/`. The full release gate run is pending (plan §10); this item is kept here only to record that RLS remains unshipped.
2. **Real-backend browser E2E** — the config and spec now exist: `codasaurus-frontend/playwright.real.config.ts` and `codasaurus-frontend/src/tests/e2e-real/critical-journey.real.spec.ts`, pinned at `937c91f`, proven 2/2 live against a real backend (`2 passed (7.3s)`) and 2/2 failing with `net::ERR_CONNECTION_REFUSED` when the server is down (`TEST_EVIDENCE.md`, "Real-backend browser E2E: live proof and full gate"). It is **not** wired into `.github/workflows/ci.yml`, so it is not a release gate, and it covers local password sign-in only. Preserved from the earlier item: full review completion still needs a GitHub fake boundary, and `REVIEW_E2E_SPEC.md` is still unimplemented. The earlier `TEST_EVIDENCE.md:47,82,223` statements that the only Playwright spec mocks `**/api/**` and that no real-backend config exists are superseded by this entry; those historical lines are left unedited for the record.
3. **MCP operator allowlisting** — OPEN. `src/mcp/mod.rs:20` states the name heuristic "is the only tool-name gate; the real controls are which servers are enabled, per-repo `checks.mcp_tools`, and offline mode", and `fn is_write_tool` (`src/mcp/mod.rs:21-76`) is that gate. It lowercases the name and splits on `_`, requiring a write prefix to lead an underscore-separated segment (`lower.split('_').any(|segment| segment.starts_with(prefix))`, `:70-75`), so camelCase-joined and suffix forms pass as read-only: `issueComment`, `file_append` and `jira_issue_transition` are all classified read-only. Tool metadata is also discarded — only the name survives at `src/mcp/mod.rs:219` (`let name = tool.get("name")?.as_str()?;`) — and the resulting name-only list is sent to LiteLLM with `"require_approval": "never"` (`src/llm/mod.rs:38`). This is not the capability/risk classification and operator allowlist CAP-10 requires (`FEATURE_INVENTORY.md` MCP row). No `ISSUE_REGISTER.md` row covers it; this item is the record.

## Final gate at `7293b13` (2026-11-30)

Fresh disposable DB `codasaurus_finalgate_20261130`, Redis `127.0.0.1:6379`, `DATABASE_URL` unset for tests; E2E used a second fresh DB `codasaurus_e2e_final_20261130`. Every locally runnable command exited 0:

| Command | Exit | Key output |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | No output |
| `cargo sort --check` | 0 | `Checking codasaurus...` |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | `Finished dev profile ... in 0.79s`, no warnings |
| `cargo check --all-targets --locked` | 0 | `Finished dev profile ... in 0.22s` |
| `cargo test --locked` | 0 | 13 `test result:` lines, 581 passed, 0 failed, 0 ignored |
| `cargo machete` | 0 | No unused dependencies found |
| `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` | 0 | 1590 advisories, 410 crates, 1 allowed warning (chrono unmaintained); yank check timed out |
| `cargo build --release --locked` | 0 | `Finished release profile [optimized] ... in 2m 47s` |
| `npm run lint` / `npm test` / `npm run build` | 0 / 0 / 0 | warnings only; 15 files / 155 tests; `built in 488ms` |
| `npx playwright test --config playwright.real.config.ts` | 0 | `3 passed (7.5s)`, `REAL_HTTP_CALLS count=36` |
| Server-down control (`SKIP_E2E_WEBSERVER=1`, port 3199) | 1 (expected) | `3 failed`, all `net::ERR_CONNECTION_REFUSED` |
| `cargo-deny check licenses bans sources` | NOT RUN | binary absent locally |

The full suite was run twice against the same DB and passed both times (581/0 each); the historical claim that `tests/full_backend.rs:3431` fails on reuse was not reproduced. See `TEST_EVIDENCE.md` and `RELEASE_READINESS_REPORT.md`.
