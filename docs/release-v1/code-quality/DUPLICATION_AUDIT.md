# Duplication Audit — exact and structural (jscpd 5.3.3)

**Tool:** `jscpd 5.3.3` at `/opt/homebrew/bin/jscpd`. Run from `/Users/lohit/Developer/codasaurus` on HEAD `7d19029` over `src/` only; `target/`, `node_modules/`, `.git/` excluded by path scoping.

```bash
jscpd --format rust --reporters console --min-lines 10 --min-tokens 70 src
jscpd --format rust --reporters console --min-lines 10 --min-tokens 70 --ignore-identifiers src
jscpd --format rust --reporters console --min-lines 10 --min-tokens 70 --ignore-literals src
```

| Run | Clones | Duplicated lines | Share | Tokens |
|---|---:|---:|---:|---:|
| plain | 10 | 132 | 0.28% | 845 |
| `--ignore-identifiers` | 54 | 937 | 1.96% | 6,409 |
| `--ignore-literals` | 61 | 1,266 | 2.64% | 5,681 |

Corpus: 144 files / 47,875 lines. The large jump in the `--ignore-*` runs is expected: normalising identifiers and literals makes repeated *shapes* (DTO mirrors, registries, test scaffolding) collide. The plain run is the only one that measures copied text; the other two are inputs to triage, not evidence of duplication on their own.

## Top clusters and triage

### J01 — three copies of the bounded HTTP response guard — HIGH
- **Category:** structural. **Severity:** high. **Duplication:** HARMFUL. **Status:** proposed.
- **Affected:** `src/index/embed.rs:82-101` (`bounded_response_bytes` at :82, `bounded_response_text` at :96); `src/llm/client.rs:147-166` (:147, :161); `src/llm/gateway.rs:761-783` (:761, :778).
- **Evidence:** jscpd plain: `index/embed.rs [91:67 - 101:2] (11 lines, 74 tokens)` ↔ `llm/client.rs [156:52 - 166:2]` ↔ `llm/gateway.rs [773:64 - 783:2]`. Manual check: all three define the same byte-limit response reader and use it with a 16 KiB error-text cap (`src/index/embed.rs:45,51`; `src/llm/client.rs:139,143`; `src/llm/gateway.rs:208,214`).
- **Root cause:** copy-paste of an SSRF-adjacent guard at each new HTTP integration point, with three different limits (`MAX_EMBEDDING_RESPONSE_BYTES`, `MAX_CHAT_RESPONSE_BYTES`, `MAX_GATEWAY_RESPONSE_BYTES`) and separate error strings.
- **Why harmful:** the guard is a security boundary (unbounded response bodies). A fix to one copy does not reach the other two.
- **Owning abstraction:** `src/util.rs` — already "Shared helpers used across the bot and API" (`src/util.rs:1`). One `pub(crate) async fn bounded_body(response: reqwest::Response, limit: usize, label: &'static str)`; callers keep their own limit constants.
- **Chosen fix:** move the guard once into `util.rs`; keep the three constants at their call sites so behaviour is unchanged. **Risk:** low — messages must remain parameterised; if any copy differs in error semantics, that difference must be preserved deliberately.
- **Not done:** no compile/test in this pass.

### J02 — GitHub repo JSON → `RepoCreate` mapping — MEDIUM
- **Category:** exact. **Severity:** medium. **Duplication:** HARMFUL. **Status:** proposed.
- **Affected:** `src/api/repos.rs:182-192`, `src/bot/mod.rs:985-996`.
- **Evidence:** jscpd plain: `api/repos.rs [182:42 - 192:29] (11 lines, 83 tokens)`. Verified by reading both blocks: identical `full_name.split_once('/')`, `RepoCreate { github_id, full_name, owner, name, default_branch, installation_id, private }`.
- **Root cause:** the same GitHub webhook payload is mapped in the dashboard sync path and in the bot installation path.
- **Why harmful:** a new `RepoCreate` field or a changed `github_id` rule has two edit sites; they already differ: `api/repos.rs:181` filters `github_id > 0`, `bot/mod.rs:988` does not. That is a real behaviour difference, not a formatting accident.
- **Owning abstraction:** `src/db/models.rs::RepoCreate` — one `from_github_json` constructor with the `> 0` filter applied consistently, or with an explicit parameter if the bot intentionally accepts zero.
- **Chosen fix:** single constructor; document and test whether zero/negative GitHub ids are legal. **Risk:** medium — unifying the filter changes bot-side data acceptance; decide explicitly before merging.
- **Not done:** no compile/test in this pass.

### J03 — axum mock-GitHub fallback in tests — MEDIUM (test-only)
- **Category:** exact. **Severity:** low. **Duplication:** HARMFUL-lite. **Status:** proposed.
- **Affected:** `src/bot/review/github.rs:657-670`, `src/bot/review/pipeline.rs:1927-1940`, `src/bot/github_extra.rs:551`.
- **Evidence:** jscpd plain cluster at `bot/review/github.rs:657-670` ↔ `bot/review/pipeline.rs:1927-1940`; the same fallback also appears at `bot/github_extra.rs:551`. `tests/common/mod.rs` only provides `database_url`, so there is no shared test helper.
- **Root cause:** each local-stub regression test starts its own axum fallback.
- **Owning abstraction:** the `cfg(test)` base-URL seam at `src/bot/review/github.rs:15-20` (`set_github_api_base_for_tests`). One `#[cfg(test)]` mock module next to it.
- **Chosen fix:** extract the mock, keep per-test assertions local. **Risk:** test-only; a shared mock must not hide which path a test exercises.
- **Not done:** no compile/test in this pass.

