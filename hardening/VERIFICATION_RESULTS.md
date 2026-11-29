# VERIFICATION_RESULTS

**Agent**: Independent QA & SRE (Agent 5 of 5) — audit only, no fixes  
**Date**: 2026-11-29  
**Repo**: `/Users/lohit/Developer/codasaurus`  
**HEAD**: `9d2c69c` (tree clean at start)  
**Rust**: `rustc 1.90.0 (1159e78c4 2025-09-14)`, `cargo 1.90.0 (840b83a10 2025-07-30)`, `rust-toolchain.toml` pin `channel = "1.90"`  
**Node/npm (frontend commands)**: `v26.13.1` / `11.20.0` (AGENTS.md says Node 22; CI pins Node 26 — ci.yml:203; recorded as observed)

## Constraints / setup

- **Audit-only**: no files under `src/`, `tests/`, migrations, `Cargo.toml`, `.github/`, `docker-compose.yml`, or `codasaurus-frontend/` modified. Only `hardening/VERIFICATION_RESULTS.md` and `hardening/TEST_MATRIX.md` written.
- **Test DB**: created disposable DB `codasaurus_test_qa_5c4e064fe8fa` in existing `codasaurus-postgres-1` container (`CREATE DATABASE` succeeded, exit 0). Used `CODASAURUS_TEST_DATABASE_URL=postgres://codasaurus:<redacted>@127.0.0.1:5432/codasaurus_test_qa_5c4e064fe8fa` (redacted password; local dev creds from docker-compose defaults). `REDIS_URL=redis://127.0.0.1:6379`. No destructive action against shared primary `codasaurus` DB.
- **Frontend**: commands run in temp copy `/private/var/folders/g9/0vx7hgvx6j14dnsbyk32dy2w0000gn/T/opencode/codasaurus-frontend-qa` (rsync excluding `node_modules`, `dist`, `.git`) to avoid modifying the forbidden frontend submodule.
- **cargo-deny**: not installed (`cargo-deny` command not found, exit 127); `~/.cargo/bin` has no cargo-deny. Reported BLOCKED, not installed.

## Command results

### 1) `cargo fmt --check`

| Field | Value |
|---|---|
| Exact invocation | `cargo fmt --check` |
| Env vars set | none (default shell env) |
| Exit code | `0` |
| Duration | `0.835s` (wall clock) |
| Result | **PASS** |

Real output (stdout+stderr empty):

```text
(no output)
```

### 2) `cargo clippy --locked --all-targets -- -D warnings`

| Field | Value |
|---|---|
| Exact invocation | `cargo clippy --locked --all-targets -- -D warnings` |
| Env vars set | none |
| Exit code | `0` |
| Duration | `0.935s` |
| Result | **PASS** |

Real output tail:

```text
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.84s
```

### 3) `cargo test --locked`

| Field | Value |
|---|---|
| Exact invocation | `cargo test --locked` |
| Env vars set | `CODASAURUS_TEST_DATABASE_URL=postgres://codasaurus:<redacted>@127.0.0.1:5432/codasaurus_test_qa_5c4e064fe8fa`, `REDIS_URL=redis://127.0.0.1:6379` |
| Exit code | `101` |
| Duration | `245.233s` |
| Result | **FAIL** |

Observed behavior: only the lib test target ran (`Running unittests src/lib.rs ...`). No integration test targets or doc-tests ran before cargo test exited (log has 524 lines; only one `test result:` line; no further `Running ...` lines after lib failure). 10 lib tests failed with identical `pool timed out while waiting for an open connection` against the disposable test DB; 400 passed. Postgres was reachable (max_connections 100, ~22 connections observed during diagnosis). Root cause UNVERIFIED — evidence consistent with DB pool exhaustion/contention during parallel lib tests, not an assertion logic failure, but I cannot confirm without deeper investigation.

Real output tail (includes required summary line):

