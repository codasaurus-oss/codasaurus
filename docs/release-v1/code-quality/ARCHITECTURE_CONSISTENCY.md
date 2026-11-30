# Architecture Consistency

**Scope:** conventions named in the brief — API/security, database, workers, configuration, review engine — checked against the code at HEAD `7d19029`. Each section names a canonical pattern where one exists and the outliers where it does not. Findings use the same schema as `SEMANTIC_REDUNDANCY.md`; status is `proposed` unless marked `look-alike`.

## 1. API and security

**Canonical pattern.** Routes are grouped into `public_router()` and `protected_router()` (`src/api/mod.rs:59-87`); `build_router` attaches `auth::auth_middleware` and `rate_limit::api_rate_limit_middleware` to the protected tree, and an `any("/api/{*rest}")` catch-all preserves the layers for unknown paths (`src/api/mod.rs:90-96`). Handlers gate with `require_organization(pool, headers, MinRole)` (`src/api/rbac.rs:104-116`); errors are `ApiError` variants whose public messages are fixed while details are logged (`src/api/errors.rs:45-62`). User-supplied URLs pass through `src/ssrf.rs` per `AGENTS.md`.

| ID | Cat / Sev | Files:line | Evidence | Root cause | H/I | Owner / fix | Risk | Status |
|---|---|---|---|---|---|---|---|---|
| AC01 authorization gate split | semantic / high | `src/api/rbac.rs:104-116,90-102,133-142,218-230`; `src/db/organizations.rs:60-70` | four gates over one session row; member admin uses strict `== "owner"` while `role_rank` normalises `admin` → `owner` | migration-era alias handled in one layer only | HARMFUL | `rbac::normalize_role`; apply before DB role check | medium | proposed (S01) |
| AC02 instance operator has no org type | semantic / medium | `src/api/rbac.rs:133-142` | returns `UserView`, discarding `organization_id` | instance-wide routes predate org context | HARMFUL-lite | distinct operator type | low | proposed (S03) |
| AC03 error mapping is safe but coarse | semantic / medium | `src/api/errors.rs:45-49`; `src/db/organizations.rs:216-218`; `src/db/repos.rs:236,308,332-350` | every `sqlx::Error` → 500; conflicts travel as `Ok(None)`/`Ok(false)`; one inline `is_unique_violation()` | no typed DB conflict at the API boundary | HARMFUL | `ApiError` conflict variant → 409 | medium | proposed (S20) |
| AC04 validation boundary | semantic / info | `src/api/mod.rs:90-96`; `src/ssrf.rs` (invariant from `AGENTS.md`) | catch-all keeps auth/rate-limit; SSRF guard is the single URL boundary | n/a | INTENTIONAL | none | none | look-alike |

**Not verified in this pass:** webhook signature-verification body, OIDC verifier internals, and per-handler field validation. These are excluded rather than assumed correct.

## 2. Database

**Canonical pattern.** `DbPool` wraps the dialect (`src/db/mod.rs:52`, `src/db/dialect.rs:4-41`); `db_execute!`/`db_query!` macros rewrite `?` placeholders (`src/db/macros.rs:4-69`); writes open transactions with `pool.as_pg().begin()` and commit explicitly (e.g. `src/db/organizations.rs:54,141`; `src/db/repos.rs:340,382`); upserts use `ON CONFLICT ... DO UPDATE`; tenant scope is `organization_id = $n::text::uuid`; row mapping is `FromRow` in `src/db/models.rs`.

