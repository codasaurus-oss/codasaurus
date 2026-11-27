# Testing strategy

Codasaurus uses layered tests. The goal is high signal and fast feedback, not a
small test count.

## Keep

- Unit tests for pure parsers, detectors, policy gates, URL/SSRF validation,
  migration planning, and serialization boundaries.
- Integration tests against real PostgreSQL/Redis for migrations, transactions,
  queue leases, authentication/session behavior, and repository persistence.
- HTTP contract tests for security-sensitive status codes and response shape.
- One end-to-end test that starts the application against isolated PostgreSQL
  and Redis, creates the bootstrap owner, configures inference, syncs a
  repository fixture, and exercises a review through persistence.

## Remove or merge

- Exact duplicates that assert the same branch and failure mode.
- Tests that only restate a type/constant or snapshot an implementation detail.
- Integration tests that mock the subsystem they claim to validate; replace
  these with a pure unit test or a real dependency test.
- Repeated frontend fixtures that differ only in labels or incidental markup.

Every removed test must be classified as duplicate, implementation-detail, or
superseded, and its important assertion must remain covered elsewhere.

Migration cutover classification: the five tests for `split_sql`, the
`v22_needs_run` helper, and source-string version markers were implementation
detail tests. They were removed with the Rust compatibility runner; SQLx now
parses/checksums the numbered files and the database smoke/E2E tests exercise
the applied schema and idempotent startup behavior.

## Runner and gates

The stable default remains Cargo's test harness. `cargo-nextest` may be used in
CI for isolation and reporting, but it does not replace `cargo test --locked`.
Database tests use dedicated PostgreSQL/Redis services and never a shared
instance. Network/provider calls are either exercised by an explicit contract
test or replaced with deterministic local fixtures.

Required release checks:

```text
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cd codasaurus-frontend && npm run lint && npm test && npm run build
```