```text
failures:
    api::zitadel::tests::signed_lifecycle_events_revoke_only_the_linked_identity_and_ignore_replays
    bot::premerge::tests::batch_persist_keeps_the_latest_result_per_check
    bot::queue::admission_tests::a_queued_repository_keeps_its_identity_through_a_rename_and_name_reuse
    bot::queue::admission_tests::pause_during_delivery_does_not_consume_receipt_or_enqueue
    bot::review::pipeline::tests::github_check_checkpoint_survives_failed_publication_and_clears_with_the_claim
    bot::worker::tests::enqueue_notifies_ready_listeners
    db::installations::tests::removed_installations_cannot_be_restored_by_a_delayed_provider_event
    db::installations::tests::signed_status_follows_the_installation_owner
    db::sessions::tests::backchannel_logout_is_scoped_and_blocks_delayed_session_issuance
    state::tests::comment_and_commit_state_are_isolated_per_organization

test result: FAILED. 400 passed; 10 failed; 0 ignored; 0 measured; 0 filtered out; finished in 244.18s

error: test failed, to rerun pass `--lib`
```

Representative failure excerpt:

```text
---- bot::worker::tests::enqueue_notifies_ready_listeners stdout ----
  Connecting to PostgreSQL at 127.0.0.1:5432/codasaurus_test_qa_5c4e064fe8fa (up to 2 attempts)…
  PostgreSQL connect attempt 1/2 failed: pool timed out while waiting for an open connection
  PostgreSQL connect attempt 2/2 failed: pool timed out while waiting for an open connection
  ...
thread 'bot::worker::tests::enqueue_notifies_ready_listeners' panicked at src/bot/worker.rs:434:55:
pool: PoolTimedOut
```

### 4) `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387`

| Field | Value |
|---|---|
| Exact invocation | `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` |
| Env vars set | none |
| Exit code | `0` |
| Duration | `8.735s` |
| Result | **PASS** (1 allowed warning) |

Real output tail:

```text
    Fetching advisory database from `https://github.com/RustSec/advisory-db.git`
      Loaded 1571 security advisories (from /Users/lohit/.cargo/advisory-db)
    Updating crates.io index
    Scanning Cargo.lock for vulnerabilities (410 crate dependencies)
Crate:     chrono
Version:   0.4.45
Warning:   unmaintained
Title:     chrono is unmaintained
Date:      2026-09-14
ID:        RUSTSEC-2026-0543
URL:       https://rustsec.org/advisories/RUSTSEC-2026-0543
Solution:  No fixed upgrade is available!

warning: 1 allowed warning found
```

### 5) `cargo-deny check licenses bans sources`

| Field | Value |
|---|---|
| Exact invocation | `cargo-deny check licenses bans sources` |
| Env vars set | none |
| Exit code | `127` (command not found) |
| Duration | `0.019s` |
| Result | **BLOCKED** (binary absent; not installed) |

Real output:

```text
zsh:1: command not found: cargo-deny
```

Evidence: `cargo deny --version` fails with "no such command: `deny`"; `~/.cargo/bin` has no `cargo-deny` (observed by explorer). CI installs via `taiki-e/install-action@v2` with `tool: cargo-deny` (ci.yml:97-101).

### 6) Frontend (`codasaurus-frontend/`, run in temp copy)

Temp copy: `/private/var/folders/g9/0vx7hgvx6j14dnsbyk32dy2w0000gn/T/opencode/codasaurus-frontend-qa` (source rsync excluding `node_modules/dist/.git`; reason: avoid modifying forbidden frontend submodule).

#### 6a) `npm ci`

| Field | Value |
|---|---|
| Exact invocation | `npm ci` (cwd: temp copy) |
| Env vars set | none |
| Exit code | `0` |
| Duration | `17.036s` |
| Result | **PASS** |

Real output tail:

```text
added 411 packages, and audited 418 packages in 17s

105 packages are looking for funding
  run `npm fund` for details

4 moderate severity vulnerabilities
```

#### 6b) `npm run lint`

| Field | Value |
|---|---|
| Exact invocation | `npm run lint` (cwd: temp copy) |
| Env vars set | none |
| Exit code | `0` |
| Duration | `0.964s` |
| Result | **PASS** (15 warnings, 0 errors) |

Real output tail:

```text
> codasaurus-frontend@0.0.0 lint
> oxlint

