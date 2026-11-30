# Severity canonicalization plan (design only)

Scope: every comparison, mapping, count, threshold, parse and display site involving
`"blocking" | "warning" | "info"` (Tier-1 vocabulary) and `"critical" | "warning" | "info"`
(LLM vocabulary) in `src/` and `tests/`. Evidence is the checked-out tree at HEAD `8f26a60`,
branch `hardening/2026-11-29`. No source was changed by this design pass.

## Verdict up front

**Do not do the full `Severity`-enum migration now.** Do three targeted fixes instead
(Section 8). The enum design is specified below in full in case the decision is overridden.
Reason: 250 literal occurrences in `src/` (9 in `tests/`), no live defect proven to be caused
by the string typing itself, a DB `CHECK` that already limits persisted values to three, and a
frozen wire format. The real risks are concentrated in three SQL `ORDER BY` lines and one
vocabulary bridge (`provenance.rs`), which can be fixed and tested without touching every
constructor.

---

## 1. Complete site inventory

Every site below has a stable ID (`S01`…`S54`) reused in Sections 2 and 6. Quotes are exact or
trimmed to the operative expression. Pure constructors (`severity: "warning"` in detector
fixtures) are excluded except where they assert a tier; the full literal list was collected
first (259 matches: 250 `src/`, 9 `tests/`) and filtered to behaviour sites.

### Class (a) — ORDERING (direction stated explicitly)

| ID | Site | Quote | Direction / meaning |
| --- | --- | --- | --- |
| S01 | `src/bot/review/findings.rs:72-80` | `.max_by_key(\|s\| match *s { "blocking" => 3, "warning" => 2, _ => 1 })` | **HIGH = more severe wins**; picks representative severity for merged CVE finding. |
| S02 | `src/bot/quality.rs:25-30,50-55` | `let sev = match f.severity { "blocking" => 0, "warning" => 10, _ => 20 }; ... sev + detector` | **LOW = higher priority, ascending**; `retain` keeps the first N. |
| S03 | `src/bot/review/llm.rs:279-284` | `ordered.sort_by_key(... "blocking" => 0, "warning" => 1, _ => 2); ... .take(40)` | **LOW = first in LLM prompt**; a flip keeps `info` and drops `blocking`. |
| S04 | `src/bot/review/pipeline.rs:849-854` | `prioritized.sort_by_key(... "blocking" => 0, "warning" => 1, _ => 2)` | **LOW = first inline comment**; `max_inline_comments` truncates at `:866`. |
| S05 | `src/bot/markdown.rs:289-303` | `let rank = \|s\| match s { "blocking" => 0, "warning" => 1, _ => 2 }; bucket.sort_by(...)` | **LOW = first** in resolved/still-open/newly-found progress buckets. |
| S06 | `src/bot/markdown.rs:509-520` | `.then(rank(&a.severity).cmp(&rank(&b.severity)))` with same rank closure at `:509-513` | **LOW = first** in overview Findings table (after status flag). |
| S07 | `src/bot/markdown.rs:569-574` | `ordered.sort_by_key(\|f\| match f.severity { "blocking" => 0, "warning" => 1, _ => 2 })` | **LOW = first** in checklist / agent-fix prompt. |
| S08 | `src/db/reviews.rs:357` | `ORDER BY severity, file_path` | **SQL ASC on text**: `blocking` < `info` < `warning` (lexical), i.e. info before warning. |
| S09 | `src/db/reviews.rs:372` | `ORDER BY severity, file_path` | Same lexical ASC as S08. |
| S10 | `src/db/reviews.rs:398` | `ORDER BY f.severity, f.file_path` | Same lexical ASC; feeds `.take(25)` at `pipeline.rs:1502-1506`. |

### Class (b) — EXTERNAL MAPPING (exact target named)

