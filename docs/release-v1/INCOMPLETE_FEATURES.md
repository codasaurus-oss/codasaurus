# Incomplete Features

Scope: capabilities classified **PARTIALLY IMPLEMENTED**, **BROKEN**, or **DISCONNECTED** in `FEATURE_INVENTORY.md`. ROADMAP ONLY items are excluded.

## Ranked by user impact

### 1. Review completeness / terminal-state model (PARTIALLY IMPLEMENTED) — High
- **What a user expects:** A review's status/history clearly shows whether it completed, was partial, failed retryably/finally, was superseded, or was skipped by policy; no dependency failure appears as clean.
- **What happens instead:** Persisted `reviews.status` only allows `pending,running,passed,failed,error` (`migrations/0001_initial_schema.sql:46`); no persisted stage status/timing/attempt model. Queue has dead-letter/retry/superseded logic (`src/bot/queue.rs:257,378,413,507`) but terminal taxonomy is not fully represented in review records.
- **Code proving it:** `migrations/0001_initial_schema.sql:46` status CHECK; `src/bot/queue.rs:224-520` queue states; no stage table/columns found in migrations after 0001 for review stages. ADR-0003 requires "completed, partial, failed-retryable, failed-final, cancelled-superseded and skipped-policy" (`docs/adr/0003-durable-review-execution.md:18-19`).
- **Smallest completion:** Add persisted review stage/status model (migration + DB writes) mapping queue/pipeline outcomes to ADR-0003 terminal states; expose in API/UI; add tests proving a scanner/model failure cannot produce clean/complete status.

### 2. GitHub review publication end-to-end proof (PARTIALLY IMPLEMENTED) — High
- **What a user expects:** A PR review produces a GitHub check/comment/review publication reliably and idempotently, including recovery after partial publication.
- **What happens instead:** The publication step is now idempotent and proven by a local-stub test, but no cited test exercises `review_pr_with_options` end-to-end through persistence, comments, review publication and check publication. `tests/full_backend.rs:3060` still only enqueues/marks done.
- **Code proving it:** `src/bot/review/pipeline.rs:48` `review_pr_with_options` (callers `src/bot/worker.rs:313`, `src/bot/commands.rs:1145`); two-phase publish/checkpoint `pipeline.rs:194-223,1301-1335`, `src/bot/review/persist.rs:21`; check publish `src/bot/github_extra.rs:243-345`. Idempotency proof: `review_publish_posts_once_and_reconciles_after_ambiguous_failure` (`src/bot/review/pipeline.rs:1940`, local stub via `src/bot/review/github.rs:19` `set_github_api_base_for_tests`) asserts one PR-review POST, reconcile after ambiguous failure, no duplicate on rerun and marker outranks SHA; issue-comment reconcile tests `src/bot/review/github.rs:736,751,766`. Earlier check tests `src/bot/github_extra.rs:538,637`, `src/bot/review/pipeline.rs:1706`. Still no `review_pr_with_options` test. Residual: inline finding comments fail open on list failure (`github.rs:237-243`); check-run creation has no idempotency key (`github_extra.rs:347-348`).
- **Smallest completion:** Add one integration test with a fake GitHub API that drives `review_pr_with_options` from execution through persisted check checkpoint, comments, review and check publication, asserting no duplicate artefacts and correct terminal state. The publication-step idempotency proof already exists; it is the full pipeline that is unproven.

### 3. Tenant isolation for queue/command/index operations (PARTIALLY IMPLEMENTED) — High
- **What a user expects:** In a multi-org deployment, queue replay/schedule and bot command/index operations are scoped to the actor's organization and cannot affect another org.
- **What happens instead:** Several paths hardcode `DEFAULT_ORGANIZATION_ID`.
- **Code proving it:** `src/bot/queue.rs:210,502,557,694` use `DEFAULT_ORGANIZATION_ID`; `src/bot/mod.rs:653,989,1000` gate command/index behavior to default org. Tenant schema/membership work is in progress per checklist M1.
- **Smallest completion:** Thread organization_id through queue replay/schedule/claim paths and bot command/index dispatch; add cross-tenant negative tests for replay/schedule and command execution.

