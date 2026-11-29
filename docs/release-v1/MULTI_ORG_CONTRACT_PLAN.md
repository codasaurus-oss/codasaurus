# Multi-org contract plan (ADR-0002 completion)

Status: **design, not implemented**. No migration was written and no database was
changed for this document. All line references are to the tree at HEAD `5ce3521`.

## 0. Scope, verdict, and the honest alternative

ADR-0002 is accepted (`docs/adr/0002-tenant-identity-authorization.md:3`) and its
contract is explicit: non-null `organization_id` on tenant rows (`:18`), every
command resolves `(subject, active organization, capability, resource)` (`:19`),
queries start from tenant context and global lookup + late ownership check is
forbidden (`:20-21`), jobs and credentials carry tenant context (`:24`), RLS only
after application ownership is complete (`:25-26`), expand/backfill/contract with
cross-tenant negative tests as release blockers (`:28-30`).

The schema is mid-migration, not finished. `0033_organization_foundation.sql:93-96`
added a NOT NULL, bootstrap-defaulted, bootstrap-CHECKed
`organization_id` to 23 tables (24 with pgvector) as a *temporary guard*; its own
header says a later cutover must switch queries before lifting the CHECK
(`:1-2`). Ten constraint drops have happened (`0047:3`, `0048:1`, `0050:2,7`,
`0052:2,8`, `0053:2,8,14,42`); the remaining 13 data-bearing tables are pinned
to the bootstrap org (`docs/release-v1/TENANT_ISOLATION_AUDIT.md:47-53`). A
second org can already be created and switched to
(`src/api/organizations.rs:40-80,84-96`, `src/db/organizations.rs:160-195`,
`src/db/sessions.rs:209-232`), so the guard is a compatibility bridge, not a
tenant model.

**Verdict for v1.** This is a large but bounded change: **5 migrations** (4 that
finish the contract, 1 gated RLS migration) and roughly **40 code sites**. It can
be made approvable and reversible only if the installation-claiming flow ships in
the same release as the CHECK removal. Without that flow, a second org is
creatable but cannot own a repository, a review, a finding, or a job.

If the release cannot carry ~40 sites plus the claim callback plus the negative
suite, the honest alternative is **not** to ship a half-tenant: close the
second-org entry points (`POST /api/organizations` and `PUT
/api/organizations/active` at `src/api/organizations.rs:40-96`) with a 403,
declare v1 single-workspace, and keep the CHECKs. Product cost: no multi-tenant
deployment, no workspace switching, no per-org credentials or learning state,
and ADR-0002 stays accepted-but-unimplemented. That is a product decision, not
a silent scope cut. A second option — "second org for memberships and learning
only, no repos" — is just today's state and should not be presented as
multi-tenancy.

## 1. Verified corrections to the input brief

These were checked against source; the brief's list is wrong in four places:

| Brief claim | Verified state |
|---|---|
| `src/main.rs:186` hardcodes the org | It does not. `src/main.rs:186` calls `schedule_review(&pool, repo, *pr, sha, when, *priority)`; the hardcode is inside `src/bot/queue.rs:502`. The CLI needs a new required argument, not a literal removal. |
| `src/bot/queue.rs:509` hardcodes the org | `:509` is `replay_dead_job`, which updates by global job id (`src/bot/queue.rs:508-519`) — a real ADR violation, but no literal. The literal binds are `:210` and `:502`; `:557` and `:694` are test helpers. |
| `src/bot/mod.rs:1052,1068` | The literal binds are at `:1057` (repo lookup) and `:1068` (discovery). `:721` is a *rejection gate*, not a bind. |
| "hardcoded `DEFAULT_ORGANIZATION_ID` sites" = 16 | 42 references exist. Most are intentional *comparisons* (`src/api/rbac.rs:96`, `src/api/repos.rs:54`, `src/api/organizations.rs:28`, `src/api/stats.rs:73`, `src/api/auth.rs:434`, `src/db/organizations.rs:85`) or identity/bootstrap plumbing (`src/db/users.rs:227,247`, `src/db/invites.rs:50,149,173`, `src/db/identities.rs:141,176`, `src/db/sessions.rs:111`, `src/db/audit.rs:66`, `src/state.rs:33`, `src/bot/auth.rs:24`). They are classified in §3, not treated as one bucket. |