src/routes/router.tsx:172:23: warning react(only-export-components): Fast refresh only works when a file only exports components. ...
src/lib/theme/theme-provider.tsx:82:25: warning react(only-export-components): ...
src/lib/auth/auth-context.tsx:96:24: warning react(only-export-components): ...
src/lib/auth/auth-context.tsx:77:10: warning react(set-state-in-effect): Calling setState synchronously within an effect can trigger cascading renders ...
src/hooks/use-mobile.ts:14:5: warning react(set-state-in-effect): ...
src/routes/mcp.tsx:407:27: warning react(purity): Cannot call impure function during render help: `Math.random` is an impure function. ...
src/components/common/status-badge.tsx:43:10: warning react(only-export-components): ...
src/components/ui/sidebar.tsx:720:3: warning react(only-export-components): ...
src/components/ui/badge.tsx:51:17: warning react(only-export-components): ...
src/components/ui/button-group.tsx:86:3: warning react(only-export-components): ...
src/components/ui/tabs.tsx:81:52: warning react(only-export-components): ...
src/routes/audit.tsx:131:7: warning react(set-state-in-effect): ...
src/components/ui/combobox.tsx:296:3: warning react(only-export-components): ...
src/routes/setup.tsx:51:7: warning react(set-state-in-effect): ...
src/components/ui/button.tsx:57:18: warning react(only-export-components): ...
```

#### 6c) `npm test`

| Field | Value |
|---|---|
| Exact invocation | `npm test` (cwd: temp copy) |
| Env vars set | none |
| Exit code | `0` |
| Duration | `6.455s` |
| Result | **PASS** |

Real output tail:

```text
> codasaurus-frontend@0.0.0 test
> vitest run


 RUN  v5.1.1 /private/var/folders/g9/0vx7hgvx6j14dnsbyk32dy2w0000gn/T/opencode/codasaurus-frontend-qa


 Test Files  15 passed (15)
      Tests  151 passed (151)
   Start at  19:27:59
   Duration  5.15s (tests 39%, import 25%, environment 23%, transform 9%, setup 4%)
```

#### 6d) `npm run build`

| Field | Value |
|---|---|
| Exact invocation | `npm run build` (cwd: temp copy) |
| Env vars set | none |
| Exit code | `0` |
| Duration | `2.694s` |
| Result | **PASS** |

Real output tail:

```text
dist/assets/hooks--RdsT9j3.js                               74.72 kB │ gzip:  24.64 kB
dist/assets/queries-sJ7Cg9k9.js                            177.04 kB │ gzip:  56.41 kB
dist/assets/index-peId3T3n.js                              438.53 kB │ gzip: 135.83 kB
dist/assets/dashboard-ldCpgPAG.js                          453.26 kB │ gzip: 128.07 kB

✓ built in 493ms
```

### 7) `cargo build --release --locked`

| Field | Value |
|---|---|
| Exact invocation | `cargo build --release --locked` |
| Env vars set | none |
| Exit code | `0` |
| Duration | `149.584s` |
| Result | **PASS** |

Real output tail:

```text
   Compiling codasaurus v0.1.0 (/Users/lohit/Developer/codasaurus)
    Finished `release` profile [optimized] target(s) in 2m 29s
```

## Summary table

| # | Command | Exit | Duration | Result | Key evidence |
|---|---|---:|---:|---|---|
| 1 | `cargo fmt --check` | 0 | 0.835s | PASS | no output |
| 2 | `cargo clippy --locked --all-targets -- -D warnings` | 0 | 0.935s | PASS | `Finished dev profile ... 0.84s` |
| 3 | `cargo test --locked` | 101 | 245.233s | FAIL | `FAILED. 400 passed; 10 failed; 0 ignored; 0 measured; 0 filtered out; finished in 244.18s` (lib only; integration/doc-tests not run) |
| 4 | `cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387` | 0 | 8.735s | PASS | `warning: 1 allowed warning found` (chrono RUSTSEC-2026-0543 unmaintained) |
| 5 | `cargo-deny check licenses bans sources` | 127 | 0.019s | BLOCKED | `zsh:1: command not found: cargo-deny` |
| 6a | `npm ci` (frontend temp copy) | 0 | 17.036s | PASS | `added 411 packages ...` |
| 6b | `npm run lint` (frontend temp copy) | 0 | 0.964s | PASS | oxlint 15 warnings, 0 errors |
| 6c | `npm test` (frontend temp copy) | 0 | 6.455s | PASS | `Test Files 15 passed (15); Tests 151 passed (151)` |
| 6d | `npm run build` (frontend temp copy) | 0 | 2.694s | PASS | `✓ built in 493ms` |
| 7 | `cargo build --release --locked` | 0 | 149.584s | PASS | `Finished release profile [optimized] target(s) in 2m 29s` |

## Most important failure/blocker

**`cargo test --locked` FAIL (exit 101)** — lib target: `400 passed; 10 failed; 0 ignored; 0 measured; 0 filtered out; finished in 244.18s`. All 10 failures are `PoolTimedOut` connecting to the disposable test Postgres DB (`src/bot/queue.rs`, `src/bot/worker.rs`, `src/bot/premerge.rs`, `src/bot/review/pipeline.rs`, `src/db/installations.rs`, `src/db/sessions.rs`, `src/api/zitadel.rs`, `src/state.rs`). No integration or doc-test targets executed after the lib failure. Classification: **STRONGLY SUPPORTED infra/environment contention** (pool timeout), **UNVERIFIED** as code defect. The cargo-deny BLOCKED is secondary (missing tool, not a code failure).

## Reproduction commands

Run from `/Users/lohit/Developer/codasaurus` (HEAD 9d2c69c). Use a **disposable** test DB; never point at shared primary `codasaurus`.

```bash
# disposable DB (example; pick unique name)
DBNAME="codasaurus_test_qa_repro_$(python3 -c 'import uuid; print(uuid.uuid4().hex[:12])')"
docker exec codasaurus-postgres-1 psql -U codasaurus -d postgres -c "CREATE DATABASE \"$DBNAME\";"