### 4. MCP OAuth & tool-risk policy (PARTIALLY IMPLEMENTED) — Medium
- **What a user expects:** MCP connections can be authorized via OAuth where supported, tools are risk-classified/allowlisted, and behavior is audited and tested.
- **What happens instead:** The owner-binding defect is fixed and has a negative-path integration test; there is still no full OAuth discovery/callback/token lifecycle test, and write-tool blocking remains a name-prefix heuristic.
- **Code proving it:** Routes `src/api/mcp_oauth.rs:18-20`; ownership check `src/api/mcp_oauth.rs:137-148` with non-destructive `peek_state` (`src/db/mcp_oauth.rs:49-59`); SSRF/timeout guards `mcp_oauth.rs:48-70,184-192`; `src/mcp/mod.rs:20-21` `is_write_tool` "heuristic safety net". Test `mcp_oauth_callback_rejects_another_users_pending_state` (`tests/full_backend.rs:3222`, DB-gated) asserts 403, no token written and state preserved after a wrong-user callback; `tests/full_backend.rs:2054` covers server lifecycle; helper SSRF tests `mcp_oauth.rs:238-282`. The earlier "no cited test covers them" is stale.
- **Smallest completion:** Add OAuth discovery/callback/token lifecycle integration tests with a fake provider; ship operator allowlisting and replace/augment the name-prefix heuristic with explicit tool capability/risk policy and audit assertions.

### 5. Triage GitHub happy paths (PARTIALLY IMPLEMENTED) — Medium
- **What a user expects:** Triage can show current GitHub PR state and request reviewers successfully when permissions and PR state allow.
- **What happens instead:** List/filter/isolation and guard paths are tested; successful GitHub fetch and successful reviewer-request paths are not.
- **Code proving it:** `src/api/triage.rs:151,229,284` GitHub interactions; tests `src/api/triage.rs:350` unit guard test, `tests/full_backend.rs:1411` integration covers authz/filters/404 only.
- **Smallest completion:** Add integration tests with mocked GitHub API for GET `/{id}/github` and POST `/{id}/reviewers` happy paths, including head-SHA mismatch and reviewer-already-requested cases.

### 6. Semantic index effectiveness (UNVERIFIED → treated as incomplete for users) — Medium
- **What a user expects:** When semantic indexing is enabled, related-symbol context improves review grounding/retrieval in a measurable way.
- **What happens instead:** Indexing/embedding code exists, but only cleanup behavior is tested (pgvector-gated) and no test proves retrieval affects review output.
- **Code proving it:** `src/index/semantic.rs:50,208`, `src/bot/review/llm.rs:68-90`, `src/bot/review/pipeline.rs:1287`; `tests/postgres_smoke.rs:1187` cleanup test only; config skip when embedding model unset `src/llm/config.rs:31-35`.
- **Smallest completion:** Add deterministic fixture test with fake embedding provider asserting related-symbol retrieval is included in prompt/context; gate on pgvector availability.

### 7. LLM offline/zero-egress contract proof (PARTIALLY IMPLEMENTED) — Medium
- **What a user expects:** Offline mode produces deterministic review output with no LLM gateway connection attempts.
- **What happens instead:** The setup-probe offline guard is fixed and unit-proven; full E2E zero-egress proof is still not cited.
- **Code proving it:** `src/llm/mod.rs:46-48` `check_connection` refuses before any HTTP client, `src/api/setup.rs:980` probe short-circuit (`08a2bfb`); `review_diff :65`; config/gateway in `src/llm/config.rs`, `src/llm/gateway.rs`. Test `check_connection_refuses_when_offline_without_network` (`src/llm/mod.rs:419`) proves the guard; remaining tests are unit/contract; CODEX_WORK R-12 noted env-blocked gateway tests.
- **Smallest completion:** Add an E2E/integration test asserting no outbound connection anywhere in offline mode and deterministic review completion with visible AI-unavailable/partial semantics (CAP-09).

