# TEST_MATRIX

**Agent**: Independent QA & SRE (Agent 5 of 5) — audit only  
**Date**: 2026-11-29  
**Repo**: `/Users/lohit/Developer/codasaurus`, HEAD `9d2c69c`  
**Source of target enumeration**: `cargo metadata --no-deps --format-version 1` (observed this session) + `tests/` file inventory.

## Enumeration

### Cargo metadata targets (test/lib/bin)

| Name | Kind | Src path |
|---|---|---|
| `codasaurus` | lib | `src/lib.rs` |
| `codasaurus` | bin | `src/main.rs` |
| `detectors_integration` | test (integration) | `tests/detectors_integration.rs` |
| `docs_links` | test (integration) | `tests/docs_links.rs` |
| `full_backend` | test (integration) | `tests/full_backend.rs` |
| `golden_detectors` | test (integration) | `tests/golden_detectors.rs` |
| `organization_migration` | test (integration) | `tests/organization_migration.rs` |
| `postgres_smoke` | test (integration) | `tests/postgres_smoke.rs` |
| `production_hardening` | test (integration) | `tests/production_hardening.rs` |
| `redis_state` | test (integration) | `tests/redis_state.rs` |
| `user_journey_qa` | test (integration) | `tests/user_journey_qa.rs` |

Doc-tests: not listed by cargo metadata as targets; `cargo test --locked` would normally run them. **Not run** in this baseline (cargo test exited after lib failure; no doc-test `Running`/`test result` lines in log).

## Per-target matrix

| Target | Kind | Requires (evidence) | Ran? | Pass | Fail | Skip/Ignored | Notes |
|---|---|---|---:|---:|---:|---:|---|
| `codasaurus` (lib) | unit/lib | Postgres + Redis for DB-backed unit tests; some pure unit tests. Env: `CODASAURUS_TEST_DATABASE_URL` required (tests/common/mod.rs guard; src/db/mod.rs:354-364 per explorer). `REDIS_URL` optional default `redis://127.0.0.1:6379`. | YES | 400 | 10 | 0 ignored, 0 measured, 0 filtered | `test result: FAILED. 400 passed; 10 failed; 0 ignored; 0 measured; 0 filtered out; finished in 244.18s` (cargo test log). All 10 failures PoolTimedOut to disposable DB; cause UNVERIFIED (infra/contention suspected). |
| `detectors_integration` | integration | Filesystem/fixtures only; drives Tier-1 detectors via parser+Config. No Postgres/Redis/network indicated (explorer read). | NO | - | - | - | Not executed; cargo test exited after lib failure. |
| `docs_links` | integration | Filesystem only; walks repo docs, asserts relative refs resolve on disk. Explorer: "string checks only... never fetches". | NO | - | - | - | Not executed. No external network dependency observed (grep for external http(s) in tests returned none; UNVERIFIED as exhaustive proof). |
| `full_backend` | integration | Postgres + Redis + loopback HTTP. Explorer: "End-to-end HTTP harness: every backend route against real Postgres + Redis." Uses MockConnectInfo, HMAC webhook signatures; spins loopback mock IdP on 127.0.0.1:0. Serialized via process-wide config. | NO | - | - | - | Not executed. |
| `golden_detectors` | integration | Filesystem fixtures only (`tests/fixtures/golden/<case>/input.rs` + `expect.json`). No DB/Redis/network indicated. | NO | - | - | - | Not executed. Only 3 golden fixture cases present (secret_leak, todo_placeholder, clean_helper); golden_detectors.rs mentions .ts/.py/.tf inputs but no such fixtures exist (explorer observation). |
| `organization_migration` | integration | Postgres. Explorer: "Populated v32 upgrade and tenant schema constraints on real PostgreSQL"; creates per-run `CREATE SCHEMA organization_test_<uuid>`. | NO | - | - | - | Not executed. |
| `postgres_smoke` | integration | Postgres. Explorer: "migrations, queue claim, users/sessions"; needs `CODASAURUS_TEST_DATABASE_URL`; serialized via `TEST_SERIAL`. Contains `DELETE FROM review_jobs` with no WHERE (footgun; requires disposable DB). | NO | - | - | - | Not executed. |
| `production_hardening` | integration | Postgres + Redis (uses `redis_url()` default; explorer noted). API/RBAC/retry helpers; may use loopback HTTP (UNVERIFIED). | NO | - | - | - | Not executed. |
| `redis_state` | integration | Redis. Explorer: "Redis-backed state: the limiter counter must be visible across connections"; `REDIS_URL` default `redis://127.0.0.1:6379`. | NO | - | - | - | Not executed. |
| `user_journey_qa` | integration | Postgres + Redis. Explorer: "End-to-end QA journey against real Postgres and Redis"; BotConfig + StateStore. | NO | - | - | - | Not executed. |
| Doc-tests | doc-test | UNVERIFIED (depends on doctest content) | NO | - | - | - | Not executed; no doc-test output in cargo test log. |

## Flags / observations

- **#[ignore]**: `grep -rn "#\[ignore\]" src tests` returned no matches (observed). Lib run reported `0 ignored`. **STRONGLY SUPPORTED: no #[ignore] tests**; silent runtime skips not exhaustively proven (UNVERIFIED).
- **Public network dependency**: No obvious external http(s) URLs in tests by grep (excluding localhost/127.0.0.1/example/github/mock patterns). `docs_links` explicitly does not fetch (explorer). `full_backend` uses loopback mock IdP. **STRONGLY SUPPORTED: no public-network-dependent tests**; UNVERIFIED as exhaustive proof.
- **Integration tests not run**: This is the main coverage gap in this baseline. The `cargo test --locked` command failed at lib target and produced no integration/doc-test results. The brief requires reporting whether they ran - they did not.
- **Disposable DB footgun**: `tests/postgres_smoke.rs` runs `DELETE FROM review_jobs` with no WHERE (explorer evidence). Confirms mandatory use of disposable `CODASAURUS_TEST_DATABASE_URL`.

## Real cargo test summary evidence

```text
test result: FAILED. 400 passed; 10 failed; 0 ignored; 0 measured; 0 filtered out; finished in 244.18s
error: test failed, to rerun pass `--lib`
```

(Log: `/private/var/folders/g9/0vx7hgvx6j14dnsbyk32dy2w0000gn/T/opencode/codasaurus_test.log`, 524 lines; only lib target executed.)