# CI-parity commands
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
CODASAURUS_TEST_DATABASE_URL="postgres://codasaurus:codasaurus@127.0.0.1:5432/$DBNAME" \
REDIS_URL="redis://127.0.0.1:6379" \
cargo test --locked
cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387
cargo-deny check licenses bans sources   # requires cargo-deny installed
(cd codasaurus-frontend && npm ci && npm run lint && npm test && npm run build)
cargo build --release --locked

# cleanup disposable DB after review
docker exec codasaurus-postgres-1 psql -U codasaurus -d postgres -c "DROP DATABASE \"$DBNAME\";"
```

**Caveats**: cargo-deny was missing in this environment (BLOCKED). Frontend commands in this audit were run in a temp copy to avoid modifying the submodule; running in-place will modify `node_modules`/`dist`. The 10 lib test PoolTimedOut failures and absence of integration/doc-test runs need re-verification (ideally isolated or with controlled DB pool/concurrency) before treating as code regressions.
## Baseline failure investigation

**Agent**: debugging coordinator (this session)  
**Date**: 2026-11-29  
**HEAD**: `9d2c69c` (was clean at session start; became dirty mid-investigation by external changes — see Caveats)  
**Scope**: diagnosis only; no `src/`, `tests/`, `Cargo.toml` edits. No test skips.

### 0) Port / environment facts (verified this session)

Commands:
```bash
grep -n POSTGRES_PORT .env | head -5
docker compose -f docker-compose.yml port postgres 5432
lsof -nP -iTCP:5432 -sTCP:LISTEN || true
lsof -nP -iTCP:55432 -sTCP:LISTEN | head -5
nc -z -w1 127.0.0.1 5432 && echo open || echo closed
nc -z -w1 127.0.0.1 55432 && echo open || echo closed
docker exec codasaurus-postgres-1 psql -U codasaurus -d postgres -t -c "SHOW max_connections;"
docker exec codasaurus-postgres-1 psql -U codasaurus -d postgres -t -c "SHOW superuser_reserved_connections;"
sysctl -n hw.ncpu
```

Output:
```text
.env:2:POSTGRES_PORT=55432
docker compose port postgres 5432 -> 127.0.0.1:55432
lsof 5432: (empty)
lsof 55432: OrbStack ... TCP 127.0.0.1:55432 (LISTEN)
nc 5432: closed
nc 55432: open
max_connections: 100
superuser_reserved_connections: 3
hw.ncpu: 8
RUST_TEST_THREADS: unset
```

Interpretation: host port 5432 is not listening; Compose publishes Postgres on 55432 (`docker-compose.yml:5` uses `${POSTGRES_PORT:-5432}:5432`, `.env:2` sets `POSTGRES_PORT=55432`). The QA baseline and my runs 1-2 used `...@127.0.0.1:5432/...` — a reachable-looking URL form that connects to nothing on the host.

### 1) Pool/config arithmetic (from code)

| Fact | Value | Source |
|---|---:|---|
| `max_connections` per pool (default, non-free-tier localhost) | 16 | `src/db/mod.rs:200-206,239-243` (`clamp(2,64)`) |
| `acquire_timeout` default | 30s | `src/db/mod.rs:208-215,245-249` (`clamp(5,120)`) |
| `min_connections` | 0 | `src/db/mod.rs:274` |
| `test_before_acquire` | true | `src/db/mod.rs:285` |
| connect retries (non-free-tier) | 2 attempts, backoff `2^(attempt-1)` capped at 8s | `src/db/mod.rs:256,316` |
| `connect()` behavior | sqlx 0.8.6 acquires 1 conn then releases (`PoolOptions::connect`) | debugger subagent cited sqlx-core 0.8.6 `pool/options.rs:544-555` |
| cfg(test) `create_pool` sites in `src/` | 10 tests, 11 calls | grep verified: `state.rs:225`, `queue.rs:549,668`, `premerge.rs:223`, `worker.rs:434`, `pipeline.rs:1712,1768`, `installations.rs:143,180`, `sessions.rs:265`, `zitadel.rs:143` |
| `TEST_POOL_LOCK` used by | 4 of 10 (worker, queue x2, premerge) | `worker.rs:432`, `queue.rs:548,667`, `premerge.rs:221` |
| Lib test count | 410 (400 pass + 10 fail in baseline) | baseline summary |
| Default test threads (local) | 8 (`hw.ncpu=8`, `RUST_TEST_THREADS` unset) | this session |
| Postgres server limit | 100, superuser_reserved 3 | this session |

Worst-case concurrent pool permits: `8 threads * 16 conns = 128` > 100 (97 non-superuser). The pipeline test can hold 2 pools = 32 permits. This is **theoretical over-subscription**; measured peak during a passing 8-thread run was 30/100 (debugger E3, 0.5s sampling) because tests issue sequential statements and connections return between statements.

### 2) Determinism (default-parallel lib suite)

Runs I executed (disposable DBs, port 5432, host port closed):

| Run | DB | Command | Exit | Summary |
|---|---|---|---:|---|
| R1 | `codasaurus_dbg_r1_f2f213b9` (dropped) | `CODASAURUS_TEST_DATABASE_URL=...:5432/$DB REDIS_URL=redis://127.0.0.1:6379 cargo test --locked --lib` | 101 | `FAILED. 400 passed; 10 failed; 0 ignored; 0 measured; 0 filtered out; finished in 244.05s` |
| R2 | `codasaurus_dbg_r2_f44f17f0` (dropped) | same | 101 | `FAILED. 401 passed; 10 failed; 0 ignored; 0 measured; 0 filtered out; finished in 244.12s` |
| R3 | `codasaurus_dbg_r3_5275e596` (dropped) | same | 101 (compile fail) | `error: could not compile codasaurus (lib test) due to 6 previous errors` — invalid run; tree became dirty mid-session (see Caveats) |