### 8. Learning rule application in review pipeline (PARTIALLY IMPLEMENTED) — Medium
- **What a user expects:** Approving/archiving learning rules changes future review findings as configured.
- **What happens instead:** API lifecycle and storage are tested; pipeline hooks exist, but no cited end-to-end test proves rule application affects emitted findings.
- **Code proving it:** `src/api/learning.rs:15-18`, `src/learning/store.rs`, `src/learning/mine.rs:136`, `src/bot/review/pipeline.rs:533,598`; `tests/full_backend.rs:1941,2524`.
- **Smallest completion:** Add pipeline/integration test: create finding, dismiss/approve rule, rerun review on fixture, assert filtered/modified finding set.

### 9. Readiness fail-closed branches (PARTIALLY IMPLEMENTED) — Medium
- **What a user expects:** `/health/ready` fails when DB or required data dir is unavailable.
- **What happens instead:** Handler implements fail-closed logic; tests only cover healthy paths.
- **Code proving it:** `src/serve.rs:451-517` `health_response`/`ready_handler`; tests `tests/full_backend.rs:397`, `tests/user_journey_qa.rs:490-496` only healthy assertions.
- **Smallest completion:** Add integration tests that simulate DB unavailable/data_dir failure and assert 503 + `ready:false`.

### 10. Detector suite (Tier-1) (PARTIALLY IMPLEMENTED) — Medium
- **What a user expects:** Every registered Tier-1 detector runs in reviews and each has a test that would fail if its detection broke.
- **What happens instead:** 18 detector ids are registered and run in parallel, but only 6 have direct integration/golden assertions; 10 have inline tests only, and `graph`/`slop-detection` have none.
- **Code proving it:** Registry/parallel run `src/detectors/mod.rs:55-149,200-236,238-311`; direct named integration/golden assertions for `secrets`, `todo-leaks`, `stale-api`, `over-engineering`, `boilerplate`, `phantom-deps`; inline-only for `iac,risky-patterns,test-coverage,lockfile-drift,license-drift,dependency-confusion,dependency-vulns,vulnerabilities,guidelines,hallucinated-imports`; zero tests in `src/detectors/graph.rs`, `src/detectors/slop.rs`. Tests: `tests/detectors_integration.rs`, `tests/golden_detectors.rs`.
- **Smallest completion:** Add named integration/golden assertions for the 10 inline-only detectors, inline tests for `graph.rs` and `slop.rs`, and run the integration targets in CI.

### 11. Auth: OIDC/ZITADEL login & session lifecycle (PARTIALLY IMPLEMENTED) — Medium
- **What a user expects:** Provider-initiated logout, revocation and deactivation end the Codasaurus session, and the full sign-in lifecycle works against a real identity provider.
- **What happens instead:** Routes and local/fixture behavior are tested, but no live/sandbox ZITADEL acceptance exists; checklist M1-03 records live provider-initiated revocation as pending.
- **Code proving it:** Routes `src/api/auth.rs:79-95`; events `src/api/zitadel.rs`; provider logic `src/oidc.rs`. Tests: `tests/full_backend.rs:1024` `auth_endpoints_oidc_login_callback_and_status`; `tests/redis_state.rs:27` single-use state across replicas; `tests/production_hardening.rs:30` `oidc_identity_survives_email_changes_without_linking_existing_accounts`; `tests/user_journey_qa.rs:442` invalid state.
- **Smallest completion:** Add live/sandbox ZITADEL acceptance for provider-initiated revocation and deactivation, and document the verified coverage.

### 12. Setup/onboarding & configuration boundary (PARTIALLY IMPLEMENTED) — Medium
- **What a user expects:** A fresh install (Cloud-like and Compose) can be driven from setup through signup/signin, org creation, GitHub install, repo policy to the first review, resuming after restarts.
- **What happens instead:** Setup routes and setup-related tests exist, but no cited end-to-end first-review journey across both deployment profiles exists.
- **Code proving it:** Routes `src/api/setup.rs:377-389`; `tests/full_backend.rs:487,646,844` cover setup status/config/admin paths; `tests/production_hardening.rs:176,194` public setup/admin freeze. Checklist M2-01/M2-04 in progress; CAP-01/CAP-11 require resumable browser-managed onboarding to first review.
- **Smallest completion:** Add a real-backend browser/API E2E for fresh install -> signup/signin -> org -> GitHub install -> repo policy -> first review in both deployment profiles.

