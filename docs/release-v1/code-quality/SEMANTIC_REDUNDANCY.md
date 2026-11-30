# Semantic Redundancy — one rule implemented more than once

**Method:** manual reading of the paths below; no tool can find two business rules that agree by accident. Every row cites a file and line that was opened. Categories: `semantic` unless stated. Status is `proposed` for every finding in this document — this pass changed no code. Line numbers are at HEAD `7d19029`.

## 1. Authorization and tenancy

### Implementation inventory ("may this user act on this repo/org/review?")

| # | Implementation | File:line | Rule |
|---|---|---|---|
| 1 | `require_organization` | `src/api/rbac.rs:104-116` | session → `role_rank(role) >= min.rank()` |
| 2 | `require_default_organization` | `src/api/rbac.rs:90-102` | (1) + `organization_id == DEFAULT_ORGANIZATION_ID` |
| 3 | `require_instance_operator` | `src/api/rbac.rs:133-142` | `is_bootstrap` only, no role; returns user without org |
| 4 | `require_capability` | `src/api/rbac.rs:218-230` | `effective_grants(role, capabilities)` contains the action |
| 5 | `require_repo_read` | `src/api/rbac.rs:152-162` | (1) at Viewer + `get_organization_repo(org, id)` |
| 6 | `require_review_read` | `src/api/rbac.rs:165-175` | (1) at Viewer + `get_review_with_repo(org, id)` |
| 7 | `change_member` actor check | `src/db/organizations.rs:60-70` | SQL role `== Some("owner")` exactly |
| 8 | last-owner / bootstrap protection | `src/db/organizations.rs:86-100` | inside the same transaction as (7) |
| 9 | `require_session` | `src/api/auth.rs:189-199` | token + `expires_at > NOW()`; no role/org |
| 10 | `switch_organization` | `src/db/sessions.rs:209-232` | membership exists for target org, `FOR KEY SHARE` |
| 11 | `get_session_user` | `src/db/sessions.rs:235-247` | view `dashboard_session_memberships`, joined on session org |
| 12 | `create` org | `src/api/organizations.rs:47` | `MinRole::Viewer` only; creator becomes owner (`src/db/organizations.rs:219-226`) |
| 13 | `owner_organization` | `src/db/installations.rs:160-171` | installation id → org where `status='active'` |
| 14 | `connected_organization` | `src/db/repos.rs:48-65` | full_name **and** github_id **and** installation_id, installation active |
| 15 | `get_owned_installation_token` | `src/bot/auth.rs:28-46` | `active_for_organization(org, inst)` before token exchange |
| 16 | `claim_for_organization` | `src/db/installations.rs:34-60` | first-writer-wins; refuses other-org owner and tombstones |
| 17 | `claim_with_token` | `src/db/installations.rs:99-156` | claim token org == caller org; tombstone/ownership checks |
| 18 | `invite_requires_oidc` | `src/api/auth.rs:433-435` | policy keyed on default-org membership |

**Verdict: these do not share one contract.** The only shared primitive is the `DashboardSessionUser` row from the `dashboard_session_memberships` view. There is no `can(actor, action, resource)`; the rules live in `api/rbac.rs`, `db/organizations.rs`, `db/installations.rs`, `db/repos.rs` and `bot/auth.rs`. Webhook/worker paths use installation ownership, not sessions at all.

### S01 — legacy `admin` role: two answers for the same authority — HIGH
- **Affected:** `src/api/rbac.rs:32-39,45-51,104-116` vs `src/db/organizations.rs:60-70`.
- **Evidence:** `rbac.rs:34` maps `"owner" | "admin" => 3` and `normalize_role` maps `"admin" => "owner"` (`:47`); `organizations.rs:67` is `if actor_role.as_deref() != Some("owner") { return Ok(MemberChange::Unauthorized); }`.
- **Root cause:** the role ladder was added during an `admin`→`owner` migration; the member-administration query predates it and was not updated. Verified by reading both bodies.
- **HARMFUL** — a legacy `admin` passes every `require_*` owner gate but cannot change members.
- **Owning abstraction:** `rbac::normalize_role` / `role_rank` (`src/api/rbac.rs:32-51`), applied before the DB comparison.
- **Chosen fix:** normalise `actor_role` via a shared helper in `db/organizations.rs` (or pass the already-normalised role from the caller). **Behaviour-compatibility risk:** medium — this *grants* member-administration to legacy `admin` accounts; confirm that is intended before shipping.
- **Status:** proposed; no test run in this pass.