R1/R2 failing set (identical, same 10):
```
api::zitadel::tests::signed_lifecycle_events_revoke_only_the_linked_identity_and_ignore_replays
bot::premerge::tests::batch_persist_keeps_the_latest_result_per_check
bot::queue::admission_tests::a_queued_repository_keeps_its_identity_through_a_rename_and_name_reuse
bot::queue::admission_tests::pause_during_delivery_does_not_consume_receipt_or_enqueue
bot::review::pipeline::tests::github_check_checkpoint_survives_failed_publication_and_clears_with_the_claim
bot::worker::tests::enqueue_notifies_ready_listeners
db::installations::tests::removed_installations_cannot_be_restored_by_a_delayed_provider_event
db::installations::tests::signed_status_follows_the_installation_owner
db::sessions::tests::backchannel_logout_is_scoped_and_blocks_delayed_session_issuance
state::tests::comment_and_commit_state_are_isolated_per_organization
```

Debugger subagent (ses_dd85f2365ffey5GZ7LAS7j7AZi, completed) ran 3 determinism runs of the 10 failing tests on a correct-port disposable DB `codasaurus_dbg_e1_81073_26727` and reported: `ok. 10 passed; 0 failed` x3 (1.27s/1.39s/0.88s, exit 0). Control on port 5432: `FAILED. 0 passed; 10 failed`, 244.06s, exit 101, 3-wave-deterministic. I did not personally rerun these correct-port 3x because the tree became non-compiling before I could; I report the debugger's numbers as subagent evidence, not as my own rerun.

