# Independent review of the duplication audit

**Role:** independent verifier. The three audit documents were not written by me and their claims are
not treated as evidence. Method: read-only inspection of source and migrations at HEAD `ad0dcc5`
(the audits cite `7d19029`, so their line numbers are stale). No `cargo`, `npm`, or test was run;
no `src/` or `tests/` file was changed. Verdicts: CONFIRMED / PARTLY / REJECTED / NOT VERIFIED.

## Claim 1 — tenant scope and repo identity / owner gate: PARTLY

**"Five implementations of one contract" — overstated.** The cited sites do not take the same keys
and do not do the same job:

- `src/db/repos.rs:33-45` `get_organization_repo_by_full_name(org, full_name)` — tenant-scoped read.
- `src/db/repos.rs:48-65` `connected_organization(full_name, github_id, installation_id)` — derives
  the tenant from verified GitHub identity; it has **no** org key because the org is the output.
- `src/db/repos.rs:89-115` `discover_from_pull_request` — an `INSERT` with an active-installation
  guard, not a resolver (`:94-102`).
- `src/db/repos.rs:265-311` `reconcile_repo_location` — an `UPDATE` keyed on `github_id` with
  installation/org/location guards (`:274-293`), also not a resolver.
- `src/bot/mod.rs:1165-1172` — inline `(org, full_name)` read **plus** an explicit github_id check
  at `:1193` and installation check at `:1199`.
- `src/bot/queue.rs:129-173` — read by `full_name + github_id + active installation` when a verified
  delivery exists (`:140`); falls back to `full_name` only at `:153-157` for the unverified CLI path.

The audit's specific assertion that `bot/mod.rs:1169` "lacks the `github_id` check present in
`repos.rs:55-60`" is factually wrong: `mod.rs:1193` rejects a mismatched `stored_github_id`. The
fallback at `queue.rs:153-157` is a deliberate no-receipt path, not a divergence for the same PR.
There is duplicated identity *logic*, but I found no input where the same verified webhook resolves
to two different repos at these entry points.

**Owner-gate divergence — REJECTED as a security defect.** The audit calls this HIGH (S01 / AC01),
but the two gates read the *same column for the same actor*:

- Session role comes from the view's `m.role` (`migrations/0046_active_organization_sessions.sql:8-14`),
  read at `src/api/rbac.rs:109` and ranked at `:110` (`role_rank`, `:32-39`).
- `src/api/users.rs:248-258` passes `access.user.email` (the same actor) to
  `src/db/organizations.rs:47-70`, which re-reads `m.role` for that email in the same org at
  `organizations.rs:60-68` and compares it to `"owner"`.
- `"admin"` cannot exist in either table: `migrations/0012_roles_and_invites.sql:2` converts
  `admin`→`owner`, `:5` adds `CHECK (role IN ('owner','maintainer','viewer'))` on `users.role`, and
  `migrations/0033_organization_foundation.sql:16` puts the same CHECK on
  `organization_memberships.role` created *after* that conversion (`:27-29` snapshots users).

So there is **no realistic input where `role_rank` says owner and `change_member` says no**.
`normalize_role` at `rbac.rs:45-51` is dead defensive code under the constraints. The duplication is
cosmetic; the claimed security defect is not established.

## Claim 2 — state transitions: PARTLY

**Every writer of `review_jobs.status` (production), with its guard:**