### S02 — two role/capability ladders over one session — MEDIUM
- **Affected:** `src/api/rbac.rs:110` (`role_rank`), `src/api/rbac.rs:224` (`effective_grants`); callers `src/api/repos.rs:309,352`.
- **Evidence:** owner/admin/maintainer get both capabilities (`:207-209`); a viewer gets only explicit JSON grants (`:210-214`). `role_rank` is a separate match on the same `user.role`.
- **Root cause:** capability delegation was deliberately introduced as a delegable subset, not as a replacement for roles.
- **INTENTIONAL** — merging the ladders would remove a real product concept (viewer delegation). Keep both, but document that only `repos.rs:309,352` are capability-gated.
- **Owning abstraction:** none. **Chosen fix:** none; add a comment at `effective_grants` naming the two callers. **Risk:** none. **Status:** look-alike.

### S03 — instance operator discards organization context — MEDIUM
- **Affected:** `src/api/rbac.rs:133-142`.
- **Evidence:** `is_bootstrap` check returns `access(user).user`, so callers cannot apply an org scope; contrast `require_default_organization` at `:90-102`.
- **Root cause:** instance-wide operations are intentionally not tenant-scoped.
- **INTENTIONAL**, but the type makes it easy for a caller to assume an org check happened.
- **Owning abstraction:** none; **fix:** keep, return a distinct `InstanceOperator` type if the two stay separate. **Risk:** low (type-only); **status:** proposed.

### S04 — five repository/installation ownership predicates — HIGH
- **Affected:** `src/db/installations.rs:160-171,34-60,99-156`, `src/db/repos.rs:48-65`, `src/bot/auth.rs:28-46`, callers `src/bot/mod.rs:939,973,976,1113,1200`, `src/api/repos.rs:80`, `src/api/github.rs:351`, `src/bot/worker.rs:417`.
- **Evidence:** `connected_organization` requires full_name + github_id + installation_id (`repos.rs:55-60`) while `owner_organization` uses only the installation id (`installations.rs:165-169`). Both decide whether a webhook may mutate a tenant's repos.
- **Root cause:** each webhook event handler grew its own lookup with the fields it happened to have in the payload.
- **HARMFUL** — a repo can be "connected" at one entry point and not at another; a missed predicate is a cross-tenant write.
- **Owning abstraction:** `db::installations::active_for_organization` plus one `db::repos::resolve_installed_repo(org, full_name, github_id, installation_id)`.
- **Chosen fix:** route webhook handlers through that resolver; keep `claim_*` writes on their transaction helpers. **Risk:** high — wrong predicate changes which webhooks are accepted; prove with `tests/cross_tenant_isolation.rs` and `tests/full_backend.rs`. **Status:** proposed.

### S05–S06 — org creation at Viewer, invite OIDC policy — LOW
- **Affected:** `src/api/organizations.rs:47`, `src/db/organizations.rs:219-226`; `src/api/auth.rs:433-435`.
- **Evidence:** any Viewer may create an org and becomes its owner; invites require OIDC based on default-org membership.
- **Root cause:** distinct product rules, not duplicated logic. **INTENTIONAL**; no owner, no fix, no risk. **Status:** look-alike.

## 2. Domain state transitions

### review_jobs.status writers

| Writer | Transition | Guard |
|---|---|---|
| `src/bot/queue.rs:146-171` `persist_job` | → `pending` (from `failed`/`superseded`) | `WHERE $7 IS NULL OR EXISTS(receipt)` |
| `src/bot/queue.rs:229-241` `claim_batch` | `pending`/`failed`/stale `running` → `running`; → `dead` at attempt cap | `FOR UPDATE SKIP LOCKED`, `leased_until < NOW()` |
| `src/bot/queue.rs:344-384` `mark_done`/`mark_superseded`/`finish_job` | `running` → `done`/`superseded` | `lease_id` match **and** `status='running'` |
| `src/bot/queue.rs:357-369` `defer_for_sha_claim` | `running` → `pending`, attempts−1 | lease + `running` |
| `src/bot/queue.rs:387-435` `mark_failed` | `running` → `dead` or `failed`+backoff | lease + `running` |
| `src/bot/queue.rs:438-479` `schedule_review` | → `pending`; deliberately leaves `running` alone | ON CONFLICT on `status='running'` |
| `src/bot/queue.rs:482-494` `replay_dead_job` | `dead` → `pending` | `status='dead' AND organization_id=$2` (no lease) |
| `src/db/repos.rs:354` `delete_repo` | DELETE any status | repo `FOR UPDATE` |
| `src/bot/worker.rs:319,422,435,440,455,467,492` | callers of the above | outcome branches |

