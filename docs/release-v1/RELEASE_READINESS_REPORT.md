# Release Readiness Report — v1

**Decision: PARTIAL. Do not release.** Backend HEAD `7293b1313dc12815026fb82b31125fe67fcb7755`
(`7293b13`), frontend submodule pin `b713aec`, branch `hardening/2026-11-29`. The branch has no
upstream, so nothing has been pushed and CI has never executed on this tree. Every gate below ran
locally on 2026-11-30 against a fresh disposable database on `127.0.0.1:55432`, never the shared
`codasaurus` database. This is one maintainer's decision document, not a release approval.

## 1. What changed (grouped, with commits)

### Security and correctness hardening (O-01..O-12)
Offline LLM invariant (`08a2bfb`); MCP OAuth SSRF/timeout (`ff4e80e`); registry outage honesty
(`210cb61`); issue-comment and PR-review publication reconciliation (`96f44d6`, `d0f952e`,
`60dccc9`, `1e6ad33`); graceful worker drain (`1297cbf`, `5ce3521`); lease horizon consistency
(`6fb394c`); API error redaction (`1d74f70`); Jira redirect policy (`9546a98`, `ef03940`);
manifest endpoint auth (`b7ab150`); OAuth owner binding (`5485570`, `626c6bf`); protected `/api`
catch-all (`af1fe34`). Ingress backpressure landed in `07b6c93`.

### Multi-org tenant contract
`2b06876` completed ADR-0002's application-level contract: migrations `0054_tenant_contract_expand.sql`
(`:2`, `:6`, `:19`, `:26`), `0055_tenant_contract_backfill.sql`,
`0056_review_checkpoint_ownership.sql:2-6`, `0057_membership_trigger_cutover.sql`,
`0058_drop_bootstrap_constraints.sql:30,40`, plus installation claiming and second-org
settings/invites. `tests/cross_tenant_isolation.rs` (10 tests, e.g. `:262`
`cross_tenant_repo_read_is_denied`, `:810` `second_org_webhook_enqueues_tenant_scoped_job_and_delivery`)
proves the negative suite. **RLS (`0059`) was deliberately not written.**

### Queue, worker and review lifecycle
`8d921bd` fences review persistence with the owning worker's lease
(`src/db/reviews.rs:239-247`, test `stale_worker_cannot_overwrite_the_current_owners_result` at
`src/db/reviews.rs:551`); `6421574` reconciles command comments by stable marker
(`src/bot/commands.rs:287-309`, test `ambiguous_command_post_retries_to_one_marked_comment` at
`:1762`); `9a52a50` covers signed webhook through persistence and HTTP read; `a75dd63` scopes the
worker lifecycle list assertion; `7293b13` drives the full review lifecycle through the worker
(`src/bot/worker.rs:721` `claimed_job_runs_the_full_review_lifecycle`).

### Auth, config and API surface
`b4a7153` resolves OIDC settings through the one DB-first authority (`src/oidc.rs:50-76`), with
`runtime_issuer_uses_db_value_when_env_differs` (`src/oidc.rs:603`) and
`runtime_issuer_falls_back_to_env_without_a_db_row` (`:643`); `8c7303d` consolidates every GitHub
API call on one base (`src/github_api.rs:23` `base()`, `production_base_is_pinned` at `:51`,
`github_url_shapes_survive_consolidation` at `:56`); `7b6aeca` deletes the unused `ReviewUpdate`
model from `src/db/models.rs`.

### Verification, tooling and frontend
`ad0dcc5` adds `cargo sort --check` and `cargo machete` to CI
(`.github/workflows/ci.yml:34,43,45`); `ec7822e` sorts `Cargo.toml`; `820b224` attaches manifest
group comments to their crates. Submodule `b713aec` adds the real-backend workspace-lifecycle
journey (`codasaurus-frontend/src/tests/e2e-real/workspace-lifecycle.real.spec.ts:50`), carried by
`913f2c0`/`340bd1e`.

## 2. How it was verified (commands actually executed)

