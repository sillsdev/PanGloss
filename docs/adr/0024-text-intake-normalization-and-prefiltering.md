---
status: accepted
---

# Canonical pre-parser text intake, normalization, and prefiltering pipeline

Owner decision, 2026-12-19. Refs #1484 (Slice 1), #1460, #1462, #916. PanGloss codifies one
canonical, ordered 7-stage pre-parser text intake pipeline whose target home is `pg-analyzer`
(`wasm32`-safe, zero `serve`-protocol dependence), to be shared by `analyze-text`, `serve`
(`check`, `classify`, `suggest`), `pg-wasm`, `pg-ffi`, and future word prediction.

## Current state vs target architecture

Naming this shared contract does not claim every piece is migrated. Landed in `pg-analyzer`
(Epic #1484 Slice 1): segmentation and alternatives, `CasePolicy`, corpus detection, `non_word_rules`
(#1461), the script inventory and `EncodingDefect` scan, reversible `rewrite` (normalization,
equivalences, offset maps) and `intake` (`prepare_token_intake`, `CaseEval`, `judge_case_policy`);
`pangloss-text-policy/v1` (#1460), `classify` (#1462), sentence-level LID (#916) and the
`pg-service` `verdict.rs` word-judgment seam that bridges intake to `Session`.

Still to do: route `pg-wasm`, `pg-ffi`, `analyze-text` policy options and future word prediction
through the same `pg-analyzer::intake` entry points; scan raw defects in `check_lid.rs` before
normalization and non-word checks (today only on rejected grammar words after policy preparation);
and move `check_lid.rs` sentence LID and `DictionaryPack` locale and title-case handling onto
`CaseEval`.

This pipeline is deployable technology, so by the
[boundary rule](0027-deployable-tech-lives-in-pangloss.md) it stays in PanGloss; Motif calls it.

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
**Dictionaries** do **not** carry a letter inventory and never receive `wrong-script` fixes or
`outOfInventoryLetters`; they receive only the script check (`other-script` and
`foreignLetters`), against the scripts of an explicit BCP 47 script subtag, or of their own words when the tag names none.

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

- **Single source of truth in `pg-analyzer`:** non-word rules, encoding defects, script inventory, reversible rewrite and intake live there, so `analyze-text` and `pg-service` consume one pipeline; `pg-service` keeps thin re-exports and the `Session` bridge.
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

- `pg-service` delegates pre-parser intake to `pg-analyzer` and keeps protocol framing, bounds, session state, word judgment and verdict caching.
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
