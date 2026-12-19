---
status: accepted
---

# Canonical pre-parser text intake, normalization, and prefiltering pipeline

Owner decision, 2026-12-19. Refs #1484 (Slice 1), #1460, #1462, #916. PanGloss codifies one
canonical, ordered 7-stage pre-parser text intake pipeline whose target home is `pg-analyzer`
(`wasm32`-safe, zero `serve`-protocol dependence), to be shared by `analyze-text`, `serve`
(`check`, `classify`, `suggest`), `pg-wasm`, `pg-ffi`, and future word prediction.

## Current state vs target architecture

Following ADRs 0010, 0011, and 0012, naming this shared contract does not claim every piece is
already migrated:

- **Already landed:** `SegmentationProfile`, `scan_runs`, segmentation alternatives, `CasePolicy`,
  corpus `Detection` (`NgramProfile`), `non_word_rules` (`#1461`), `script` (`EncodingDefect`,
  `scan_encoding_defects`, `script::Inventory`, `wrong-script`, `other-script`, `foreignLetters`,
  `outOfInventoryLetters`, `scripts_from_bcp47`, `COMPOSITE_SCRIPTS`), reversible `rewrite`
  (`UnicodeNormalizationPolicy`, `PolicyCasePolicy`, `EquivalenceRule`, `normalize_nfc_with_map`,
  `apply_equivalences`, `map_sent_to_raw`, `nfc_decomposed_defect_at`, `normalize_nfd`,
  `lowercase_for_locale`, `is_title_case`), and `intake` (`CaseEval`, `FormOutcome`,
  `judge_case_policy`, `PreparedToken`, `TokenIntake`, `prepare_token_intake`) in `pg-analyzer`
  (Epic `#1484` Slice 1); `pangloss-text-policy/v1` (`#1460`), `classify` (`#1462`), sentence-level
  LID (`#916`), and the deepened `verdict.rs` word-judgment seam (`Verdicts`, `Judged`, `judge*`,
  `prepare_policy_word`, `remap_script_evidence`) bridging `pg-analyzer` intake to `Session` in
  `pg-service` (with thin re-exports for `non_word_rules`, `script`, and `text_policy::rewrite`);
  and `UnsegmentableAt::from_sent_and_nfd_char_index` in `pg-parse`.
- **Target architecture (remaining / planned):** Routing `pg-wasm`, `pg-ffi`, `analyze-text`
  policy/non-word options, and future word prediction through the same `pg-analyzer::intake`
  entry points; routing `check_lid.rs` through raw-defect scanning before normalization/non-word
  checks (currently `check_lid.rs` scans raw defects only on rejected grammar words after policy
  preparation); and unifying `check_lid.rs` sentence-LID and `DictionaryPack` locale/title-case
  handling onto `CaseEval` directly.

## Context

Pre-parser intake logic grew across two crates: `pg-analyzer` (`SegmentationProfile`, `scan_runs`,
segmentation alternatives, `CasePolicy`, and corpus detection) and `pg-service` (`non_word_rules`,
raw `EncodingDefect` and script-inventory analysis, and `check`/`suggest` case and language
routing). Keeping those steps split across crates or callers risks silent drift: normalizing before
scanning erases raw presentation-form defects, rewriting before segmenting shifts caller offsets, and
filtering inconsistently gives different verdicts between `analyze-text`, `serve`, and WASM hosts.

Consolidating intake into `pg-analyzer` establishes a single source of truth before morphological
parsing or dictionary lookup runs, while keeping `pg-analyzer` free of `serve`-protocol framing,
I/O, and native-only dependencies.

## Decision

Every PanGloss text-intake caller targets one ordered 7-stage pipeline in `pg-analyzer`. Stage
order is a hard invariant; reordering or skipping stages invalidates offset fidelity, defect
detection, or explicit-override precedence.

### 1. Spans, explicit markup, and sentence boundaries

Accept caller spans/runs (`text` + `spans` XOR `checks[]` per request; `word` XOR `runs` per item
inside `checks[]`) and compute UAX #29 sentence boundaries. Explicit markup or run language tags
always take precedence over statistical language identification (LID).

### 2. Segmentation ([ADR 0011](0011-fieldworks-compatible-segmentation.md))

Segment text using the language/writing-system `SegmentationProfile` (word-forming characters,
joiners, hyphen/apostrophe rules, and styled-run exclusions), preserving exact caller UTF-8 byte,
UTF-16 code-unit, and Unicode scalar offsets alongside each raw sent token string and any dual-role
segmentation alternatives.

### 3. Raw encoding-hygiene scan ([ADR 0021](0021-lookalike-letters-are-flagged-not-folded.md))

Scan each **raw sent token** for `EncodingDefect` items — compatibility ligatures (including Hebrew
presentation forms `U+FB1D..=U+FB4E` that NFC decomposes, across `U+FB00..=U+FB4F`), `U+FFFD`
replacement characters, and `Cc` control characters (`char::is_control()`). `Cf` format joiners
(`U+200C` ZWNJ and `U+200D` ZWJ, `JOINERS` in `pg-analyzer`) are word-forming joiners, **not**
encoding defects.

This stage MUST run before Unicode normalization (Stage 4) and before any `TextPolicy` equivalence
rewrite. Running NFC or policy folding first would silently decompose or rewrite defective characters
before they are detected.

### 4. Canonical normalization and opt-in `TextPolicy` equivalences ([ADR 0021](0021-lookalike-letters-are-flagged-not-folded.md))