### S07 — allowed `review_jobs` transitions live in six SQL strings — MEDIUM
- **Affected:** `src/bot/queue.rs:146-171,229-241,344-384,357-369,387-435,438-479,482-494`.
- **Evidence:** every writer spells its own `status` predicate; three separate `CASE` expressions encode the attempt/backoff rule. No named state machine exists.
- **Root cause:** the queue was built write-by-write; the lease (`lease_id` + `status='running'`) is the only implicit invariant.
- **HARMFUL** — a new writer can bypass the lease. **Owning abstraction:** `src/bot/queue.rs::finish_job` already centralises the running→terminal path; extend it to all transitions.
- **Chosen fix:** one `transition_job(pool, id, lease_id, target)` using `FOR UPDATE SKIP LOCKED`; keep `schedule_review`'s `running` exemption as an explicit parameter. **Risk:** high if the lease or backoff semantics change; prove with `tests/production_hardening.rs` lease/heartbeat tests and `tests/postgres_smoke.rs`. **Status:** proposed.

### S08 — `reviews.status` has no transition guard — HIGH
- **Affected:** `src/db/reviews.rs:183` (`upsert_review` resets to `pending`), `:264-272` (`passed`/`failed`), readers at `:64-66,:374` (`failed`, `error`, `pending`, `running`, `passed`), `src/db/models.rs:65` (`ReviewUpdate` defined, zero callers — verified by `rg -F ReviewUpdate src tests`), migrations in `migrations/` (no CHECK constraint found).
- **Evidence:** the rank `CASE` at `reviews.rs:64-66` handles `'running'` and `'error'`, which no writer in `src/db/reviews.rs` produces; `upsert_review` can reset a `passed` review to `pending`.
- **Root cause:** review status was treated as a display field, not a state machine; the read-side enum grew ahead of the writers.
- **HARMFUL** — silent regression of completed reviews. **Owning abstraction:** `src/db/reviews.rs` is the only writer module.
- **Chosen fix:** one `set_review_status` with an explicit allowed set; delete the unused `ReviewUpdate` only after that helper exists. **Risk:** medium — a stricter set could reject legitimate re-reviews; test with a state-transition unit test. **Status:** proposed.

### S09 — installation status: one guarded writer, two bypasses — MEDIUM
- **Affected:** `src/db/installations.rs:246-260` `record_status` (refuses from `removed`, refuses no-op, deactivates repos), bypasses at `:42-44`, `:130-137` direct INSERT `'active'`, tests at `:295`, `src/api/github.rs:733`.
- **Root cause:** claim paths insert rows directly; status updates go through the guarded helper.
- **HARMFUL-lite** — a new claim path can create an `active` installation without the transition check.
- **Owning abstraction:** `db::installations::record_status`. **Chosen fix:** have claims call it after insert (or move the guards into a shared transaction helper). **Risk:** low-medium; **status:** proposed.

### S10 — three encodings of "is this run still mine" — HIGH
- **Affected:** `src/bot/queue.rs:344-384` (`lease_id`), `src/state.rs:166-195` (`lease_owner`), `src/db/reviews.rs:183` (nothing).
- **Evidence:** `ReviewState::set_reviewed_sha_async` uses a string lease owner; the queue uses a UUID lease id; `upsert_review` overwrites regardless of ownership.
- **Root cause:** three separately added freshness mechanisms.
- **HARMFUL** — a stale worker can mark a review complete after its job lease was reclaimed.
- **Owning abstraction:** the queue lease id, already carried by `ReviewJob`. **Chosen fix:** pass the lease id into the review-state write and check it in the same transaction. **Risk:** high; prove with an in-flight-job/heartbeat test in `tests/production_hardening.rs`. **Status:** proposed.

## 3. Configuration and defaults