Environment: fresh DB `codasaurus_finalgate_20261130` for Rust tests, fresh DB
`codasaurus_e2e_final_20261130` for E2E, both on `127.0.0.1:55432`; Redis `redis://127.0.0.1:6379`.
`DATABASE_URL` was deliberately unset for `cargo test` so the dedicated-DB assertion could not be
tripped. Raw logs: `/private/var/folders/g9/0vx7hgvx6j14dnsbyk32dy2w0000gn/T/opencode/finalgate-7293b13/`.

| Command | Exit | Result |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | No output |
| `cargo sort --check` | 0 | `Checking codasaurus...` |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | `Finished dev profile ... in 0.79s`, no warnings |
| `cargo check --all-targets --locked` | 0 | `Finished dev profile ... in 0.22s` |
| `cargo test --locked` | 0 | 13 `test result:` lines, **581 passed**, 0 failed, 0 ignored |
| `cargo machete` | 0 | `didn't find any unused dependencies` |
| `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` | 0 | 1590 advisories, 410 crates, `warning: 1 allowed warning found` (chrono 0.4.45 unmaintained, RUSTSEC-2026-0543); yank check timed out on a registry request |
| `cargo build --release --locked` | 0 | `Finished release profile [optimized] ... in 2m 47s` |
| `npm run lint` (frontend) | 0 | Warnings only, no errors |
| `npm test` (frontend) | 0 | `Test Files 15 passed (15)`, `Tests 155 passed (155)` |
| `npm run build` (frontend) | 0 | `✓ built in 488ms` |
| `npx playwright test --config playwright.real.config.ts` (server up) | 0 | `3 passed (7.5s)`; `REAL_HTTP_CALLS count=36` |
| `SKIP_E2E_WEBSERVER=1 E2E_BASE_URL=http://127.0.0.1:3199 npx playwright test --config playwright.real.config.ts` | 1 (expected) | `3 failed`, all `net::ERR_CONNECTION_REFUSED`, no `REAL_HTTP_CALLS` lines |
| `cargo build --locked` (debug, for E2E) | 0 | `Finished dev profile ... in 20.30s` |
| `cargo-deny check licenses bans sources` | **NOT RUN** | Binary absent locally (`cargo-deny` not installed); exit 127 on version probe. CI installs it. |

`cargo test --locked` per target, all `0 failed; 0 ignored`:

```
src/lib.rs                         461 passed; finished in 3.62s
src/main.rs                          3 passed; finished in 0.00s
tests/cross_tenant_isolation.rs     10 passed; finished in 6.61s
tests/detectors_integration.rs      19 passed; finished in 4.52s
tests/docs_links.rs                  1 passed; finished in 0.00s
tests/full_backend.rs               34 passed; finished in 30.85s
tests/golden_detectors.rs            3 passed; finished in 0.12s
tests/organization_migration.rs      1 passed; finished in 0.25s
tests/postgres_smoke.rs             20 passed; finished in 2.28s
tests/production_hardening.rs       24 passed; finished in 1.72s
tests/redis_state.rs                 4 passed; finished in 0.01s
tests/user_journey_qa.rs             1 passed; finished in 2.63s
Doc-tests codasaurus                 0 passed; finished in 0.00s
```

The full suite was also run a **second time against the same reused DB**: exit 0, again 581 passed /
0 failed. The earlier claim that `tests/full_backend.rs:3431` fails on a reused DB was **not
reproduced** at this HEAD; the containing test
`full_user_journey_bootstrap_auth_config_sync_review_teardown` (`tests/full_backend.rs:3350`) also
passed twice in isolation. That historical risk is retired, not confirmed fixed by a code change.

## 3. What was independently reviewed (and what that review rejected)

`docs/release-v1/code-quality/INDEPENDENT_REVIEW.md` (verdicts at `ad0dcc5`) checked the duplication
and dead-code audits against source. It was read-only: no test or runtime execution.

