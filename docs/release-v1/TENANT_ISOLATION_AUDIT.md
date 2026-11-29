# Tenant isolation audit (release v1 gate)

Scope: every code path that reads or writes organization-scoped data in
`src/db/*`, `src/api/*`, `src/bot/*`, `src/learning/*`, `src/index/*`,
`src/state.rs`, `src/mcp/*`, plus the schema in `migrations/*.sql`.
Static audit only: no tests were run and no database was mutated for this
report. `CONFIRMED` means the query/handler evidence is in the tree at the
cited line; it does **not** mean a live exploit was demonstrated. `UNVERIFIED`
means a runtime fixture is required to decide the question.

## Verdict on the release gate

The literal gate, "no unresolved critical tenant-isolation defects", is **not
provably satisfied**.

- No **live** cross-tenant read or write through an authenticated HTTP handler
  was found. Every handler that resolves a repo/review/user id
  (`src/api/rbac.rs:152-173`, `src/api/reviews.rs:93-103`,
  `src/api/repos.rs:268-339`, `src/api/triage.rs:151-165`) resolves it with an
  org-scoped query using `access.organization_id` from the session view.
- There are, however, **confirmed unresolved defects** against ADR-0002
  (`docs/adr/0002-tenant-identity-authorization.md`): no RLS at all, six
  production queries that use the forbidden "global lookup, late/no ownership
  check" pattern, a review checkpoint table with no tenant key, and hardcoded
  `DEFAULT_ORGANIZATION_ID` across the queue/webhook/CLI/command paths. These
  are latent today only because a `CHECK` constraint pins the data-bearing
  tables to the bootstrap organization. A second organization can be created
  through the API, so the constraint is a temporary guard, not a design that
  isolates tenants.
- `docs/release-v1/FEATURE_INVENTORY.md:43` and
  `docs/release-v1/INCOMPLETE_FEATURES.md:19-23` already classify tenant
  isolation as PARTIALLY IMPLEMENTED / High. That classification is correct.

## 1. Schema: scoped vs global

`migrations/0033_organization_foundation.sql:83-96` adds `organization_id UUID
NOT NULL DEFAULT <bootstrap> REFERENCES organizations(id)` plus a
`legacy_bootstrap_organization CHECK (organization_id = <bootstrap>)` to 23
tables (24 where pgvector is installed). Constraint drops since then:
`0047:3` audit_log, `0048:1` invites, `0050:2,7` review_comments /
reviewed_commits, `0052:2,8` dismissed_findings / learned_rules,
`0053:2,8,14,42` repo_symbols / repo_edges / index_status /
repo_symbol_embeddings. **No other table has had the constraint dropped.**

Tables carrying an `organization_id` column: **30**.

| Table | Org key evidence | CHECK still present? | Can hold 2nd-org rows? |
|---|---|---|---|
| `agent_events`, `dismissals`, `finding_baseline`, `findings`, `mcp_oauth_states`, `mcp_oauth_tokens`, `pr_diff_lines`, `pre_merge_check_runs`, `quality_gates`, `repos`, `review_jobs`, `reviews`, `webhook_deliveries` | `0033:83-96` | yes | **No** (23514) |
| `audit_log`, `invites`, `review_comments`, `reviewed_commits`, `dismissed_findings`, `learned_rules`, `repo_symbols`, `repo_edges`, `index_status`, `repo_symbol_embeddings` | `0033:83-96`, drops above | no | Yes |
| `sessions` | `0046:2` | never had one | Yes |
| `organization_memberships`, `teams`, `team_memberships`, `github_installations` | `0033:14,32,42,59` | n/a (native key) | Yes |
| `review_policy_revisions`, `organization_review_defaults` | `0041:2`, `0042:2` | n/a (native key) | Yes |

Tenant roots / indirect:
- `organizations` (`0033:3`) is the tenant root; its `id` is the org key.
- `review_github_checks` (`0045:2-5`) has **no** `organization_id`; it is keyed
  only by `review_id BIGINT PRIMARY KEY REFERENCES reviews(id)`.

