# Product program implementation baseline (2026-11-27)

Fixed point: `be236f9a571006ebd6540376c17be49bf944f454`

This is the evidence baseline for `M0-01`. It records the repository state before product-program
implementation; it is not a claim that the existing behavior is production-ready.

## Repository shape

| Surface | Baseline |
| --- | ---: |
| Rust and SQL (`src/`, `tests/`, `migrations/`) | 45,450 lines |
| Frontend TypeScript/TSX/CSS (`codasaurus-frontend/src`) | 19,315 lines |
| Rust tests | 482 |
| Frontend tests | 162 |
| SQL migrations | 23 (`0001`, then `0011`–`0032`) |
| Backend API route declarations | 73 route calls across API and server modules |

The frontend is a Git submodule and must be committed in its repository before the parent pointer is
updated. The pre-existing `.env.example` worktree modification is user-owned and outside this baseline.

## Architecture observed

- One Rust package/binary contains Axum API, GitHub webhook handling, durable PostgreSQL review queue,
  workers, detectors, LiteLLM client, MCP, indexing and persistence.
- PostgreSQL is authoritative; Redis holds rate-limit, session/OIDC and bootstrap coordination state.
- The React application is built from the pinned `codasaurus-frontend` submodule and served by the
  Rust image in the unified deployment.
- Compose contains PostgreSQL/pgvector, Redis, ZITADEL, LiteLLM and Codasaurus.
- The schema is still instance-global: there are no organization, membership, team or installation
  ownership tables. This confirms tenant/identity work must precede commercial or feature expansion.
- Review jobs already use PostgreSQL claims/leases and partial indexes, but the planned review-stage,
  scanner-run and tenant-fairness domains do not yet exist.

## Validation baseline

Passed before implementation:

- `cargo fmt --check`
- `cargo clippy --locked --all-targets -- -D warnings`
- `cargo test --locked --no-run`
- non-database detector, golden-fixture and documentation-link integration tests
- frontend `npm test` (15 files, 144 tests)
- frontend production build

Full database tests were deliberately not run until test database isolation was corrected. Several
tests fell back from `CODASAURUS_TEST_DATABASE_URL` to `DATABASE_URL`, and `postgres_smoke` performs
global `DELETE FROM review_jobs`. That combination could modify a development or shared database.

The first implementation change makes destructive PostgreSQL tests require
`CODASAURUS_TEST_DATABASE_URL`, refuses it when equal to `DATABASE_URL`, removes fallback/default URLs,
and gives CI a dedicated `codasaurus_test` database.

After that isolation change, the complete Rust suite passed against an explicitly created local
`codasaurus_test` database and isolated Redis instance: 480 tests across library, binary, integration,
database, Redis, full-backend and user-journey targets. Network-using tests required execution outside
the filesystem/network sandbox; the first sandboxed attempt was correctly classified as an
environment restriction rather than an application regression.

## Frontend findings at baseline

Oxlint completed with warnings rather than errors:

- synchronous state changes in effects in mobile detection, authentication, audit pagination and setup;
- render-time `Math.random()` when constructing a custom MCP server;
- component modules exporting non-component helpers, which weakens Fast Refresh boundaries.

Tests and build passed, so these are cleanup/refactor inputs rather than proof of a failing user
journey. Render purity and effect-state warnings are handled before aesthetic or feature work;
generated/design-system export boundaries are handled without duplicating components.

## Existing benchmark and regression evidence

- `tests/fixtures/golden/` contains clean, secret-leak and TODO-placeholder detector contracts.
- `tests/detectors_integration.rs` covers clean and defective Rust, Python and JavaScript inputs plus
  dependency and severity behavior.
- `tests/full_backend.rs` exercises the backend HTTP surface against real PostgreSQL/Redis.
- `tests/user_journey_qa.rs` covers the backend setup/review journey.
- Frontend Vitest suites cover setup, auth, repositories, reviews, settings, MCP, users and audit;
  Playwright has a critical journey specification.

This evidence is a starting corpus. Milestones M3 and M4 must add representative scanner and AI
quality datasets with expected provenance, location, cost and failure behavior.

## Baseline stop conditions

Do not advance to tenant schema changes until:

1. destructive database tests cannot select the runtime database implicitly;
2. non-destructive Rust and frontend gates remain green;
3. schema/API/environment inventories are linked from the product program;
4. the existing user-owned `.env.example` modification remains unmodified.