| ID | Site | Quote | Target |
| --- | --- | --- | --- |
| S11 | `src/detectors/sarif.rs:53-59,98` | `"blocking" => "error", "warning" => "warning", _ => "note"` | SARIF `level`: `error\|warning\|note` (emitted at `:98`). |
| S12 | `src/bot/github_extra.rs:138-144,160` | `"blocking" => "failure", "warning" => "warning", _ => "notice"` | GitHub Checks `annotation_level`: `failure\|warning\|notice` (emitted at `:160`). |
| S13 | `src/detectors/vulnerabilities.rs:47-51,107-108` | `"CRITICAL" \| "HIGH" => "warning", _ => "info"`; unreachable ⇒ `"info"` | OSV advisory severity → Tier-1 label (unversioned import check). |
| S14 | `src/detectors/dependency_vulns.rs:70-72` | `"CRITICAL" \| "HIGH" => "blocking", _ => "warning"` | OSV advisory severity → Tier-1 label (version-aware detector). |
| S15 | `src/llm/schema.rs:66-70`, `src/llm/prompts.rs:140` | `"enum": ["critical", "warning", "info"]`; `- critical: exploitable or clearly break-production` | Third-party LLM output contract; `critical` is the gateway's merge-blocking label. |
| S16 | `src/bot/provenance.rs:141-147` | `// Normalize Tier-1 "blocking" into the LLM "critical" label for display.` / `out.severity = "critical".into();` | Tier-1 → LLM label for display only; consumed by S26–S28. |

### Class (c) — FILTER / THRESHOLD PREDICATE

| ID | Site | Quote | Predicate |
| --- | --- | --- | --- |
| S17 | `src/bot/review/findings.rs:4-19` | `rank(sev) >= rank(min)` (3/2/1, unknown ⇒ 1 + `tracing::warn!`) | Floor filter; high = severe. Caller `pipeline.rs:672`. |
| S18 | `src/confidence.rs:44` | `let floor = if f.severity == "blocking" { 3 } else { 2 };` | Confidence floor for grounding. |
| S19 | `src/bot/concern.rs:13-19` | `if severity == "blocking" { return true; } severity == "warning" && concern == "security"` | Hard Tier-1 predicate. |
| S20 | `src/bot/concern.rs:46-56` | `\|\| f.severity == "info"` in `soft_only` | Soft-only (⇒ Low confidence) predicate. |
| S21 | `src/detectors/mod.rs:214` | `iter().any(\|f\| f.severity == "blocking")` | `has_blocking()`. |
| S22 | `src/bot/commands.rs:1147-1152` | `matches!(detector, ...) \|\| f.severity == "blocking"` | Security-command row filter. |
| S23 | `src/bot/readiness.rs:151-156` | `f.severity == "warning"` ∧ reachable ⇒ "reachable critical" blocker | Vulnerability readiness blocker. |
| S24 | `src/bot/strictness.rs:44-58` | `if pack.min_severity == "info" { ... = "warning" }`, `== "blocking"` | Policy-floor presets (value predicate, not a numeric rank). |
| S26 | `src/bot/provenance.rs:108` | `if issue.line == 0 && sev != "info" { return None; }` | Requires line citation for anything above info. |
| S27 | `src/bot/provenance.rs:129` | `if !any_hit && (issue.line == 0 \|\| sev == "critical")` | Token-overlap requirement, stricter for `critical`. |
| S28 | `src/bot/provenance.rs:142` | `if (sev == "critical" \|\| sev == "blocking") && conf < 3` | Downgrade to `warning` unless high confidence. |
| S29 | `src/bot/review/pipeline.rs:857` | `if f.severity == "blocking" { has_blocking = true; }` | Drives REQUEST_CHANGES posture. |
| S30 | `tests/detectors_integration.rs:517-519` | `severity == "blocking" \|\| == "warning" \|\| == "info"` | Test: all emitted tiers are in the closed vocabulary. |

### Class (d) — COUNT / GROUP (metric)

