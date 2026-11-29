# Dead Code Audit

**Scope:** Rust backend (`src/`, `Cargo.toml`) at `eff8ea3` on `hardening/2026-11-29`.  
**Method:** static read-only audit (rg/grep, manual call-site tracing). No `cargo` commands run; no code edited.  
**Rules applied:** trait dispatch, macros, `pub` API surface, dynamic dispatch, and test-only reachability were checked before calling anything dead. Historical migrations are excluded.

## Correction (2026-11-29)

The initial draft incorrectly classified `util::env_set` as SAFE with "no call sites outside its own definition and its own test". Repo-wide search shows it is live at `src/db/config.rs:385`, `src/api/github.rs:53`, `src/api/github.rs:87`, `src/api/setup.rs:672`, `src/api/setup.rs:673`, plus its own test in `src/util.rs:97-106`.

**How the error happened:** an earlier `env_set` search was truncated (`head -40`) and the conclusion was drawn from truncated output. That missed call sites below the truncation, including `src/db/config.rs`. This correction re-ran repo-wide word-boundary searches for every NEEDS-CHECK/SAFE candidate across `src/`, `tests/`, and `build.rs`, and no conclusion below is based on truncated search output.

## Summary

| Risk class | Count | Estimated lines saved (SAFE only) |
|---|---:|---:|
| SAFE | 0 | 0 |
| NEEDS-CHECK | 4 | ~32 (if confirmed) |
| DO-NOT-REMOVE | 9 | 0 |
| Debt (not deletion) | 4 | 0 |

**Top 10 SAFE removals:** none. **This codebase has no demonstrable dead code** from this static audit. The remaining candidates are either public-API `NEEDS-CHECK` items with no in-repo callers, or live/test-only/compatibility paths that must not be removed.

## Deletion Candidates (NEEDS-CHECK)

| Candidate | Kind | File:line | Evidence (repo-wide search) | What must be checked before deletion | Risk | Est. lines saved |
|---|---|---|---|---|---|---:|
| `detectors::is_excluded` | unused pub fn wrapper | `src/detectors/mod.rs:332-335` | `grep -rn '\bis_excluded\b' src tests build.rs` -> `src/detectors/mod.rs:332` (definition), `src/detectors/mod.rs:362` (doc comment reference in `is_excluded_prepared` docs). No call sites. Actual callers use `prepare_exclude_patterns`/`is_excluded_prepared` (`src/bot/review/pipeline.rs:233,238`, `src/learning/store.rs:5,35,47`). | `detectors` is `pub mod` (`src/lib.rs:23`), so `codasaurus::detectors::is_excluded` is externally reachable. Check downstream crates/forks/CLI before removal; prefer deprecation window. | NEEDS-CHECK | 4 |
| `db::mcp_oauth::get_token` | unused pub fn | `src/db/mcp_oauth.rs:86-98` | `grep -rn '\bget_token\b' src tests build.rs` -> `src/db/mcp_oauth.rs:86` only. Adjacent MCP OAuth APIs are used: `save_state/consume_state/save_token/delete_token/has_token/token_for_server` referenced by `src/api/mcp_oauth.rs` and `src/mcp/mod.rs`. | `db` is `pub mod`; function is `pub`. Confirm no out-of-tree scripts/tools/consumers call it. | NEEDS-CHECK | 13 |
| `db::users::owner_count` | unused pub fn | `src/db/users.rs:180-186` | `grep -rn '\bowner_count\b' src tests build.rs` -> `src/db/users.rs:180` only. Runtime uses `owner_exists` (`src/serve.rs:123`, `src/api/setup.rs:22,36,430,1637,1640,1647`). | Public DB API; may be used by external tooling/admin scripts. Confirm before removal. | NEEDS-CHECK | 7 |
| `db::users::delete_user` | unused pub fn | `src/db/users.rs:258-265` | `grep -rn '\bdelete_user\b' src tests build.rs` -> `src/db/users.rs:258` only. `api/users.rs` exists but does not call this helper. | Public DB API with destructive semantics. Confirm no out-of-tree admin CLI/scripts rely on it; if unsupported by design, document/deprecate rather than silently delete. | NEEDS-CHECK | 8 |

## DO-NOT-REMOVE