Genuinely global (no org key, evidence):
- `app_config` (`0001:11`). `0033:88-90` explicitly keeps platform config out
  of the owned-table list but notes "Tenant settings currently stored in
  app_config need a per-key cutover". `review_strictness` was cut over in
  `0042:14-17`; LLM/MCP/ticket keys were not.
- `users` (`0001:105`), `oidc_identities` (`0037:3`),
  `oidc_account_lifecycle` (`0049:3`), `oidc_logout_watermarks` (`0051:12`).
  Identity is provider-global; org affiliation lives in
  `organization_memberships`.
- `schema_version` was dropped (`0032:2`).

Proof that the CHECK is load-bearing: `tests/organization_migration.rs:93-99`
asserts SQLSTATE `23514` when inserting a second-org `review_jobs` row, and
`:232-245` asserts FK `23503` (not a leak) for reviews/findings after those
specific CHECKs are dropped.

## 2. Query inventory

Method: static extraction of every `sqlx::query*` / `db_*!` call site in the
scope directories, excluding `#[cfg(test)]` modules, counting a query as
org-filtered when its SQL text contains `organization_id`.

- Non-test query call sites: **176**
- With `organization_id` in the SQL: **98**
- Without: **78**
- Of the 78, **43** touch an org-scoped table (the other 35 touch `app_config`,
  `users`, OIDC tables, or are connectivity probes).

Org value sources in the filtered queries:
- Session: `access.organization_id` from `dashboard_session_memberships`
  (`src/db/sessions.rs:240`), reached via `require_organization`
  (`src/api/rbac.rs:104-117`). Used by every authenticated API handler.
- Path/repo lookup: `src/api/rbac.rs:152-173` resolves repo/review id with
  `get_organization_repo` / `get_review_with_repo` (`src/db/repos.rs:23`,
  `src/db/reviews.rs:149`), both org-filtered.
- Job: `src/bot/worker.rs:533` and `src/bot/review/pipeline.rs:101,533` use
  `job.organization_id`.
- Hardcoded `DEFAULT_ORGANIZATION_ID`: webhook ingest, queue enqueue/schedule,
  CLI schedule, bot commands, detector learning filter (see T-03).

## 3. Findings

### T-01 — HIGH — CONFIRMED — no RLS; isolation is application-only
Evidence: no `ENABLE ROW LEVEL SECURITY`, `CREATE POLICY`, or `row_security`
statement exists in `migrations/*.sql` or in the scanned Rust sources. ADR-0002
requires RLS "after application ownership is complete" with a non-owner,
non-`BYPASSRLS` role; that step has not happened.
Why it matters: any one missed `WHERE organization_id = ...` is a direct
cross-tenant read/write. There is no database backstop.
How to prove: create org A and org B rows in `learned_rules` and `sessions`,
connect with the application role used in production, run a bare
`SELECT * FROM learned_rules`, and observe both orgs' rows returned. Under the
intended design it should return none/only the session's org.

### T-02 — HIGH — CONFIRMED as pattern — global lookup with no/late ownership check
ADR-0002 explicitly forbids "global object lookup followed by a late ownership
check". These production queries do it:

| file:line | query | org filter | live today? |
|---|---|---|---|
| `src/db/repos.rs:36` | `SELECT * FROM repos WHERE id = ?` | none | blocked by CHECK on `repos` |
| `src/db/repos.rs:43` | `SELECT * FROM repos WHERE full_name = ?` | none | blocked by CHECK + global unique `full_name` |
| `src/db/reviews.rs:247` | `INSERT INTO review_github_checks (review_id, payload) VALUES ($1,$2) ...` | table has no org key | blocked by CHECK on `reviews` |
| `src/db/reviews.rs:256` | `UPDATE reviews SET status = $2, completed_at = NOW() WHERE id = $1` | none | blocked by CHECK on `reviews` |
| `src/db/reviews.rs:271` | `SELECT r.id, c.payload FROM reviews r JOIN review_github_checks c ... WHERE r.repo_id=$1 AND r.pr_number=$2 AND r.pr_head_sha=$3` | none | blocked by CHECK on `reviews` |
| `src/db/reviews.rs:302` | `DELETE FROM findings WHERE review_id = $1` | none | blocked by CHECK on `findings` |
| `src/db/reviews.rs:353` | `SELECT * FROM findings WHERE review_id = ?` | none | no production caller (test-only) |
| `src/db/reviews.rs:382` | `SELECT f.* FROM findings f WHERE f.review_id = (SELECT r.id FROM reviews r WHERE r.repo_id=? AND r.pr_number=? ...)` | none | blocked by CHECK on `reviews`/`findings` |
| `src/db/review_defaults.rs:13` | `SELECT d.strictness, d.revision FROM repos r JOIN organization_review_defaults d USING (organization_id) WHERE r.id = $1` | join carries org, WHERE does not | blocked by CHECK on `repos` |
| `src/api/github.rs:70` | `SELECT installation_id FROM repos WHERE installation_id IS NOT NULL LIMIT 1` | none | blocked by CHECK; handler is default-org-only |