| Helper family | File:line | Semantics |
|---|---|---|
| `parse` / `u32` / `u64` / `usize` | `src/env.rs:5-21` | zero/non-numeric → default |
| `flag_truthy` / `env_flag` / `env_set` | `src/util.rs:74-90` | missing/empty → false |
| `env_u64` / `env_usize` | `src/bot_runtime.rs:30-43` | `env_u64` filters `>0`; `env_usize` does **not** |
| `env_u32` | `src/api/rate_limit.rs:16-21` | no zero filter |
| `env_var` | `src/llm/config.rs:84-86` | plain `std::env::var` wrapper |
| `retention_days` | `src/db/audit.rs:7-13` | clamp 7..730 |
| pool parsing | `src/db/mod.rs:239-249` | clamp 2..64 / 5..120 |

**Direct reads:** `rg -n 'env::var\(|env::var_os\(' src` → **99 lines**; 8 are test-only (`src/llm/mod.rs:408,421`, `src/db/invites.rs:205`, `src/db/mod.rs:354,357`, `src/api/github.rs:546`, `src/api/setup.rs:1672,1757`), leaving **91 production lines**. Densest: `src/api/setup.rs` 14, `src/serve.rs` 10, `src/oidc.rs` 8, `src/main.rs` 6, `src/db/mod.rs` 5.

### S11 — three numeric env parsers with different zero semantics — MEDIUM
- **Affected:** `src/env.rs:5-21`, `src/util.rs:74-90`, `src/bot_runtime.rs:30-43`; also `src/api/rate_limit.rs:16-21`, `src/db/audit.rs:7-13`, `src/db/mod.rs:239-249`.
- **Evidence:** `env_usize` at `src/bot_runtime.rs:38-43` has no `.filter(|v| *v > 0)`, while `src/env.rs:7` has it and tests it at `:42-46`. Already recorded in `DEAD_CODE_AUDIT.md:52`.
- **Root cause:** local parsers were added before `crate::env` was the established helper; `src/env.rs:3` explicitly permits callers that accept zero.
- **HARMFUL** — `CODASAURUS_AUTO_IMPROVE_MAX_DIFF=0` means zero in one path and "use default" in another.
- **Owning abstraction:** `crate::env` (`src/lib.rs:41`). **Chosen fix:** add `env::usize_allow_zero` for knobs where zero is meaningful; migrate the rest. **Risk:** medium; **status:** proposed.

### S12 — 91 production direct env reads bypass the helpers — MEDIUM
- **Affected:** highest-density files above; examples `src/serve.rs:119,124,245,381,384`, `src/api/setup.rs:499,619,681,1307-1308,1558-1559`.
- **Evidence:** the 99/91 counts above; `src/api/mod.rs:48` and `src/serve.rs:438` re-read `GITHUB_APP_ID` directly.
- **Root cause:** startup/config code predates the helpers and secrets are read once at boot.
- **HARMFUL** for numeric knobs, **INTENTIONAL** for one-shot secrets. **Owning abstraction:** `crate::env` + `util::env_set`. **Chosen fix:** migrate numeric knobs only; leave one-shot secrets. **Risk:** low if semantics preserved; **status:** proposed.

### S13 — contradictory DB-vs-env precedence — HIGH
- **Affected:** `src/db/config.rs:227-235` (`config_or_env`: DB wins) vs `src/db/config.rs:294-302` (`ENV_MIRROR_KEYS` docs: at boot env wins; `apply_db_to_env` at `:385-387` skips keys already set in env; `sync_env_mirrors_to_db` at `:418-425` copies env→DB when DB row is absent). Other DB-first paths: `src/llm/config.rs:88-95`, `src/bot/offline.rs:50-70`, `src/api/mod.rs:36-55`.
- **Evidence:** quoted doc at `db/config.rs:298-301`: "At boot: env wins when set; otherwise DB is applied into the process env." `config_or_env` at `:228-234` returns the DB value first.
- **Root cause:** the mirror mechanism was added later than `config_or_env` and both are "correct" for their own keys, but they share one dashboard and one `.env` file.
- **HARMFUL** — `OIDC_ISSUER` is DB-first while `PUBLIC_URL` is env-first; an operator cannot predict which wins without reading the module.
- **Owning abstraction:** `db::config::config_or_env` (already used for OIDC/Jira/Linear at `src/api/settings.rs:608,686-692,739`).
- **Chosen fix:** make every mirrored key resolve through `config_or_env` *or* document the two classes explicitly in `.env.example`. **Risk:** high — reversing precedence changes live deployments. **Status:** proposed; needs an operator decision, not a blind merge.