**Actionable, and since fixed at this HEAD:**
- Claim 2's stale-worker interleaving (worker A overwrites worker B's persisted verdict) was a real
  narrow window. Fenced by `8d921bd` (`src/db/reviews.rs:239-247`), proved by
  `stale_worker_cannot_overwrite_the_current_owners_result`.
- Claim 4's config contradiction (`oidc.rs` env-first vs `settings.rs` DB-first for the same key) was
  real and was the review's highest-risk single change. `b4a7153` routes `oidc.rs` through
  `config_or_env`, with two named tests.
- Marker-less command replies (Claim 3, `commands.rs:279` at review time) are now marker-based and
  reconciled by `6421574`.
- `ReviewUpdate` (Claim 2) was confirmed to have zero callers and deleted by `7b6aeca`.
- Claim 1's tenant/repo identity work was completed end-to-end by `2b06876` with a 10-test negative suite.

**Rejected by that independent review:**
- The owner-gate divergence was **rejected as a security defect**: both gates read the same `m.role`
  for the same actor, and `admin` cannot exist under the schema CHECKs. `normalize_role` is cosmetic.
- "Auto-fix publishes without the idempotency marker" was **rejected**: `src/bot/review/llm.rs`
  embeds the marker and pre-checks `review_exists`; only post-failure reconciliation is missing.
- The `AUTO_IMPROVE_MAX_DIFF=0` "two meanings" example was **not verified** — one consumer only.
- "Five rank encodings" was mislabelled: two cited sites are label/count maps, not ranks.
- `bot/mod.rs:1169` "lacks the github_id check" was **false** (`:1193` has it).
- Duplicate delivery-receipt inserts and the `exchange_installation_token` caller were checked and
  rejected as bypasses.

**Still open from those audits (not fixed here):**
- Severity-direction divergence: threshold/max family vs ascending-sort family; no single contract.
- Two retry engines share backoff/jitter but differ in rate-limit header handling and metrics.
- Auto-fix review POST reports success on 5xx without post-failure reconciliation.
- `src/detectors/graph.rs` / `slop.rs` have no tests (O-18); process-global registry offline `AtomicBool`
  (O-13); frontend MCP id/upsert (O-16); dead `database_provider` write (O-19).

## 4. Measured performance (cited, not re-measured)

No performance measurement was repeated for this gate; the numbers below are from
`docs/release-v1/PERFORMANCE.md` (baseline at `1d74f70`, idle/empty instance, 200 sequential
requests per endpoint):

- `/health` p50/p95/p99/max **1.991 / 3.308 / 4.402 / 16.706 ms**;
  `/health/ready` **2.109 / 3.268 / 4.010 / 6.732 ms**;
  `/api/openapi.json` **1.860 / 2.981 / 3.813 / 6.348 ms**;
  `/api/setup/status` **2.038 / 3.399 / 6.612 / 13.382 ms**.
- 0 confirmed bad query plans; 3 GOOD; 1 INCONCLUSIVE (claim batch Q1) with a named conditional
  index gap (`idx_review_jobs_ready` has `idx_scan = 0`; the 3-status `OR` makes its partial
  predicate unusable). At 1 row the seq scan is appropriate — not a measured bottleneck.
- Connection pool 22/100; app ~1.87 % CPU / 9.945 MiB of 1 GiB, Postgres ~0.42 % / 191 MiB at idle.
- `repo_symbol_embeddings`: 1624 kB of index on 8 kB heap, 0 rows, 0 index scans.
- Not measured anywhere: throughput under load, claim latency with a populated queue, concurrent
  enqueue contention, vector retrieval, LLM review path. There is no performance proof of the
  multi-org or worker changes in this report.

## 5. REMAINING RISKS (no spin)

1. **RLS is not shipped.** Migration `0059` does not exist. ADR-0002:25-26 preconditions remain open:
   no application role that neither owns protected tables nor has `BYPASSRLS`, no per-transaction
   tenant GUC, and test #9 (cross-tenant negative coverage as a release blocker) is not an RLS test.
   Tenant isolation rests on application-level `organization_id` scoping only; a future query that
   forgets the predicate has no database backstop. See `MULTI_ORG_CONTRACT_PLAN.md` §10.
