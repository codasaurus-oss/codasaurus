# Code-Quality Baseline — `hardening/2026-11-29`

**Scope:** Rust backend only (`src/`, 144 `.rs` files, 47,875 lines reported by jscpd), plus `Cargo.toml`, `build.rs`, `tests/` for reachability and dependency checks. The React submodule, Markdown prose and generated `target/` output are out of scope.

**Snapshot:** branch `hardening/2026-11-29`, HEAD `7d19029`, clean working tree at the time of measurement. A separate session owns `cargo` and is applying a rustfmt baseline; no `cargo` or `npm` command was run in this pass, and no file under `src/` or `tests/` was edited. **Line numbers in this document are those of `7d19029` and may drift after the rustfmt commit.** Re-run the commands in `VALIDATION.md` against the new HEAD before implementing a finding.

**Authority:** repo `AGENTS.md` (read in full) and the nested instructions — there are none under `src/` or `tests/`; the only other `AGENTS.md` is inside `codasaurus-frontend/node_modules/recharts/` and is unrelated. Earlier pass docs under `docs/release-v1/` are treated as evidence, not as instructions, and `DEAD_CODE_AUDIT.md` is reconciled explicitly in `DEAD_CODE.md`.

## Method

1. **Exact/structural duplication:** `jscpd` 5.3.3 (`/opt/homebrew/bin/jscpd`), three runs over `src/`: plain, `--ignore-identifiers`, `--ignore-literals`. See `DUPLICATION_AUDIT.md` for commands, counts, clusters and triage.
2. **Semantic duplication:** manual reading of the authorization, state-transition, configuration, database, GitHub-publication and LLM/MCP paths. Tool output cannot find two business rules that agree by accident; every verdict names the implementations and their callers. See `SEMANTIC_REDUNDANCY.md`.
3. **Structural anti-patterns:** `ast-grep` 0.51.3 with 5 project-specific rules written under `docs/release-v1/code-quality/ast-grep-rules/`. `sg` is deprecated in this version; `ast-grep` was used. See `VALIDATION.md`.
4. **Dead code / dependencies:** static reconciliation of the existing `DEAD_CODE_AUDIT.md` at HEAD and a source-level grep of every `Cargo.toml` entry. No cargo-based dependency tool was installed or run. See `DEAD_CODE.md` and `DEPENDENCIES.md`.
5. **Architecture consistency:** comparison of observed patterns against the conventions in the brief and `AGENTS.md`. See `ARCHITECTURE_CONSISTENCY.md`.

## Classification rubric

| Field | Values | Meaning |
|---|---|---|
| Category | `exact` | near-identical text; jscpd plain run finds it |
| | `structural` | same shape, different identifiers/literals; found by `--ignore-*` runs or by reading |
| | `semantic` | same business rule implemented twice; no textual similarity required |
| Severity | `high` | a wrong authorization, state or security decision becomes possible when copies diverge |
| | `medium` | drift causes bugs or extra maintenance but each copy is currently correct |
| | `low` | cosmetic or test-only duplication |
| Duplication | `HARMFUL` | copies must stay in sync and no shared owner enforces it |
| | `INTENTIONAL` | the repetition is the domain (registries, DTO mirrors, phase-ordered lists) or is required for isolation |
| Status | `proposed` | evidence gathered, no code changed in this pass |
| | `look-alike` | investigated and deliberately not merged |
| | `confirmed existing` | already documented in an earlier audit |

An `owning abstraction` is accepted only if it removes a concept (one rule, one gate, one lookup) rather than adding a layer that hides several. "none" is a valid answer and is used where the repetition is intentional.

## What this baseline does not claim

- No code was compiled, linted, tested or formatted in this pass; no fix is proven by a test run here. Each recommendation names the test that must be run by the implementation session.
- jscpd measures textual similarity, not correctness. Every cluster was triaged by reading the implicated files before being called real duplication.
- Dependency findings are **CANDIDATES** only: grep cannot see macro-generated uses, feature-gated uses or build-script uses, and no `cargo machete`/`cargo shear` confirmation was performed.
- Frontend/API contract coverage is out of scope (see `FRONTEND_BACKEND_MATRIX.md` from earlier passes).