Apply the configured canonical Unicode normalization form (NFC or NFD — **never** NFKC or NFKD) and
explicit opt-in `pangloss-text-policy/v1` equivalences via a 3-layer merge:

1. `PackManifest` default
2. Workspace/session policy
3. Per-request policy (highest precedence)

Retain an exact offset map from the normalized/rewritten form back to caller-sent coordinates,
covering both Unicode normalization and equivalence rewrites.

### 5. Non-word prefilters (`non_word_rules`)

Classify numbers, punctuation-only tokens, URLs, emails, paths/dates, and no-letter tokens
non-destructively in deterministic rule-precedence order (`no-letter`, `urls`, `emails`, `mentions`,
`hashtags`, `paths-and-dates`, `emoji-mixed`, `digit-mixed`, `snake-case`, `camel-case`,
`all-caps`). Matched tokens receive an explicit non-word classification rather than being dropped
or hidden.

### 6. Script inventory and out-of-inventory classification ([ADR 0021](0021-lookalike-letters-are-flagged-not-folded.md))

Per ADR 0021, only **grammars** have a script inventory (grammar character tables plus
`exemplarCharacters`): rejected grammar tokens are checked for `wrong-script` look-alike repairs,
`outOfInventoryLetters` (outside-inventory letters in a script the inventory already uses),
`other-script`, and `foreignLetters` (other-script letters without a unique UTS #39 look-alike).
**Dictionaries** do **not** carry a script inventory and never receive `wrong-script` fixes or
`outOfInventoryLetters`; they receive only the BCP 47 script check (`other-script` and
`foreignLetters`).

Every reported `at` offset MUST map back to caller-sent coordinates via the Stage 4 offset map
(never shifted by NFC/NFD normalization or equivalence rewrites) — the same caller-coordinate
fidelity invariant enforced by `UnsegmentableAt::from_sent_and_nfd_char_index`.

### 7. `CasePolicy` and multi-language / sentence-LID routing ([ADR 0010](0010-multi-language-spelling-prediction-and-analysis.md), [ADR 0020](0020-one-spelling-source-per-language.md))

Evaluate `CasePolicy` (`written-then-lower` or `exact`; an explicit per-request `casePolicy` always
wins over lower-layer policy defaults) and resolve multi-language routing in order:

1. Explicit markup/run or per-item language tags
2. Sentence-level LID (`words`-weighted 90% threshold, using static `OnceLock<NgramProfile>` plus a
   live `SuppliedRoot` tie-breaker)
3. `assumed` fallback

Feed the resulting normalized candidate forms and language order across the narrow `WordChecker` /
`WordJudgement` seam (`Morpher`, `DictionaryPack`, `wordLists`, `spellingMarks`).

## Hard invariants and boundary rules

- **Single source of truth in `pg-analyzer` (Epic `#1484` Slice 1 landed):** `non_word_rules`,
  `EncodingDefect`, `script::Inventory`, reversible `rewrite`, and `intake` (`PreparedToken`,
  `prepare_token_intake`, `CaseEval`, `judge_case_policy`) live in `pg-analyzer` alongside
  segmentation and detection so `analyze-text` and `pg-service` (`check`, `classify`, `suggest`)
  consume one shared pipeline instead of duplicating intake rules; `pg-service` keeps thin
  re-exports and the `Session` bridge in `script.rs` and `verdict.rs`.
- **Zero `serve`-protocol dependence and `wasm32`-clean:** `pg-analyzer` has no dependency on
  `pg-service`, JSONL framing, filesystem I/O, or native compiler crates, and uses zero unapproved
  crates.
- **Non-destructive classification:** Every segmented token produces an explicit classification or
  outcome; nothing is silently dropped or mutated out of sight.
- **Caller-sent coordinate fidelity:** Every diagnostic offset (`EncodingDefect`, `foreignLetters`,
  `outOfInventoryLetters`, `UnsegmentableAt`) and token span addresses caller-sent coordinates,
  never internal NFD/NFC or policy-rewritten indices.
- **No NFKC/NFKD:** Only NFC and NFD are used for normalization, never NFKC or NFKD.
- **Precedence invariants:** Explicit markup/run language tags override statistical LID; explicit
  per-request `casePolicy` overrides workspace/session and `PackManifest` defaults.

## Consequences

- Under Epic `#1484` Slice 1, `pg-service` delegates pre-parser intake (`non_word_rules`, raw
  encoding-hygiene scanning, script classification, reversible normalization/equivalence rewrites,
  coordinate mapping, and `CaseEval` / `judge_case_policy`) to `pg-analyzer`, keeping protocol
  framing, bounds, session state, `Session` word judgment (`verdict.rs`), and verdict caching in
  `pg-service`.
- Once consolidated, all callers (`analyze-text`, `serve`, `pg-wasm`, `pg-ffi`, and prediction)
  agree on token boundaries, defect reports, policy overrides, non-word classifications, and
  diagnostic offsets.
- Any new intake rewrite or prefilter must sit in its stage order and preserve the inverse coordinate
  map to caller-sent text.

Related: [widened purpose](0010-multi-language-spelling-prediction-and-analysis.md),
[FieldWorks-compatible segmentation](0011-fieldworks-compatible-segmentation.md),
[multi-language word evidence](0012-multi-language-word-evidence.md),
[one spelling source per language](0020-one-spelling-source-per-language.md),
[look-alike letters are flagged, not folded](0021-lookalike-letters-are-flagged-not-folded.md), and
[modular warm runtime and pluggable ranking](0025-modular-warm-runtime-and-pluggable-ranking.md).
