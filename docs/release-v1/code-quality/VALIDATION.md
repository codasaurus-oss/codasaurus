# Validation — commands, outputs and limits

All commands were run from `/Users/lohit/Developer/codasaurus` at HEAD `7d19029` on branch `hardening/2026-11-29`. **No `cargo`, `npm`, formatter, lint or test command was run in this pass**; a separate session owns cargo and is applying a rustfmt baseline. No file under `src/` or `tests/` was edited. The only writes are this directory.

## 1. Tool versions and scope

```bash
jscpd --version            # 5.3.3  (/opt/homebrew/bin/jscpd)
ast-grep --version         # 0.51.3 (sg is deprecated in this version)
git rev-parse --short HEAD # 7d19029
git status --short         # empty at measurement time
find src tests -type f -name '*.rs' | xargs wc -l | tail -1   # 56682 total
```

jscpd reported 144 files / 47,875 lines for `src/` alone (it excludes some files by its own defaults); the 56,682 figure includes `tests/`.

## 2. jscpd commands and results

```bash
jscpd --format rust --reporters console --min-lines 10 --min-tokens 70 src
jscpd --format rust --reporters console --min-lines 10 --min-tokens 70 --ignore-identifiers src
jscpd --format rust --reporters console --min-lines 10 --min-tokens 70 --ignore-literals src
```

| Run | Clones | Lines | Share | Tokens |
|---|---:|---:|---:|---:|
| plain | 10 | 132 | 0.28% | 845 |
| `--ignore-identifiers` | 54 | 937 | 1.96% | 6,409 |
| `--ignore-literals` | 61 | 1,266 | 2.64% | 5,681 |

All ten plain-run clusters and the meaningful `--ignore-*` clusters were triaged in `DUPLICATION_AUDIT.md`. `target/`, `node_modules/` and `.git/` were excluded by scoping the scan to `src/`.

## 3. ast-grep rules (5 written, all re-run)

Rules live in `docs/release-v1/code-quality/ast-grep-rules/`. Counts below are from a fresh re-run of each rule with structured JSON, which is the authoritative number:

```bash
ast-grep scan --json --rule docs/release-v1/code-quality/ast-grep-rules/<name>.yml src/
```

| Rule file | Intent | JSON hits | Verdict |
|---|---|---:|---|
| `api-error-internal-leak.yml` | `ApiError::internal`/`Internal` with a non-literal message | **2** | Both hits are wrapper definitions inside `src/api/errors.rs:55,77`, not call-site leaks. The top-level `constraints:` block is not enforced by this ast-grep version, so the rule is imprecise; treat as a guard needing a file exclusion before use as a gate. |
| `discarded-spawn-handle.yml` | bare `tokio::spawn` whose `JoinHandle` is dropped | **37** | Over-broad: the `has … stopBy: end` form matches enclosing statements too. `rg -n '^\s*tokio::spawn\(' src` finds **12** real bare spawns: `src/bot/mod.rs:694,797,805,833,869,894,907,910,916`, `src/bot/worker.rs:264`, `src/llm/gateway.rs:1036`, `src/api/setup.rs:1889`. Two are test stubs (gateway/setup). Keep the 12-line list, not the 37. |
| `ignored-fallible-await.yml` | `let _ = <future>.await` hides failure | **42** | Noise as a gate: roughly half are deliberate best-effort calls (e.g. `src/bot/commands.rs:429,482`, `src/bot/worker.rs:435`). Diagnostic only. |
| `inline-env-numeric-parse.yml` | `std::env::var(...).ok().and_then(...parse())` duplicates `src/env.rs` | **11** | Real. Hits: `src/bot_runtime.rs:31,39`; `src/api/setup.rs:1308,1559`; `src/api/rate_limit.rs:19`; `src/bot/mod.rs:959`; `src/db/audit.rs:8`; `src/main.rs:126,236`; `src/db/mod.rs:239,245`. `src/env.rs:3` permits intentional zero-accepting callers, so triage each before migrating. |
| `sqlx-query-format.yml` | `sqlx::query*(&format!(...))` instead of bind | **1** | `src/bot/queue.rs:612` — `EXPLAIN {RUNNABLE_DEPTH_SQL}` in a test, interpolating a const fragment. No production problem; keep as a future guard. |

A research agent initially reported 0, 11, (not written), 11 and 1 hits from the rich reporter before the rule set was finalised. The JSON re-run above supersedes those numbers; the discrepancies are explained by rule imprecision and truncated rich output, not by code changes.

