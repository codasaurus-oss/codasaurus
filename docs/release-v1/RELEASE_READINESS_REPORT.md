# Release Readiness Report — v1

**Decision: PARTIAL. Do not release.** Backend HEAD `d221b39`, frontend submodule pin `2c5d165` (was `64399c9`),
branch `hardening/2026-11-29`. The branch has no upstream, so nothing has been pushed and CI has
never executed on this tree. Every gate below ran locally on 2026-11-30 against fresh disposable
databases on `127.0.0.1:55432`, never the shared `codasaurus` database. This is one maintainer's
decision document, not a release approval.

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
group comments to their crates. Submodule `64399c9` adds the real-backend review-visibility journey
(`codasaurus-frontend/src/tests/e2e-real/review-visibility.real.spec.ts:80`), carried by `cd916ea`;
the workspace lifecycle, settings persistence and critical journeys sit alongside it at the same pin.

The pin then moved to `2c5d165` (parent `55c654c`, branch `hardening/2026-11-29`) to render `pr_title`
as a muted second line in the Reviews list, closing the detail-only title gap. The list endpoint
already returned a nullable `pr_title` (`src/db/reviews.rs:95`, `codasaurus-frontend/src/lib/api/schemas.ts:234`),
so no backend file changed; `TEST_EVIDENCE.md` records the fail-then-pass E2E at
`review-visibility.real.spec.ts:103`.

`09c79c6` corrects the stale `database_provider` claim in `hardening/ARCHITECTURE.md:19`.

## 2. How it was verified (commands actually executed)

Environment: a fresh disposable database for Rust tests and a second fresh disposable database for
E2E, both on `127.0.0.1:55432` and both dropped after the runs; Redis `redis://127.0.0.1:6379`.
No source changes were made for this pass.

| Command | Exit | Result |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | No diff |
| `cargo sort --check` | 0 | `Checking codasaurus...` |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | `Finished dev profile`, no warnings |
| `cargo check --all-targets --locked` | 0 | `Finished dev profile ... in 10.23s` |
| `cargo test --locked` | 0 | 13 `test result:` lines, **596 passed**, 0 failed, 0 ignored |
| `cargo machete` | 0 | `didn't find any unused dependencies` |
| `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` | 0 | 1590 advisories, `warning: 1 allowed warning found` (chrono `RUSTSEC-2026-0543`, unmaintained, not a vulnerability) |
| `cargo build --release --locked` | 0 | `Finished release profile ... in 2m 59s` |
| `npm ci` (frontend) | SKIPPED | `node_modules` already present |
| `npm run lint` (frontend) | 0 | Warnings only (`only-export-components`, `set-state-in-effect`), no errors |
| `npm test` (frontend) | 0 | `Test Files 15 passed (15)`, `Tests 156 passed (156)` |
| `npm run build` (frontend) | 0 | `✓ built in 653ms` |
| `npx playwright test --config playwright.real.config.ts` (server up) | 0 | `5 passed (8.0s)` |
| `SKIP_E2E_WEBSERVER=1 npx playwright test --config playwright.real.config.ts` | 1 (expected) | `5 failed`, backend unreachable at `http://127.0.0.1:3123` |
| `cargo-deny check licenses bans sources` | **NOT RUN** | Binary absent locally (`error: no such command: deny`); not installed. CI installs it. |

`cargo test --locked` per target, all `0 failed; 0 ignored`:

```
src/lib.rs                         475 passed; finished in 3.45s
src/main.rs                          3 passed; finished in 0.00s
tests/cross_tenant_isolation.rs     10 passed; finished in 6.43s
tests/detectors_integration.rs      19 passed; finished in 2.86s
tests/docs_links.rs                  1 passed; finished in 0.00s
tests/full_backend.rs               34 passed; finished in 32.53s
tests/golden_detectors.rs            3 passed; finished in 0.11s
tests/organization_migration.rs      1 passed; finished in 0.19s
tests/postgres_smoke.rs             21 passed; finished in 2.39s
tests/production_hardening.rs       24 passed; finished in 1.74s
tests/redis_state.rs                 4 passed; finished in 0.06s
tests/user_journey_qa.rs             1 passed; finished in 2.69s
Doc-tests codasaurus                 0 passed; finished in 0.00s
```

The first E2E attempt reused the database `cargo test` had populated, which left 19 `owner` rows
behind: `/api/setup/status` returned `admin:true`, global-setup skipped owner creation, and logins
got 401. Re-running against a second fresh disposable database gave 5/5. CI uses a fresh test
database, so this was a local-only harness artefact, not a product defect. Local Node is v26.13.1
against the Node 22 stated in `AGENTS.md`; lint, test and build still passed.

The pin bump to `2c5d165` re-ran the frontend gates on the final tree: `npm run build` 0
(`✓ built in 690ms`), `npm test` 0 (15 files / 159 tests), `npm run lint` 0 (14 pre-existing warnings,
0 errors), mocked `npx playwright test --config playwright.config.ts` 0 (`10 passed (7.0s)`), and the
real-backend suite 0 (`5 passed (6.5s)`). The Rust gates above were not rerun because no `src/` file
changed; their numbers are from `d221b39` + pin `64399c9`.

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
- Severity ranking is shared for sort and merge sites by O-32 (`79ddbfb`), but the threshold/max
  family remains separate; there is still no single contract across every site.
- Two retry engines share backoff/jitter but differ in rate-limit header handling and metrics.
- Process-global registry offline `AtomicBool` (O-13) stays OPEN; RLS (`0059`) is unshipped. The MCP
  prefix gate and multi-org `cfg(test)` fake remain as described in §5.