### S14–S15 — global env mutation and silent zero clamp — MEDIUM
- **Affected:** `src/db/config.rs:385-391` (`std::env::set_var` through `util::env_set`), `src/db/mod.rs:239-249`.
- **Evidence:** zero for `CODASAURUS_DB_MAX_CONNECTIONS` parses, then `.clamp(2,64)` yields 2, not the default 16.
- **Root cause:** clamp-after-parse instead of `env::u32`. **HARMFUL-lite.** **Owning abstraction:** `crate::env`. **Fix:** parse with `env::u32`, then clamp. **Risk:** low. **Status:** proposed.

## 4. Database access semantics

### S16 — tenant predicate repeated 72 times — HIGH
- **Affected:** SQL across `src/db/*.rs`; `rg -F 'organization_id = ' src/db` → **72 lines**; `rg -o -F '::text::uuid' src` → **161 occurrences** (verified). Examples `src/db/repos.rs:11,27,41,100`, `src/db/organizations.rs:28-31,72-76`, `src/db/audit.rs:43-57`, `src/db/reviews.rs:120-142`.
- **Root cause:** every query hand-spells `organization_id = $n::text::uuid`; two query builders duplicate the predicate.
- **HARMFUL** — a query that omits it is a tenant leak; nothing enforces its presence.
- **Owning abstraction:** a new `src/db/scope.rs` is justified here because it removes one concept (tenant scope), not hides several; reuse the existing `QueryBuilder` style in `audit.rs`/`reviews.rs`.
- **Chosen fix:** one `org_scoped_query(select, org, filters)`; migrate the 72 sites incrementally. **Risk:** high — SQL rewrite; prove with `tests/cross_tenant_isolation.rs` and `tests/organization_migration.rs`. **Status:** proposed.

### S17 — two duplicate org-scoped query builders — MEDIUM
- **Affected:** `src/db/audit.rs:43-57` `scoped_audit_query`, `src/db/reviews.rs:120-142` `organization_reviews_query`.
- **Evidence:** both push `organization_id = <bind>::text::uuid` then optional filters; verified by reading both bodies.
- **HARMFUL**; owner as S16; fix: fold into `org_scoped_query`; **risk:** low; **status:** proposed.

### S18 — repository identity resolved five ways — HIGH
- **Affected:** `src/db/repos.rs:33-45` (`get_organization_repo_by_full_name`), `:48-65` (`connected_organization`), `:89-115` (`discover_from_pull_request`), `:265-311` (`reconcile_repo_location`), plus inline `src/bot/mod.rs:1169` and `src/bot/queue.rs:140-155`.
- **Evidence:** each uses a different subset of `organization_id`, `full_name`, `github_id`, `installation_id`; `bot/mod.rs:1169` lacks the `github_id` check present in `repos.rs:55-60`.
- **Root cause:** entry-point-driven lookups added over time. **HARMFUL** — the same PR can resolve to different repos in different paths.
- **Owning abstraction:** `src/db/repos.rs` with one explicit `RepoIdentity` predicate (no new module).
- **Chosen fix:** one resolver taking an identity struct; keep location reconciliation as a separate write. **Risk:** high; prove with webhook tests in `tests/full_backend.rs`. **Status:** proposed.

### S19–S22 — other DB divergences

| ID | Cat / Sev | Files:line | Evidence | Root cause | H/I | Owner | Fix | Risk | Status |
|---|---|---|---|---|---|---|---|---|---|
| S19 pagination | semantic / low | `src/db/reviews.rs:75,101-104`; `src/db/audit.rs:23-26` | fixed `$4/$5`, builder `LIMIT/OFFSET`, no cursor anywhere | different UI shapes | INTENTIONAL | none | none | none | look-alike |
| S20 conflict mapping | semantic / medium | `src/api/errors.rs:45-49`; `src/db/organizations.rs:216-218`; `src/db/repos.rs:236,308,332-350` | all `sqlx::Error` → 500; conflicts signalled via `Ok(None)`/`Ok(false)` or inline `is_unique_violation()`; no 409 | DB layer had no typed conflict | HARMFUL | `api::errors::ApiError` | map unique violation to 409 at API boundary | medium (API contract) | proposed |
| S21 hardcoded org uuid | semantic / low | `src/db/organizations.rs:28,73` vs `src/db/mod.rs:25` | literal `'00000000-0000-4000-8000-000000000001'` in two SQL strings | copy from constant | HARMFUL | `db::DEFAULT_ORGANIZATION_ID` | one-line substitution | low | proposed |
| S22 duplicated member SELECT | exact / low | `src/db/organizations.rs:27-31` vs `:72-76` | verbatim SELECT differing only in `FOR UPDATE` clause | copy | HARMFUL-lite | `db::organizations` | shared const SQL string | low | proposed |