Why it leaks when the guard is lifted: the selectors are globally unique
surrogate ids (`repos.id`, `reviews.id`, `findings.review_id`) or no key at all,
so a caller that can supply another org's id reads or mutates that org's row.
No handler performs a second membership check after these calls (the bot call
sites are `src/bot/review/pipeline.rs:219,1409` and
`src/bot/review/persist.rs:21`).
How to prove: in a transaction, drop the CHECK on `reviews`/`findings`, insert
org A and org B reviews, then call `db::reviews::update_review` /
`pending_github_check` / `get_latest_completed_findings_for_pr` with org A's
id from an org B job context and assert no org A row is returned/changed.

### T-03 — HIGH — CONFIRMED hardcoding — `DEFAULT_ORGANIZATION_ID` in webhook/queue/CLI/commands
| file:line | effect |
|---|---|
| `src/bot/mod.rs:1052-1068` | PR webhook looks up and discovers repos only in the default org |
| `src/bot/mod.rs:721` | bot commands are ignored unless the repository resolves to the default org |
| `src/bot/queue.rs:210` | `persist_job` binds the bootstrap org for job + delivery + repository_id |
| `src/bot/queue.rs:502` | `schedule_review` binds the bootstrap org and resolves the repo by name in that org |
| `src/bot/queue.rs:509` | `replay_dead_job` updates by global job id, no org |
| `src/main.rs:186` | CLI `schedule` has no org argument, so it always uses T-03's `queue.rs:502` |
| `src/bot/commands.rs:334,380,1148,1182,1193,1213,1266,1364` | command review/index/stats/learning use the bootstrap org |
| `src/detectors/mod.rs:229` | `run_all` filters findings with bootstrap-org learned rules |

What breaks, and when: as soon as `repos`, `review_jobs`, `reviews` and
`findings` can hold a second org's rows (i.e. their `legacy_bootstrap_organization`
CHECKs are dropped, the same contract change already applied to
`invites`/`learned_rules`/`index_status`), (a) PR webhooks for a second org's
repo are silently skipped at `src/bot/mod.rs:1052` (`repository_paused` /
`connection_unavailable`), (b) jobs scheduled or replayed from a second-org
context are labelled and executed as default-org work, and (c) a command or
detector run on a second-org repo filters/mutates default-org learning state.
Today this is **not** a live cross-tenant leak because those CHECKs still
reject second-org rows; it is a confirmed, unresolved blocker to turning the
half-built second org into a real tenant.
How to prove: create a second org, drop the CHECKs in a test transaction,
create a repo/review/job owned by it, deliver a signed PR webhook for that
repo, and assert the enqueued `review_jobs.organization_id` equals the second
org; today it is either absent or the bootstrap id.

