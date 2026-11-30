# Dead Code — reconciliation with the existing audit

**Existing artifact:** `docs/release-v1/DEAD_CODE_AUDIT.md` (baseline `eff8ea3`). This document does not replace it; it states agreement, staleness and gaps at HEAD `7d19029`. **No cargo-based dead-code tool was run** (see `DEPENDENCIES.md` for why); all conclusions are static and all removals remain NEEDS-CHECK unless a tool or an external-consumer survey confirms them.

## Findings

### DC01 — the four NEEDS-CHECK candidates still exist — CONFIRMED EXISTING
- **Category:** semantic (reachability). **Severity:** low. **Status:** confirmed existing. **Duplication:** n/a.
- **Affected / evidence (verified at HEAD):**
  - `detectors::is_excluded` — `src/detectors/mod.rs:337`; only `src/detectors/mod.rs:339` (delegates to `is_excluded_prepared`) and a doc reference at `:367`. Real callers use `prepare_exclude_patterns`/`is_excluded_prepared` (`src/bot/review/pipeline.rs:248`, `src/learning/store.rs:5,47`). The prior audit cited `:332-335` — line numbers drifted.
  - `db::mcp_oauth::get_token` — `src/db/mcp_oauth.rs:100`; prior audit cited `:86-98`.
  - `db::users::owner_count` — `src/db/users.rs:180` (unchanged).
  - `db::users::delete_user` — `src/db/users.rs:258` (unchanged).
- **Root cause:** `pub` surface in `pub mod` (`src/lib.rs:10-33`) makes in-repo absence insufficient evidence of deadness.
- **HARMFUL / INTENTIONAL:** n/a — reachability, not duplication.
- **Owning abstraction:** none; these are API surface, not duplicated concepts.
- **Chosen fix:** keep. Confirm with downstream consumers before any deprecation. **Risk:** removing any of them is a public-API break; `delete_user` is destructive and must not be silently deleted.

### DC02 — `get_token` is stale in the prior audit: it has a test caller — HARMFUL (stale evidence)
- **Category:** semantic. **Severity:** medium (evidence quality, not runtime). **Status:** proposed doc correction. **Duplication:** n/a.
- **Affected / evidence:** `grep -n -F 'get_token' src tests build.rs` → `tests/full_backend.rs:3498: db::mcp_oauth::get_token(&pool, &server_id, owner_id)` and `src/db/mcp_oauth.rs:100:pub async fn get_token(`. The prior audit's `DEAD_CODE_AUDIT.md:29` states "definition only" and rates it NEEDS-CHECK.
- **Root cause:** the earlier audit excluded test callers from the call-site evidence for this item (it correctly counted test callers for `state::ReviewState::try_claim_sha` at `DEAD_CODE_AUDIT.md:38`).
- **HARMFUL / INTENTIONAL:** INTENTIONAL — a test-only reachable API is not dead; the stale claim is the problem.
- **Owning abstraction:** none.
- **Chosen fix:** reclassify `get_token` alongside `try_claim_sha`/`force_claim_sha` as "test-only, not dead" in the prior audit; deleting it requires updating `tests/full_backend.rs:3498`. **Risk:** low; no code change here.

### DC03 — the prior dependency section overstates coverage — HARMFUL (stale evidence)
- **Category:** semantic. **Severity:** medium. **Status:** proposed doc correction. **Duplication:** n/a.
- **Affected / evidence:** `docs/release-v1/DEAD_CODE_AUDIT.md:60` says "Name/underscore grep … found references for every dependency and dev-dependency". Source-level check (see `DEPENDENCIES.md`) finds no code reference for dev-dependencies `rand` 0.8 (`Cargo.toml:92`) and `tempfile` (`Cargo.toml:95`): every hit is a string literal (`src/detectors/hallucinated_imports.rs:359`, `src/dep_parser.rs:266,271`) or a comment (`src/retry.rs:40`). Also, there is no `[features]` table in `Cargo.toml` (`:16-97` then `:99 [lints.rust]`), so "used-only-via-feature" cannot occur here; the prior audit does not state that.
- **Root cause:** grep counted literal occurrences in detector fixture strings as dependency usage.
- **HARMFUL / INTENTIONAL:** HARMFUL — false confidence in the dependency set.
- **Owning abstraction:** none; this is an audit-method correction.
- **Chosen fix:** mark both as CANDIDATE requiring tool confirmation; see `DEPENDENCIES.md`. **Risk:** removing a dev-dep changes test compilation only, but only after a real dependency tool agrees.

### DC04 — `bot_runtime` env parsing still duplicates `src/env.rs` — CONFIRMED EXISTING
- **Category:** semantic (duplication). **Severity:** medium. **Status:** confirmed existing; proposed consolidation. **Duplication:** HARMFUL.
- **Affected / evidence:** `src/bot_runtime.rs:30-43` defines its own positive-integer env parser; `src/env.rs:5-21` defines `parse`/`u32`/`u64`/`usize`. `DEAD_CODE_AUDIT.md:52` already records the semantic difference: `bot_runtime`'s `env_usize` does not reject `0`, `src/env.rs:7` does (test at `src/env.rs:42-46`).
- **Root cause:** the worker config was added before the shared helper was established.
- **Owning abstraction:** `crate::env` (`src/lib.rs:41`, crate-visible) — no new module.
- **Chosen fix:** route `bot_runtime` through `crate::env::usize`, but only after deciding whether `0` is legal for each worker knob; that is a behaviour change if not. **Risk:** medium — `0` currently means "no bound" in one path and "absent, use default" in the other.
- **Not done:** no compile/test in this pass.

### DC05 — no new dead-code candidates found — NONE FOUND
- Checked: repo-wide name searches for the four prior candidates, the `database_provider` write-only key (`src/serve.rs:65`, `src/api/setup.rs:581`, as cited in `DEAD_CODE_AUDIT.md:51`), and the dependency name set. No additional item met the bar of "no caller, not public, not test-reachable, not a migration". `pub` items with no in-repo callers were **not** called dead.

## Limits

- No `cargo udeps`, `cargo machete`, `cargo shear`, feature-matrix build or runtime tracing; trait objects, macros and re-exports can make a name-absent item live.
- Line numbers will drift when the other session's rustfmt baseline lands; re-run the cited greps before acting.
- Nothing was deleted, edited or staged outside `docs/release-v1/code-quality/`.