### 13. Repository management & GitHub installation lifecycle (PARTIALLY IMPLEMENTED) — Medium
- **What a user expects:** GitHub installation callbacks and sync bind repositories successfully, and rename/transfer, permission and suspension events reconcile repository state.
- **What happens instead:** Local CRUD/policy paths are tested; sync is only tested through the "No GitHub App configured" error path, and installation lifecycle states are not end-to-end verified.
- **Code proving it:** Routes `src/api/repos.rs:24-28`; install webhooks `src/bot/mod.rs:783-818` with detached-repo deactivation `src/bot/mod.rs:813` (`src/db/installations.rs:64`); `tests/full_backend.rs:1251` `repo_endpoints_list_detail_update_sync_and_delete`; sync error path `tests/full_backend.rs:1368-1385`. Checklist M2-02/M2-03 in progress.
- **Smallest completion:** Add mocked-GitHub integration tests for successful sync, installation callback binding, rename/transfer reconciliation, and permission/suspension states.

### 14. Settings & secrets handling (PARTIALLY IMPLEMENTED) — Medium
- **What a user expects:** Secrets are masked on read, production-invalid configuration fails closed, and each setting enforces its own authorization and validation.
- **What happens instead:** Round-trip and connection-test paths are covered; secret masking on read, production-invalid-config fail-closed, and a per-setting authorization/validation matrix are not cited.
- **Code proving it:** Routes `src/api/settings.rs:122-132`; `tests/full_backend.rs:1668` `settings_endpoints_read_update_and_connection_tests`, `:1843` `settings_endpoints_destructive_connection_clears`. CAP-11/CAP-15 require typed/progressive disclosure and production config validation.
- **Smallest completion:** Add coverage for secret masking on read, production-invalid-config fail-closed, and the per-setting authorization/validation matrix.

### 15. Audit log (PARTIALLY IMPLEMENTED) — Low-Medium
- **What a user expects:** Privileged actions are completely recorded, retention is enforced, and export/redaction guarantees hold.
- **What happens instead:** Only the basic read endpoint is tested; completeness on privileged actions, retention behavior, and export/redaction are not.
- **Code proving it:** Route `src/api/audit.rs:22`; retention helper `src/db/audit.rs:137` `prune_older_than_days`; `tests/full_backend.rs:2213` `audit_endpoints_list`. CAP-14 expects tamper-evident enough audit, export and retention behavior.
- **Smallest completion:** Add tests for audit completeness on privileged actions, retention behavior, and export/redaction guarantees.

### 16. API versioning / OpenAPI compatibility contract (DISCONNECTED) — Low-Medium
- **What a user expects:** A supported, versioned API contract (`/api/v1`) with compatibility checks preventing accidental breaking changes.
- **What happens instead:** Routes are served under unversioned `/api/*`; no `/api/v1` nesting found; OpenAPI spec exists but no CI compatibility-diff gate found.
- **Code proving it:** `src/api/mod.rs:73-86` nests `/api/...` (no `/api/v1`); ADR-0006:14 requires `/api/v1` and OpenAPI compatibility-diffed; `.github/workflows/ci.yml` has fmt/clippy/test/build but no openapi diff step; `tests/full_backend.rs:415-420` checks spec presence.
- **Smallest completion:** Either add `/api/v1` alias/routing with deprecation plan or update ADR/contract; add OpenAPI diff check in CI against previous release/baseline.

## Notes

- **Coverage:** all 15 in-scope capabilities from `FEATURE_INVENTORY.md` (14 PARTIALLY IMPLEMENTED + 1 DISCONNECTED) are ranked above, plus the UNVERIFIED semantic index entry (item 6) treated as incomplete for users.
- **BROKEN:** none identified by code evidence in this pass.
- **ROADMAP ONLY (excluded):** data lifecycle export/delete/rotation, `/ops` operator console, scanner adapter/isolated runner/external portfolio, human-approved actions, billing/metering enforcement, and other program-deferred expansions (GitLab/Bitbucket/Azure, IDE/CLI, active-active multi-region, Django rewrite, etc.).