| Site | Transition | Guard |
|---|---|---|
| `src/bot/queue.rs:147-171` | insert `pending`; on conflict `failed`/`superseded`→`pending` | unique key + status CASE (`:160-165`), receipt/`$7` gate (`:159`) |
| `src/bot/queue.rs:217-245` | `pending`/`failed`/stale `running`→`running`, or →`dead` | CTE predicates `:221-224`, `FOR UPDATE SKIP LOCKED` `:226`, join `:242` |
| `src/bot/queue.rs:357-369` | `running`→`pending`, attempts−1 | `lease_id` + `status='running'` (`:362`) |
| `src/bot/queue.rs:371-384` (`finish_job`, called by `mark_done`/`mark_superseded`) | `running`→`done`/`superseded` | `lease_id` + `status='running'` (`:375`) |
| `src/bot/queue.rs:396-407` | `running`→`dead` | `lease_id` + `status='running'` (`:400`) |
| `src/bot/queue.rs:417-429` | `running`→`failed` + backoff | `lease_id` + `status='running'` (`:421`) |
| `src/bot/queue.rs:450-470` | insert `pending`; on conflict →`running`/`pending` | unique key; `running` deliberately preserved (`:464-468`) |
| `src/bot/queue.rs:482-493` | `dead`→`pending` | `status='dead'` + `organization_id` (`:486`), no lease |