2. **Multi-org installation-claiming is proven only against the `cfg(test)` fake.** The claim tests
   call `claim_installation(..., "test-jwt", ...)` (`src/api/github.rs:539,589`; DB assertion at
   `tests/postgres_smoke.rs:998`). No real GitHub App installation or manifest flow was exercised;
   the JWT exchange, webhook identity binding and installation-token semantics are unverified live.
3. **The MCP tool-name gate is a prefix heuristic with no operator allowlist.** `is_write_tool`
   (`src/mcp/mod.rs:20-76`) lowercases and splits on `_`, so camelCase/suffix forms such as
   `issueComment`, `file_append` and `jira_issue_transition` classify as read-only. Tool metadata is
   discarded (`:219`), the name-only list reaches LiteLLM with `"require_approval": "never"`
   (`src/llm/mod.rs:38`). CAP-10's capability/risk classification and operator allowlist are absent.
4. **Browser E2E is Chromium-only and partial.** The real-backend suite has 3 journeys — owner
   sign-in, wrong-password control, workspace lifecycle — and does not cover the full dashboard
   (settings, reviews, triage, invites, audit, MCP) or any real GitHub/IdP path. The backend review
   lifecycle is covered by Rust tests (`src/bot/worker.rs:721`, `tests/full_backend.rs:3350`), not
   by a browser. The suite is not wired into `.github/workflows/ci.yml`; it only runs by hand.
5. **No push, therefore no CI run on this branch.** `git rev-parse --abbrev-ref --symbolic-full-name
   @{u}` reports "no upstream configured for branch 'hardening/2026-11-29'". All PASS results above
   are local, on one host, with a locally installed toolchain; the DCO, actionlint, Docker build and
   cargo-deny CI jobs have not run.
6. **`cargo-deny` was not run locally.** The binary is absent (exit 127 on version probe), so
   licenses/bans/sources policy is unverified locally. CI installs it; until CI runs, that policy
   has no evidence at this HEAD.
7. **Four documented OPEN issues remain**: O-13 (process-global registry
   offline race), O-16 (frontend MCP fabricated `custom-` id / PUT upsert — the new lint warning at
   `codasaurus-frontend/src/routes/mcp.tsx:407` is the same `Math.random` pattern), O-18 (detector
   test gaps), O-19 (dead `database_provider` write). See `ISSUE_REGISTER.md`.
8. **Audit findings left unfixed:** severity-direction divergence, retry-engine rate-limit/metrics
   divergence, and auto-fix POST success-on-5xx without reconciliation. These are known and
   triaged, not silent.
9. **`cargo audit` is a time-of-check result with a degraded yank check.** Both runs reported
   `couldn't check if the package is yanked: registry: request could not be completed in the allotted
   timeframe` while still exiting 0. Only the three documented ignores were used; a new advisory
   published after the run is not covered, and yanked-version status was not established.
10. **Full review pipeline E2E is still absent.** No test calls `review_pr_with_options` end-to-end;
    `REVIEW_E2E_SPEC.md` is a spec, not an implementation. Check-run creation has no GitHub
    idempotency key (`src/bot/github_extra.rs:347-348`), and inline finding comments can fail open
    to a duplicate when the comment list fails (`src/bot/review/github.rs:237-243`).
11. **Live integrations remain unproven:** OIDC/ZITADEL, semantic retrieval effectiveness, learning
    rule effect on emitted findings, readiness fail-closed branches, and named assertions for 10
    inline-only detectors. Do not infer production behaviour from the local password-auth E2E.
12. **Only 16 frontend lint warnings, but they are not all cosmetic:** besides fast-refresh and
    `set-state-in-effect` noise, the unused `baseURL` import in
    `src/tests/e2e-real/workspace-lifecycle.real.spec.ts:5` and the `Math.random` call at
    `src/routes/mcp.tsx:407` are real signals. Lint exits 0 because they are warnings.
