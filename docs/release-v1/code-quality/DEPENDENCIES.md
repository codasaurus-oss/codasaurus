# Dependencies — source-level check (no cargo tool)

**Scope:** every entry in `Cargo.toml:16-97`. **Method:** `grep -rIw <ident> src tests build.rs | wc -l` for each crate name in underscore form; hyphen literals (`tower-http`, `aho-corasick`, …) do not appear in code and were not counted. **Every row below is a CANDIDATE requiring tool confirmation** — no `cargo machete`, `cargo shear`, `cargo udeps`, build or feature-matrix run was performed, and none was installed. The other session owns `cargo`.

There is **no `[features]` table** in this manifest (`Cargo.toml:16-97`, then `:99 [lints.rust]`), so "used-only-via-feature" cannot apply to a local feature. Third-party feature usage is not visible to grep and remains a candidate limitation.

| Crate | Declared | Grep hits | Assessment | Further check |
|---|---|---:|---|---|
| clap | :17 | 2 | used — `src/main.rs:6` | tool |
| serde | :20 | 178 | used | tool |
| serde_json | :21 | 533 | used | tool |
| utoipa | :24 | 84 | used | tool |
| utoipa-swagger-ui | :25 | 1 | used — `src/api/openapi.rs:114` | tool |
| toml | :26 | 51 | used — `src/config.rs:807`, `src/dep_parser.rs:49` | tool |
| url | :27 | 247 | used | tool |
| reqwest | :30 | 160 | used | tool |
| tokio | :31 | 354 | used | tool |
| anyhow | :34 | 160 | used | tool |
| dirs | :37 | 9 | used — `src/storage.rs:14` | tool |
| regex | :40 | 40 | used | tool |
| aho-corasick | :43 | 3 | used — `src/detectors/security.rs:4` | tool |
| axum | :46 | 264 | used | tool |
| tower-http | :47 | 1 | used — `src/serve.rs` | tool |
| tower | :48, :96 | 6 | used — `src/serve.rs:17,296`; tests | tool |
| sqlx | :51 | 557 | used | tool |
| uuid | :52 | 325 | used | tool |
| chrono | :53 | 50 | used | tool |
| redis | :56 | 94 | used | tool |
| ipnet | :57 | 1 | used — `src/api/rate_limit.rs:8` | tool |
| tracing | :60 | 269 | used | tool |
| tracing-subscriber | :61 | 6 | used — `src/telemetry.rs` | tool |
| tracing-opentelemetry | :62 | 2 | used — `src/telemetry.rs:14,99` | tool |
| opentelemetry | :63 | 1 | used — `src/telemetry.rs:7` | tool |
| opentelemetry_sdk | :64 | 1 | used — `src/telemetry.rs:8` | tool |
| opentelemetry-otlp | :65 | 1 | used — `src/telemetry.rs:67` | tool |
| argon2 | :68 | 9 | used | tool |
| jsonwebtoken | :71 | 6 | used | tool |
| subtle | :74 | 3 | used (2 real; 1 prose at `src/detectors/slop.rs:104`) | tool |
| hmac | :75 | 9 | used — `src/bot/verify.rs:1` | tool |
| sha2 | :76 | 18 | used | tool |
| hex | :78 | 28 | used — `hex::encode` | tool |
| petgraph | :80 | 2 | used — `src/graph/mod.rs:3` | tool |
| base64 | :83 | 18 | used | tool |
| tree-sitter | :84 | 1 | used — `src/index/extract.rs:7` | tool |
| tree-sitter-rust | :85 | 1 | used — `src/index/extract.rs:46` | tool |
| tree-sitter-go | :86 | 1 | used — `src/index/extract.rs:48` | tool |
| tree-sitter-python | :87 | 1 | used — `src/index/extract.rs:50` | tool |
| tree-sitter-javascript | :88 | 1 | used — `src/index/extract.rs:52` | tool |
| tree-sitter-typescript | :89 | 1 | used — `src/index/extract.rs:54` | tool |
| **rand 0.8** (dev, :92) | :92 | 2 | **possibly-unused CANDIDATE** — hits are a detector fixture string (`src/detectors/hallucinated_imports.rs:359`) and a comment (`src/retry.rs:40`); no `use rand`/`rand::` | tool |
| rand10 → rand 0.10 (dev, :93) | :93 | 2 | used in unit tests — `src/oidc.rs:512`, `src/github_jwt.rs:76` | tool |
| rsa (dev, :94) | :94 | 5 | used in unit tests — `src/oidc.rs:507`, `src/github_jwt.rs:75` | tool |
| **tempfile** (dev, :95) | :95 | 3 | **possibly-unused CANDIDATE** — hits are string fixtures `tempfile = "3"` / assertion in `src/dep_parser.rs:266,271` and a detector word list (`src/detectors/hallucinated_imports.rs:232`); no `tempfile::` | tool |
| tower (dev, :96) | :96 | 6 | used — `tests/full_backend.rs`, `tests/production_hardening.rs` | tool |
| http-body-util (dev, :97) | :97 | 6 | used in `#[cfg(test)]` — `src/api/auth.rs:559-563`, `src/api/setup.rs:1662-1667` | tool |

## Findings

### DP01 — dev-dependencies `rand` and `tempfile` have no code reference — MEDIUM
- **Category:** semantic (dependency reachability). **Severity:** medium. **Status:** CANDIDATE, no change. **Duplication:** n/a.
- **Affected:** `Cargo.toml:92`, `Cargo.toml:95`; evidence strings at `src/detectors/hallucinated_imports.rs:359,232`, `src/dep_parser.rs:266,271`, `src/retry.rs:40`.
- **Evidence:** `grep -rIw rand src tests build.rs` → 2 lines, neither a `use`/`rand::` call; `grep -rIw tempfile src tests build.rs` → 3 lines, all string literals.
- **Root cause:** detector fixtures mention crate names as test data; the grep in `DEAD_CODE_AUDIT.md:60` counted those as usage.
- **HARMFUL / INTENTIONAL:** HARMFUL if the entries are dead (extra dev dependency surface); the fixture strings themselves are INTENTIONAL detector data and must not be deleted.
- **Owning abstraction:** none.
- **Chosen fix:** run a real unused-dependency tool, then either remove the two entries or document why they are retained. **Risk:** removal only affects test compilation; do not remove on grep evidence alone.

### DP02 — every other dependency has at least one real source reference — INFO
- **Category:** semantic. **Severity:** info. **Status:** CANDIDATE, no change. **Duplication:** n/a.
- **Affected:** all rows above except DP01; see `Cargo.toml:16-97`.
- **Evidence:** per-crate grep counts in the table, cross-checked with `DEAD_CODE_AUDIT.md:60`.
- **Root cause:** n/a. **HARMFUL / INTENTIONAL:** n/a. **Owning abstraction:** none.
- **Chosen fix:** none in this pass. **Risk:** grep can miss macro-generated and feature-gated uses; a tool is required before any removal.

## Not checked

- No build, no feature matrix, no transitive-dependency or license audit (see `deny.toml` and `cargo deny` in CI), no frontend package check.
- `rand10` is an alias for `rand` 0.10 (`Cargo.toml:93`), so its low grep count is expected, not a candidate.
- Line numbers are at HEAD `7d19029` and will drift after the rustfmt baseline.