| ID | Site | Quote | Metric |
| --- | --- | --- | --- |
| S31 | `src/gates.rs:94-99` | `*counts.entry(f.severity).or_insert(0) += 1` | Tier counts for gates. |
| S32 | `src/gates.rs:107-118` | `HighIssues => counts.get("blocking")`, `MediumIssues => counts.get("warning")` | Gate metric lookup; aliases documented at `:40-43`. |
| S33 | `src/detectors/mod.rs:217-223` | `count_by_severity()` → `HashMap<&'static str, usize>` | Tier counts used by overview/checks. |
| S34 | `src/bot/markdown.rs:408-413` | `counts.get("blocking"/"warning"/"info")` | Status badge strip + `ready` (`:413`). |
| S35 | `src/bot/markdown.rs:735-740` | `counts.get("blocking"/"warning")`, `warning <= max_warnings` | Checks message gate. |
| S36 | `src/api/reviews.rs:110-118,134` | `by_severity.entry(f.severity.clone()) += 1` → JSON `by_severity` | API group-by (wire key must stay the lowercase string). |
| S37 | `src/bot/policy.rs:208-242` | `.filter(\|f\| f.severity == "blocking").count()` / `"warning"` vs `max_*` | Count caps; violation emits a synthetic blocking finding. |
| S38 | `src/bot/quality.rs:57-73` | per-tier counters vs `budget.max_blocking/max_warning/max_info` | Signal-budget retention. |
| S39 | `src/bot/readiness.rs:108-113` | `filter(\|f\| f.severity != "info").count() <= 2` | "Open findings" readiness signal. |
| S40 | `src/bot/github_extra.rs:180-190` | three `.count()`s ⇒ `action_required\|neutral\|success` | Check-run conclusion. |
| S41 | `tests/detectors_integration.rs:451` | `by_severity.contains_key("blocking") \|\| ...("warning")` | Test: detector suite produces a tier. |

### Class (e) — PERSISTENCE / parse of stored or incoming string

| ID | Site | Quote | Boundary |
| --- | --- | --- | --- |
| S42 | `src/bot/review/findings.rs:90-94` | `match max_sev { "blocking" => "blocking", "warning" => "warning", _ => "info" }` | Canonicalizes internal representative into a storable Tier-1 string. |
| S43 | `src/bot/policy.rs:65-68` | `if matches!(*v, "blocking" \| "warning" \| "info") { pack.min_severity = ... }` | Stored setting; **invalid value is ignored**, not defaulted. |
| S44 | `src/bot/policy.rs:107-110` | `if matches!(s.as_str(), "blocking" \| "warning" \| "info") { pack.min_severity = s }` | Policy JSON; invalid value ignored. |
| S45 | `src/bot/review/pipeline.rs:174` | `min_severity: policy_pack.min_severity.clone()` | String copied into `BotPolicy` (internal wire). |
| S46 | `src/bot/review/effective_policy.rs:170` | `"severity_floor": self.pack.min_severity` | JSON API output field (name/value unchanged). |
| S47 | `src/bot/review/persist.rs:98` | `severity: f.severity.to_string()` | `Finding` → `FindingCreate` → DB. |
| S48 | `src/db/reviews.rs:449,464` | `severities.push(f.severity.clone())`; `INSERT INTO findings (... severity ...)` | Batch insert; `$8::text[]`. |
| S49 | `migrations/0001_initial_schema.sql:67` | `severity TEXT NOT NULL CHECK (severity IN ('blocking', 'warning', 'info'))` | Stored vocabulary — `critical` is **not persistable**. (Index at `:80`.) |
| S50 | `src/learning/store.rs:515-525` | `"blocking" => "warning", "warning" => "info", other => other`; `== "info" ⇒ "warning"` | Learned `downgrade`/`always_warn` rule applied to stored severity. Earlier audit cited `src/api/learning/store.rs:517`; actual path is `src/learning/store.rs:517`. |
| S25 | `src/bot/provenance.rs:107` | `let sev = issue.severity.to_ascii_lowercase();` | Incoming LLM string parse (feeder for S26–S28). |

### Class (f) — DISPLAY formatting

| ID | Site | Quote | Output |
| --- | --- | --- | --- |
| S51 | `src/bot/markdown.rs:45-50` | `"blocking" => "**Needs fix**", "warning" => "**Note**", _ => "**FYI**"` | Inline-comment badge. |
| S52 | `src/bot/markdown.rs:533-539` | `row.severity` written into markdown table cells | Raw tier label shown to users. |
| S53 | `src/bot/commands.rs:1170-1175` | `"\| `{}` \| ..."` with `f.severity` | Security-command table cell. |
| S54 | `src/bot/review/llm.rs:128-140` | `issue.severity` interpolated into LLM-review comment text | Raw LLM label (`critical` included). |