All 10 forbidden queries in the brief were verified at the exact cited lines
(`src/db/repos.rs:36,43`; `src/db/reviews.rs:247,256,271,302,353,382`;
`src/db/review_defaults.rs:13`; `src/api/github.rs:70`). One detail matters:
`src/db/reviews.rs:353` has no production caller (only
`tests/production_hardening.rs:685`), and `src/db/repos.rs:36` and
`src/db/reviews.rs:309` have no callers at all; the smallest fix is deletion,
not a signature change.

## 2. Migration sequence

Numbering follows the existing four-digit, filename-ordered SQLx scheme
(`src/db/migrations.rs:3-11`). `0054` is the next free number at HEAD; renumber
if another migration lands first. SQLx applies up-migrations only and checksums
them, so **every rollback below is a new numbered forward migration** (or,
before the file is applied, deletion of that unapplied file) — never an edit to
an applied file.

Deploy order is**: expand → code cutover → contract CHECK drop → claim flow →
(gated) RLS**. A code deploy that resolves a real org is schema-compatible with
the bootstrap CHECKs as long as every resolved org *is* bootstrap in a
single-org install; that is what makes the ordering safe.

| Step | Migration | Exact DDL / operation | Depends on | Safe with old code? | Rollback |
|---|---|---|---|---|---|
| 1 | `0054_tenant_contract_expand.sql` | See §2.1: add nullable `review_github_checks.organization_id`; create `installation_claim_tokens`, `installation_tombstones`, `organization_config` | 0033, 0045, 0046 | **Yes** — additive only; nullable column and new tables; no writer changed | New migration dropping the three tables and the column. Safe while no code writes the column. |
| 2 | `0055_tenant_contract_backfill.sql` | `UPDATE review_github_checks c SET organization_id = r.organization_id FROM reviews r WHERE c.review_id = r.id AND c.organization_id IS NULL;` | Step 1 | **Yes** — data only | No inverse needed; values are correct and unused by old code. To rewind fully, `UPDATE ... SET organization_id = NULL` (harmless). |
| 3 | `0056_review_checkpoint_ownership.sql` | See §2.2: `SET NOT NULL`, drop `review_github_checks_pkey`, add composite PK + composite FK to `reviews(organization_id,id)` | Step 2; `reviews_organization_and_id_key` (`0036:4`) | **Yes for single-org**: old code inserts without the column, so it fails only if the old code is still deployed *and* writes a checkpoint. Therefore this migration must run **after** the code cutover in §3 item 3 | Forward migration: `ALTER COLUMN organization_id DROP NOT NULL`, drop composite PK/FK, restore `PRIMARY KEY (review_id)`. Safe because `review_id` remains globally unique. |
| 4 | `0057_drop_bootstrap_constraints.sql` | See §2.3: drop `legacy_bootstrap_organization` from the 13 remaining tables; drop the bootstrap `DEFAULT` from all 23 tenant-owned tables | Steps 1–3, §3 cutover deployed, §6 tests #1–#8 green in staging | **No, by design** — this is the point of no return. Old hardcoded writers would mint default-org rows for second-org objects | Forward migration re-adding `CHECK (organization_id = bootstrap) NOT VALID` per table (skip tables that already hold non-bootstrap rows), then clean/quarantine those rows and `VALIDATE`. Full reversal requires deleting second-org data; document that explicitly. |
| 5 | `0058_row_level_security.sql` — **GATED, not in the v1 rollout** | §5 policy sketch | §5 checklist complete **and** ops has provisioned the application role | Only after step 4 has been stable and §6 test #9 is green | Forward migration: `DROP POLICY`/`DISABLE ROW LEVEL SECURITY`; application scoping stays in code. |

### 2.1 `0054` expand DDL