| ID | Cat / Sev | Files:line | Evidence | Root cause | H/I | Owner / fix | Risk | Status |
|---|---|---|---|---|---|---|---|---|
| AC05 tenant scope is textual, not typed | semantic / high | `src/db/*.rs` (72 lines with `organization_id = `, 161 `::text::uuid`) | every query spells the cast; two hand-written builders (`src/db/audit.rs:43-57`, `src/db/reviews.rs:120-142`) | no shared query-scope primitive | HARMFUL | one org-scoped builder | high | proposed (S16/S17) |
| AC06 repository identity has five definitions | semantic / high | `src/db/repos.rs:33-45,48-65,89-115,265-311`; `src/bot/mod.rs:1169`; `src/bot/queue.rs:140-155` | each entry point selects a different subset of org/full_name/github_id/installation | entry-point-driven lookups | HARMFUL | one `db::repos` resolver | high | proposed (S18) |
| AC07 placeholder duality | semantic / medium | `src/db/macros.rs:4-69`; `src/db/dialect.rs:4-41`; `src/db/repos.rs:54-65,72-76,94-115` | macro path rewrites `?`; some queries use raw `$N`; the macro also rewrites `?` inside casts such as `?::text::uuid` | macros added after raw queries | INTENTIONAL for one dialect; document macros-first | none | look-alike (S06) |
| AC08 pagination shapes differ | semantic / low | `src/db/reviews.rs:75,101-104`; `src/db/audit.rs:23-26` | fixed offsets, builder offsets, no cursor | UI needs differ | INTENTIONAL | none | none | look-alike (S19) |
| AC09 migrations layout contradicts repo instruction | semantic / medium | `src/db/migrations.rs:3-11`, `migrations/` (49 files), `AGENTS.md` repository map | `src/db/migrations.rs:11` is `sqlx::migrate!("./migrations")`; AGENTS.md says "There is no top-level `migrations/` directory: the Postgres schema is embedded SQL in `src/db/migrations.rs`" | AGENTS.md was not updated when migrations moved to files | HARMFUL (stale guidance; a future agent may edit the wrong place) | `AGENTS.md` repository map | low (docs only) | proposed |
| AC10 default-org UUID is duplicated in SQL | semantic / low | `src/db/organizations.rs:28,73` vs `src/db/mod.rs:25` | literal UUID appears twice instead of the constant | copy from constant | HARMFUL | `db::DEFAULT_ORGANIZATION_ID` | low | proposed (S21) |

## 3. Workers

**Canonical pattern.** `src/bot/queue.rs` owns all `review_jobs` writes: `enqueue`/`persist_job` (`:75-171`), `claim_batch`/`claim_next` with `FOR UPDATE SKIP LOCKED` (`:197-298`), `heartbeat` (`:328-342`), `mark_done`/`mark_superseded`/`mark_failed` with `lease_id` + `status='running'` guards (`:344-435`), `runnable_depth` backpressure (`:506`). Worker lifecycles are held in `WorkerHandles` (`src/bot/worker.rs:23`), drained by `bot::drain_workers` (`src/bot/mod.rs:194-227`, called at `src/serve.rs:157`).

| ID | Cat / Sev | Files:line | Evidence | Root cause | H/I | Owner / fix | Risk | Status |
|---|---|---|---|---|---|---|---|---|
| AC11 queue lease is the strongest single guard | semantic / info | `src/bot/queue.rs:344-384,387-435` | all terminal transitions require `lease_id` match and `status='running'` | n/a | INTENTIONAL | keep as the owner for transitions | none | look-alike |
| AC12 `schedule_review` and `replay_dead_job` are lease-exempt | semantic / medium | `src/bot/queue.rs:438-479,482-494` | one deliberately leaves `running` untouched; the other is org-scoped with no lease | distinct operational entry points | INTENTIONAL but undocumented | document in `queue.rs` | low | proposed |
| AC13 "still mine" is encoded three ways | semantic / high | `src/bot/queue.rs:344-384`; `src/state.rs:166-195`; `src/db/reviews.rs:183` | `lease_id`, `lease_owner`, and no check at all | three mechanisms added at different times | HARMFUL | queue lease id | high | proposed (S10) |
| AC14 fire-and-forget spawns | structural / medium | `src/bot/mod.rs:694,797,805,833,869,894,907,910,916`; `src/bot/worker.rs:264` | 12 bare `tokio::spawn` statements; `WorkerHandles` covers worker loops, not webhook fan-out | webhook tasks were not included in the handle registry | HARMFUL-lite | `WorkerHandles`/`JoinSet` | medium (shutdown drain) | proposed (V02) |
| AC15 `reviews.status` writes are unguarded | semantic / high | `src/db/reviews.rs:183,264-272`; `src/db/models.rs:65` | `upsert_review` resets `passed`→`pending`; unused `ReviewUpdate` defines a transition type with no writer | status treated as display data | HARMFUL | `set_review_status` | medium | proposed (S08) |

## 4. Configuration

**Canonical pattern.** Three sources coexist: process env (`src/env.rs`, `src/util.rs`, direct `std::env::var`), DB `app_config` with a cache (`src/db/config.rs:40,195`), and TOML config (`src/config.rs`, `toml` dependency). `src/db/config.rs:227-235` `config_or_env` is the one helper that expresses DB-first precedence; `:294-302` `ENV_MIRROR_KEYS` documents env-first at boot for mirrored keys.

