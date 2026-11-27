# Rust backend architecture

Codasaurus remains a single Rust package because the HTTP server, review worker,
detectors, and persistence layer share domain types and are released together.
Splitting those areas into crates would add dependency/version boundaries without
preventing any current dependency cycle. If a component becomes independently
reusable or needs a different feature/target, it can graduate to a workspace
member then.

## Module map

```text
src/
├── api/          HTTP routes, auth, RBAC, OpenAPI, setup
├── bot/          webhook/review orchestration, queue, rendering, policy
├── db/           PostgreSQL pool, models, repositories, migrations
├── detectors/    pure Tier-1 finding detectors and SARIF
├── index/        repository symbol extraction, persistence, embeddings
├── learning/     learned-rule storage and mining
├── llm/          LiteLLM gateway, prompts, schemas, budgets, costs
├── mcp/          MCP catalog, client, cache, tool policy
├── context/      repository guidelines and rules
├── registry/     package/OSV metadata clients and caches
└── cross-cutting modules
    baseline, config, parser, redis, oidc, retry, ssrf, state, metrics
```

`src/lib.rs` is only the crate index and architecture map. Domain modules own
their submodules and expose the narrowest useful API; implementation helpers
should remain private or `pub(crate)` unless integration tests or the binary
need them. The HTTP layer depends on application services, while detectors and
parsers remain free of HTTP and database concerns.

## Organization rules

- Keep one concern per module and split files when a module becomes difficult to
  review (roughly 300–500 lines is a review trigger, not a hard limit).
- Prefer `foo.rs` plus `foo/` for newly split modules; do not create new
  `mod.rs` trees.
- Keep SQL in `migrations/`, database queries in `db/`, and provider clients in
  their integration modules. Do not make handlers own persistence or network
  retry policy.
- Add public exports deliberately. Avoid root-level glob re-exports and avoid
  exposing third-party implementation types through the crate facade.
- Integration tests exercise public boundaries; unit tests stay beside pure
  logic. Tests requiring PostgreSQL, Redis, GitHub, or LiteLLM use dedicated
  fixtures/services and are never silently converted into mocks.

This layout follows the Rust Book's module/file separation guidance and Cargo's
workspace boundary guidance. A workspace split is deferred until a real
independent dependency, target, release, or reuse boundary appears.