```sql
-- The only tenantless tenant object left (0045:2-5).
ALTER TABLE review_github_checks
    ADD COLUMN organization_id UUID REFERENCES organizations(id);

-- One-time state for a verified installation claim (§4).
CREATE TABLE installation_claim_tokens (
    token           TEXT PRIMARY KEY,
    organization_id UUID NOT NULL REFERENCES organizations(id),
    requested_by    BIGINT NOT NULL REFERENCES users(id),
    expires_at      TIMESTAMPTZ NOT NULL,
    consumed_at     TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX idx_installation_claim_tokens_org
    ON installation_claim_tokens (organization_id, created_at DESC);

-- Global, non-tenant tombstone: keeps the guarantee at installations.rs:83-84
-- that a late provider event cannot revive a removed installation, without
-- inventing a fake tenant owner for an installation nobody claimed.
CREATE TABLE installation_tombstones (
    installation_id BIGINT PRIMARY KEY,
    status          TEXT NOT NULL CHECK (status IN ('suspended', 'removed')),
    recorded_at     TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Tenant settings split needed by ADR-0002:24; app_config stays platform-only
-- (0001:11, 0033:88-90, TENANT_ISOLATION_AUDIT.md:170-183).
CREATE TABLE organization_config (
    organization_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    key             TEXT NOT NULL,
    value           TEXT NOT NULL,
    PRIMARY KEY (organization_id, key)
);
```

`review_github_checks.organization_id` is deliberately nullable here and
non-null in `0056`; that is the expand/backfill/contract split ADR-0002:28 asks
for.

### 2.2 `0056` contract DDL

```sql
ALTER TABLE review_github_checks ALTER COLUMN organization_id SET NOT NULL;

ALTER TABLE review_github_checks DROP CONSTRAINT review_github_checks_pkey;
ALTER TABLE review_github_checks
    ADD PRIMARY KEY (organization_id, review_id),
    ADD CONSTRAINT review_github_checks_organization_review_fkey
        FOREIGN KEY (organization_id, review_id)
        REFERENCES reviews (organization_id, id) ON DELETE CASCADE;
```

This mirrors the established pattern at `0036:6-14` and `0050:1-9`: keep the
global surrogate id but make the org edge enforceable. A write from org B
carrying org A's `review_id` now fails with `23503` instead of silently
attributing the checkpoint.

### 2.3 `0057` contract DDL

```sql
DO $$
DECLARE
    t TEXT;
    -- The 13 tables whose legacy_bootstrap_organization CHECK survives.
    still_checked TEXT[] := ARRAY[
        'agent_events', 'dismissals', 'finding_baseline', 'findings',
        'mcp_oauth_states', 'mcp_oauth_tokens', 'pr_diff_lines',
        'pre_merge_check_runs', 'quality_gates', 'repos', 'review_jobs',
        'reviews', 'webhook_deliveries'
    ];
    -- All 23 tables listed at 0033:78-89 plus repo_symbol_embeddings.
    owned TEXT[] := ARRAY[
        'agent_events', 'audit_log', 'dismissals', 'dismissed_findings',
        'finding_baseline', 'findings', 'index_status', 'invites',
        'learned_rules', 'mcp_oauth_states', 'mcp_oauth_tokens',
        'pr_diff_lines', 'pre_merge_check_runs', 'quality_gates',
        'repo_edges', 'repo_symbols', 'repos', 'review_comments',
        'review_jobs', 'reviewed_commits', 'reviews', 'webhook_deliveries',
        'repo_symbol_embeddings'
    ];
BEGIN
    FOREACH t IN ARRAY still_checked LOOP
        EXECUTE format('ALTER TABLE %I DROP CONSTRAINT legacy_bootstrap_organization', t);
    END LOOP;
    FOREACH t IN ARRAY owned LOOP
        EXECUTE format('ALTER TABLE %I ALTER COLUMN organization_id DROP DEFAULT', t);
    END LOOP;
END $$;
```

`repo_symbol_embeddings` is optional (`0033:87-89`, `0053:26-48`): guard the
default drop with `to_regclass` as `0053` does. Keep the global unique index
`idx_repos_full_name` (`0001:34`): one installation has exactly one owner
(`github_installations.id` is a global PK at `0033:57-61`), so two orgs cannot
legitimately own the same full name. Dropping it would need a separate decision.

## 3. Query cutover

Org source for every cutover is one of four verified roots:

- **session** — `access.organization_id` from `dashboard_session_memberships`
  (`src/db/sessions.rs:234-247`) via `require_organization`
  (`src/api/rbac.rs:104-127`);
- **job** — `job.organization_id` on `review_jobs`, already threaded through the
  worker (`src/bot/worker.rs:312-364,521-537`);
- **verified webhook object** — `webhook_repository_organization`
  (`src/bot/mod.rs:891-904`), which calls `connected_organization`
  (`src/db/repos.rs:66-80`) and matches full name + GitHub id + installation id
  + active installation status. This is the only safe root for bot paths;