## 5. GitHub publication

| Path | Location | Contract |
|---|---|---|
| Slot comments (walkthrough/checks/readiness/status/…) | `src/bot/review/github.rs:389` → `:430`, marker `:349`, create `:476`, listing failure aborts `:465` | stored id → PATCH, else marker scan |
| Raw command comment | `src/bot/commands.rs:305` | `retry::github_request`, no marker/slot |
| Raw ignore reply | `src/bot/commands.rs:1279` | same, no marker |
| PR review (findings/approve) | `src/bot/review/pipeline.rs:1351,1427`, reconcile `:1387-1419` | marker + pre-check + reconcile; no retry by design `:1425` |
| PR review (auto-fix) | `src/bot/review/llm.rs:232-249` | hand-built headers, `review_exists` `:209`, warn-only on failure `:247` |
| Check run | `src/bot/github_extra.rs:266`, dedup `:358`, no idempotency key `:347` | lookup + annotation dedup |
| Reactions/labels/reviewers/PR patch | `src/bot/github_extra.rs:13,105,417,62` | best-effort `post_json` retries |

### S23 — command comments have no idempotency marker — HIGH
- **Affected:** `src/bot/commands.rs:305`, `:1279` vs `src/bot/review/github.rs:389-476`.
- **Evidence:** both use `retry::github_request` directly; `post_or_update_comment` (`:389`) is the only path with stored id + marker reconciliation.
- **Root cause:** commands were implemented before the publication contract existed.
- **HARMFUL** — a retry after an ambiguous 5xx posts a second user-visible comment.
- **Owning abstraction:** `bot::review::github::post_or_update_comment`, extended with a `kind`.
- **Chosen fix:** route both command paths through it. **Risk:** low-medium — becomes updatable in place instead of appended; test with a local-stub command test. **Status:** proposed.

### S24 — auto-fix review bypasses the review publication contract — HIGH
- **Affected:** `src/bot/review/llm.rs:232-249` vs `src/bot/review/pipeline.rs:1351-1419`; headers helper at `src/bot/review/github.rs:163`.
- **Evidence:** `llm.rs:233-243` hand-builds headers instead of `github_api_headers`; `:244-248` only logs `tracing::warn!` on POST failure; `pipeline.rs:1387-1419` reconciles.
- **Root cause:** auto-fix suggestions were added as an independent LLM path.
- **HARMFUL**; owner: `pipeline.rs::publish_pr_review`. **Fix:** make it `pub(crate)` and call it from `llm.rs`. **Risk:** low; prove with the existing local-stub idempotency test (`src/bot/review/pipeline.rs:1944`). **Status:** proposed.

### S25 — two GitHub retry engines — MEDIUM
- **Affected:** `src/retry.rs:48` `retry_async`, `src/retry.rs:101` `github_request`; `src/bot/review/github.rs:145` uses `retry_async`, `src/bot/commands.rs:306,1282` and `src/api/repos.rs:259` use `github_request`.
- **Evidence:** `github_request` honours `Retry-After`/`x-ratelimit-reset` (`retry.rs:158`) and records 429 metrics (`:130`); `retry_async` + `is_reqwest_error_retryable` (`github.rs:145`) ignores them.
- **Root cause:** two retry layers introduced at different times. **HARMFUL** — review publication can burn through rate limits.
- **Owning abstraction:** `retry::github_request`. **Fix:** move review publication onto it. **Risk:** low-medium; existing stub at `github.rs:736` still applies. **Status:** proposed.

### S26–S27 — remaining publication divergences

