# Refactoring Decisions

Every decision below was tested against one question: **does the merge remove a concept, or merely hide several behind a layer?** Where the answer was "hide", the decision is to keep the repetition. No code was changed in this pass; every decision is `proposed` unless marked `look-alike`.

## Decision register

| ID(s) | Decision | Owning abstraction | Removes which concept | Behaviour-compatibility risk | Test that proves it | Status |
|---|---|---|---|---|---|---|
| S04, S16–S18, S21, S22 | **MERGE** tenant scope + repo identity | one org-scoped query builder in `src/db/`, one resolver in `src/db/repos.rs` | "which org predicate applies at this entry point" | high — wrong predicate changes which webhooks are accepted | `tests/cross_tenant_isolation.rs`, `tests/organization_migration.rs`, webhook resolution test | proposed |
| S01 | **MERGE** owner check | `rbac::normalize_role` applied before the DB role comparison | two meanings of "owner" | medium — legacy `admin` gains member-admin rights | regression test: `admin` and `owner` get the same `MemberChange` result | proposed |
| S02, S03, S05, S06 | **KEEP** capability ladder, instance operator, org creation, invite OIDC policy | none | would hide delegation and instance-scope concepts | n/a | n/a | look-alike |
| S07–S10 | **MERGE** state transitions | `bot/queue.rs::transition_job` + `db/reviews.rs::set_review_status`, queue lease id shared with `state.rs` | six SQL state machines + three "still mine" encodings | high — lease/backoff and re-review semantics | `tests/production_hardening.rs`, `tests/postgres_smoke.rs`, new "passed cannot reset" test | proposed |
| S11–S15 | **MERGE** numeric env parsing; **DECIDE** precedence before merging it | `crate::env` (`env::usize_allow_zero` where zero is legal), `db::config::config_or_env` | local parsers and "DB or env?" | high — reversing precedence changes live deployments | `src/env.rs` tests + setup precedence test | proposed |
| S23–S25, S27 | **MERGE** GitHub publication and retry | `review/github.rs::post_or_update_comment`, `pipeline.rs::publish_pr_review`, `retry::github_request` | marker-less comments, hand-built headers, two retry engines | low-medium — comments become updatable instead of appended | `review_publish_posts_once_and_reconciles_after_ambiguous_failure` (`src/bot/review/pipeline.rs:1944`) extended to commands/auto-fix | proposed |
| S26, S28a, S28d, S35 | **KEEP** no-retry review creation, LiteLLM-owned retry/SSRF gate, `&'static str` severity | none | would remove documented safety and zero-alloc choices | n/a | n/a | look-alike |
| S28b, S28c, S29 | **MERGE** gateway/MCP retry and token heuristic | `retry::retry_async`, `llm::cost::estimate_spend_microdollars` returning tokens too | retry-per-integration, heuristic-per-consumer | low | gateway/MCP stub tests; metrics equality test | proposed |
| S30–S34 | **MERGE** severity ranking, fingerprint parsing, cap derivation, strict gate parse | `review/findings.rs::severity_rank`, one marker parser, `SignalBudget` from `PolicyPack` | five rank maps, two fingerprint parsers, three caps | high for caps — changes user-visible finding counts | `tests/golden_detectors.rs`, reactions/ignore tests, gates tests | proposed (separate decision) |
| J01 | **MERGE** bounded response guard | `src/util.rs::bounded_body(response, limit, label)` | three divergent size guards | low — preserve limits and messages | existing detector/LLM response tests | proposed |
| J02 | **MERGE** GitHub repo JSON mapping | `db::models::RepoCreate::from_github_json` | two `github_id` rules | medium — zero/negative id acceptance differs | unit test on the constructor + both callers | proposed |
| J03, J04, J06, J07 | **MERGE** test scaffolding and local probe/failure helpers | existing `cfg(test)` base-URL seam, `status_of`/`callback_body`, `http_client`, local async helper | copied test setup and error shapes | low (test-only), medium for J06's public error text | narrow unit tests; check API error contract for J06 | proposed |
| J05 | **MERGE** command token→comment→log block | `post_issue_comment_kind` (`src/bot/commands.rs:283`) | three copies of one publication | low | command stub test | proposed |
| J08 | **KEEP** registries, DTO mirrors, metrics families | none | merging would hide distinct domain entries | n/a | n/a | look-alike |
| B06, B09 | **KEEP** placeholder duality and pagination shapes | none | intentional dialect and UI distinction | n/a | n/a | look-alike |
| DC01–DC03 | **KEEP** public API candidates; **CORRECT** the audit text | none | deletion is a public-API break | high for removals | downstream/tool confirmation first | proposed doc change |
| DP01 | **CANDIDATE** dev-deps `rand`, `tempfile` | none | n/a | low (test compilation) | tool confirmation before removal | proposed |

## Rationale for the non-obvious keeps

- **S02 capability ladder:** `effective_grants` (`src/api/rbac.rs:205-216`) is a product feature (viewer delegation) with exactly two callers (`src/api/repos.rs:309,352`). Folding it into `role_rank` would delete delegation; that is a scope change, not a refactor.
- **S26 no-retry review creation:** the comment at `src/bot/review/pipeline.rs:1425` explains that an ambiguous 5xx must be reconciled, not retried. Adding retry would reintroduce duplicate reviews.
- **S35 `&'static str` severity:** `src/detectors/mod.rs:129` avoids an allocation per finding; the cost is the five rank maps in S30. Fix the rank maps (one function), not the type.
- **J08 registries:** jscpd's `--ignore-identifiers` overlaps in `api/openapi.rs:32-93` and `config.rs:8-39` are one-offset self-overlaps — the repetition *is* the list of endpoints/fields.

## Sequencing for the implementation phase

1. **Decisions first, code second:** S13 and S33 change operator-visible behaviour (precedence, finding counts). Get an explicit answer before editing those paths. They are not part of a mechanical cleanup.
2. **Mechanical, low-risk merges:** J01, J03, J04, J05, J07, S21, S22, S28b/c, S29. Each has a local owner and a narrow test.
3. **High-risk merges, one at a time with their tests:** S04/S16–S18 (queries + webhook), S07–S10 (queue + review state), S23–S25 (publication), S01 (owner role). Do not combine two of these in one change.
4. **Documentation:** update `AGENTS.md`'s repository map for AC09 (file-backed migrations) in the same commit as any db-layer change, and update `.env.example` when S13 is decided.
5. **Close the loop:** re-run jscpd and all five ast-grep rules on the new HEAD, record before/after numbers in `VALIDATION.md`, and only then mark a decision `done`.

## What this decision register does not authorise

- No deletion of a `pub` item on name absence alone (DC01); no dependency removal on grep alone (DP01).
- No change to webhook signature checks, SSRF guards or offline-mode behaviour (`AGENTS.md` invariants).
- No change to API error status codes without a contract decision (S20).
- No frontend work; the React submodule is a separate repository.