**False positives checked and excluded:** `src/bot/markdown.rs:878` (`"critical"` is a Mermaid
reserved word), `src/config.rs:199` (pre-merge *mode* default `"warning"`), `src/config.rs:430`
(pushback hint text), `src/telemetry.rs:59` (log filter), `src/registry/mod.rs:726-733` (OSV
`severity` as `HIGH`/`UNKNOWN`), `src/detectors/graph.rs:214` (test assertion only — recorded as
a test site rather than a production comparison). AGENTS.md says there is no top-level
`migrations/` directory, but `migrations/0001_initial_schema.sql` exists and is the authoritative
schema; S49 comes from there, not from `src/db/migrations.rs` (which embeds the migrator only).

**Audit claims not found as stated:** the "five rank functions" set in
`docs/release-v1/code-quality/ARCHITECTURE_CONSISTENCY.md:60` and `SEMANTIC_REDUNDANCY.md:239`
does not exist. Two of its five (`github_extra.rs:136-141`, `gates.rs:111-118`) are S12 (an
external label map with no direction) and S32 (a count lookup); the real ordering sites are
S01–S10. `INDEPENDENT_REVIEW.md:212-213` already reached this conclusion independently.

**Class counts:** (a) ORDERING **10**, (b) EXTERNAL MAPPING **6**, (c) FILTER/THRESHOLD **13**,
(d) COUNT/GROUP **11**, (e) PERSISTENCE/parse **10**, (f) DISPLAY **4**. Total **54** behaviour
sites. (S25 is counted in (e), S16 in (b); IDs are numbered by discovery, not grouped.)

---

## 2. Semantic classes — definitions and direction contract

- **(a) ORDERING.** `ascending` means the sort key increases left-to-right and the smallest key
  is emitted/consumed first. All Rust list sorts here are ascending with `blocking = 0`,
  `warning = 1`, `info/unknown = 2`, i.e. **low key = high priority**. S01 is the sole
  *descending* family: it takes a maximum with `blocking = 3`, `warning = 2`, `info/unknown = 1`.
  The three SQL sites are lexical ASC (`blocking`, `info`, `warning`) with no explicit priority
  mapping. These three directions must never be collapsed into one `rank()` without naming which
  family is in use.
- **(b) EXTERNAL MAPPING.** Exact targets: SARIF `error/warning/note` (S11); GitHub Checks
  `failure/warning/notice` (S12); OSV `CRITICAL|HIGH` → Tier-1 `warning` at S13 and `blocking`
  at S14; LLM JSON schema `critical/warning/info` (S15) with Tier-1 `blocking` → `critical` for
  display at S16. There is no ordering in this class.
- **(c) FILTER/THRESHOLD.** A boolean over one or two severities. The only numeric floor is
  S17 (`rank >= floor`, high = severe). S24 compares a *configured floor value*, not a finding.
- **(d) COUNT/GROUP.** Tallies per tier; keys are lowercase strings where they cross a JSON,
  config or DB boundary (S36, S45–S48).
- **(e) PERSISTENCE/parse.** Stored or incoming strings. S43/S44 have **strict** semantics
  (unrecognised ⇒ ignore the setting); S17 and S25 have **lenient** semantics (unrecognised ⇒
  `Info` / lowest tier, with a warning at S17). These must stay distinct.
- **(f) DISPLAY.** User-visible labels derived from severity; no decisions taken here.

---

## 3. Inconsistencies — bug vs deliberate difference

**I1 — `critical` alias: accepted where it is not produced, and not accepted where it is
produced. Latent trap; no live bug proven.** Tier-1 vocabulary is closed at
`src/detectors/mod.rs:128` (`/// Severity: "blocking", "warning", "info"`) and enforced by
`migrations/0001_initial_schema.sql:67` (`CHECK (severity IN ('blocking','warning','info'))`).
LLM vocabulary is different: `src/llm/schema.rs:68` declares `"enum": ["critical", "warning",
"info"]`, and `src/bot/provenance.rs:141-147` rewrites Tier-1 `blocking` into `critical`
(`out.severity = "critical".into();`). `critical` is *accepted* by
`provenance.rs:142` (`(sev == "critical" || sev == "blocking") && conf < 3`) and
`provenance.rs:129` (`sev == "critical"` forces token overlap), but *not accepted* by
`findings.rs:5-17` (unknown ⇒ rank 1 = lowest, with a warning), `policy.rs:66,108` (three-value
whitelist), `gates.rs:113-117` (no `counts.get("critical")` key), or the DB `CHECK`. Today no
path copies an LLM severity into a Tier-1 `Finding`: the only LLM→Finding construction is
`src/bot/review/llm.rs:183-185` (`severity: "info"`), and `LlmIssue` literals exist only in
`schema.rs:16` and tests. So gates cannot currently be fooled. If a future path promoted an LLM
issue directly, `gates.rs:113` would count zero blockers and the merge gate would pass:
**that is the bug this alias makes possible**, not one observable today.