- **installation owner row** — `SELECT organization_id FROM github_installations
  WHERE id = $1 AND status = 'active'` (`src/db/installations.rs:48-61`).

| # | Site | Minimal change | Org source | When absent |
|---|---|---|---|---|
| 1 | `src/db/repos.rs:36` `get_repo` | **Delete** — no callers; `get_organization_repo` at `:18-33` is the scoped equivalent | n/a | n/a |
| 2 | `src/db/repos.rs:43` `get_repo_by_full_name` | Delete; caller `src/bot/mod.rs:250` uses `webhook_repository_organization` + `get_organization_repo_by_full_name` (`src/db/repos.rs:51-63`) or `connected_organization` | verified webhook object | Ignore command, `repository_unconnected` (same as today's non-default path at `src/bot/mod.rs:721-725`) |
| 3 | `src/db/reviews.rs:247` checkpoint insert | Add `organization_id` column and bind `review.organization_id` in the same insert | job/review row on `ReviewCreate` | Impossible: `reviews.organization_id` is NOT NULL (`0033:93-95`); a missing org is a bug, fail the transaction |
| 4 | `src/db/reviews.rs:309` `update_review` | **Delete** — no callers; if retained, add `organization_id` and `WHERE id = $1 AND organization_id = $2` | n/a | n/a |
| 5 | `src/db/reviews.rs:271` `pending_github_check` | Add `organization_id` arg; `WHERE r.organization_id = $4 AND r.repo_id = $1 ...`; update callers `src/bot/review/pipeline.rs:219,1771,1784,1794` | job org | Return `None` (no checkpoint) |
| 6 | `src/db/reviews.rs:302` `delete_findings_on` | Add org arg and `DELETE ... WHERE review_id = $1 AND organization_id = $2`; caller is `src/db/reviews.rs:244` inside the transaction that already has the review | review row | Fail the transaction |
| 7 | `src/db/reviews.rs:353` `get_findings_for_review` | Add org arg and org predicate; update `tests/production_hardening.rs:685` (or drop the helper entirely — test-only) | review org | Empty vec |
| 8 | `src/db/reviews.rs:382` `get_latest_completed_findings_for_pr` | Add org arg; scope the subquery `WHERE r.organization_id = $3 AND r.repo_id = $1 ...`; update `src/bot/review/pipeline.rs:1409` | job org | Empty vec |
| 9 | `src/db/review_defaults.rs:13` `for_repository` | Add `organization_id` arg; `WHERE r.organization_id = $2 AND r.id = $1`. The join at `:15` derives org from the *object*, which is exactly the forbidden shape | caller's org (`src/bot/review/effective_policy.rs:47` passes `repo.org`) | `None` → balanced default, never bootstrap defaults |
| 10 | `src/api/github.rs:70` `manage_url` | Replace `require_role` (`:68`) with `require_organization`; query `SELECT installation_id FROM repos WHERE organization_id = $1::uuid AND installation_id IS NOT NULL ORDER BY id LIMIT 1`; fall through to the per-org claim URL from §4 | session | New install link, never an arbitrary installation |

Related but not in the brief: `src/db/audit.rs:66` inserts `audit_log` without
an org and relies on the bootstrap DEFAULT (`0033:93-95`, `0047:3`). It must
take an explicit org once `0055` lands, or the first second-org action will be
attributed to bootstrap.

### 3.1 Hardcoded `DEFAULT_ORGANIZATION_ID` — sites that must change

| Site | Change | Org source / absent behavior |
|---|---|---|
| `src/bot/mod.rs:1057,1068` | Look up and discover the repo in the org returned by `webhook_repository_organization(&payload)` (`:891-904`), not bootstrap | Verified webhook object; absent → existing `installation_unavailable` / `repository_paused` skip at `:1060-1081` |
| `src/bot/mod.rs:721` | Replace `!= DEFAULT` with `!= Some(resolved_org)`; keep the rejection | Verified webhook object; absent → `repository_unconnected`, fail closed |
| `src/bot/queue.rs:210` (`persist_job`) | Add org to `NewReviewJob`; bind it at `$9` for the job, delivery receipt (`:170-172`) and repository resolution (`:178-185`). Refuse to enqueue when no verified org exists | Verified webhook object / installation owner; absent → no job |
| `src/bot/queue.rs:502` (`schedule_review`) | Add `organization_id: &str`; bind it at `:502`; `src/main.rs:186` (and the command definition) gains a required `--organization` | CLI argument (validated against `organizations`); absent → error, never bootstrap |
| `src/bot/queue.rs:508-519` (`replay_dead_job`) | Add org arg and `WHERE id = $1 AND organization_id = $2`; `src/main.rs:160` supplies it | Operator-supplied org, validated; absent → error |
| `src/bot/commands.rs:334,380,1148,1182,1193,1213,1266,1364` | Add `organization_id` to `WebhookContext` (`src/bot/mod.rs:119-138`), populate once at dispatch where the org is already resolved (`:720`), then use `ctx.organization_id` for the learning store, review run, claim release, stats and index calls | Verified webhook object; absent → ignored at `src/bot/mod.rs:721-725` |
| `src/bot/auth.rs:20-25` | Derive the org from the installation owner row (`src/db/installations.rs:48-61`) instead of hardcoding, then call `get_owned_installation_token`. This avoids editing the ~15 `get_installation_token` callers in `src/bot/commands.rs:318-1473` | Installation owner row; absent → fail closed at `src/bot/auth.rs:37-41` |
| `src/detectors/mod.rs:229` | `run_all` takes the org from the review job (`ReviewOptions`/pipeline context); with no org, skip learned-rule filtering rather than filter with bootstrap rules | Job org; absent → no filtering |
| `src/state.rs:31-41` | Remove `from_pool` or make it require an org; `src/bot/commands.rs:287` is its only production caller | Webhook org |
| `src/db/installations.rs:24-46` | Replace `claim_default` with `claim_for_organization(pool, org, id)`, removing `:36` and `:45`; callers are `src/bot/mod.rs:930,1091` and `src/api/repos.rs:85` | Verified claim (§4) or session org; absent → no claim |
| `src/db/installations.rs:85-135` (`record_status`) | Look up the existing owner; never insert a bootstrap row at `:103`. Unknown installations go to `installation_tombstones` and `claim_for_organization` refuses tombstoned ids | Owner row; absent → tombstone only |
| `src/api/repos.rs:44-58` (`sync_repos`) | Drop the bootstrap-only guard at `:54` and sync only installations owned by `access.organization_id`; use `claim_for_organization` at `:85` | Session |
| `src/db/audit.rs:66` | Explicit org argument | Caller's verified context |

Sites that **stay** hardcoded-on-purpose: `src/api/rbac.rs:96`,
`src/api/settings.rs:149`, `src/api/setup.rs:453` (instance operator/platform
config), `src/api/stats.rs:73` and `src/api/organizations.rs:28` (legacy
compat flag, not an object selector), `src/db/users.rs:227,247` and
`src/db/organizations.rs:85` (bootstrap operator grant). These are not tenant
scopes and should be left alone. `src/db/invites.rs:50,149,173` and
`src/db/identities.rs:139-179` need a separate decision: they currently force
bootstrap invites/memberships even though `invites` lost its CHECK at `0048:1`;
they are part of the second-org membership path and are counted in §7.

## 4. Installation ownership — the verified claim flow

**No, a second org cannot become fully functional without this flow.** Every
repository row requires an active installation owned by the *same* org: the
enqueue CTE joins `repos` to `github_installations` on both id and org
(`src/bot/queue.rs:157-168`), token issuance checks
`active_for_organization` (`src/bot/auth.rs:36-41`), webhook sync starts with
`claim_default` (`src/bot/mod.rs:925-932`), and the sync endpoint rejects every
non-bootstrap org before it lists installations (`src/api/repos.rs:54-58`).
The dashboard likewise only offers the install link in the instance workspace
(`codasaurus-frontend/src/routes/repos.tsx:58`). Without a claim path, org B
can hold members, invites, learning rules and index rows but can never own a
repo, review, finding or job — the ADR contract is unachievable.

Flow (all steps fail closed):

1. **Start.** `POST /api/github/install-claim` with `require_organization(...,
   Owner)` in the actor's *active* org (`src/api/rbac.rs:104-127`). Insert a
   `installation_claim_tokens` row with a 32-byte random token, the active org,
   the acting user, and a ~10 minute expiry. Return
   `https://github.com/apps/{slug}/installations/new?state={token}`. The slug
   source already exists (`src/api/github.rs:18-32`).
   **Verify before shipping** that the configured GitHub App returns `state` on
   its setup callback. If it does not, replace the token-in-URL step with a
   pending-claim row keyed to the requesting org and bind it to the signed
   `installation.created` webhook by installation id and account login; do not
   infer GitHub behavior from this document.
2. **Callback.** Authenticated handler receives `installation_id`, `state`, and
   `setup_action`. In one transaction: `SELECT ... FROM installation_claim_tokens
   WHERE token = $state AND consumed_at IS NULL AND expires_at > NOW() FOR UPDATE`;
   require `organization_id == session.organization_id`; require the org has an
   owner membership for the session user (membership check, not just session
   org); require the installation is genuinely installed for this App by an
   authenticated `GET /app/installations/{id}` using the App JWT (`src/bot/auth.rs:48-70`
   shows the JWT pattern) or by a verified `installation.created` webhook — the
   webhook HMAC gate already fails closed at `src/bot/mod.rs:580-586` and
   `src/bot/verify.rs:7-27`.
3. **Bind.** `INSERT INTO github_installations (id, organization_id, status)
   VALUES ($id, $org, 'active') ON CONFLICT (id) DO NOTHING`, then assert the
   existing row's `organization_id = $org`; any other owner → `409 Conflict`,
   **never an UPDATE**. The global PK at `0033:57-61` makes first verified claim
   final. Refuse if the id is in `installation_tombstones` with `removed`.
   Consume the token in the same transaction.
4. **Sync.** Call `sync_installation_repos` with the claimed org
   (`src/bot/mod.rs:925-952`), passing the org into `RepoCreate` writes.
   Unsigned or unverified installation events continue to be rejected;
   `record_status` resolves the owner from `github_installations` instead of
   assuming bootstrap (`src/db/installations.rs:85-135`).

**What stops org B claiming org A's installation:** three independent checks —
(a) the one-time token is bound to org B's session and consumed atomically;
(b) the global `github_installations.id` PK plus `ON CONFLICT DO NOTHING` plus
no re-assignment path means the first verified owner wins; (c) a callback for
an id already owned by org A returns 409 and leaves the row unchanged. Even if
org B obtains a valid token, it cannot overwrite org A's row. Optional
hardening (not required for the contract): store `account_login` on the
installation and require it to match an org-level configured GitHub account, so
a claim cannot be made against an installation the org does not control.

## 5. Background jobs and tenant context

| Path | Current binding | Required resolution |
|---|---|---|
| Review admission (enqueue) | `src/bot/queue.rs:210` binds bootstrap for the job, delivery and repo id | Verified webhook object at `src/bot/mod.rs:891-904`; job row then carries org for its whole life (`src/bot/worker.rs:312-364,521-537`) |
| Review execution | Already correct: `job.organization_id` drives repo resolution (`src/bot/worker.rs:313`), token issuance (`:354,417`), state (`:533`) | No change; keep all child queries org-scoped per §3 |
| Repo discovery / sync | `src/bot/mod.rs:930` `claim_default`; `src/api/repos.rs:85` same; PR webhook discovery at `src/bot/mod.rs:1057,1068` | Claimed org from §4; PR webhook org from `connected_organization` (`src/db/repos.rs:66-80`) |
| Learning rules | `src/detectors/mod.rs:229`, `src/bot/commands.rs:334,380,1213` use bootstrap `LearningStore` (`src/learning/store.rs:59-66`) | Job/webhook org, passed explicitly; `LearningStore` already scopes every query by `self.organization_id` |
| Index context | `src/bot/mod.rs:658-689` derives org from the webhook, already correct; `src/bot/commands.rs:1364` hardcodes it | Use `ctx.organization_id`; `src/index/mod.rs:17,95,133` and `src/index/store.rs` already take org parameters |

## 6. RLS — precondition checklist and gating

There is **no** RLS or `BYPASSRLS` configuration anywhere in `migrations/` or
the Rust sources (verified: no `ROW LEVEL SECURITY`, `CREATE POLICY`,
`row_security`, `SET ROLE`). ADR-0002:25-26 forbids adding it before application
ownership is complete. `0058` is therefore **not part of the v1 rollout**.

Preconditions, all must be evidence-backed:

- [ ] All 10 queries in §3 removed or org-scoped; no global lookup + late check.
- [ ] No tenant-bound `DEFAULT_ORGANIZATION_ID` remains outside the intentional
      platform gates listed in §3.1.
- [ ] `0057` applied; every tenant-owned writer supplies an explicit org (prove
      by inserting a second-org row into each of the 23 tables in a test).
- [ ] `review_github_checks` org NOT NULL and composite FK (`0056`).
- [ ] Installation claim flow live; every installation has exactly one owner.
- [ ] `audit_log` and `organization_config` writes carry org.
- [ ] Background workers set the transaction org from `job.organization_id`,
      not from request/user input.
- [ ] §6 tests #1–#8 green on a populated second-org fixture.
- [ ] Ops: a dedicated **application** role that is NOT the table owner, NOT
      `BYPASSRLS`, NOT `SUPERUSER`; migrations run under a separate owner role.
      The app role must not be able to assume the owner role.
- [ ] Every application transaction sets `SET LOCAL codasaurus.organization_id =
      '<verified uuid>'`; unset/empty must deny all rows, never fall back to
      bootstrap.

Policy shape (illustrative, apply per org-keyed table in `0058`):

```sql
ALTER TABLE learned_rules ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON learned_rules
  USING (organization_id = nullif(current_setting('codasaurus.organization_id', true), '')::uuid)
  WITH CHECK (organization_id = nullif(current_setting('codasaurus.organization_id', true), '')::uuid);
```

`organizations`, `users`, `oidc_*`, `app_config` and `sessions` are not
org-keyed in the same way and need their own explicit policies; do not claim RLS
is complete until each has one and test #9 passes. The application role must
**not** own the protected tables and must **not** have `BYPASSRLS` — otherwise
`ALTER TABLE ... FORCE ROW LEVEL SECURITY` is irrelevant and policies give false
assurance (see `docs/adr/0001-rust-product-platform.md:81`,
`docs/product-program/system-design.md:104`).

## 7. Negative tests — release blockers

Fixtures follow `docs/release-v1/TENANT_ISOLATION_AUDIT.md:243-250`: org A =
bootstrap, org B created via the API, actor A/actor B members only of their
own org, object A owned by org A. DB-gated integration tests, unique fixtures,
rollback per neighbouring tests. Add the two claim tests to the audit's list.

| # | Actor → object | Expected |
|---|---|---|
| 1 | B viewer → `GET /api/reviews/{A review}`, `/findings`, `/sarif` | 404, no A finding/path/title/policy in body |
| 2 | B owner (`repos:write`) → `PUT`/`DELETE /api/repos/{A repo}` | 404; row unchanged |
| 3 | A → `PUT /api/organizations/active` with B's UUID (and B → nonexistent UUID) | 404; `/api/auth/me` still reports original org |
| 4 | B → A's learning rule R: list, approve, archive, delete | R absent from list; 404 on all mutations; A row unchanged |
| 5 | B → `GET /api/audit`, `GET /api/stats` | No A event/review/dismissal; stats cache not shared across sessions (`src/api/stats.rs:74-83`) |
| 6 | Signed `pull_request` webhook for an org B repo, CHECKs dropped | Enqueued `review_jobs.organization_id` and `webhook_deliveries.organization_id` = B; repeat with `schedule_review` and `replay_dead_job` from B context |
| 7 | B rules seeded, command/index invoked for a B repo | B learning store used; no A rule applied (`src/bot/mod.rs:721`, `src/detectors/mod.rs:229`, `src/bot/commands.rs:1364`) |
| 8 | Direct DB calls with A object from B context: `update_review`, `pending_github_check`, `get_latest_completed_findings_for_pr`, `get_repo`, `get_repo_by_full_name`, checkpoint insert | Removed or org-filtered; A rows untouched; checkpoint insert fails `23503` |
| 9 | Application role with B's GUC reads all 23 tenant tables + global tables | Zero A rows; role is not owner and lacks `BYPASSRLS` (**only after `0058`**) |
| 10 | B owner → `GET`/`PUT /api/settings` | 403; `app_config` unchanged; B's `organization_config` independent |
| 11 | B owner starts a claim, then replays it against A's installed installation | 409; `github_installations.organization_id` still A; token consumed; no A row changed |
| 12 | B claim callback with forged/unsigned `installation.created`, or with A's installation id but B's token where A is already the owner | 401 on unsigned webhook (`src/bot/mod.rs:580-586`); 409 otherwise |
| 13 | Claim token expired/consumed/reused from a different session org | 403/410; no installation row created |

The existing `tests/organization_migration.rs:93-99` proves the CHECK is
load-bearing (SQLSTATE `23514`); that test must be updated when `0057` lands,
and replaced by equivalent cross-tenant assertions so the guard is not simply
removed without a replacement.

## 8. Risk, blast radius, and reversal

**What breaks existing single-org installs.** Nothing functional if the deploy
order in §2 is respected: bootstrap rows keep their ids and all resolved orgs
are bootstrap until step 4. Behavior changes that need operator notice:
`codasaurus queue schedule` and `queue replay` gain a required `--organization`
(`src/main.rs:160,186`); existing cron/CI automation must be updated. The CLI
fallback to bootstrap is deliberately removed — silently defaulting is the
defect being fixed.

**Data that can be stranded.**

- `audit_log` rows written through `src/db/audit.rs:66` carry only the bootstrap
  DEFAULT (`0033:93-95`, `0047:3`); there is no provenance to reattribute them.
  Leave them with bootstrap and document the gap.
- Second-org rows already in `invites`, `learned_rules`, `index_status`,
  `review_comments`, `reviewed_commits` (`0047:3,0048:1,0050:2,7,0052:2,8,0053:14`)
  are valid; do not rewrite them.
- `app_config` credentials stay with the platform/bootstrap; org B must enter
  its own values in `organization_config` or use none (product cost, ADR-0002:24).
- Installations registered before the claim flow belong to bootstrap
  (`src/db/installations.rs:36,103`, `src/api/repos.rs:85`). Moving one to org B
  requires an explicit, operator-driven transfer that this plan deliberately
  does **not** provide: the global PK makes ownership final. Treat this as a
  known migration limitation and surface it in the UI.

**Single riskiest step: `0057`, dropping the 13 remaining CHECKs.** It converts
every latent defect in §3 into a live cross-tenant path in one DDL, and RLS — the
database backstop — cannot ship in the same release because its preconditions
include step 4 being stable. Mitigate: ship §3 and §4 first, run §6 tests #1–#8
against a second-org fixture with the CHECKs temporarily dropped in a
transaction, rehearse the `NOT VALID` re-add rollback, and keep the release
window narrow. If that rehearsal fails, stop before `0057` and keep v1
single-workspace rather than shipping an unbacked tenant boundary.

**Reversal summary.** `0054` → drop new objects. `0055` → no-op. `0056` →
restore nullable column and single-column PK (safe, ids stay unique). `0057` →
re-add `NOT VALID` CHECKs and validate only after second-org rows are removed or
quarantined; non-trivial and data-destructive if a full rollback is required after real
traffic. `0058` → drop policies, disable RLS; keep application scoping.

## 9. Answers to the four design questions

- **Migration step count:** 5 (`0054`–`0058`): 4 required to finish the tenant
  contract in v1 and 1 gated RLS migration for a later release. All rollbacks
  are new forward migrations because SQLx applies up-migrations only
  (`src/db/migrations.rs:3-17`).
- **Can a second org become fully functional without installation claiming?**
  **No.** Repo existence requires an active installation owned by the same org
  (`src/bot/queue.rs:157-168`, `src/bot/auth.rs:36-41`), both registration paths
  bind bootstrap (`src/db/installations.rs:36,103`), and the sync endpoint and
  dashboard gate out non-bootstrap orgs (`src/api/repos.rs:54`,
  `codasaurus-frontend/src/routes/repos.tsx:58`).
- **Estimated code sites:** ~40 — 10 query bodies from §3 (4 of them deletions),
  12 tenant-bound hardcodes (§3.1), 6 plumbing/CLI/struct changes
  (`NewReviewJob`, `WebhookContext`, `ReviewOptions`/`run_all`, `schedule_review`,
  `replay_dead_job`, `main.rs` args), 7 API/web gates and invite/OIDC paths, and
  ~6 secondary org-bound helpers (`audit`, `invites`, `identities`, `sessions`,
  `users`, `repos.sync`). Test fixtures are additional but mechanical.
- **Single riskiest step:** `0057` — dropping the 13 surviving
  `legacy_bootstrap_organization` CHECKs before RLS exists.