**Rules deliberately not written** (reported by the same agent, with counts where measured):
- direct `std::env::var` outside `src/env.rs` — 30+ hits, mostly intentional startup reads; too noisy.
- `unwrap()/expect()` outside tests — 361 hits before exclusion; test-module exclusion proved unreliable.
- `.map_err(|e| ApiError::internal_error(format!(...)))` — 3 hits (`src/api/setup.rs:486,1178,1483`); safe because `internal_error` logs and returns a generic body.
- `let _ = …await` as a gate — see `ignored-fallible-await.yml` above.
- Raw `StatusCode` responses in `src/api/` — intentional empty-body statuses (204/409/GONE).

## 4. Independent spot-checks performed by this coordinator

These were run to verify subagent claims before using them:

| Check | Command | Observed output |
|---|---|---|
| `get_token` is test-reachable | `rg -n -F 'get_token' src tests build.rs` | `tests/full_backend.rs:3498` call + `src/db/mcp_oauth.rs:100` definition — prior audit's "definition only" is stale |
| `is_excluded` has no callers | `rg -n -F 'is_excluded' src tests` | definition at `src/detectors/mod.rs:337`, delegation `:339`, doc `:367`; real callers use `is_excluded_prepared` |
| `rand`/`tempfile` have no code use | `grep -rIw rand src tests build.rs`; `grep -rIw tempfile …` | 2 and 3 hits, all fixture strings/comments |
| bounded response guard ×3 | `rg -n 'bounded_response_bytes\|bounded_response_text' …` | three definitions `index/embed.rs:82,96`, `llm/client.rs:147,161`, `llm/gateway.rs:761,778` |
| Repo JSON mapping differs | `sed -n '178,196p' src/api/repos.rs`; `sed -n '981,999p' src/bot/mod.rs` | API filters `github_id > 0`; bot does not |
| Env helper zero semantics | `sed -n '25,45p' src/bot_runtime.rs`; `sed -n '1,21p' src/env.rs` | `env_usize` has no `>0` filter; `env::parse` has `.filter` at `:7` |
| Precedence contradiction | `sed -n '215,242p' src/db/config.rs`; `sed -n '294,305p' src/db/config.rs` | `config_or_env` DB-first at `:228-234`; mirror doc env-first at `:298-301` |
| Tenant predicate count | `rg -n -F 'organization_id = ' src/db \| wc -l`; `rg -o -F '::text::uuid' src \| wc -l` | 72 and 161 |
| Strict owner check | `sed -n '55,105p' src/db/organizations.rs` | `actor_role.as_deref() != Some("owner")` at `:67` |
| Unused `ReviewUpdate` | `rg -n -F 'ReviewUpdate' src tests` | definition only, `src/db/models.rs:65` |
| Migrations layout | `sed -n '1,18p' src/db/migrations.rs`; `find migrations -type f \| wc -l` | `sqlx::migrate!("./migrations")` at `:11`; 49 SQL files — contradicts `AGENTS.md` |

## 5. Not run (and why)

| Check | Status | Reason / owner |
|---|---|---|
| `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo audit`, `cargo-deny`, `cargo build --release --locked` | **NOT RUN** | Another session owns cargo and is applying the rustfmt baseline; this phase is read-only by design. |
| `npm ci`, `npm run lint`, `npm test`, `npm run build` in `codasaurus-frontend/` | **NOT RUN** | Out of scope (backend analysis) and would contend with the same checkout. |
| `cargo machete`, `cargo shear`, `cargo udeps` | **NOT RUN / NOT INSTALLED** | Explicitly forbidden by the brief; dependency rows are CANDIDATES. |
| Runtime reproduction of any finding | **NOT RUN** | No test or server was started; HARMFUL/INTENTIONAL labels are from code reading, not failing tests. |

## 6. How the implementation session should verify

1. Re-run the jscpd and ast-grep commands above after the rustfmt commit; line numbers in these docs are from `7d19029`.
2. For each implemented change, run the narrowest covering test named in `SEMANTIC_REDUNDANCY.md`'s ranking (cross-tenant isolation, production hardening lease tests, publication idempotency stub, env/setup tests), then `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo test --locked` with a dedicated `CODASAURUS_TEST_DATABASE_URL`/`REDIS_URL`, as `AGENTS.md` requires.
3. For any dependency removal, confirm with a real unused-dependency tool first; never act on the grep table alone.
4. Re-read `DEAD_CODE.md` after rustfmt: the four NEEDS-CHECK candidates may have moved again.