### T-04 — MEDIUM — CONFIRMED — global table used for tenant-ish settings
`app_config` is global (`migrations/0001:11`, `src/db/config.rs:200,238,285`).
`src/api/settings.rs:339-420` writes LLM/ticket/MCP keys, daily budget and
similar values through `db::config::set_config` into that table. The write
side is protected: `require_owner` / `require_maintainer` resolve to
`require_default_organization` (`src/api/rbac.rs:90-102`), so a second-org owner
gets 403. The read side `GET /api/settings` is likewise default-org-only
(`src/api/settings.rs:149`). Live cross-tenant write: **UNVERIFIED** (no tenant
path reaches it). The defect is that a second org silently shares the default
org's integration credentials and budget, contrary to ADR-0002's "integration
credentials carry tenant context" and the migration's own per-key cutover note.
How to prove: create org B, sign in as its owner, `GET /api/settings` (expect
403 today), then inspect `app_config` as that org and show the values are the
default org's. A per-tenant cutover would give org B an empty/independent set.

### T-05 — MEDIUM — CONFIRMED — `review_github_checks` has no tenant key
`migrations/0045:2-5` defines `review_github_checks(review_id BIGINT PRIMARY KEY
REFERENCES reviews(id), payload JSONB)`, with no `organization_id`. All access
is by `review_id` (`src/db/reviews.rs:247,271`, `src/state.rs:177`). Today the
FK plus the CHECK on `reviews` keeps it in the default org. When those guards
are lifted, the checkpoint is a tenantless object addressed by a global id,
which is exactly the ADR-0002 forbidden shape.
How to prove: after dropping the CHECK on `reviews`, insert one org A and one
org B review, call the checkpoint write from an org B context, and query the
table with only `review_id` to show no org attribution is recorded.

### T-06 — LOW — CONFIRMED — default-org audit writes from unscoped helper
`src/db/audit.rs:66` inserts `audit_log` without `organization_id`; the column
default from `0033` is the bootstrap id (only the CHECK was dropped in `0047`).
Every current caller is a default-org or instance-operator context
(`src/api/auth.rs:535`, `src/api/settings.rs:381,419,495,582,659`,
`src/api/mcp.rs:166,207`, `src/api/users.rs:290`, `src/bot/mod.rs:971`), so
there is no confirmed live leak. It is a latent misattribution: the first
audited action performed by a second-org actor through a new handler would be
written into the default org's audit trail.
How to prove: call `db::audit::log_event` from a request whose session org is
org B and assert the row's `organization_id`; today there is no such caller.

## 4. `DEFAULT_ORGANIZATION_ID` verdict

Option (b), with a qualification: it is not a live cross-tenant data leak
today, but it is a **live multi-tenancy defect**, not a legitimate "single-org
product" state.

Evidence for "single-org today":
- `legacy_bootstrap_organization` CHECK at `migrations/0033:95` still exists on
  all 13 data-bearing tables listed in section 1;
  `tests/organization_migration.rs:93-99` proves it rejects a second-org row.
- `github_installations` is globally keyed on `id` (`0033:57-63`) and both
  registration paths bind the bootstrap org (`src/db/installations.rs:36,103`);
  there is no API to add an installation to a second org. Without an
  installation, a second org cannot own a `repos` row and therefore cannot own
  a review, finding or job.

Evidence that "single-org today" is not a valid permanent answer:
- A second org **can be created right now**: `POST /api/organizations`
  (`src/api/organizations.rs:40-80`) accepts any viewer and calls
  `create_for_member` (`src/db/organizations.rs:160-190`), which inserts the
  organization and an owner membership. `PUT /api/organizations/active`
  (`src/api/organizations.rs:84-96`, `src/db/sessions.rs:214`) switches the
  session after verifying membership. Second orgs already accumulate real
  data: memberships, sessions, invites, audit rows, learning rules and index
  rows (all had the CHECK dropped).
- The bot/queue paths in T-03 do not resolve the org of the object they act
  on; they force the bootstrap id. That is a behavioural fork the moment the
  guard is lifted, and it already makes second-org learning rules invisible
  to reviews (`src/detectors/mod.rs:229`).