`src/bot/mod.rs:1489`, `src/bot/queue.rs:560` and `:590` also write status but are inside
`#[cfg(test)]` fixtures, not production paths. **No double transition exists under a live lease**:
every terminal writer requires both the current `lease_id` and `status='running'`, so a second
caller updates zero rows. The status predicates are duplicated across eight statements (more than
the audit's six), which is a maintainability concern, not a live race.

**Every writer of `reviews.status`:** `src/db/reviews.rs:171-199` (`upsert_review`, resets to
`pending` at `:183` on conflict) and `src/db/reviews.rs:264-272` (`passed`/`failed`). Neither has a
status predicate *or* a lease guard. `ReviewUpdate` at `src/db/models.rs:65` has zero callers in
`src/` or `tests/` — CONFIRMED. Readers at `reviews.rs:64-66` do name `error`/`running`, but
`error` is a legal legacy value (`migrations/0001_initial_schema.sql:46`), so that is not evidence
of a writer bug.

**Concrete interleaving (real, but narrower than the audit's "silent reset" framing):**
1. Worker A claims a job (`queue.rs:229-245`); its heartbeat (`queue.rs:328-340`) stalls or fails.
2. Worker B reclaims the same row after lease expiry (`queue.rs:223-226`), persists its verdict
   (`src/bot/review/pipeline.rs:970-983` or `:1171-1182` → `reviews.rs:264-272`) and marks done.
3. A finishes later and persists its own verdict through the *unguarded* `reviews.rs:264-272`,
   overwriting B's `passed`/`failed`. A's `mark_done` (`src/bot/worker.rs:435`) then returns
   `LeaseLost`, but the dashboard row already holds A's result.
The SHA-claim ownership check (`src/state.rs:173-193`) runs only *after* persistence, at
`pipeline.rs:215` via `finish_review` at `:983`. This requires both the job lease and the SHA
claim (`state.rs:106-130`) to expire, so it is a real but narrow window. Conversely, the audit's
claim that `upsert_review` can leave a completed review `pending` is overstated: its only
production caller, `record_completed_review_with_check` (`reviews.rs:247` and `:264-272`), puts the
reset and the terminal write in one transaction (`:231-273`).

## Claim 3 — GitHub publication: PARTLY

**Marker-less comments — CONFIRMED.** `src/bot/commands.rs:279` calls
`post_issue_comment_kind(..., None)`, so `:304-318` posts directly with `retry::github_request` and
no marker or reconciliation. The ignore reply at `src/bot/commands.rs:1278-1290` does the same.
Ambiguous 5xx retries can produce a duplicate user-visible comment.

**Auto-fix "publishes without the idempotency marker" — REJECTED.** The path has the marker:
```rust
// src/bot/review/llm.rs:209-221
if review_exists(client, auth_header, repo_name, pr_number, head_sha,
                  Some(AUTO_FIX_MARKER)).await.unwrap_or(false) { return Ok(()); }
// :225
"{AUTO_FIX_MARKER}\n### Codasaurus auto-fix\n\n{} one-click suggestion{} ..."
```
What it lacks is **reconciliation after a failed POST**, not the marker:
```rust
// src/bot/review/llm.rs:233-249
let resp = client.post(&review_url)
    .header("Authorization", auth_header) /* hand-built headers, not github.rs:163-181 */
    ... .send().await?;
if !resp.status().is_success() {
    tracing::warn!(... "auto-fix suggestion review POST failed");
}
Ok(())
```
Compare `src/bot/review/pipeline.rs:1387-1419` (re-list and reconcile after ambiguous failure).
The practical difference is that the current attempt reports success on 5xx; the *next* invocation
still hits the pre-check at `:209`, so the audit's duplicate-publication implication is weaker than
stated.

**Two retry engines — PARTLY.** Both use the same `RetryConfig` and the same `delay()` (backoff,
jitter and cap at `src/retry.rs:20-44`), and both callers pass `api_default()`/`quick()`; so
**backoff, jitter and max attempts do not differ**. The difference is status handling:
`retry.rs::github_request` (`:101-156`) inspects the response, honours `Retry-After` /
`x-ratelimit-reset` (`:158-183`) and emits 429/retry metrics (`:130`,`:133`); `retry_async`
(`:48-82`) delegates classification to `is_reqwest_error_retryable` (`:85-98`) over
`error_for_status()` at `src/bot/review/github.rs:145-157`, so it retries the same 429/5xx statuses
but ignores rate-limit headers and metrics. Operationally relevant, not a backoff divergence.

## Claim 4 — config: CONFIRMED (with one sub-claim NOT VERIFIED)

- 99 direct `env::var`/`env::var_os` lines — CONFIRMED.
- The contradiction is **real and stronger than the audit's example**: `oidc_issuer` is in
  `ENV_MIRROR_KEYS` (`src/db/config.rs:337`), yet `src/api/settings.rs:608` resolves it with
  `config_or_env` (DB-first at `config.rs:228-235`), while `src/oidc.rs:49` reads `OIDC_ISSUER`
  directly from the env. At boot, `src/serve.rs:57-58` calls `sync_env_mirrors_to_db` then
  `apply_db_to_env`; the latter skips keys already set in env (`config.rs:384-387`). Concrete
  outcome with DB `oidc_issuer=https://db.example` and env `OIDC_ISSUER=https://env.example`: the
  live OIDC client uses `env.example`, the dashboard "test connection" probes `db.example` — two
  issuers in one process. The same key is genuinely resolved both ways; this is not two disjoint
  classes of settings.
- Three real settings traced:
  1. `oidc_issuer` / `OIDC_ISSUER` — env-first for `src/oidc.rs:49`, DB-first for
     `src/api/settings.rs:608` (contradiction above).
  2. `max_inline_comments` / `CODASAURUS_MAX_INLINE_COMMENTS` — mirror key at `config.rs:314`;
     `src/bot_runtime.rs:20` reads env, which `apply_db_to_env` (`config.rs:384-393`) populates from
     DB only if env is unset. DB wins when env unset, env wins when set; no `config_or_env` reader.
  3. `review_timeout_secs` / `CODASAURUS_REVIEW_TIMEOUT_SECS` — same mirror mechanism
     (`config.rs:313`); same env-wins-on-conflict behaviour.
- "Three numeric parsers" is loose: `src/util.rs:74-90` parses **boolean flags**, not numbers. The
  real divergence is `src/env.rs:5-21` (zero→default) vs `src/bot_runtime.rs:38-43` (zero accepted)
  vs `:30-36` (zero→default).
- The audit's S11 example (`CODASAURUS_AUTO_IMPROVE_MAX_DIFF=0` meaning two different things) is
  **NOT VERIFIED**: the only consumer is `src/bot_runtime.rs:25` via `env_usize`; no second path
  reads that key through `env.rs::usize`.

## Claim 5 — severity directions: PARTLY

The directions really differ, but the audit mislabelled two of its five sites and undercounted:

- **Higher = more severe:** `src/bot/review/findings.rs:4-19` (blocking=3, used with `>=` at `:19`;
  caller `src/bot/review/pipeline.rs:667` filters by `min_severity`) and `findings.rs:72-79`
  (`max_by_key` picks the representative severity).
- **Lower = higher priority, ascending sort:** `src/bot/markdown.rs:289-293` (`:299-303`),
  `:509-513` (`:514-519`), `:569-571`, `src/bot/quality.rs:24-30` (`:51-52`),
  `src/bot/review/pipeline.rs:845-849`, `src/bot/review/llm.rs:278-283`.
- **Not ranks at all:** `src/bot/github_extra.rs:136-142` maps severity to GitHub annotation level
  strings; `src/gates.rs:111-118` maps gate metrics to count lookups. Neither has a direction, so
  calling them "two of five rank encodings" is wrong.

A naive single `rank()` with "higher = more severe" substituted into the ascending-sort sites
**would silently reverse orderings**: e.g. `llm.rs:283` takes the first 40 after sorting, so it
would keep `info` findings and drop `blocking` ones; `pipeline.rs:845-849` would post inline
comments in the worst-last order; `quality.rs:51-52` would select low-priority signals under its
budget. The risk is real; the correct framing is "threshold/max family vs ascending-sort family",
not "two inverted tables".

## One harmful duplication the audit may have missed: none found

A bounded search of authorization, queue/lease and publication paths found no *harmful* semantic
duplication beyond the above. Two promising candidates were checked and rejected:

- Delivery receipts are inserted twice: `src/bot/mod.rs:82-96` (`is_duplicate_delivery`) and the
  receipt CTE in `src/bot/queue.rs:142-145`. They serve different event classes: the PR path
  returns at `mod.rs:656` *before* `is_duplicate_delivery` at `:658`, so no PR delivery is consumed
  by the first insert.
- `exchange_installation_token` (`src/bot/auth.rs:49`) is called without `active_for_organization`
  from `src/api/triage.rs:180`, but that caller verifies an org-scoped active installation through
  `get_organization_repo` at `triage.rs:161-171` (join at `src/db/reviews.rs:24-27`). Not a bypass.

Absence is a valid result; this is not a claim that the rest of the codebase is clean.

## Highest-risk single change

**One config-resolution contract (S13/AC16).** It is the only verified case where two consumers of
the *same key in the same process* get different answers (`oidc.rs:49` vs `settings.rs:608`), and
the boot path synchronises env into the DB (`serve.rs:57-58`, `config.rs:409-435`), so a precedence
flip can persist a new value rather than merely changing a read. It affects SSO and ticket/LLM
credentials, cannot be decided from code alone (operator intent is required), and there is no
local test that establishes the current precedence. The tenant SQL rewrite has a larger line-level
blast radius, but its desired end state is unambiguous; the config change is the one where a
plausible implementation silently alters live deployment behaviour.

## Cosmetic duplication presented as harmful

- **S01 / AC01 owner gate:** no divergent authorization outcome for any input permitted by the
  schema; a strict string compare plus a defensive alias is cosmetic (`organizations.rs:68`,
  `rbac.rs:34,47`). Stated as HIGH security defect — overstated.
- **S18's "`bot/mod.rs:1169` lacks the github_id check":** false, see `:1193`.
- **S11's `AUTO_IMPROVE_MAX_DIFF=0` example:** only one consumer, so the claimed "zero in one path,
  default in another" is unverified.
- **"Five rank encodings" (S30/AC20):** `github_extra.rs:136-142` and `gates.rs:111-118` are
  label/count mappings, not rank tables; conversely six real sort sites were omitted.
- **"Auto-fix publishes without the idempotency marker" (S24):** it embeds the marker and
  pre-checks `review_exists` (`llm.rs:209-225`); only post-failure reconciliation is missing.

## Not verified

No runtime execution, no test results, no diff applied. I did not read
`src/bot/review/pipeline.rs` end-to-end (only the publication, persist and target-check regions
cited above), did not inspect generated SQL plans, and did not evaluate the frontend. Line numbers
are from the checked-out tree at `ad0dcc5`, not the audits' `7d19029`.