| Candidate | Kind | File:line | Evidence / why not dead | What must be checked before deletion | Risk |
|---|---|---|---|---|---|
| `util::env_set` | live pub(crate) helper (corrected from SAFE) | `src/util.rs:88-90` | `grep -rn '\benv_set\b' src tests build.rs` -> `src/util.rs:88,97,99,101,103,105` (def+tests), `src/db/config.rs:385` (boot-time env mirror bridge), `src/api/github.rs:53,87`, `src/api/setup.rs:672,673`. | Deleting breaks dashboard/env mirror behavior for LLM/public URL/GitHub config. Keep. | DO-NOT-REMOVE |
| `state::ReviewState::try_claim_sha` | test-only, not dead | `src/state.rs:101-103` | `grep -rn '\btry_claim_sha\b' src tests build.rs` -> `src/state.rs:101` (def); test callers `tests/postgres_smoke.rs:67,111`, `tests/production_hardening.rs:360,375,377`. No production callers in src, but test-reachable is not dead. | Public method in `pub mod state`; remove only with external API review and test updates. | DO-NOT-REMOVE |
| `state::ReviewState::force_claim_sha` | test-only, not dead | `src/state.rs:106-108` | `grep -rn '\bforce_claim_sha\b' src tests build.rs` -> `src/state.rs:106` (def); test callers `tests/production_hardening.rs:359,374`. | Public method in `pub mod state`; may be used by external tooling/manual re-review flows. | DO-NOT-REMOVE |
| `state::ReviewState::set_reviewed_sha_async` | live production method | `src/state.rs:161-168` | `grep -rn '\bset_reviewed_sha_async\b' src tests build.rs` -> `src/state.rs:161,264`, `src/bot/review/pipeline.rs:1695`, `tests/postgres_smoke.rs:73,112`, `tests/production_hardening.rs:362,367`. | Production caller exists; removal would break review pipeline. | DO-NOT-REMOVE |
| `ReviewState::legacy_comment_key` / legacy comment lookup | backward-compat path | `src/state.rs:47-79` | Read path falls back to legacy `repo/pr` comment key for `walkthrough` (`src/state.rs:69-78`). Needed for pre-migration comment records. | Only removable after a data migration/backfill proves no legacy keys remain in all deployments. | DO-NOT-REMOVE |
| `db::migrations` and embedded migrations | schema migration | `src/db/migrations.rs`, `src/db/mod.rs` migration wiring | Historical migrations are required to upgrade existing installs; explicitly excluded by audit rules. | Never delete historical migrations; only add forward migrations/squash strategies with upgrade proof. | DO-NOT-REMOVE |
| `detectors::DETECTOR_REGISTRY` / detector modules | registry + dispatch | `src/detectors/mod.rs:47-120,238-316` | Single source of truth for drift guard and security classification; detectors invoked through `scan`/`run_all` and module-specific paths. Name-absence is not evidence due trait/macro/pub surface. | Any detector removal requires registry, config, SARIF/policy, docs, and test updates. | DO-NOT-REMOVE |
| Used detector helpers (`prepare_exclude_patterns`, `is_excluded_prepared`, `is_golden_fixture_path`, `is_test_or_fixture_path`, `registry_for_language`, `extract_package_name`, `external_imports`) | used pub/pub(crate) helpers | `src/detectors/mod.rs:337-472` | Call sites in `src/learning/store.rs`, `src/bot/review/findings.rs`, `src/bot/review/pipeline.rs`, `src/bot/markdown.rs`, `src/detectors/graph.rs`, `src/detectors/phantom_deps.rs`, `src/registry/mod.rs` tests. | Treat as behavior/API surface. | DO-NOT-REMOVE |
| `api::bootstrap` module (no router) | utility module | `src/api/bootstrap.rs`, `src/serve.rs:131`, `src/api/setup.rs:1620,1624,1662,1674,1684` | `arm`/`consume`/`BOOTSTRAP_SECRET_HEADER` are used for first-owner bootstrap security flow. | Replace end-to-end before removal; update setup/bootstrap tests. | DO-NOT-REMOVE |

## Debt (Not Deletion Candidates)

| Item | Kind | File:line | Evidence | Why debt, not deletion | Risk |
|---|---|---|---|---|---|
| `database_provider` config key written, never read | dead config write | `src/serve.rs:65`, `src/api/setup.rs:581` | `grep -rn "database_provider" src tests codasaurus-frontend` shows only those two writes; no reads. DB runtime is PostgreSQL (`src/db/mod.rs::create_pool`, serve setup). | Removing writes is safe only after confirming no external tooling/ops dashboards depend on the key existing in `app_config`. Not a runtime code path. | NEEDS-CHECK |
| `bot_runtime::BotRuntimeConfig` env parsing duplicates `crate::env` | duplicated helper logic | `src/bot_runtime.rs:30-43`, `src/env.rs:11-21` | Both define env u64/usize parsing with slightly different semantics (`env_usize` in bot_runtime does not filter `>0`; `src/env.rs` does). `BotRuntimeConfig::default()` is constructed in many hot paths. | Consolidation changes behavior/validation semantics; needs careful decision, not blind deletion. | NEEDS-CHECK |
| TODO/FIXME markers are detector/test data, not action debt | debt scan note | `src/bot/markdown.rs:146,1496,1520`, `src/detectors/security.rs:12,186,335`, `src/bot/review/findings.rs:213,216`, `src/config.rs:84` | Hits are detector patterns/messages or test fixtures (`"// TODO: fix"`, `example TODO`), not unresolved implementation TODO comments. | No deletion; keep as test/detector fixtures unless fixture contract changes. | DO-NOT-REMOVE |
| Commented-out code / large dead blocks | debt scan note | repo-wide sample | No obvious large commented-out Rust blocks found; comments are mostly explanatory. Precise count needs AST-aware tooling. | Do not mass-delete comments without semantic review. | NEEDS-CHECK |

## Dependency Audit (Cargo.toml)

| Dependency | Kind | Evidence | Risk | Notes |
|---|---|---|---|---|
| All listed deps/dev-deps | dependency usage scan | Name/underscore grep across `src/`, `tests/`, `build.rs` found references for every dependency and dev-dependency declared in `Cargo.toml` (e.g., `utoipa-swagger-ui` only `src/api/openapi.rs`, `petgraph` only `src/graph/mod.rs`, `ipnet` only `src/api/rate_limit.rs`, `tower-http` only `src/serve.rs`). `tempfile` appears in test code strings, not as a runtime dep. | NEEDS-CHECK | No Cargo.toml removal candidate identified without running `cargo udeps`/`cargo machete --with-metadata`. Grep can miss macro-generated or feature-gated uses. |

## Observations / Limits

- Static and conservative. No `cargo check/test/clippy`, no `cargo udeps`/`cargo machete`, no feature-matrix build, no runtime tracing.
- No item marked dead on name-absence alone; trait/macro/pub/test/external reachability considered. `pub` items with no in-repo callers were classified NEEDS-CHECK, not SAFE.
- No code was deleted or modified. The only file written is this report.