So: hardcoded id = safe against cross-tenant exposure only while the CHECKs
hold; the CHECKs are a migration compatibility bridge (`0033:1-2` says "A
later cutover must switch those queries before lifting the bootstrap check"),
and that cutover has not happened.

## 5. Negative tests to write

Fixtures: org A = bootstrap `00000000-0000-4000-8000-000000000001`, org B =
created via `POST /api/organizations`; actor A and actor B each hold a viewer
or owner membership in their own org only; object A is a row owned by org A.
All are DB-gated integration tests in `tests/full_backend.rs` or
`tests/postgres_smoke.rs` conventions (use `common::database_url()`, unique
fixtures, rollback/truncate as the neighbouring tests do).

1. **Cross-org review read (T-02).** `GET /api/reviews/{orgA_review_id}` with
   actor B's session cookie. Expected 404, response contains no finding,
   file path, PR title or policy from org A. Repeat for
   `GET /api/reviews/{id}/findings` and `/sarif`.
2. **Cross-org repo mutation (T-02).** `PUT /api/repos/{orgA_repo_id}` and
   `DELETE /api/repos/{orgA_repo_id}` with actor B (owner in org B, therefore
   `repos:write`). Expected 404 and `SELECT ... WHERE id = orgA_repo_id`
   unchanged. This is the test that catches a future switch from
   `require_repo_read` to the unscoped `db::repos::get_repo`.
3. **Active-org switch to a non-membership (trust boundary).**
   `PUT /api/organizations/active` with actor A's cookie and org B's UUID.
   Expected 404 and `GET /api/auth/me` still reports org A. Repeat with actor
   B switching to a third, nonexistent org.
4. **Learning isolation (tables that can already hold two orgs).** As actor
   A, `POST /api/learning/rules` create rule id R; as actor B,
   `GET /api/learning/rules` must not contain R, and
   `POST /api/learning/rules/{R}/approve`, `/archive`, `DELETE` must 404.
   Assert the org A row is unchanged after each.
5. **Audit and stats isolation.** As actor B, `GET /api/audit` and
   `GET /api/stats` must return no org A event/review/dismissal; seed one of
   each in org A first. Also assert the stats cache does not serve org A's
   payload to actor B (different sessions, same process).
6. **Queue ownership (T-03).** In a transaction with the CHECKs on
   `repos`/`review_jobs` dropped, create an org B repo and installation,
   deliver a signed `pull_request` webhook for it through
   `ingest_review_delivery`, then assert the new `review_jobs.organization_id`
   is org B and `webhook_deliveries.organization_id` is org B. Repeat with
   `schedule_review` and `replay_dead_job` called from an org B context.
7. **Command/index learning scope (T-03).** With org B rules seeded, invoke
   the command path for an org B repo and assert the learning store used is
   org B's, not the bootstrap org's; assert no org A rule was applied.
8. **Unscoped-query contract tests (T-02).** Direct DB tests calling
   `db::reviews::update_review`, `pending_github_check`,
   `get_latest_completed_findings_for_pr`, `db::repos::get_repo`,
   `get_repo_by_full_name` with an org A object while the caller context is
   org B; assert the queries are either removed or org-filtered and the org A
   row is untouched.
9. **RLS backstop (T-01).** After implementing ADR-0002 RLS, connect as the
   application role with org B's setting and read `learned_rules`,
   `sessions`, `audit_log` directly; assert zero org A rows. Assert the app
   role does not own the protected tables and lacks `BYPASSRLS`.
10. **Second-org settings boundary (T-04).** As org B owner,
    `GET /api/settings` and `PUT /api/settings/llm_api_key` expected 403;
    assert `app_config` row for `llm_api_key` is unchanged.

Top 3 to implement first: **#1** (cross-org review read), **#3** (active-org
switch to a non-membership), **#6** (queue/webhook org ownership). They cover
the API read boundary, the session trust boundary, and the hardcoded-id defect
respectively; #4 should follow because its tables already hold multiple orgs.

## 6. What was not verified

- No test, cargo command, live endpoint or database was run; all findings are
  from source and migration reads.
- Whether a specific handler can be reached with a malicious id on a deployed
  instance with second-org rows: UNVERIFIED, because the CHECKs prevent
  creating those rows in a normal deployment today.
- Whether `db::reviews::get_findings_for_review` (`src/db/reviews.rs:349`) is
  live: no production caller was found, only `tests/production_hardening.rs:685`.