| ID | Cat / Sev | Files:line | Evidence | H/I | Fix | Risk | Status |
|---|---|---|---|---|---|---|---|
| S26 PR-review create deliberately unretried | semantic / low | `src/bot/review/pipeline.rs:1425` | comment explains 5xx ambiguity; reconcile at `:1387-1419` instead | INTENTIONAL | keep | none | look-alike |
| S27 check run has no idempotency key | semantic / medium | `src/bot/github_extra.rs:347,358` | lookup + annotation dedup only; ambiguous POST can duplicate a check run | HARMFUL-lite | route through marker contract if available | medium | proposed |

## 6. LLM / MCP boundaries

### S28 — retry and timeout implementations
- **Inventory:** `retry_async` `src/retry.rs:48`; `github_request` `src/retry.rs:101`; GitHub client timeout 60s `src/bot/review/github.rs:39`; LLM client timeout from env `src/llm/client.rs:14`; MCP 20s `src/mcp/client.rs:19`; gateway 15s `src/llm/gateway.rs:166`.
- **S28a (`src/llm/client.rs:81-84`)**: deliberately no retry — LiteLLM owns it. **INTENTIONAL**, matches `AGENTS.md`.
- **S28b (`src/llm/gateway.rs:186-217`)**: admin `request` has no retry at all while `client.rs:1-3` documents "one retry path". **HARMFUL-lite**; fix: either use the shared retry helper or state that admin calls are single-attempt by design. **Risk:** low. **Status:** proposed.
- **S28c (`src/mcp/client.rs:124`, `src/mcp/cache.rs:75`)**: `req.send()` has no retry; a transient failure is cached negatively for 300s. **HARMFUL**; owner `retry::retry_async` with `RetryConfig::quick()` around `call_rpc`'s send. **Risk:** low; **status:** proposed.
- **S28d (`src/mcp/client.rs:103,21,13`)**: SSRF gate, redirects disabled, 256 KiB cap. **INTENTIONAL** — keep.

### S29 — budget accounting — MEDIUM
- **Affected:** `src/llm/budget.rs:1` (enforcement in LiteLLM), `src/llm/cost.rs:110` `estimate_spend_microdollars`, callers `src/metrics.rs:73`, `src/db/events.rs:19`; heuristic duplicated at `src/db/events.rs:14-16` and `src/metrics.rs:73` (`prompt_chars/4`, `0.4*max_tokens`); spend at `src/llm/client.rs:99-102,121` records `max_tokens`, never actual completion tokens.
- **Root cause:** metrics and events each re-derive the token heuristic; the ledger is estimate-only by design.
- **HARMFUL-lite** for the duplicate heuristic, **INTENTIONAL** for LiteLLM enforcement.
- **Owning abstraction:** `llm::cost::estimate_spend_microdollars`; return the token estimate alongside the cost so callers stop re-deriving it. **Risk:** low. **Status:** proposed.

## 7. Review engine conventions

| ID | Cat / Sev | Files:line | Evidence | H/I | Owner / fix | Risk | Status |
|---|---|---|---|---|---|---|---|
| S30 severity ranking ×5 | semantic / medium | `src/bot/review/findings.rs:5-19`, `src/bot/markdown.rs:288-291,510-511,569-571`, `src/bot/github_extra.rs:136-141`, `src/gates.rs:113-117`, `src/bot/quality.rs:26-30` | five `match`/rank tables; only `findings.rs:4` warns on unknown values, others rank `_` as info | HARMFUL | `review::findings::severity_rank`; callers delegate | medium (serialized strings) | proposed |
| S31 policy detector absent from registry | semantic / medium | `src/bot/policy.rs:184,213,232,264` vs `src/detectors/mod.rs:47-120` | emits `detector: "policy"`; registry documented as single source of truth (`:41-46`) has no policy entry; `Findings::extend` debug-assert at `:200` is latent | HARMFUL | register `policy` or document why it is external | low | proposed |
| S32 fingerprint parsers diverge | semantic / high | `src/bot/review/github.rs:269`, `src/bot/reactions.rs:11-54`, `src/bot/markdown.rs:58` | `github.rs` scans `fingerprint: <hex>` anywhere; `reactions.rs` requires a backtick or `@codasaurus ignore` prefix and `len>=8`; both parse the same 12-char `short_fp`; dedup uses `short_fp` (`:218`) while reactions scan the full body (`:23`) | HARMFUL | one `parse_fingerprint_markers` in `review::findings`; reactions delegates | medium (undo/ignore semantics) | proposed |
| S33 caps enforced three times | semantic / medium | `src/bot/policy.rs:207` (`max_blocking=0`, `max_warnings=50`, defaults `:19-31`), `src/bot/quality.rs:49` (`SignalBudget` 12/5/0), `src/bot/strictness.rs:64`, `src/bot/review/effective_policy.rs:100` | no reconciliation between policy-pack caps and signal budget | HARMFUL | derive `SignalBudget` from `PolicyPack` | high (user-visible finding counts) | proposed |
| S34 gates fail open on typo | semantic / low | `src/gates.rs:152` | `parse_metric` silently defaults unknown metrics to `Issues`, widening the gate | HARMFUL | strict parse with warning | medium | proposed |
| S35 `&'static str` severity | semantic / low | `src/detectors/mod.rs:129` | forces string literals at 14 construction sites incl. `src/bot/review/llm.rs:183`; zero-alloc benefit | INTENTIONAL | none | none | look-alike |