**I2 — SQL ordering disagrees with every Rust ordering. Probable bug; confirm with product
before changing.** `src/db/reviews.rs:398` `ORDER BY f.severity, f.file_path` sorts lexically
(`blocking`, `info`, `warning`); its consumer at `src/bot/review/pipeline.rs:1502-1506` takes
the first 25 as prior-review context for the LLM. The parallel live path says
`src/bot/review/llm.rs:277` `// Prefer blocking findings first; cap volume for token cost.`
and sorts `blocking`, `warning`, `info` at `:279-284`. Same intent ("top N findings in LLM
context"), opposite order for `warning` vs `info`. S08/S09 feed API/SARIF consumers; changing
them changes API response order, so they are a separate decision from S10.

**I3 — OSV severity maps two ways. Deliberate.** `src/detectors/vulnerabilities.rs:107`
`"CRITICAL" | "HIGH" => "warning"` versus `src/detectors/dependency_vulns.rs:71`
`"CRITICAL" | "HIGH" => "blocking"`. The header at `dependency_vulns.rs:1-6` states the
distinction explicitly (unversioned, reachability-gated import check vs version-aware manifest
check). Do not unify.

**I4 — gate metric aliases. Deliberate.** `src/gates.rs:40-43` documents `HighIssues` as an
alias of `BlockerIssues` and `MediumIssues` of `WarningIssues` for backward-compatible config;
`:114,116` implement it. Not a bug.

**I5 — unknown-value handling is consistent, not divergent.** `findings.rs:10-16` warns and
treats unknown as lowest tier; the `_` arms of S02, S03, S04, S05, S06, S07, S11, S12 all place
unknown in the lowest-priority/least-severe bucket. The exception is S43/S44, where unknown is
*ignored* rather than downgraded — that is deliberate config validation and must be preserved.

**I6 — priority inversion inside S02 (pre-existing, not cross-site).**
`src/bot/quality.rs:45` adds `sev + detector`: a `warning` from `secrets` (10+0 = 10) can sort
ahead of a `blocking` from an unregistered detector (0+11 = 11). A naive substitution of an
enum's "high = severe" rank here would invert the whole budget, so this row is a red flag in
Section 6 even though behaviour is preserved.

---

## 4. Proposed type (if the decision to migrate is overridden)

A single small enum in `src/bot/review/findings.rs` (or `src/detectors/mod.rs` if all modules
need it), with **inherent methods only — no trait abstraction**:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity { Blocking, Warning, Info }   // Ord = display priority: Blocking first
impl Severity {
    pub fn parse(raw: &str) -> Self;          // blocking|warning|info; unknown ⇒ Info + warn
    pub fn try_parse(raw: &str) -> Option<Self>; // strict: unknown ⇒ None (S43/S44)
    pub fn parse_llm(raw: &str) -> Self;      // lowercase; critical|blocking ⇒ Blocking
    pub fn severity_rank(self) -> u8;         // Blocking 3, Warning 2, Info 1 (high = severe)
    pub fn as_str(self) -> &'static str;      // "blocking"|"warning"|"info" — wire/DB exact
    pub fn to_llm_label(self) -> &'static str;// Blocking ⇒ "critical" (display only)
}
```

- **Variants:** exactly three. `critical` is **not** a fourth variant. It is the LLM gateway's
  label for the same merge-blocking concept (`schema.rs:69`: "critical = merge-blocking
  production risk"), is only ever produced inside `LlmIssue.severity` (`provenance.rs:146`),
  and a fourth variant would make a value representable that the DB `CHECK` (S49) rejects and
  every Tier-1 producer would have to avoid. Translate at the boundary with
  `parse_llm`/`to_llm_label`; keep `LlmIssue.severity: String` unchanged.
- **Ordering:** derived `Ord` follows declaration order `Blocking < Warning < Info`, i.e. *first
  in a sorted list = highest priority*. This matches S02–S07. S01 (argmax) and S17 (floor) must
  use `severity_rank()` (high = severe). Never use derived `Ord` for a `>=` threshold — that is
  the exact inversion an earlier audit nearly introduced.
- **Parse/fallback:** `parse` preserves `findings.rs:10-16` (unknown ⇒ lowest tier + warning).
  `try_parse` preserves `policy.rs:66,108` (invalid setting ⇒ ignored). `parse_llm` lowercases
  like `provenance.rs:107` and folds `critical` onto `Blocking`.
- **serde:** `Serialize` emits `as_str()` so JSON/DB keys stay byte-identical (S36, S45, S46,
  S47). `Deserialize` must be hand-written via `parse` (not `#[serde(rename_all)]`) so an
  unrecognised stored value degrades to `Info` instead of failing the whole row.
- **Conversion per class:** (a) `parse` + derived `Ord` for ascending sorts; `severity_rank()`
  for S01; SQL left textual (see I2). (b) exhaustive match on the enum for SARIF/GitHub;
  explicit OSV-uppercase match at S13/S14; `parse_llm`/`to_llm_label` at S15/S16. (c)
  `severity_rank()` for S17/S18, variant equality for the rest. (d) key maps/JSON by `as_str()`
  so wire keys are unchanged; internal maps may key by `Severity`. (e) `parse` on DB read and
  lenient ingestion, `try_parse` for S43/S44, `as_str()` at insert; S49 unchanged. (f) `parse`
  then match for badge text.

---

## 5. Migration order and commit boundaries

Convert pure neighbours first, ordering and predicates next, persistence last. The type flip
must be final: until then `Finding.severity` stays `&'static str` and each call site parses at
use, so every intermediate commit compiles and is independently reviewable.

1. **C0 `test: characterize severity direction and vocabulary contracts`** — add the tests in
   Section 7 against current behaviour. No production change; proves the baseline.
2. **C1 `refactor: centralize severity parse and external mappings`** — add the enum with
   `parse`/`try_parse`/`as_str`; convert S11–S16 (mappings, no ordering) and S31–S36 (counts).
   No wire or sort changes.
3. **C2 `refactor: route severity ordering through one contract`** — S01–S07; run C0 direction
   tests. Leave S08–S10 (SQL) untouched; if I2 is confirmed, fix S10 in a separate commit with
   its own test, because it changes API-facing order.
4. **C3 `refactor: route severity thresholds and predicates through Severity`** — S17–S24,
   S26–S30, S37–S41.
5. **C4 `refactor: make the LLM critical alias conversion explicit`** — S25, S43, S44 and the
   S15/S16 boundary; strict vs lenient parse becomes visible in the code.
6. **C5 `refactor: make Finding.severity a Severity enum`** — mechanical constructor change at
   all 250 literal sites plus S42, S45–S48, S51–S54. Custom serde keeps the wire format exact;
   `tests/production_hardening.rs:667-696` is the regression guard for the DB `CHECK`.

If only the targeted fixes are taken (Section 8), the commit set is just C0 + two small commits;
C1–C5 are not started.

---

## 6. Per-site behaviour table (old → new, identical?)

All rows are **identical** unless marked **RED FLAG**. The enum's wire serialization is
byte-identical by construction; differences would be bugs in the plan, not intended changes.

| ID | Class | Old behaviour | New behaviour | Identical? |
| --- | --- | --- | --- | --- |
| S01 | a | argmax `blocking=3,warning=2,other=1` | `max_by_key(Severity::severity_rank)` | yes |
| S02 | a | ascending `sev+detector`, unknown 20 | same expression over `as parsed` unknown ⇒ Info ⇒ 20 | yes — **RED FLAG**: adding `Ord` here instead of keeping `sev+detector` changes which finding survives the budget (I6) |
| S03 | a | ascending 0/1/2, `.take(40)` | derived `Ord` (Blocking<Warning<Info) | yes |
| S04 | a | ascending 0/1/2, inline cap | derived `Ord` | yes |
| S05 | a | ascending 0/1/2 per bucket | derived `Ord` | yes |
| S06 | a | ascending 0/1/2 after status | derived `Ord` | yes |
| S07 | a | ascending 0/1/2 checklist | derived `Ord` | yes |
| S08 | a | SQL lexical ASC | unchanged | yes |
| S09 | a | SQL lexical ASC | unchanged | yes |
| S10 | a | SQL lexical ASC into `.take(25)` | unchanged by C1–C5; separate fix only if I2 confirmed | yes — **RED FLAG** if reordered: API and LLM context order change |
| S11 | b | SARIF error/warning/note | exhaustive enum match, unknown⇒Info⇒note | yes |
| S12 | b | GitHub failure/warning/notice | exhaustive enum match, unknown⇒Info⇒notice | yes |
| S13 | b | OSV CRITICAL/HIGH⇒warning | unchanged external match | yes |
| S14 | b | OSV CRITICAL/HIGH⇒blocking | unchanged external match | yes |
| S15 | b | LLM schema critical/warning/info | unchanged wire enum; `to_llm_label` documents bridge | yes |
| S16 | b | blocking⇒critical at `:146` | `to_llm_label()` | yes |
| S17 | c | `rank >= floor`, unknown⇒1 + warn | `severity_rank() >= severity_rank(floor)`, `parse` fallback | yes |
| S18 | c | blocking⇒floor 3 else 2 | variant check | yes |
| S19 | c | blocking or security-warning | variant + concern check | yes |
| S20 | c | info ∈ soft_only | variant check | yes |
| S21 | c | `has_blocking` any() | variant check | yes |
| S22 | c | security detector or blocking | variant check | yes |
| S23 | c | warning ∧ reachable | variant check | yes |
| S24 | c | equality on String floor | equality on `try_parse` result | yes |
| S25 | e | lowercase incoming LLM string | `parse_llm` (lowercases, folds critical) | yes |
| S26 | c | `sev != "info"` ⇒ need line | `parse_llm(sev) != Info` | yes |
| S27 | c | critical ⇒ need token overlap | `parse_llm(sev) == Blocking` | yes — **RED FLAG**: if written as `sev == "blocking"`, LLM `critical` loses the stricter check (I1) |
| S28 | c | critical or blocking + low conf ⇒ warning | `parse_llm(sev) == Blocking` | yes |
| S29 | c | blocking ⇒ has_blocking | variant check | yes |
| S30 | c | test tier membership | test enum variants | yes |
| S31 | d | HashMap keyed by &str | internal map keyed by `Severity` | yes (keys via `as_str` at wire) |
| S32 | d | High/Medium aliases to blocking/warning counts | same via variants | yes |
| S33 | d | `count_by_severity` &str keys | same, `as_str` keys | yes |
| S34 | d | counts for badges/ready | same | yes |
| S35 | d | counts vs max_warnings | same | yes |
| S36 | d | API `by_severity` string keys | `as_str()` keys — byte-identical | yes — **RED FLAG** if enum keys are serialized directly |
| S37 | d | count caps | same | yes |
| S38 | d | per-tier retain counters | same | yes |
| S39 | d | `!= "info"` count | `!= Info` count | yes |
| S40 | d | three counts ⇒ conclusion | same | yes |
| S41 | d | test by_severity keys | same | yes |
| S42 | e | canonicalize max to three strings | `severity_rank` then `as_str` | yes |
| S43 | e | invalid setting ⇒ **ignored** | `try_parse` ⇒ None ⇒ ignored | yes — **RED FLAG**: lenient `parse` would silently set Info and tighten a policy |
| S44 | e | invalid policy JSON ⇒ ignored | `try_parse` ⇒ ignored | yes — same red flag |
| S45 | e | String clone into BotPolicy | `as_str().to_owned()` | yes |
| S46 | e | `"severity_floor": self.pack.min_severity` | `as_str()` — same JSON | yes |
| S47 | e | `f.severity.to_string()` | `f.severity.as_str().to_string()` | yes |
| S48 | e | clone into `$8::text[]` | `as_str().to_owned()` | yes |
| S49 | e | DB CHECK three values | unchanged | yes — **RED FLAG** if a fourth variant or `critical` is ever persisted |
| S50 | e | downgrade / always_warn string mapping | enum mapping with `other ⇒ other` preserved | yes |
| S51 | f | Needs fix / Note / FYI | `parse` then same mapping | yes |
| S52 | f | raw label in markdown | `as_str()` | yes |
| S53 | f | raw label in command table | `as_str()` | yes |
| S54 | f | raw LLM label | unchanged (LLM string) | yes |

---

## 7. Test plan (one per class; each must fail if the direction flips)

All names are concrete and new except where an existing test is reused.

- **(a) ORDERING** — `severity_sorting_keeps_blocking_in_first_forty_llm_findings`: build 41
  findings with 41 `info` inserted before one `blocking` in input order; assert the `blocking`
  finding is present after `llm.rs`'s sort+`take(40)`. A "high = severe" substitution drops it.
  Companion: `severity_sql_order_puts_info_before_warning_today` (characterizes S10; if I2 is
  fixed, rename to `severity_sql_order_puts_blocking_first_in_prior_review_memory`).
- **(b) EXTERNAL MAPPING** — `severity_external_maps_are_exact`: one assertion set for
  `sarif_level(Blocking) == "error"`, `annotation_level(Blocking) == "failure"`,
  `annotation_level(Unknown) == "notice"`, and
  `osv_mapping_stays_detector_specific` asserting `vulnerabilities` CRITICAL⇒warning and
  `dependency_vulns` CRITICAL⇒blocking (locks I3 as deliberate).
- **(c) FILTER/THRESHOLD** — `severity_at_least_is_high_is_severe`: assert
  `severity_at_least("blocking","info")` is true and `severity_at_least("info","blocking")` is
  false; a direction flip fails both.
- **(d) COUNT/GROUP** — `gate_metrics_count_blocking_and_warning_by_tier` with one finding of
  each tier, asserting `BlockerIssues == 1`, `HighIssues == 1`, `WarningIssues == 1`,
  `MediumIssues == 1`, `InfoIssues == 1` — catches a swapped map or a total-count substitute.
- **(e) PERSISTENCE/parse** — `severity_parse_unknown_falls_back_to_info_with_warning`,
  `severity_try_parse_rejects_unknown_for_policy_settings`,
  `severity_wire_round_trip_keeps_lowercase_strings`, and
  `critical_alias_is_llm_only_and_never_persisted` (parse_llm("critical") == Blocking,
  `to_llm_label(Blocking) == "critical"`, `as_str(Blocking) == "blocking"`). Reuse existing
  `tests/production_hardening.rs:667-696` for the DB `CHECK` rather than duplicating it.
- **(f) DISPLAY** — `severity_badge_maps_blocking_warning_info_to_needs_fix_note_fyi`.
- **Alias regression** — `critical_issue_requires_token_overlap_and_is_downgraded_without_high_confidence`
  extends `src/bot/provenance.rs:250-260`; assert `critical` survives with high confidence but
  becomes `warning` with medium, and is dropped when no patch token overlaps.

---

## 8. Recommended minimal alternative (what to do instead)

1. **Fix the LLM/Tier boundary only.** Add two small helpers (or the enum's `parse_llm` /
   `to_llm_label`) in `src/bot/provenance.rs`, make S15/S16/S25–S28 use them, and add
   `critical_alias_is_llm_only_and_never_persisted`. This removes I1's trap without touching
   constructors or wire format.
2. **Document and, with product confirmation, fix I2.** If the intent really is "blocking
   first everywhere", change S10 to
   `ORDER BY CASE f.severity WHEN 'blocking' THEN 0 WHEN 'warning' THEN 1 ELSE 2 END, f.file_path`.
   Keep S08/S09 (public API/SARIF order) unchanged unless explicitly approved. Add the
   prior-review-memory test from Section 7.
3. **One shared rank function, no type change.** Move `findings.rs:5-17`'s `rank` into a named
   `pub(crate) fn severity_rank(&str) -> u8` and use it at S01 and S17 only; add direction tests
   for the six ascending sorts so a future "unify" attempt fails loudly.

**What would make the full enum worth it:** (a) a fourth severity tier is introduced, or LLM
and Tier-1 vocabularies are unified so more than one path carries both labels; (b) a second
persistence format needs the same three-value validation and parse fallback; (c) new comparison
sites appear faster than one per release, making the current 54-site duplication grow; or
(d) a production incident is traced to a mistyped severity string. None of these is true at
`8f26a60`, so the full migration is deferred.

**Not checked in this design pass:** no source was edited, no cargo/npm command was run, no test
was executed, and no runtime behaviour was observed. All statements above are from static reads
of the checked-out tree. Frontend (`codasaurus-frontend`) severity rendering is out of scope and
was not inspected.