### J04 — duplicated installation assertions — MEDIUM (test-only)
- **Category:** exact. **Severity:** low. **Duplication:** HARMFUL-lite. **Status:** proposed.
- **Affected:** `src/api/github.rs:814-832` and `src/api/github.rs:875-893`.
- **Evidence:** jscpd plain cluster `api/github.rs:814-832` ↔ `:875-893`, 19 lines / 102 tokens. Both assert installation-created and claim-consumed state.
- **Root cause:** two callback tests grown by copy rather than parameterised.
- **Owning abstraction:** existing `status_of`/`callback_body` helpers in the same `#[cfg(test)]` module.
- **Chosen fix:** one assertion helper taking the expected status. **Risk:** test-only, low.

### J05 — repeated installation-token → comment → error-log block — MEDIUM
- **Category:** structural. **Severity:** medium. **Duplication:** HARMFUL. **Status:** proposed.
- **Affected:** `src/bot/commands.rs:328-341`, `:370-383`, `:409-421`; 16 `get_installation_token(&ctx.cfg…` sites in that file.
- **Evidence:** jscpd `--ignore-identifiers` clusters at those three ranges; `spawn_simple_comment` (`src/bot/commands.rs:327`) already encodes the shape, and `post_issue_comment_kind` (`src/bot/commands.rs:283`) is the nearby publication helper.
- **Root cause:** each slash command resolves a token, posts and logs independently.
- **Owning abstraction:** `post_issue_comment_kind` at `src/bot/commands.rs:283`, extended with a `kind` parameter instead of a parallel function.
- **Chosen fix:** route the three blocks through that helper. **Risk:** low-medium — command-specific log text must survive; check the callers before removing it.

### J06 — repeated provider probe shape — MEDIUM
- **Category:** structural. **Severity:** medium. **Duplication:** HARMFUL. **Status:** proposed.
- **Affected:** `src/api/settings.rs:553-567`, `:619-635`, `:705-719`, `:749-764`.
- **Evidence:** jscpd `--ignore-identifiers` clusters: `http_client(10)` → send → `!status().is_success()` → `ApiError::bad_request(format!("… (HTTP {})", resp.status()))`.
- **Root cause:** four provider-connection probes copied from one another.
- **Owning abstraction:** `http_client` in the same module plus `ApiError::upstream` (`src/api/errors.rs:59-62`), which deliberately hides upstream text from clients.
- **Chosen fix:** local `probe(resp, provider)` that maps failure through `ApiError::upstream`. **Risk:** medium — the current `bad_request` messages echo the HTTP status to the dashboard; changing them changes the API error contract. This must be decided, not silently changed.

### J07 — repeated abort-heartbeat / mark_failed / sleep block — LOW
- **Category:** structural. **Severity:** low. **Duplication:** HARMFUL-lite. **Status:** proposed.
- **Affected:** `src/bot/worker.rs:275-291` and `:292-311`.
- **Evidence:** jscpd `--ignore-identifiers` cluster; the two blocks differ only in message text and delay.
- **Root cause:** two failure branches in `process_claimed_job` written by duplication.
- **Owning abstraction:** a local async helper inside `src/bot/worker.rs`.
- **Chosen fix:** extract the helper. **Risk:** low — preserve both messages and delays.

### J08 — look-alikes, deliberately not merged — INTENTIONAL
- **Category:** structural (tool false positives). **Severity:** none. **Duplication:** INTENTIONAL. **Status:** look-alike.
- **Affected / evidence:** jscpd `--ignore-identifiers` reports shifted self-overlaps: `api/openapi.rs [32:9 - 92:36] (61 lines, 669 tokens)` vs `[33:9 - 93:36]`; `config.rs [8:5 - 36:42]` vs `[11:5 - 39:34]`. Similar shapes occur in `db/macros.rs:4-69`, `metrics.rs:52-138`, `db/models.rs:78-113` (`Finding` vs `FindingCreate` field mirror), `api/learning.rs:65-104`, `detectors/style.rs:194-260`.
- **Root cause:** the repetition *is* the domain: one `paths(...)` entry per endpoint, one struct field per config key, one macro arm per DB dialect, one DTO field per model field.
- **Owning abstraction:** none — merging would hide distinct concepts behind a generator.
- **Chosen fix:** none. **Risk:** none.

## Not checked

- `tests/`, `build.rs`, the frontend submodule and non-Rust formats were out of scope for jscpd; test-only clusters above were picked up from `src/` `#[cfg(test)]` modules only.
- jscpd's token-level windowing can miss cross-file semantic duplication; that is covered in `SEMANTIC_REDUNDANCY.md`.
- No fix in this file has been compiled or tested; none was applied in this documentation pass.