- Auto-fix post-failure reconciliation is now FIXED by O-33 (`7cf2fb8`); graph/slop tests (O-18)
  in `04ea439`, the frontend MCP id (O-16) via frontend `f5b1d35` pinned by `5f0cf76`, and the dead
  `database_provider` write (O-19) in `06dc412`.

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

1. **RLS is not shipped.** Migration `0059` does not exist and was deliberately left out. ADR-0002:25-26
   preconditions remain open: no application role that neither owns protected tables nor has
   `BYPASSRLS`, no per-transaction tenant GUC, and test #9 (cross-tenant negative coverage as a release
   blocker) is not an RLS test. Tenant isolation rests on application-level `organization_id` scoping
   only; a future query that forgets the predicate has no database backstop. See
   `RELEASE_READINESS.md` and `MULTI_ORG_CONTRACT_PLAN.md:4-9`.
2. **Multi-org installation-claiming is proven only against the `cfg(test)` fake.** The claim tests
   call `claim_installation(..., "test-jwt", ...)` (`src/api/github.rs:539,589`; DB assertion at
   `tests/postgres_smoke.rs:998`). No real GitHub App installation or manifest flow was exercised;
   the JWT exchange, webhook identity binding and installation-token semantics are unverified live.
3. **The MCP tool-name gate is a prefix heuristic with no operator allowlist.** `is_write_tool`
   (`src/mcp/mod.rs:20-76`) lowercases and splits on `_`, so camelCase/suffix forms such as
   `issueComment`, `file_append` and `jira_issue_transition` classify as read-only. Tool metadata is
   discarded (`:219`), the name-only list reaches LiteLLM with `"require_approval": "never"`
   (`src/llm/mod.rs:38`). CAP-10's capability/risk classification and operator allowlist are absent
   (`RELEASE_READINESS_REPORT.md:169-174`, `FEATURE_INVENTORY.md:29`).
4. **Browser E2E is Chromium-only and partial.** The real-backend suite has exactly 5 journeys —
   sign-in, wrong-password control, workspace lifecycle, settings persistence and review visibility —
   and does not cover triage, invites, audit, MCP or any real GitHub/IdP path. The backend review
   lifecycle is covered by Rust tests (`src/bot/worker.rs:721`, `tests/full_backend.rs:3350`), not
   by a browser. The suite is not wired into `.github/workflows/ci.yml`; it only runs by hand.
5. **No push, therefore no CI run on this branch.** `git rev-parse --abbrev-ref --symbolic-full-name
   @{u}` reports "no upstream configured for branch 'hardening/2026-11-29'". All PASS results above
   are local, on one host, with a locally installed toolchain; the DCO, actionlint, Docker build and
   cargo-deny CI jobs have never run.
6. **`cargo-deny` was not run locally.** The binary is absent (`error: no such command: deny`), so
   licenses/bans/sources policy is unverified locally. CI installs it; until CI runs, that policy
   has no evidence at this HEAD.
7. **`cargo audit` is a time-of-check result and its yank check was degraded.** The earlier runs
   reported that the yanked-version check could not complete while still exiting 0; the current run
   reports 1590 advisories and `warning: 1 allowed warning found` (chrono `RUSTSEC-2026-0543`,
   unmaintained, not a vulnerability). Only the three documented ignores were used; a new advisory
   published after the run is not covered.
8. **O-13 stays OPEN.** The process-global registry offline flag is written from four sites
   (`src/serve.rs:98`, `src/api/settings.rs:431`, `src/bot/commands.rs:1139`,
   `src/bot/review/pipeline.rs:165`) and `effective.offline` is resolved globally, not per repo.
   Every cheap exit changes offline behaviour or admits no failing test first: an env-only read fails
   open, task-local overrides break at `spawn_blocking` and `JoinSet`, and threading an `offline`
   flag needs ~15-20 signatures across detectors and registry. See `ISSUE_REGISTER.md:21` and
   `:93-101`.
9. **`review_exists` ORs `commit_id` with the marker**, so reconciliation can accept a pre-existing
   Tier-1 review as the auto-fix review for the same commit. That predicate is explicit in
   `src/bot/review/github.rs:531-570` but was previously undocumented; see `REVIEW_E2E_SPEC.md:160`
   and `ISSUE_REGISTER.md:12`. It is correct for de-duplication but means the auto-fix path can
   treat a non-auto-fix review as its own.
10. **A pre-existing unlocked test remains.** `manual_default_branch_survives_sync`
    (`tests/full_backend.rs:3307`) still takes no serialisation guard; `0f90339` scoped only the
    journey test at `:3350`, not this one. Running the suite concurrently with itself can still
    contend on shared rows.
11. **Severity ordering is user-visible.** Findings now order `blocking → warning → info` instead of
    alphabetically (`blocking, info, warning`); no test pins the old order, only the new one
    (O-30 / `333503e`; `TEST_EVIDENCE.md:661-819`). The 25-item prior-review LLM memory changes with it.
12. **Two retry engines remain.** They share backoff/jitter but differ in rate-limit header handling
    and metrics; not consolidated.
13. **Full review pipeline E2E is still absent.** No test calls `review_pr_with_options` end-to-end;
    `REVIEW_E2E_SPEC.md` is a spec, not an implementation. Check-run creation has no GitHub
    idempotency key (`src/bot/github_extra.rs:347-348`), and inline finding comments can fail open
    to a duplicate when the comment list fails (`src/bot/review/github.rs:237-243`).
14. **Live integrations remain unproven:** OIDC/ZITADEL, semantic retrieval effectiveness, learning
    rule effect on emitted findings, readiness fail-closed branches, and named assertions for 10
    inline-only detectors. Do not infer production behaviour from the local password-auth E2E.