## Ranked changes — the five that most reduce real risk or complexity

These drive the implementation phase. Each is a merge of existing concepts, not a new abstraction layer.

1. **One tenant scope and one repository identity resolver** (S04, S16–S18, S21, S22). *Reduces:* cross-tenant write risk; removes the "which predicate applies here?" concept. *Blast radius:* every `src/db/*.rs` query with `organization_id`, plus webhook handlers in `src/bot/mod.rs:939-1200`, `src/bot/queue.rs:140-155` and `src/bot/auth.rs:28-46`. *Proof test:* `tests/cross_tenant_isolation.rs` and `tests/organization_migration.rs` plus a new test that the same payload resolves to one repo at every webhook entry point.
2. **One authorization predicate for owner-level actions** (S01, S03, S04). *Reduces:* the legacy-`admin` contradiction and installation-vs-session ambiguity. *Blast radius:* `src/api/rbac.rs`, `src/db/organizations.rs:60-100`, `src/db/installations.rs`, `src/bot/auth.rs`. *Proof test:* a regression test asserting legacy `admin` and `owner` get the same member-management answer, plus existing cross-tenant tests.
3. **One state-transition gate for `review_jobs` and `reviews`** (S07–S10). *Reduces:* stale-worker completion and silent reset of finished reviews. *Blast radius:* `src/bot/queue.rs`, `src/bot/worker.rs`, `src/db/reviews.rs`, `src/state.rs`. *Proof test:* `tests/production_hardening.rs` lease/heartbeat/in-flight tests and `tests/postgres_smoke.rs`; add a test that a `passed` review cannot be reset by `upsert_review`.
4. **One GitHub publication + retry contract** (S23–S25, S27). *Reduces:* duplicate user-visible comments/reviews and rate-limit burn. *Blast radius:* `src/bot/review/github.rs`, `src/bot/review/pipeline.rs`, `src/bot/review/llm.rs`, `src/bot/commands.rs`, `src/bot/github_extra.rs`, `src/retry.rs`. *Proof test:* `review_publish_posts_once_and_reconciles_after_ambiguous_failure` (`src/bot/review/pipeline.rs:1944`) extended to command comments and auto-fix reviews.
5. **One config-resolution contract** (S11–S15). *Reduces:* "DB or env?" ambiguity and zero-value drift. *Blast radius:* `src/env.rs`, `src/util.rs`, `src/db/config.rs`, `src/bot_runtime.rs`, `src/db/mod.rs`, `src/api/setup.rs`, `src/serve.rs`, `.env.example`. *Proof test:* `src/env.rs` unit tests plus a setup test asserting DB and env precedence for one mirrored and one DB-first key. Requires an operator decision before reversing precedence.

**Not in the top five but tracked:** S30–S34 (severity ranking, policy registry, fingerprint parsing, cap reconciliation, fail-open gates). They change user-visible finding counts, so they need their own decision and tests rather than being folded into a structural pass.

## Not checked

- Runtime behaviour of any path; no test was executed in this pass.
- `src/bot/review/pipeline.rs` (2,052 lines) was grepped for call sites but not read end-to-end; its internal review-state writes are inferred from `db/reviews.rs` and `bot/queue.rs`.
- `src/api/users.rs` as the caller of `change_member`; the strict-owner divergence (S01) is established from both rule bodies but not from that caller.
- Migration CHECK constraints beyond a grep; indexes behind the pagination queries.
- Frontend consumers of API error statuses and finding severity labels.
