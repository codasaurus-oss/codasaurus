# Engineering Backlog - Core Review Engine, Detectors & LLM (Agent 4)

Scope: `src/bot/review/`, `src/detectors/`, `src/llm/`, `src/parser.rs`, `src/dep_parser.rs`, `src/registry/`, `src/learning/`, `src/index/`, `src/graph/`, `src/context/`, `src/confidence.rs`, `src/gates.rs`.

Method: source-level read only. No code/tests changed, no cargo run. Confidence classes: **Confirmed** (direct code evidence), **Likely** (strong evidence, small runtime gap), **Needs-runtime-proof**.

## P0

### P0-1: Offline setup LLM probe can open an LLM connection
- **Defect:** `test_llm_connection` builds config via `LlmConfig::from_env()` and calls `check_connection()` with no offline-mode check. `from_env()` does not consult offline mode (`src/llm/config.rs:205-221` only resolves env vars). `check_connection()` posts to `/chat/completions` via `post_chat` (`src/llm/mod.rs:45-64`), and `post_chat` has no offline guard (`src/llm/client.rs:85-145`).
- **Evidence:** `src/api/setup.rs:964-971` (`test_llm_connection`); `src/llm/config.rs:205-221` (`from_env`); `src/llm/mod.rs:45-64` (`check_connection` -> `post_chat`); `src/llm/client.rs:85-145` (`post_chat` sends HTTP). Offline invariant: `AGENTS.md:91-93` "Offline mode must never open an LLM connection". Offline config block exists elsewhere: `src/llm/config.rs:119-135,235-244`.
- **Confidence:** Confirmed.
- **Reproduction:** With `CODASAURUS_OFFLINE=1` or DB `offline_mode` enabled, invoke setup LLM save/probe path that reaches `test_llm_connection("litellm")`; observe HTTP POST attempt to configured `base_url/chat/completions`. (Runtime proof needed in a safe env; code path is clear.)
- **Smallest correct fix:** Make `test_llm_connection` refuse when offline (use `offline_mode_from_env_and_db`/`from_db_or_env` or explicit offline check before `from_env`/`check_connection`), and/or make `check_connection`/`post_chat` enforce offline fail-closed defense-in-depth. Add a test covering setup probe under offline.

## P1

### P1-1: Registry failure causes silent "clean" in dependency-confusion detector
- **Defect:** `dependency_confusion` treats only `Ok(Some(true))` as a hit; `Ok(None)` and `Err` fall through to no finding. A registry outage/unknown response can silently report no dependency-confusion risk.
- **Evidence:** `src/detectors/dependency_confusion.rs:10-12,33-52` (`matches!(registry::check_package("npm", dep), Ok(Some(true)))`; no else branch). Registry returns `Ok(None)`/`Err` on transient/unknown failures: `src/registry/mod.rs:228-287`, especially `:258-286` caches `Ok(None)|Err` as `SoftFail` and returns original result.
- **Confidence:** Confirmed.
- **Reproduction:** Simulate `registry::check_package` returning `Ok(None)` or `Err` for a scoped npm package present publicly; run `detect_with_lookup`/`detect` and observe empty findings.
- **Smallest correct fix:** On `Ok(None)|Err`, emit an info/warning "could not verify" finding (like hallucinated-imports does at `src/detectors/hallucinated_imports.rs:67-89`), or propagate a detector error. Do not silently treat unknown as safe.

### P1-2: Registry failure causes silent "clean" in license-drift detector
- **Defect:** `license_drift` ignores `Ok(None)` and logs `Err` at debug only; no finding emitted. Outage/unknown metadata can silently miss copyleft licenses.
- **Evidence:** `src/detectors/license_drift.rs:69-98` (`Ok(None) => {}` and `Err => tracing::debug!`).
- **Confidence:** Confirmed.
- **Reproduction:** Make `registry::get_metadata` return `Ok(None)` or `Err` for a copyleft dependency; run detector; observe no findings/log-only.
- **Smallest correct fix:** Emit info finding on unknown metadata for dependencies that were checked, or surface error to caller/pipeline. Keep "clean" only for confirmed permissive/absent-copyleft metadata.

### P1-3: LLM review JSON is deserialized without semantic schema validation
- **Defect:** `review_diff` deserializes model content directly into `LlmReviewOutput` via serde; it does not validate enum domains, line/file invariants, verdict domain, or max-issues after parse. Provider-side `response_format` is requested (`src/llm/schema.rs:144-153`, `client.rs:52-59`), but client cannot assume provider enforcement.
- **Evidence:** `src/llm/mod.rs:104-111` (`serde_json::from_str(content)` into `LlmReviewOutput`, no post-validation). Schema models severity/category/confidence as `String` (`src/llm/schema.rs:15-33`), default confidence "medium" (`:41-43`). Verdict is `String` (`:10-13`).
- **Confidence:** Confirmed.
- **Reproduction:** Feed a mocked LLM response with invalid severity `"catastrophic"`, unknown category, verdict `"YOLO"`, 200 issues, negative line; observe deserialization succeeds and data flows downstream.
- **Smallest correct fix:** Add explicit post-deserialize validation (allowed verdict/severity/category/confidence, issue cap, line >=0, file non-empty, rationale/suggestion bounds) and reject/sanitize invalid issues before returning. Add tests for malformed/overlong model output.