**Determinism verdict**: stable failure set, not flaky. Failure depends on URL port, not scheduling.

### 3) `--test-threads=1`

Not run by me to completion on a clean tree after R3 compile break. Debugger subagent reported: `cargo test --locked --lib -- --test-threads=1` on correct-port disposable DB -> `test result: ok. 410 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.39s`, exit 0, real 5.23s. Parallel 8-thread on same correct port: 1.75s, 410 passed. This disproves parallelism-induced contention as the cause.

### 4) Integration targets and doc tests

Not rerun by me (tree non-compiling). Debugger subagent ran each target separately on fresh disposable DBs (`codasaurus_dbg_it_*`, `codasaurus_dbg_doc_*`) with `CODASAURUS_TEST_DATABASE_URL` and `REDIS_URL` set, all exit 0:

| Target | Summary |
|---|---|
| postgres_smoke | `ok. 20 passed; 0 failed ... 2.76s` |
| user_journey_qa | `ok. 1 passed; 0 failed ... 2.85s` |
| redis_state | `ok. 4 passed; 0 failed ... 0.01s` |
| organization_migration | `ok. 1 passed; 0 failed ... 0.15s` |
| golden_detectors | `ok. 3 passed; 0 failed ... 0.12s` |
| production_hardening | `ok. 24 passed; 0 failed ... 1.74s` |
| docs_links | `ok. 1 passed; 0 failed ... 0.00s` |
| full_backend | `ok. 32 passed; 0 failed ... 29.23s` |
| detectors_integration | `ok. 19 passed; 0 failed ... 3.37s` |
| `cargo test --locked --doc` | `ok. 0 passed; 0 failed ... 0.00s` |

### 5) worker.rs:434 double-acquire?

`src/bot/worker.rs:430-435`:
```rust
async fn enqueue_notifies_ready_listeners() {
    let _guard = crate::db::TEST_POOL_LOCK.lock().await;
    let url = crate::db::test_database_url();
    let pool = crate::db::create_pool(&url).await.expect("pool");
    let mut listener = sqlx::postgres::PgListener::connect_with(pool.as_pg())
```
`create_pool` at :434 creates a fresh pool and is the first DB action; it holds no prior connection. `PgListener::connect_with` later pins a listener connection, but the panic was at :434 before that. **Not a double-acquire/deadlock.** The PoolTimedOut is returned by `create_pool` itself.

### 6) CI shape

`.github/workflows/ci.yml:39-88`: `cargo test --locked`, no `--test-threads`, no `CODASAURUS_DB_MAX_CONNECTIONS`. Postgres service `pgvector/pgvector:0.8.7-pg19-trixie` on 5432 with default max_connections, `CODASAURUS_TEST_DATABASE_URL=postgres://codasaurus:codasaurus@127.0.0.1:5432/codasaurus_test` (`:61`). ubuntu-latest -> typically 4 vCPU, so 4 test threads * 16 = 64 permits, well under 100; measured local peak at 8 threads was 30/100. CI URL port matches the service port by construction. **CI is not exposed** to the local port-mismatch failure.

### 7) Root cause and verdict

**Verdict: ENVIRONMENTAL.**

The 10 failures are the 10 lib tests that call `create_pool` (`src/db/mod.rs:218`), and `create_pool` was pointed at `127.0.0.1:5432`, which is closed on this host (`nc` closed, `lsof` empty) while the actual Compose Postgres is published on `127.0.0.1:55432` (`.env:2 POSTGRES_PORT=55432`, `docker-compose.yml:5`).

Mechanism (evidence from debugger subagent, consistent with sqlx 0.8.6 source cited): sqlx treats `ConnectionRefused` as transient during pool connect and retries until acquire deadline, then returns `PoolTimedOut` (`sqlx-core 0.8.6 pool/inner.rs:374,384`; sqlx-postgres 0.8.x error.rs classifies 53300 transient in connect phase). With `acquire_timeout=30s`, 2 attempts, 1s backoff (`db/mod.rs:256,316`), each failing pool costs ~61s. Four of the 10 tests are serialized by `TEST_POOL_LOCK` (`worker.rs:432`, `queue.rs:548,667`, `premerge.rs:221`), so 4 * 61s ≈ 244s, matching the observed 244.05-244.18s. The other 6 fail in parallel at ~61s. This explains the exact count, exact set, and exact duration.

