# Release Readiness — status: PARTIAL

**One-line status:** PARTIAL — at backend HEAD `48f0e14` (frontend pin `9704884`) the register marks O-01/02/03/04/05/06/07/08/09/10/11/12/15/17 FIXED with named tests in-tree, but nothing was executed in this documentation pass (frontend fixes are in the submodule, several backend tests are DB-gated), O-13/16/18/19 remain OPEN, `cargo-deny` is BLOCKED locally (binary absent; CI installs it), real-backend browser E2E is in progress and NOT yet proven, and multi-org is NOT shipped; this is not a release-ready declaration.

Scope of evidence: direct code reads and `git log`/`git show` against the reconciled backend tree at `dcb63bb` on `hardening/2026-11-29` (frontend submodule pin `9704884`). Cargo was **not** run in this documentation pass; gate results recorded by another session are in `TEST_EVIDENCE.md`. Every test below was confirmed to exist by name in `src/`, `tests/` or `codasaurus-frontend/src/tests/`; existence is verified, pass/fail was not re-run in this pass.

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
- **Live cross-tenant negative suite** and `/api/v1` + OpenAPI compatibility-diff gate: uncovered (`INCOMPLETE_FEATURES.md` items 3, 16).

## Head moved during this pass

Another session committed `9546a98` (O-09 Jira redirect fix) after the dispatch-time HEAD `626c6bf`; it is verified and folded into the tables above. The O-07 backpressure work then landed as `07b6c93`, the tracker redirect fallback was closed in `ef03940`, and the frontend pointer moved in `6d9965d` to pin `9704884`; the issue register was reconciled at `dcb63bb`. O-07 is now FIXED there with in-tree tests identified by name, not executed in this documentation pass.

## Open blockers

1. No CI/local execution of the commands above, so the honest label for every fix is "code present, test exists, result unrecorded".
2. O-13 (process-global offline race), O-16 (frontend MCP id/upsert), O-18 (detector tests) and O-19 (dead config write) remain OPEN in `ISSUE_REGISTER.md`; O-07 was designed in `a543c13` and implemented in `07b6c93`, and O-15/O-17 are FIXED at frontend pin `9704884`.
3. `SECURITY_FIX_SPECS.md` is a spec pinned at `5ce3521` and still describes S-1..S-4 as open; its "current state" sections are stale relative to HEAD even though the spec itself was implemented. `REVIEW_E2E_SPEC.md` likewise cites pre-marker line numbers in `github.rs`/`pipeline.rs`.

## Known unshipped items (explicitly out of this release)

1. **Multi-org contract** — `MULTI_ORG_CONTRACT_PLAN.md` remains a plan. Queue replay/schedule/claim and bot command/index paths still hardcode `DEFAULT_ORGANIZATION_ID` (`src/bot/queue.rs:210,502,557,694`, `src/bot/mod.rs:653,989,1000`); no cross-tenant negative suite.
2. **Real-backend browser E2E** — `TEST_EVIDENCE.md:47,82,223` documents that the only Playwright spec mocks `**/api/**`, no real-backend config exists, and full review completion needs a GitHub fake. `REVIEW_E2E_SPEC.md` is unimplemented.
3. **MCP operator allowlisting** — `src/mcp/mod.rs:20-21` `is_write_tool` is a name-prefix "heuristic safety net", not the capability/risk classification and operator allowlist CAP-10 requires (`FEATURE_INVENTORY.md` MCP row).