### P1-4: Pipeline inline dedup collapses distinct findings by (file, detector)
- **Defect:** Review pipeline posts at most one inline comment per `(file, detector)` pair, independent of line/message/fingerprint. Distinct defects in same file from same detector may be silently suppressed from inline comments.
- **Evidence:** `src/bot/review/pipeline.rs:845-848` (`seen_detectors` key `(f.file.clone(), f.detector.clone())`; `continue` on duplicate). Finding identity is finer-grained: fingerprint includes detector+file+line+message (`src/detectors/mod.rs:174-181`).
- **Confidence:** Confirmed (behavioral); impact severity depends on product intent.
- **Reproduction:** Create two blocking secrets in same file at different lines with same detector; observe only first inline comment posted.
- **Smallest correct fix:** Dedup by finding fingerprint or `(file, detector, line, message hash)` for inline comments, while keeping volume caps. If intentional, document as policy and add test proving the chosen contract.

## P2

### P2-1: LLM transport lacks defense-in-depth offline guard
- **Defect:** `post_chat`/`chat_text`/`review_diff` perform HTTP inference without checking offline mode; they rely on callers obtaining config via `from_db_or_env`.
- **Evidence:** `src/llm/client.rs:85-145,169-194` no offline check; `src/llm/mod.rs:65-112` no offline check. Only config acquisition checks offline: `src/llm/config.rs:119-135,235-244`. Embed path has env-only guard: `src/index/embed.rs:27-30`.
- **Confidence:** Likely (defense-in-depth gap; current main callers use `from_db_or_env`).
- **Reproduction:** Construct or obtain `LlmConfig` via `from_env()` in offline mode and call `review_diff`/`check_connection`.
- **Smallest correct fix:** Add a shared offline assertion in transport (`post_chat`/embedding POST) or require config to carry an offline-checked provenance flag; keep acquisition check as primary.

### P2-2: `index/embed.rs` offline check is env-only
- **Defect:** Embedding endpoint checks `offline_mode_from_env_and_db(None)` (env-only when pool None). DB-only offline would be missed if this check were the only gate. Today config acquisition usually blocks earlier, but the guard is weaker than `from_db_or_env`.
- **Evidence:** `src/index/embed.rs:27-29`; `src/llm/config.rs:121-123` returns env-only when pool is None.
- **Confidence:** Likely.
- **Reproduction:** Enable offline in DB only, no env var; obtain config through an env-only path and call `embed_texts`; observe env-only check passes.
- **Smallest correct fix:** Accept optional pool/offline flag, or check both env and a passed-in resolved offline state; ensure callers pass DB-aware offline state.

### P2-3: Budget is not enforced locally before LLM call
- **Defect:** Local code parses/stores daily budget but does not block `post_chat` when budget is exhausted. A single PR can exceed budget depending on LiteLLM behavior/config.
- **Evidence:** `src/llm/budget.rs:1-38` says "Enforcement lives in LiteLLM" and only parses/resolves budget. `src/llm/client.rs:85-145` sends request without budget check. `src/llm/cost.rs:110-121` is estimate only.
- **Confidence:** Confirmed as local behavior; runtime enforcement depends on LiteLLM deployment.
- **Reproduction:** Set small daily budget, run multiple large review_diff calls; observe local process still issues requests (LiteLLM may or may not reject).
- **Smallest correct fix:** If product requires local fail-closed, track spend pre-call and short-circuit with explicit "budget exhausted" error; otherwise document dependency on LiteLLM virtual-key budget and add observability.

### P2-4: Truncation limit is bytes in diff assembly, chars elsewhere
- **Defect:** `review/llm.rs` breaks diff assembly on `diff.len() > max_diff_chars` (bytes) while LLM-side truncation uses char counts. This is inconsistent; byte-based check is UTF-8-safe here because whole patches are appended, but limits differ semantically.
- **Evidence:** `src/bot/review/llm.rs:48-59` (`if diff.len() > max_diff_chars { break; }`). Char-based truncation: `src/llm/mod.rs:71-72`, `src/llm/prompts.rs:8-14`.
- **Confidence:** Likely (low impact, correctness/consistency).
- **Reproduction:** Construct patches with multibyte chars near limit; observe byte-based cutoff differs from configured char budget.
- **Smallest correct fix:** Use char count or a consistent byte/char budget policy in both places; document unit.

### P2-5: Finding identity can collapse distinct defects
- **Defect:** Fingerprint is SHA256 of detector+file+line+message only. Same detector/file/line/message at different semantic sites cannot exist, but different defects with identical message on same line collapse; conversely line shifts create new fingerprints. Also short fingerprints used in UI/posted dedup (`markdown.rs:58` per explorer) increase collision surface theoretically (12 hex chars).
- **Evidence:** `src/detectors/mod.rs:174-181` fingerprint inputs; `src/bot/review/persist.rs:82` namespaces by review id; `src/bot/markdown.rs:58` `short_fp` (from explorer map).
- **Confidence:** Likely (design tradeoff).
- **Reproduction:** Emit two findings same detector/file/line/message - same fingerprint. Use short_fp collision scenario (theoretical).
- **Smallest correct fix:** Include column/rule_id/evidence hash where available, or document stability contract. Keep short_fp only for display, never as authoritative key.

## Needs Runtime Proof

- **LLM provider `response_format` enforcement:** Schema requests strict JSON (`src/llm/schema.rs:144-153`), but actual enforcement depends on LiteLLM/provider behavior. Prove by sending invalid-shape responses through a mocked gateway/provider.
- **Gate blocking end-to-end:** `evaluate_gate` is unit-tested, but full PR pipeline blocking/publishing behavior under failing gate needs integration/runtime proof (`src/bot/review/pipeline.rs:712-720`, `:1192-1207`).
- **Offline/egress in deployed LiteLLM topology:** Gateway management calls (`src/llm/gateway.rs`) use master key and HTTP; confirm they are not considered "LLM connection" in product terms and are appropriately gated in offline deployments.