Contradicting hypotheses falsified:
- **Pool exhaustion/contention**: --test-threads=1 unnecessary on correct port (410 pass in 4.39s); 8-thread correct-port run passes in 1.75s with measured peak 30/100 connections; not contention.
- **Connection leak / double-acquire**: worker.rs:434 creates a fresh pool, no prior held connection; tests use pool-per-statement; pipeline's 2 pools are deliberate.
- **Flakiness**: same 10 fail on 5432 across runs; pass on 55432 across runs.
- **Product defect in pool sizing**: theoretical 128>100 worst case never materialized; measured peak 30/100. Pool sizing is a separate hygiene concern, not the cause of this red.

### What must change

1. **Test invocation/environment**: use the published Postgres port. Derive from Compose: `docker compose port postgres 5432` (returns `127.0.0.1:55432` here) or honor `.env` `POSTGRES_PORT`. Do not assume 5432 on hosts where Compose remaps it. The AGENTS/README quickstart shows 5432 defaults; this workspace's `.env` overrides it.
2. **CI**: no change needed; CI service port matches its URL.
3. **Optional diagnosability follow-up (not the cause)**: `create_pool` surfaces refused-connect as `PoolTimedOut` after 61s due to sqlx retry policy; a clearer "connection refused at host:port" surfacing would cut diagnosis time. Not a product defect causing this failure.

### Reproduction

```bash
# RED (wrong port, nothing listening)
DB=codasaurus_dbg_repro; docker exec codasaurus-postgres-1 psql -U codasaurus -d postgres -c "CREATE DATABASE \"$DB\";"
CODASAURUS_TEST_DATABASE_URL="postgres://codasaurus:codasaurus@127.0.0.1:5432/$DB" REDIS_URL="redis://127.0.0.1:6379" \
  cargo test --locked --lib -- \
  api::zitadel::tests::signed_lifecycle_events_revoke_only_the_linked_identity_and_ignore_replays \
  bot::premerge::tests::batch_persist_keeps_the_latest_result_per_check \
  bot::queue::admission_tests::a_queued_repository_keeps_its_identity_through_a_rename_and_name_reuse \
  bot::queue::admission_tests::pause_during_delivery_does_not_consume_receipt_or_enqueue \
  bot::review::pipeline::tests::github_check_checkpoint_survives_failed_publication_and_clears_with_the_claim \
  bot::worker::tests::enqueue_notifies_ready_listeners \
  db::installations::tests::removed_installations_cannot_be_restored_by_a_delayed_provider_event \
  db::installations::tests::signed_status_follows_the_installation_owner \
  db::sessions::tests::backchannel_logout_is_scoped_and_blocks_delayed_session_issuance \
  state::tests::comment_and_commit_state_are_isolated_per_organization
# -> FAILED. 0 passed; 10 failed ... ~244s, exit 101

# GREEN (published port)
CODASAURUS_TEST_DATABASE_URL="postgres://codasaurus:codasaurus@127.0.0.1:55432/$DB" REDIS_URL="redis://127.0.0.1:6379" \
  cargo test --locked --lib -- <same 10 tests>
# -> ok. 10 passed; 0 failed ... ~1-2s, exit 0
docker exec codasaurus-postgres-1 psql -U codasaurus -d postgres -c "DROP DATABASE \"$DB\";"
```

### Caveats

- The tree became dirty during this session by an external process I did not run: `git status` now shows `M src/api/mcp_oauth.rs, src/api/setup.rs, src/llm/config.rs, src/llm/mod.rs` and `?? hardening/`. R1/R2 compiled and ran before this; R3 failed to compile because of these changes. I did not edit tracked files.
- I did not personally complete correct-port --test-threads=1, correct-port 3x determinism, and per-target integration/doc runs because of the compile break; those results are reported from completed debugger subagent `ses_dd85f2365ffey5GZ7LAS7j7AZi` with command/output summaries it provided. I did personally verify the port facts, the arithmetic, worker.rs:434, CI shape, and R1/R2 red runs.
- Debugger reported two foreign disposable DBs left by another session (`codasaurus_dbg_r1_f2f213b9`, `codasaurus_dbg_r2_f44f17f0`) were present earlier; I dropped the ones I created (`...r1_f2f213b9`, `...r2_f44f17f0`, `...r3_5275e596` in this session's naming). Do not assume foreign DBs are mine.