| ID | Cat / Sev | Files:line | Evidence | Root cause | H/I | Owner / fix | Risk | Status |
|---|---|---|---|---|---|---|---|---|
| AC16 two precedence contracts | semantic / high | `src/db/config.rs:227-235,294-302,385-387,418-425`; `src/api/mod.rs:36-55`; `src/llm/config.rs:88-95`; `src/bot/offline.rs:50-70` | DB-first vs env-first vs DB-OR-env for different keys behind one dashboard | mirror mechanism added later | HARMFUL | `config_or_env` or explicit documented classes | high (deployment behaviour) | proposed (S13) |
| AC17 numeric env parsers diverge | semantic / medium | `src/env.rs:5-21`; `src/util.rs:74-90`; `src/bot_runtime.rs:30-43`; `src/api/rate_limit.rs:16-21`; `src/db/audit.rs:7-13`; `src/db/mod.rs:239-249` | 91 production direct reads; `env_usize` accepts zero, `crate::env` rejects it | local parsers predate helper | HARMFUL | `crate::env` | medium | proposed (S11/S12) |
| AC18 env mirror mutates process globals | semantic / medium | `src/db/config.rs:385-391`; `src/util.rs:88-90` | `env_set` writes env at boot and on dashboard save | immediate-effect requirement | INTENTIONAL but risky under threads | document; test order dependence | low | proposed (S14) |

## 5. Review engine

**Canonical pattern.** `DETECTOR_REGISTRY` (`src/detectors/mod.rs:47-120`) is documented as the single source of truth for detector metadata; `Finding` is the common output type (`src/detectors/mod.rs:129`); exclusion patterns are prepared once (`src/detectors/mod.rs:337-472`); policy packs and strictness are layered through `src/bot/policy.rs` / `src/bot/strictness.rs` / `src/bot/review/effective_policy.rs`; gates parse findings into pass/fail (`src/gates.rs`); LLM output is validated under `src/llm/schema.rs`.

| ID | Cat / Sev | Files:line | Evidence | Root cause | H/I | Owner / fix | Risk | Status |
|---|---|---|---|---|---|---|---|---|
| AC19 registry excludes `policy` | semantic / medium | `src/bot/policy.rs:184,213,232,264`; `src/detectors/mod.rs:41-46,47-120,200` | findings carry `detector: "policy"` but no registry entry; `Findings::extend` debug-assert could fire if they ever flow through it | policy predates registry | HARMFUL | register or document | low | proposed (S31) |
| AC20 severity ranking ×5 | semantic / medium | `src/bot/review/findings.rs:5-19`; `src/bot/markdown.rs:288-291,510-511,569-571`; `src/bot/github_extra.rs:136-141`; `src/gates.rs:113-117`; `src/bot/quality.rs:26-30` | only `findings.rs:4` warns on unknown values | each renderer copied the map | HARMFUL | `findings::severity_rank` | medium | proposed (S30) |
| AC21 cap reconciliation missing | semantic / medium | `src/bot/policy.rs:19-31,207`; `src/bot/quality.rs:49`; `src/bot/strictness.rs:64`; `src/bot/review/effective_policy.rs:100` | three independent caps; nothing reconciles pack caps with signal budget | layered features | HARMFUL | derive budget from `PolicyPack` | high | proposed (S33) |
| AC22 fingerprint markers diverge | semantic / high | `src/bot/review/github.rs:218,269`; `src/bot/reactions.rs:11-54`; `src/bot/markdown.rs:58` | two parsers accept different bodies for the same 12-char fingerprint | reactions added independently | HARMFUL | one marker parser | medium | proposed (S32) |
| AC23 gates fail open on unknown metric | semantic / low | `src/gates.rs:152` | unknown metric silently becomes `Issues`, widening the gate | permissive default | HARMFUL | strict parse + warning | medium | proposed (S34) |

## Not checked

- No code was compiled or tested; no claim here is a runtime observation.
- `AGENTS.md` sections on deployment, CI and the frontend are outside this pass; only its repository map and stated invariants were compared with code.
- Webhook signature verification, OIDC verifier math and the 2,052-line `src/bot/review/pipeline.rs` were not read end-to-end.
