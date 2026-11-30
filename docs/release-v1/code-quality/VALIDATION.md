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

## Final gate at `7293b13` (2026-11-30) — supersedes section 5 "NOT RUN"

Section 5 above is historical: it was written while another session owned cargo. The final gate was
executed on 2026-11-30 at backend HEAD `7293b13`, frontend pin `b713aec`, on a fresh disposable DB
(`codasaurus_finalgate_20261130` at `127.0.0.1:55432`) and Redis `127.0.0.1:6379`. `DATABASE_URL`
was unset for tests. Exact commands, exit codes and every test result line are in
`docs/release-v1/TEST_EVIDENCE.md` ("Final gate at 7293b13"); counts are repeated here.

| Command | Exit | Observed |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | No output |
| `cargo sort --check` | 0 | `Checking codasaurus...` |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | No warnings |
| `cargo check --all-targets --locked` | 0 | Clean |
| `cargo test --locked` | 0 | 13 targets, **581 passed**, 0 failed, 0 ignored |
| `cargo machete` | 0 | No unused dependencies found |
| `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` | 0 | 1590 advisories, 410 crates, 1 allowed warning (chrono unmaintained); yank-check registry timeout |
| `cargo build --release --locked` | 0 | `Finished release profile ... in 2m 47s` |
| `npm run lint` / `npm test` / `npm run build` | 0 / 0 / 0 | warnings only / 155 passed (15 files) / `built in 488ms` |
| `npx playwright test --config playwright.real.config.ts` | 0 | `3 passed (7.5s)`, `REAL_HTTP_CALLS count=36` |
| Server-down control | 1 (expected) | `3 failed`, all `ERR_CONNECTION_REFUSED` |
| `cargo-deny check licenses bans sources` | NOT RUN | Binary absent locally (exit 127 on version probe) |

The suite was run twice against the same DB: exit 0 both times, 581/0 each. The historical
`full_backend.rs:3431` reused-DB failure was not reproduced at this HEAD.

## Audit finding disposition at `7293b13`

The independent review (`INDEPENDENT_REVIEW.md`, verdicts at `ad0dcc5`) triaged the duplication and
dead-code audits. Disposition at this HEAD:

| Finding | Review verdict | Disposition at `7293b13` |
| --- | --- | --- |
| Stale worker overwrites current owner's verdict (Claim 2 interleaving) | Real, narrower than the audit's "silent reset" framing | **Actionable → FIXED** in `8d921bd`; `src/db/reviews.rs:239-247`, test `:551`. Passes in the final gate. |
| `oidc_issuer` resolved env-first in `oidc.rs`, DB-first in `settings.rs` (Claim 4; review's highest-risk change) | CONFIRMED, stronger than the audit's example | **Actionable → FIXED** in `b4a7153`; `src/oidc.rs:50-76`, tests `:603,643`. Passes in the final gate. |
| Marker-less command replies (Claim 3, `commands.rs:279` at review time) | CONFIRMED, ambiguous 5xx can duplicate | **Actionable → FIXED** in `6421574`; `src/bot/commands.rs:287-309`, test `:1762`. Passes in the final gate. |
| `ReviewUpdate` model with zero callers (Claim 2) | CONFIRMED | **Actionable → FIXED** in `7b6aeca`; deleted from `src/db/models.rs`. |
| Tenant/repo identity and owner gate (Claim 1) | PARTLY — "five implementations" overstated | Application contract **completed** in `2b06876` with 10 cross-tenant tests passing; RLS still unshipped (`0059`). |
| Owner-gate divergence as a HIGH security defect (S01/AC01) | **REJECTED** — same `m.role`, same actor, `admin` impossible under schema CHECKs | Not fixed; no fix needed. Cosmetic `normalize_role` retained. |
| "Auto-fix publishes without the idempotency marker" (S24) | **REJECTED** — marker and `review_exists` pre-check present (`llm.rs:209-225`) | Not fixed as claimed; the real gap (no post-failure reconciliation at `llm.rs:233-249`) remains OPEN. |
| `AUTO_IMPROVE_MAX_DIFF=0` two-meanings example (S11) | **NOT VERIFIED** — one consumer only | No change. |
| "Five rank encodings" (S30/AC20) | PARTLY/REJECTED — two cited sites are label/count maps, not ranks; six real sort sites omitted | OPEN: severity-direction divergence remains; no single `rank()` contract introduced (naive unification would reverse orderings). |
| `bot/mod.rs:1169` "lacks the github_id check" (S18) | **REJECTED** — `:1193` has it | No change. |
| Duplicate delivery receipts / `exchange_installation_token` caller | Checked and rejected as bypasses | No change. |
| Two retry engines | PARTLY — same backoff/jitter, differ in rate-limit headers and metrics | OPEN, documented, not consolidated. |
| `get_token` "definition only" (DC02) | Stale evidence — has a test caller at `tests/full_backend.rs:3498` | No removal. Corrected in `DEAD_CODE.md`. |
| jscpd/ast-grep rule imprecision (section 3) | Diagnostic only, not gates | Unchanged; `cargo-sort`/`cargo-machete` are now the CI-enforced gates (`ad0dcc5`). |

## Final gate at `d221b39` (2026-11-30)

The final gate was rerun at backend HEAD `d221b39`, frontend pin `64399c9`, on a fresh disposable
Postgres at `127.0.0.1:55432` (a second fresh disposable database for E2E; both dropped after the
runs) and local Redis `redis://127.0.0.1:6379`. No source changes were made. Counts are repeated
here; exact commands and every result line are in `docs/release-v1/TEST_EVIDENCE.md` ("Final gate at
`d221b39`").

| Command | Exit | Observed |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | No diff |
| `cargo sort --check` | 0 | `Checking codasaurus...` |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | `Finished dev profile`, no warnings |
| `cargo check --all-targets --locked` | 0 | `Finished dev profile` in 10.23s |
| `cargo test --locked` | 0 | 13 binaries, **596 passed**, 0 failed, 0 ignored |
| `cargo machete` | 0 | `didn't find any unused dependencies` |
| `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` | 0 | 1590 advisories, 1 allowed warning (chrono `RUSTSEC-2026-0543`, unmaintained, not a vulnerability) |
| `cargo build --release --locked` | 0 | `Finished release profile` in 2m 59s |
| `npm ci` | SKIPPED | `node_modules` already present |
| `npm run lint` / `npm test` / `npm run build` | 0 / 0 / 0 | warnings only / 156 passed (15 files) / `✓ built in 653ms` |
| `npx playwright test --config playwright.real.config.ts` | 0 | `5 passed (8.0s)` |
| Server-down control (`SKIP_E2E_WEBSERVER=1`) | 1 (expected) | `5 failed`, backend unreachable at `http://127.0.0.1:3123` |
| `cargo-deny check licenses bans sources` | NOT RUN | binary absent locally (`error: no such command: deny`) |

Disposition of the audit findings at this HEAD:

- **FIXED:** O-30 (`333503e`), O-31 (`d18bd92`), O-32 (`79ddbfb`), O-33 (`7cf2fb8`), O-34
  (`0f90339`), O-35 (`09c79c6`), O-36 (`980fe50`), O-37 (`64399c9`/`cd916ea`).
- **REJECTED:** the owner-gate divergence as a security defect (row at `:130`) and the
  "`bot/mod.rs` lacks the github_id check" claim (row at `:134`). Both remain not fixed; no fix is
  needed.
- **OPEN:** O-13; RLS (`0059`); the MCP prefix gate with no operator allowlist; multi-org claiming
  proven only against the `cfg(test)` fake; the pre-existing unlocked
  `tests/full_backend.rs:3307` test; the Reviews LIST not rendering `pr_title`.
- **NOT RUN:** `cargo-deny` (binary absent) and CI entirely (DCO, actionlint, Docker, cargo-deny),
  because nothing was pushed.
