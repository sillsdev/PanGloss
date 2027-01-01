# Changelog

Release notes are authored, not generated. A pull request does not edit this file: it adds one
fragment under `changes/unreleased/` (see its README). The prepare step of `rust/tools/release.ps1`
folds the fragments into the new version section, in file-name order, and deletes them. It refuses a
version with neither fragments, a `## Unreleased` section nor a version section.

## 0.67.0

Released 2026-12-31.

### Breaking and format changes

- `.pgpack` files are much smaller: `pangloss pack` writes `RUNT` payload format 2, which stores each FieldWorks GUID once in a table that `RUNT` and `META` share (#1828). This build still reads format 1 packs; an older engine refuses a format 2 pack, so update the engine before publishing rebuilt packs.
- The first `screen` on a `.pgpack` no longer rebuilds the screen: `pangloss pack` stores the finished screen tables in `SCRN` beside the cascade layers (#2131). Packing does that work once, so it takes a few seconds longer on a large grammar, and `SCRN` grows by about 0.3 MB; repack to get the faster load. This build still reads older packs, and an older engine refuses a rebuilt one. `--cache-dir` screen entries are rebuilt once (screen codec version 3).

### Parse results may change

- An infixed word is no longer rejected by an ad hoc "adjacent to right" exclusion because the split root was counted twice (#2109).
- An ad hoc exclusion is now checked at every occurrence of its key morpheme or allomorph, so a repeated affix no longer escapes it; this differs from HermitCrab until sillsdev/machine#752 is fixed (#2091).

### Changes

- `suggest` takes `includeAnalyses` and then gives each suggestion the grammar judged as one word its readings, morpheme by morpheme, without parsing anything more; with word counts loaded a suggestion also carries `logProb`, and every group says `countsLoaded` and `scoringBasis` (#1833).
- `stems` now weighs how likely each stem's affixes are under the loaded word counts, and ranks a bare whole word above a shorter stem with an affix more often; where two readings give one stem and class, it keeps the better-scoring one (#1401).
- A compound reading that only splits a listed entry into its parts now carries `splitOfListedEntry`, the entry's id, in `parse` (`analyses` and `traceDetails`), `queryWords` and `batch --analyses`; no reading is added, removed or reordered. `ready.capabilities` gains `compoundSplitMarks` and `--describe` gains `interfaces.compoundSplitMark`. A host that refuses unknown reading members must accept the new one before taking this build: an older Motif build pointed at this binary with `MOTIF_PANGLOSS_EXE` rejects `splitOfListedEntry` on `batch --analyses` and serve rows (Motif otherwise runs its pinned release and adds the member in the pin-bump PR) (#2120).
- `screen` now rejects far more non-words in grammars with one-segment harmony or assimilation rules (Turkish vowel harmony, for example), so `suggest` checks fewer candidates there. Each segment such a rule rewrites now keeps its other features; before, it could become any segment the replacement class allows, consonants included (#2134).
- `batch --analyses` rows now carry `depthCapped: true`, without `--engine`, when a compound's affixed non-head search reached its fixed depth; raising `--work-cap` does not help such a word. The member is absent otherwise. A host that refuses unknown row members must accept it before taking this build (#2137).
- `parse` and `batch --analyses` take opt-in `--rank-readings` and `--training-counts <morpheme-stats.json>`: readings are listed by word-shape probability, best first, each scored reading gains `shapeScore` (and `parse` prints a `reading:` line per reading), `.pgpack` grammars are read with their `TRNG` counts, and ranking without counts is refused; default output is unchanged (#2139)

## 0.66.0

Released 2026-12-31.

### Parse results may change

- Add opt-in `requireAffixedNonHead` on compounding rules (snapshot parser parameters, HC XML loading, engine analysis/synthesis, and `templates` service metadata), rejecting bare grammar and overlay non-head roots while keeping inflected, derived, and null-affix non-heads (#1787).
- Allow `TrailAlternative` to share matching non-empty `non_heads`, preserve earlier rules without orphaned nodes when `HeadGate::build_within` hits its byte bound, and scope `compound_head_gate` rule checks and head root admission by backward-reachable POS (#1812).
- Reuse `grammar_facts::min_segments` for left-edge non-head copy checks and remove duplicate `pattern_min_segments` (#1884).
- Match featureless segments against defined segments on phonological lanes while keeping distinct featureless segments apart in root lookup, overlay lookup, and surface rendering, removing the four pending `PanGloss#1260` rows (#1260).

### Changes

- Reordered costed edit-2 ball survivors prior-first (after `pool_cap` truncation by `(cost, word)`) with NFC normalization before `surface_prior_hint` and sound remaining-floor early stopping under dynamic signals, preserving `(cost, word)` order when dynamic signals are inactive.
- Wired `SuggestWorkBudget` into `suggest` under `BudgetConfig::parse_only(max_candidates)`, keeping `candidatesTried` synchronized via `charge_parse`, recording screen probes passively without charging `maxCandidates`, and releasing the `RootNgram` reserve when `ball_screen(2)` returns a filter. Part of #2000.
- Restricted deletion-tail `anywhere` states and `SuffixOrder` loosening on head-final compounds with `inflectBeforeCompounding` or `deriveBeforeCompounding` to each rule's own allowed non-head affix sites and outermost suffixes, keeping `order.inside` capped to those sites instead of disabling suffix ordering grammar-wide (#2102).
- Marking a few roots for `screen` queries now builds only their paths through the lexicon instead of two copies of the whole trie; answers are unchanged.
- The screen reads its reduced layers' arcs directly instead of asking each state about every token.
- `suggest` and `classify` keep the edit-ball screen when stems have been added to the lexicon, instead of screening candidates one at a time (#2112, part of #1849).
- Internal: the marked `screen` search can prune with a `CoReach` table; no query attaches one yet.
- `export-hc-xml` now writes irregular inflection types, variants, clitics, circumfixes, metathesis rules, ad hoc prohibitions and entries with several MSAs, so it exports the FieldWorks fixture projects it used to refuse. (#995)
  - The `entry_refs_unsupported`, `infl_types_unsupported` and `msa_equality_unsupported` refusals are no longer emitted.
- The Morph-LM scorer now takes `root_pos_id` from the root's own lexical part of speech, so a derived word is no longer scored as if its root had the derived part of speech.
- Raised the `pg-train` deploy gate's default `min_verses` from 500 to 2000.
- The `pangloss` binary now builds with the `morphlm` feature and loads a pack's `MLM1` section. The default language-model weight stays 0, so results do not change.
- The Morph-LM scorer can score a candidate as a masked cloze in its sentence (context tokens with their affixes, cropped to the model's window). No request supplies a sentence yet, so results do not change. The affix id encoding is provisional until `PGMLM1` carries id maps.
- Added ADR 0040: new-stem preseeding and gloss guessing run offline on the user's device, with an optional static gloss-vector pack.

## 0.65.0

Released 2026-12-31.

### Breaking and format changes

- Default `pangloss batch --max-words` to `1000` when omitted, keeping `all` when combined with `--screen-first check`, `--trace-rejections`, `--stats`, `--stats-profile`, `--stats-compact`, `--stats-manifest`, `--cache`, `--cache-pack`, `--retire`, `--retire-out`, `--result-cache`, `--cost-column`, or `--work-columns`; pass `--max-words all` to parse every word in other runs (#1655).

### Parse results may change

- Allow free variation across affix and root allomorphs with equal or overlapping environment sets regardless of per-environment sibling order, while keeping non-shared environments, elsewhere forms, and distinct intervening barriers blocking (#1902).

### Changes

- Land the cold-start import/cache and cascade gate train (#1334, #1044, #1105):
  - Cut cold-start import and rule-cache overhead by using 64 KiB `BufReader` buffers and reusing `Scratch::buf`, adding `pg_fwdata::ImportOptions` and `pg_load::LoadOptions::include_stored_analyses` (default `false` in `LoadOptions::default()`, keeping `true` for full-provenance imports) to skip unneeded `WfiAnalysis`/`WfiMorphBundle`/`WfiGloss`/`CmAgent` records while keeping `WfiWordform` spellings and `lean` parity, precomputing `OwningTables` once in `RuleCache::build`, and interning `StratumReachability` constraints with `FxHashMap` (#1334).
  - Add the W2 cascade class-membership and `Modify`-image gate (`cascade_class_membership_gate`) with synthetic fault checks covering dropped focus tokens and uncovered `Modify` images (#1044).
  - Restore strict equality between the marked query screen and the independent two-track skip-track projection in `cascade_query_gate` and `iterative_pair` (#1105).
- Index set-label lookups in `Table::each_target` with `partition_point`, attach co-reachability pruning tables on plain screens (bumping `SCREEN_CODEC_VERSION` to 2), and skip `.pgcl` cascade decoding on warm `.pgsr` screen cache hits by storing `char_ids` in a `PGSE` cache envelope with lazy cascade loading for queries (#1847, #1557).
- Tightened the edit-2 ball screen time slice to one quarter of remaining request time (`remaining() / 4`), leaving more budget for edit-2 fallback when a ball overruns its slice.
- Ran the bounded root n-gram fallback ahead of `Tier2`/`CostedTier2` on `ball_limited` edit-2 fallbacks (deduplicating verified candidates in `seen_d2` and suppressing `root_ngram_capped` when the following tier finishes exhaustively), and dropped the dead `max_edits == 1` guard on `run_costed`.
- Reported additive per-phase `ball_capped_<phase>_<reason>` / `ball_stopped_<phase>` codes alongside `ball_capped` / `ball_stopped` in `SuggestGroup.limits` (covering `build`, `load`, `backward`, `backward_det`, `forward`, `forward_det`, and `strings`).
- Added orthography-gated hyphen and apostrophe compound splits (plus internal separator replacement at `Substitute { from, to: " " }` cost) in `suggest` and added a standalone deterministic `SuggestWorkBudget` module.

## 0.64.0

Released 2026-12-31.

### Parse results may change

- Leave an output-only feature variable open in synthesis and record it as unresolved instead of keeping the input node's feature value (#1898)
- Share a restored star segment between a rewrite rule's target and environment even when star sets are off so readings needing one restored segment as both target and context are preserved (#1703)

### Changes

- Exclude `project.name` (the `.fwdata` file stem) from `Snapshot::grammar_hash()` so renaming or copying a `.fwdata` file leaves `ready.grammarId`, `grammarIdParts.semantic`, and `grammar_hash`-keyed caches unchanged while keeping `provenance.grammar.name` and `provenance.project` intact and preserving `Snapshot::grammar_digest()` unchanged (#1062).
- Carry the grammar's canonical trimmed `Language.Name` as optional `languageName` on `pangloss serve`'s `ready` line and each `ready.grammars[]` entry (omitted when the grammar has no name), matching the `grammarName` lineage key validated by `lexicon` import.
- Validate `pangloss serve --dictionary` tags, duplicate languages, pack files, and grammar-language clashes before loading or compiling any grammar, returning `bad_request` naming the offending `language` (#1075).
- Add the read-only `intake` serve op returning per-token written form (NFC under default policy, plus active equivalences), locale-aware folded key, case verdict (`written`, `lowercase`, `titleCase`, `exact`), preserved caller offsets, raw encoding defects, and matched non-word rule ID without parsing (#1531).
- Added read-only `classifyDelta` serve op comparing the session's active text policy against an inline `pangloss-text-policy/v1` `candidatePolicy` without mutating session state (#1532).
  - Aggregates moved tokens into `(fromBucket, toBucket, ruleId?) -> { types, tokens, sampleTypes }` cells alongside `unchanged.{types, tokens}`, deduplicating by unique surface type with bounded `sampleLimit` (1–100, default 10) and optional `timeoutMs` (1–600,000).
  - Enforces the same optional mutually-exclusive `language`/`grammarId` primary-grammar selector as `classify` (fail-closed `grammar_required` when `N > 1` without a selector).
- `textPolicy` stores Layer 2 (`pgpack`) and Layer 3 (`workspace`) overrides per grammar slot in multi-grammar sessions, adds optional `grammarId` / `language` selectors (required when `N > 1` outside `mode: "patch"`, defaulting to slot 0 when `N == 1`), returns per-slot `grammarStamp`, validates `[language]` against the targeted slot (including `mode: "patch"` with `grammarId`), updates `grammarInputsStamps` per slot, and applies each grammar slot's own policy in `check`, `classify`, `segment`, `parse`, `screen`, `queryWords`, `wordStates`, and `documentStats` (#1535)
- `import --no-provenance` now emits compact JSON with a minimal `schemaVersion: 1` `conversionProvenance` stub (preserving `sourceInventoryStatus`, `sourceCensus`, `importIssues`, and `writingSystemsRead` while emptying `sourceObjects`, `graphToSnapshot`, and `importLoadDecisions`), so the snapshot compiles with `parse` and keeps `complete: true` under `import --digest`; `facts` rejects a `schemaVersion: 1` stub and asks to re-import without `--no-provenance`. Default `import` and `grammar-health --snapshot-out` output are unchanged.
- Extend the native-only `exportFwmd` `serve` op to support `kind: "guide" | "issues" | "links" | "project"` alongside `"texts"`, returning `guide`, `issues`, `texts`, `missingTargets`, `links`, `danglingLinks`, and `findings` via the shared `pg_service::ops::export_fwmd::export_project_from_path` helper (also used by `pangloss export-fwmd`), keeping `kind: "texts"` output unchanged and refusing `textGuids` / `parseMissing: true` on non-`"texts"` kinds (#1877).
- Combine bare non-head compound rules into one shared bitmask prefix walk per shape and key `AffixedMemo::ends` by non-head spec to reduce multi-rule `MaxRoots=3` compounding overhead (#1878).
- Merge strictly functionally equivalent single-allomorph root entries across distinct lexical entries during unfiltered, untraced lexical lookup (skipping non-canonical members and expanding surviving readings back to every member's exact allomorph and morpheme IDs) to avoid redundant synthesis work on homographs (#1951).
- Wire optional `.pgpack` v2 `MLM1` Enhancer Morph-LM loading (verified against `grammar_hash` and `vocab_hash`, degrading cleanly to `WeightedLinearScorer` on absence, mismatch, oversized workspace, or corrupt bytes) and `MorphLmScorer` behind `CandidateScorer` under the opt-in `pg-service/morphlm` feature (off by default in `pg-cli`/`pg-wasm`/`pg-ffi`), add `interfaces.serveOps.{suggest,stems}.morphlm`, and add optional `StemChoice.suggestedGlosses` and `StemChoice.likelyProperNoun` fields (omitted when absent) (ADR 0038, #2081).
- Emit a non-fatal `fwdata.missing-writing-system-ldml` warning when a `.fwdata` project or `.fwbackup` archive lacks an LDML file for its default vernacular writing system, without changing `writing_systems_read` completeness semantics (#2082). In `grammar-health`, project-settings warnings like `fwdata.missing-writing-system-ldml` emit `fieldworks.guid: null`, widening the Motif contract pin shape from `"string"` to `"null|string"`.
- Make `sigterm_mid_run` tests in `pg-cli` synchronize deterministically via a `--out` FIFO on Linux (#1559).
- Pass cooperative cancellation/deadline polling and a 250,000-step per-candidate cap into `suggest` and `classify` screening (`Screen::screen_with_stop` and `ScreenSession::screen_rejects_over`) so slow candidate screens stop promptly within the request deadline and fall back conservatively to `check` instead of overshooting or falsely rejecting words.

## 0.63.0

Released 2026-12-30.

### Breaking and format changes

- Add opt-in `ParseOptions::refuse_listed_stem_guesses` (off by default) to drop guessed roots whose case-sensitive NFD surface form matches a listed or overlay-supplied stem allomorph, and report each refusal in the new `ParseOutcome::refused_listed_stem_guesses` field (#2043). Clients constructing `ParseOutcome` literals must initialize `refused_listed_stem_guesses`.
- Compound non-head depth check now requires `member_can_finish` before reporting a word capped, and reports the fixed depth bound explicitly as `depth_capped` (`depthCapped` in JSON verdicts and CLI completion metadata, `LimitReason::DepthCapped`, `FailureStatus::DepthCap`, `depth_limit` in diagnostic evidence and `record-v1.schema.json`) while keeping `capped` true for compatibility; Rust callers constructing `ParseOutcome`, `StopReasons`, or `WordVerdict` must initialize `depth_capped`, and exhaustive matches on `LimitReason` or `FailureStatus` must handle the new variant (#2053)

### Parse results may change

- Backtrack a greedy longest-match segment when it ends immediately before a combining mark (`ccc != 0`) and strands that mark, while keeping standalone combining-mark phonemes on the greedy longest match and leaving non-combining greedy failures unchanged (#1656)

### Changes

- Add optional `language` and `grammarId` primary-grammar selectors to `classify` so multi-grammar sessions route the primary check, script/inventory check, and bounded similarity to the selected grammar slot and treat all other loaded grammar slots as `other-language` siblings, failing closed with `grammar_required` when omitted for sessions holding multiple grammars (#1534).
- Merge contiguous far-side environment passes of one FieldWorks affix allomorph into a single compiled `AffixAllomorphDef` carrying all of their environments and `env_guids`, avoiding duplicate analysis work while keeping near-side passes, empty-environment passes, and free-fluctuation boundaries intact (#1536).
- Load each grammar independently on `pangloss serve` startup so one failing grammar no longer tears down a multi-grammar session (#1537). When at least one grammar loads, failures are reported in the optional `ready.failedGrammars` array (`{path, grammarId?, languages?, code, message}`, omitted when empty); when zero grammars load, startup remains `fatal` (`grammar_load_failed`).
- Add optional `grammarInputsStamps` (`grammarId -> per-grammar inputsStamp`) on `check` and `classify` replies so multi-grammar hosts can invalidate cached verdicts for only the grammar whose inputs changed while keeping session-wide `inputsStamp` unchanged (#1538).
- Supplied-lexicon reconciliation now resolves missing class signatures by matching part of speech and inflection class, automatically rebinding unique successors (keeping entries `Active`) and reporting `reboundStems`, `unresolvedSignatures` (0 or 2+ candidates), and `likelyDuplicates` (active entries matching an official entry's NFC-normalized form under a different id) as optional fields on `ReconciliationReport` and `LexiconAnswer` (#1829)
- `import` carries display-only `Description` text for phonemes, natural classes and phonological rules under `phonology.descriptions` (excluded from `grammar_hash` and `grammar_digest`), and adds `--no-provenance` (experimental) to omit `conversionProvenance` for smaller snapshots; `--digest --no-provenance` is a usage error (exit 2) (#1832)
- `.pgpack` `META` `lexiconCatalog` now stores interned stem inflection-class and morphosyntactic-feature tables (referenced labels and deduplicated `featureSets`), `lexiconEntry` exposes optional `msas[].inflectionClass` and `msas[].features` with names/abbreviations on `.fwdata`/`.fwbackup`/`.pgpack`, and `parse` with `traceDetails: true` populates morpheme display fields and stem `inflectionClass`/`features` from `META` `lexiconCatalog` while keeping older packs loading cleanly (#1838).
- Skip affix rules in a stratum whose every allomorph requires a segment absent from the post-phonology shape and unrestorable by any live impure rule in that stratum, and propagate unreachable syntactic categories and compounding MPR features across affix and compounding rules (including bare and affixed non-heads). Keeps full trace, rejection-recorder, and external/guessed-root soundness intact.
- Add the read-only `wordStates` serve op and pure `classify_word_states` helper (`pangloss.word-states` v1) to classify and count a text's words in one run across `setAside`, `parses`, `needsStem`, `unfinished`, `grammarGap`, and `notJudged` (#1851). Supports counting from finished parse rows with strict provenance-digest verification or running live against the loaded grammar and supplied lexicon without treating `accepted`/`ignored` word-list entries as parsed.
- `pangloss export-fwmd` now supports `--kind guide`, `issues`, `links`, and `project` to deterministically export Grammar Guide sections, open Motif issues, and the bidirectional link list (with dangling-link reporting and validation) from `.fwdata` and `.fwbackup` projects (#1877).
- `pangloss export-fwmd --kind project` now includes interlinear texts (`texts/<guid>.fw.md`, `texts`, and `missingTargets`), and `--kind links` / `--kind project` now extract links from texts and stored analyses (authored `silfw://` links, structural `text-analysis` / `text-entry` links, dangling text references, and derived `shared-morpheme` links between analyses and Grammar Guide sections) (#1877).
- Added optional `accept_without_suggest` list (`+Use/SpellNoSugg` analogue) and `[overrides]` (`misspelled -> intended` Tier-0 correction map) to `pangloss-word-lists/v2` documents (#2001). Forms in `accept_without_suggest` are accepted by `check` (`status: "accepted"`, `source: "wordlist"`) while excluded from `suggest` (vouched scans, edit-1/edit-2, costed, dictionary, and capitalized forms). Entries in `[overrides]` run in O(1) at Tier-0 ahead of edit-1 candidates with locale-aware case folding, casing adaptation, `never_offered` / `accept_without_suggest` suppression, and `check`/vouched target validation across both grammar and dictionary sources. `wordLists` `mode: "patch"` accepts `list: "acceptWithoutSuggest"` and preserves `[overrides]`. `wordLists` answers emit optional `acceptWithoutSuggest` and `overrides` counts when non-zero.
- Raise `MAX_SCREEN_TABLE_STATES` in `suggest`/`classify`'s compiled-screen cost gate from `8_192` to `65_536` so compiled screens for `tur` (13.6k states), `ceb` (14.5k), `swh` (14.6k), `sme` (16.1k), and `isl` (26.6k) stay `used` instead of flipping to `tooCostly` (#2002).
- Add opt-in `--refuse-listed-stem-guesses` to `parse`, `batch`, and `serve` (refused with exit 2 when guessing is off), emit optional `refusedListedStemGuesses` on `pangloss.trace-details` (`result.refusedListedStemGuesses`), `pangloss.parse-analysis` NDJSON rows, and `serve` `parse` replies (omitted when off or empty), and document case-sensitive NFD matching in `--help` / `--describe` (#2043).
- Include `lexicon.homographNumbers` and `lexicon.missingLexemeForms` in `Snapshot::grammar_digest()` when `morphology.parserParameters.strata` is set (keeping them out when `Strata` is unset or blank so default-strata digests stay unchanged) so Strata-matching changes invalidate digest-keyed caches (#2064).
- `why-not --expect-json` accepts `choice.guid.allomorph_guid` (a FieldWorks `MoForm` GUID, matching any compiled pass of that form on the morpheme) and optional 0-based `choice.guid.allomorph_pass` to narrow it to one compiled pass; `pangloss --describe` advertises `interfaces.whyNot.expectAllomorphGuid: true` (#932).

## 0.62.0

Released 2026-12-30.

### Breaking and format changes

- Standardized `pg-wasm` grammar and session builder errors, normalized service `describe()` metadata, and derived real `JsonSchema` for `Sem*` and `SemOp` IR types (#1985, #1929):
  - `PanGlossGrammar` constructors (`new`, `withoutWorkLimits`, `withWordMemCapMib`) now throw structured `{code, message, details}` errors instead of plain strings; `PanGlossSessionBuilder.withWordMemCapMib` checks for address-space overflow at `build` time with `bad_request`.
  - `docs/formats/pangloss-service.schema.json` and `packages/service-types/index.d.ts` now emit typed `Sem*` unions and `SemOp[]` instead of untyped `string`/`{}[]` stubs; `PersonSpec.person` is now optional and typed `person?: SemPerson | null`.
  - `describe()` on `classificationMatrix`, `classificationGuide`, `generate`, `effects`, and `match` now includes `version`, `readOnly`, `request`, and `errors` (keeping legacy keys `requestFields` and `errorCodes`), enforced by `pg-service` registry tests for all described ops except `parse`.

### Parse results may change

- `generate`: promote dual-compiled clitic `MoStemMsa` entries in `morphemes[]` (when `ruleId` and `formGuid` are omitted) to their unique clitic affix-process rule unless an authored compounding rule can actually take that entry as a non-head (matching `non_head_required_syn_fs` and `non_head_prod_restrictions_mpr`, or setting `inflect_before_compounding` / `derive_before_compounding`), instead of disabling clitic promotion grammar-wide whenever any authored compounding rule exists (#1985)
- Collapsed the legacy `pg-translate` pipeline (`meaning`, `english`, `sem_op_map`, `node_builder_legacy`, and `can_use_node_pipeline`) onto the single `MeaningNode` pipeline with a direct `label_ops` parser, unified pronoun/`be`/POS helpers, and keyed `WfiGloss` storage in `pg_translate::Lexicon` by `(surface_nfc, Option<analysis_signature>)` with surface-only fallback for legacy catalogs so homographs with different analyses do not collide (#1985).
- Match FieldWorks `ILexEntry.ShortName` when naming affix rules and resolving `<Strata>` entries (#2027): use only the default vernacular writing system (citation form, else lexeme form, else first alternate form, else `???`), add `MoMorphType` affix markers only when the default-WS citation form is absent, and append positive homograph numbers.

### Changes

- Unsupported-rule overlap checks now delegate class membership to `segment::nat_class_cd_set_with_constraints` (omitting alpha-targeted features so variables override class constraints and defaulted lanes match `SharedFeatures` like C# HermitCrab), bind alpha variables jointly across input and output, and reject empty slots when no variables are present; `pangloss rule-diagnostics` reports every distinct declined shape for a rule with several subrules (#1845)
- Skip candidate `<PhoneticOutput>` blocks that reference out-of-scope `<AlphaVariable variableFeature="..."/>` ids when generating `RhsOther` edits in `cascade_phon_edit_differential`, dropping unloadable edits from 21/1068 (24/986 on the 2026-12-29/30 nightlies) to 0/1068 (#1887).
- Generalized `RequiredRootGate` to prune copy and stem-changing derivational affixes per rule with POS-aware reachability and family-sibling unioning (#1899)
  - Supports both `PreUnapply` checks on `copies_whole_input` rules (including segment-inserting affixes) and `PostUnapply` checks on stem-changing rules (such as `ModifyFromInput`), checking `o.shape` in `StratumAnalyzer` after unapplication so `ShapeGraph` stays pure.
  - Replaces whole-stratum `affix_keeps`/`given` bailouts with per-rule POS reachability (`pos_reach` backward closure and `max_apps` handling), checks `w.shape` when an opaque rule can run above a `PreUnapply` rule, and replaces the whole-stratum `family_below` bailout with same-or-earlier-stratum family-sibling bit unioning.
- `deriveBeforeCompounding` now tracks the first member's required MPR features (`non_head_prod_restrictions_mpr`) backward through rule outputs and `Overwrite` groups in `Chains` and `readings_of`, pruning stems that cannot satisfy the restriction after non-producing or overwriting derivational rules while preserving exact results for `blockable` family entries (#1903).
- Enforce a shared aggregate optional-memo pool cap on `WorkBudget` (partitioned equally across the four `OptionalGenCache` tables so siblings never starve or deadlock), report memo-only peak bytes in `memo_overflow()`, and migrate `AffixedMemo` and `SplitMemo` onto `OptionalGenCache` with `memo_capped` overflow signaling and byte release on drop (#1914, #1985).
- Support `timeoutMs: 0` in `suggest` to disable the wall-clock deadline while keeping `maxCandidates`/`maxEdits` deterministic bounds (#1922).
- Add public `pg_cli::speller_bench` library module (`SpellerBenchConfig`, `SpellerBenchReport`, `SpellerBenchError`, `validate_config`, `run_speller_bench`) and `pangloss speller-bench` CLI subcommand emitting aggregate-only `camelCase` JSON (`schema: "pangloss.spellerBench"`, integer `schemaVersion: 1`) across coverage, false-accept rate, seeded suggest tiers (`tier0`, `d1_kbd`, `d1_rand`, `d2`, `rare_inflected_d1`), Unicode fuzz cases, and optional built-in Spellbook Hunspell incumbent comparison; adds `speller-bench` to `pangloss --describe` (Motif contract regenerated) (#1922).
- Analysis now tracks `needs_partial` when a final template unapplies after a non-template rule in a partial-rule grammar and prunes paths whose shape or remaining strata cannot unapply any synthesis-partial rule (`PartialRuleLookAhead`), skipping dead branches, lookup, and root guessing (#1953).
- `scripts_from_bcp47`: inspect only the RFC 5646 script subtag position (after the primary language and up to three 3-letter extlangs), returning empty instead of reading a 4-letter subtag after a region, variant, or `x-` private-use prefix (#1985)
- Harden `.fwbackup` import and `.fw.md` export (`pg-fwdata`, `pg-fwmd`, `exportFwmd`) (#1985):
  - Cap uncompressed `.fwdata` (512 MiB) and LDML (16 MiB) entries when reading `.fwbackup` archives and reopen the matched `.fwdata` entry by index.
  - Preserve repeated morpheme occurrences when `exportFwmd`'s `parseMissing` projects parsed words.
  - Reject Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`) in `pg_fwmd::is_safe_guid`.
  - Escape tabs, ASCII/C1 control characters, and Unicode line separators (`U+2028`, `U+2029`) in `.fw.md` YAML front-matter strings.
- `pg-service`: precompute `CostTable::cheapest_edit()` as O(1), remove the redundant static cost-table cache from `CostTableWire::validate()`, stream canonical JSON directly into SHA-256 and reuse the stored hash in `predict`, key `SuggestKey::cost_table` by content hash instead of `id@version` (ADR 0022), filter `never_offered` dictionary suggestions before `maxSuggestions` truncation, and check every reading length in `suggest_words` length prefiltering (#1985)
- `suggest` root n-gram fallback and `ball.edit2`: include active supplied roots and exclude wholly suppressed official roots via a revision-keyed overlay delta, key the base index by casing (`None` vs Turkic) and search all `candidates::readings`, normalize splice boundaries with `join_nfd`, honor cancellation/deadlines inside Pass C, thread `edit1` + `structured_d2` `seen_d2` from both costed and uncosted paths, report `complete: false` with `stopReason: "work_limit"` and `limits: ["root_ngram_capped"]` when any hard cap is hit, and select the top `pool_cap` `ball.edit2` survivors before sorting (#1985)
- Removed the `translate` Cargo feature so `pg-translate` is always enabled in `pg-service`, `pg-cli`, `pg-ffi`, and `pg-wasm` (clearing the `cost_bounds` warning, #1926).
- Eliminated redundant analysis/occurrence projections on translated `parse` requests by adding `pg_parse::project_parse_analysis_with_occurrences` and reusing its projected occurrences in `translation_of` (1x per analysis instead of 4x), and in `BatchTranslator::translate` (1x instead of 2x).
- Included entry and allomorph `morph_type` in `CatalogLexicon::compute_translation_revision` so changing affix placement invalidates cached translations.
- `pg-rules`: eliminate duplicate `exclude_anywhere::reject_rule` calls on the non-tree `Attempt::Full` analysis path, avoid heap `Vec` allocations and repeated trail scans in `ExcludeAnywhereIndex`, and pass `active_recorder` to `skip_allomorph` (recording `note_skipped_replay` when saturated) (#1985)
- `queryWords`: respect request cancellation and deadlines during screen query building (`bounds.interrupt()`), guard `PreparedQuerySlot` stores against `set_cache_profile` races with a generation counter and `table_limit` check, and cache compiled `env_gate` environments on `PreparedQuery` with retained-byte accounting (#1985)
- Eliminate duplicate `.fwdata`/`.fwbackup` parsing in `pangloss export-fwmd --parse-missing` and align internal `pg-fwdata`/`pg-fwmd` helpers (#1985):
  - Add `pg_fwdata::FwdataRtObserver` / `import_file_lean_observing` and `pg_fwmd::GraphBuilder` / `export_texts_from_builder` so `--parse-missing` parses the project XML once while keeping ADR 0037 crate boundaries intact.
  - Reopen `.fwbackup` `.fwdata` entries by scanned index in `pg-fwmd` and share case-insensitive top-level `.fwdata` matching and size-limit error formatting in `pg-fwdata`.
  - Deduplicate `parse_fw_bool`, `canonical_guid_or_lower`, and `best_alt_opt` inside `pg-fwdata`.
- Fixed `constrain` with `order: "surface"` so rooted surface walks keep optional and required template suffix slots and pending derivational suffix chains visible behind outer prefixes, both before and after trailing suffixes, and so `pruneDeadEnds: true` validates pending-prefix completion without false-stripping live suffix edges (#1988).
- Export optional FieldWorks `CmSemanticDomain` metadata from `pg-fwdata` into `pg-snapshot` (`semanticDomains` and `senseSemanticDomains`), preserving hierarchy parents and per-writing-system abbreviations/names with zero JSON overhead when senses have no domains and no change to `grammar_hash` or `grammar_digest` (#1989).
- Added `SensePreference`, `TranslateOptions`, `translate_with_options`, and `translate_word_with_options` to `pg-translate` so callers can pass an optional ASCII case-insensitive `sense_guid` override or finite per-sense `sense_scores` map for contextual sense ranking while keeping default behavior unchanged (#1990).
- Prioritize `BallFilter` edit-2 verification by vouched status and NFC surface prior hints, and bound dynamic stage-2 early stop using `CandidateScorer::max_prior_bonus` / `max_frequency_swing` with a safe fallback for unbounded or non-finite priors (#2000).
- `pg-service`: add `O(L)` space-joined word-split candidates (`u + " " + v`) for run-together words of 4+ base+mark clusters, cap Tier-0 diacritic tail-fill after the first chunk when `1 <= found < max` while reporting `complete: false` (`work_limit`, `diacritic_variants_capped`), and keep phonetic tiers 5/15 cleanly reserved (#2000)
- `suggest` fallback ladder parity: run `structured_d2` ahead of brute-force `CostedTier2` on costed `ball_limited` queries, and relax `maybe_run_root_ngram` to fill remaining slots while `found.len() < max` and filter costed candidates individually against `maxCost` (#2000)
- Screen compilation widens individual phonology rules with more than 64 subrules via a sound optional widening ladder (dropping one environment side with deduplication, then dropping both environments if still over budget) and records them in `Accounting::widened_phonology`, while `suggest`/`classify` replace the raw 64-subrule cliff with a deterministic compiled-screen cost gate over distinct table bytes, max table states, and layer count (#2002).
- Skip `ball_screen(2)` and edit-2 settling on costed `suggest` queries when edit-1 already settled the answer under `obeys_triangle_inequality` tables or when no held edit-1 hit exceeds the two-step cost floor (including `min_confusable`) and no edit-1 candidate exceeds `maxCost` (#2003)
- Advance `conformance.commit` to `dea01cd` (`fpc#350`, all 41 `del-reapps-*` variant `reference-defect` rows) and read `conformance/status.yaml` plus `words.yaml` `expect_crash: true` metadata directly in `rust/tools/run-conformance.sh`, shrinking `known-conformance-divergences.txt` from 36 entries to 1 and `pangloss_expectations` in `oracle-conformance-known-divergences.json` from 32 entries to 3 (#2014).
- Leave `lexicon.entries[].citationForm` out of `Snapshot::grammar_digest()` when `morphology.parserParameters.strata` is absent or blank (keeping it when `Strata` is set), and bump `GRAMMAR_DIGEST_SEMANTICS` to `snapshot-grammar-sha256-v2` so citation-form edits no longer invalidate grammar digests for default-strata projects (#2019).
- Fixed six `pg-translate` / translation bugs: preserve human-approved `WfiGloss` readings when `name: true` on unparsed words, preserve `explain`/`uncertain`/`not_said`/`dropped`/`per_analysis` metadata and prepend `WordGloss` entries to `ir_readings` in `translate_word`, interleave prefixes and suffixes inside-out so outer prefix inflections scope outside inner suffix derivations (`PL-sing-AGENT`), stop doubling patient pronouns in passive+causative clauses, normalize ASCII case in `word_forms::rule` while preserving capitalization, and cap `matching::covers` search expansions (`MAX_COVER_STEPS`) with a conservative `tie: true` fallback.

## 0.61.0

Released 2026-12-30.

- `suggest`: derive the cache key's casing locale from the queried grammar/spelling source rather than always slot 0, and preserve Greek combining iota subscript (`U+0345`) when titlecasing the first letter instead of uppercasing it to capital iota (#1880)
- Browser wasm compiler guard: expand `wasm-size-budget.js guard` beyond `compile/pipeline.rs` to cover compiler entry/module symbols and `pg_load::load::compile_snapshot`, run the guard on `release.yml`'s `pack-gzip` bundle, assert both guards in `linux-containment-ci.tests.ps1`, replace the two intra-doc links in `pg-load/src/load.rs` with backticks, and update `docs/development/wasm-size-budget.md` to reflect that `release.yml` publishes `pangloss-wasm-web.tar.gz` (#1909)
- `queryWords`: cache the last built prepared query screen (`PreparedQueryCache` with forkable `QuerySet`s and `WitnessIndex`) per grammar slot, keyed by screen identity, lexicon revision, added-stems flag, universe, and query specs, so repeated chunked `queryWords` calls reuse it without rebuilding (#1883)
- Shared two-generation bounded optional memo cache (`OptionalGenCache`) in `pg-fst::work::memo` with glibc-chunk table accounting, `WorkBudget::try_charge_optional` tracking, rollover telemetry (`MemoTable`, `MemoOverflow`), and `memo_cap_bytes` config (default 1 MiB per table).
- `ParseOutcome` now exposes `memo_capped` and `memo_overflow` when any optional memo table rolls over or refuses a charge, without changing parse results.
- Migrated `RootAnswers` (previously 4 MiB, un-evicted) and `RootSearchCache` (previously unbudgeted against `WorkBudget`) onto `OptionalGenCache`.
- Support optional multi-character `confusables` rewrite pairs on `CostTable` and rank matching rewrites ahead of generic edits in `suggest` (#1942); `lexiconSearch` and `predict` reject non-empty `confusables` with `bad_request`.
- Add an O(L) structured d=2 fast-path (`longswapchar`, `movechar`, `doubletwochars`) in `suggest` when `maxEdits >= 2` and the screen is unavailable or the edit-2 ball hits a cap or time slice (#1946).
- `suggest` now adds a cached grammar-native character n-gram root fallback (with affix-margin stripping/re-attachment and surface prefix/suffix splicing, every candidate verified through HermitCrab) when `maxEdits >= 2`, screening prevents exhaustive edit-2 (e.g. `screen: "tooCostly"` or `"refused"`), and earlier tiers found no suggestion, without changing `maxEditsApplied` or adding external wordlists (#1946).
- `constrain`: add optional `pruneDeadEnds` (bounded co-accessibility lookahead, depth 8 / 128 states), deterministic 16-char lowercase hex FNV-1a 64-bit `stateHash` (omitted when `valid: false` or stopped), compound `nonHeadPos`/`nonHeadSide` (`"left" | "right"`), `boundRoot` for `stemClass` selectors (rejected with `root` or without `stemClass`), no-root `surface` `compatibleStemClasses` when `canTakeRoot: true`, and incremental `surface` support for suffix-derivation + outer-prefix words (#1964)
- `constrainBatch`: add read-only serve-only op evaluating up to 1,000 `constrain` requests against a single borrowed grammar slot (`bad_request` reason `too_many_requests` above the cap) (#1964)

## 0.60.0

Released 2026-12-30.

### Parse results may change

- `generate`: resolve dual-compiled clitic `MoStemMsa` entries in `morphemes[]` (when `ruleId` and `formGuid` are omitted) to their unique clitic affix-process rule (`role: "rule"`) when the grammar has no authored compounding rules (ignoring synthesized default compounding rules and inflectional-type variants), keeping `msa_not_owned_by_entry`, enclitic-as-root, `formGuid`, and authored compounding `NonHead` behavior unchanged (#1928)

### Changes

- Added interlinear FieldWorks text `.fw.md` export via the native-only `pg-fwmd` crate, the `pangloss export-fwmd` CLI subcommand (`pangloss.export-fwmd` v1), and the `exportFwmd` `pg-service` op (#1877).
  - Streams `.fwdata` and `.fwbackup` projects on demand without keeping the XML DOM on `Session` or adding `pg-fwmd` to `pg-wasm`.
  - Emits deterministic LF `.fw.md` with `{.gloss}` row order `tx mb lc ge ps wg wc ap ft lt nt wa am ms sn`, optional `--parse-missing` / `parseMissing`, and structured `staleTargets` / `missingTargets` diagnostics.
- `pangloss batch --analyses` now accepts experimental `--translate[=explain|ir]`, `--name`, and `--include-wfi-glosses`, emitting the `TranslationAnswer` shape under each parsed row's `translation` member (omitted on screened and `notParsed` rows), forwarding `--lexicon` `glossLanguage`, and validating occurrence projection so reading indices stay aligned (#1932).
- Re-enable the `pg-service/translate` feature in `pg-wasm`, restoring `parse` with `translation` in browser WebAssembly builds (#1933).
- `parse --trace-details` (and `serve parse` with `traceDetails`) now reports the template slot actually filled by a multi-slot affix in both `morph.slot` and `msa.slot`, falling back to the sole slot for single-slot MSAs and `null` when multiple slots could apply with no unambiguous template slot assignment; `msa.slots` still lists every declared slot (#1939).
- Add CLDR release-42 Icelandic (`is-windows`) keyboard layout (`is`, `isl`) and script-level Latin QWERTY (`Latn` -> `en-windows`, uncertain) fallback for `sw`, `swh`, `ceb`, `id`, `ms`, `fil`, and other Latin-script tags lacking a language-specific CLDR layout (#1942).
- `suggest` now iterates `BallFilter::words` directly at edit-2 in both uncosted and costed searches instead of enumerating blind `Tier2`/`CostedTier2` strings, and computes exact weighted 2-edit costs and edit-1 lowerings via a delete-1 index over `edit1.parents` (#1943).
- `suggest` no longer charges screened-out misses against `maxCandidates` (`candidatesTried`); fallback per-candidate screening enforces its own bounded screen cap so HermitCrab verification is not starved by misses (#1943).
- `suggest` now skips edit-2 cleanly when accepted script, tier0, or edit-1 hits are guaranteed to outrank every edit-2 candidate under the active weights, marking the answer `complete: true` so `SuggestCache` keeps it instead of burning the deadline on filler (#1945).
- Treat Indic virama/pulli marks (`ccc=9`) as standalone edit units in `letter_edit::units` and `suggest`'s alphabet so pulli edits are single keystrokes matching CLDR keyboard cost tables and Tamil's edit alphabet avoids compound consonant+pulli bloat (#1944).
- `pangloss batch` accepts `--morpher-settings <path>` to apply PROTOCOL.md section 8 `morpher.json` settings (keeping the 5-column adapter TSV contract), and `rust/tools/run-conformance.sh` declares the `morpher-settings` capability using `{morpher}` (#1961).
- `constrain`: cache the immutable rule/slot/sense index once per grammar slot (`OnceLock<ConstrainGrammarCache>`) and add optional `compact: true` to omit `forms`, `gloss`, `features`, and `senseGuid` from `nextMorphemes[]` without computing them (#1963)
- `generate`: accept optional `ruleId` on `morphemes[]` matching `constrain`'s `nextMorphemes[].ruleId` (disambiguating multi-rule MSAs; cross-checked against `entryGuid`/`msaGuid`/`msaClass` when both are sent, with `bad_request` reasons `unknown_rule` and `rule_identity_mismatch`) and document that `constrain(order="firing")` is inner-to-outer while `generate` expects `reversed(firing)` (#1965)
- Speed up `facts` and `grammar-health --facts-out` SQLite export by writing fresh temp databases with in-memory journaling and `synchronous=OFF` before atomic sync/rename, parsing Snapshot JSON once, and emitting canonical JCS keys directly without intermediate `serde_json::Value` trees (output bytes unchanged).

## 0.59.0

Released 2026-12-29.

### Parse results may change

- Where a deletion rule removes a segment found only in suffixes, the parser now restores it only where the rest of the word can follow it, and holds the restored segments of one gap together as one set of sounds, so words with many possible restorations take much less work. It does so only for a grammar without phonological features and metathesis, where every rule changes one segment, joins several into one, or inserts one segment at every place at once, and every affix and compound leaves its base in one unchanged piece. For such a grammar every reading found before is still found, and some readings the grammar generates that HermitCrab misses are found too, such as a suffix `-yay` deleted by two rules in turn. A word near the work cap can be cut that was not before, and the other way round; a cut word is reported as incomplete, as always. A new info diagnostic, `grammar.rule.deletion-tail-filter`, says whether this acts on a grammar, or which single rule stops it (#1556).
- A null affix that requires an exception feature, such as the one an irregular form type puts in an obligatory slot, is no longer unapplied on a word in which no root has that feature; readings are unchanged and such grammars take fewer work steps (#1820)
- A word is no longer lost when a rule's left environment can give an alpha variable two values and the right environment accepts only one of them: analysis tries each value. Words that HermitCrab parses are found again, and a few that HermitCrab generates but cannot parse are found too (sillsdev/machine#745) (#1873)
- A segment natural class in a character table of more than 63 definitions is matched as one constraint in analysis and in alpha-variable environments, which takes fewer work steps (#1873)
- Words built by a phonological rule that applies all at once are now read where HermitCrab reads them: when its sounds have no phonological features, and when it compares alpha-variable polarity or a string of segments in its environment (#1893).
- Words are now read where one part of a phonological rule must reuse a sound that another part of the same rule already undid, as HermitCrab reads them (#1894).
- **Readings can change for grammars whose sounds have phonological features: compare your whole word list once.** A natural class listed by its sounds now matches what FieldWorks's parser matches: every sound that fits the feature values of the listed ones, not only the listed ones (#1895)
  - Some words gain a reading and some lose one; grammars whose sounds have no features read as before
  - If one listed sound has no features, the class matches every sound
  - A load warning, `grammar.natclass.matches-unlisted`, names each such class, the sounds that come in and the rules that use it
  - Motif sees these warnings in the `diagnostics` of `serve`'s ready reply; `match` with `segmentTest: identity` still matches only the listed sounds, and the default test matches them as rules do, environments included
- A circumfixed or reduplicated word no longer loses a reading when phonological rules may have inserted or deleted segments in different places of two candidate stems: PanGloss drops a candidate only when one it keeps accepts everything the dropped one accepts. hc.dll still loses such readings (sillsdev/machine#749). (#1904)

### Changes

- `parse` takes `translation: true` with `analyses: true`, and the CLI `parse --translate`: a parsed word shows the meaning of the lexicon entry its pieces are linked to, else a hyphenated literal reading (#1865)
  - A grammar compiled from a FieldWorks project keeps each entry's complex-form links and abstract lexeme form in its lexicon catalog; a pack made before answers `unavailable` and needs to be made again
  - Motif sees only additions in `--describe`: the `parse` flag `--translate`, and on the serve `parse` op the request field `translation` with `defaultTranslation: false` and its description; no version changes
- `parse --translate` and `translation: true` compose a plain English phrase for an inflected word, such as "I sang" or "planks", from the sense and the Leipzig or FieldWorks labels of its affixes; a label without wording is named in `notSaid` and never printed (#1867)
  - A literal reading is no row when another reading of the same stem says every piece; its analysis is listed under `leftOut`
  - A derivational affix without an entry is now named in `notSaid`
  - Motif sees a new `--describe` text for the serve `parse` field `translation`; in the answer, `leftOut`, the `source` value `composed` and the `notSaid` reason `unknown-label` are added; no version changes
- A grammar compiled from a FieldWorks project keeps the irregular English forms of its glosses in its lexicon catalog, from a table of Wikidata lexeme forms (CC0) with corrections of our own, for word translation to use (#1867)
  - `grammarId` does not change with that table; a pack made before has no forms, and a word added at run time takes the spelling rules' forms
- Word translation Slice 3 compiles FieldWorks `CatalogSourceId` and `FsFeatStruc` features (including `FsFeatStrucType`, `GlossAbbreviation`, agreement containers `cSubjAgr`/`cObjAgr`/`cPossessorAgr`/`cErgAgr`/`cAbsAgr`, and portmanteau `FsSymFeatVal` values), an optional flat whole-label override map, and a POS-aware GOLD/UniMorph/Leipzig fallback table (covering verified `EticGlossList.xml` gaps) into versioned numeric `SemOp` bundles (`irSchemaVersion: 1`) on `CatalogLexicon` without changing `grammarId` (#1868)
  - `parse` accepts `translation: true | "explain" | "ir"` and the CLI accepts `--translate`, `--translate=explain`, and native/CLI-only `--translate=ir`.
  - `"explain"` emits full per-piece provenance (`said`, `covered-by-entry`, `transparent-concord`, `dropped`, `not-said`), named ties, and typed `errorReason` codes (`unmapped-tag`, `missing-fw-gloss`, `unsupported-derivation`, `slot-conflict`, `ambiguous-tag`).
  - `"ir"` emits `irSchemaVersion: 1`, `translationRevision`, and gloss-independent `irReadings` carrying compiled `Vec<SemOp>` per piece plus `readingId`, `source`, `isUncertain`, `nUnmappedTags`, `nSlotConflicts`, and optional `complexFormId`.
  - `pg-wasm` remains free of the compile-time `SemOp` tables and IR output.
- Word translation Slice 4 replaces the flat slot-based phrase builder with a recursive, gloss-independent `MeaningNode` IR and a single three-tier English realizer, and adds opt-in proper-name support (#1869, #1879)
  - `pg-translate` builds scoped `MeaningNode` trees inside-out from compiled `SemOp`s and `MoDerivAffMsa` `From/ToPOS` transitions (`node_builder`), supporting stacked nominals/cases, copula-on-noun/adjective, paired circumfixes without `AffixOrder` doubt, modals, evidentials, symmetrical voice, single-affix derivations, and valence plus one category-changing derivation (`MAX_DERIV_DEPTH = 1`).
  - `realize::realize_node` is now the single English realizer for both the `MeaningNode` path and legacy/runtime-gloss `Meaning` paths (`english::phrase` delegates via `meaning_to_node`). Unmapped inflectional pieces in `Source::Literal` emit bracketed markers instead of silently dropping.
  - `IrReading` adds optional gloss-independent `meaningNode`, `realizationTier`, `concordAbsorbed`, and `buildConflicts` fields on native/CLI `--translate=ir` builds (`pg-wasm` stays free of `MeaningNode` tables and IR output).
  - `parse` adds optional `name: true` (CLI `--name`), returning an unparsed word's surface form unchanged with `source: "name"` (`#1879`). Parsed proper nouns preserve capitalization, absorb definiteness, and avoid plural spelling rules.
- Word translation Slice 5 adds opt-in import and precedence for human-approved FieldWorks `WfiGloss` entries without changing `grammarId` or default behavior (#1871)
  - `pg-fwdata` retains `CmAgent` and `WfiGloss` (without retaining empty `CmAgentEvaluation` records) and extracts human-approved wordform glosses via `CmAgent` (`Human == true`) -> `Approves` -> `WfiAnalysis.Evaluations` -> `Meanings` -> `WfiGloss.Form` in analysis writing systems, skipping unapproved parser-only analyses and empty forms.
  - `Snapshot` and `CatalogLexicon` gain optional `wfiGlosses` (`BTreeMap<String, Vec<String>>`, omitted when empty). `Snapshot::grammar_hash` (`grammarId`) is strictly invariant. `CatalogLexicon.wfi_glosses` is populated and folded into `translationRevision` only when opted in (`include_wfi_glosses: true`) and non-empty.
  - `parse` adds optional `includeWfiGlosses` (default `false`, requires `translation`), and the CLI adds `--include-wfi-glosses` on `parse` (requires `--translate`) and `pack`. When opted in, human-approved `word-gloss` readings precede `entry`, `composed`, and `literal` readings in deterministic deduped order.
- The browser build is about 230 KB smaller compressed (about 1.2 MB raw): it no longer carries the FieldWorks snapshot compiler, which no browser call can reach. No export changes (#1905)
- Hunspell dictionaries using `FLAG num` with numeric flag `0` (such as standard `tr_TR`) now load by remapping flag `0` to an unused flag before passing the dictionary to Spellbook (#1921)
- Fix word-translation ranking, English realization, label parsing, analysis-index alignment, and add `translationRevision` on `CatalogLexicon` (#1923)
  - Cross-stem literal readings keep natural fewest-pieces-first order instead of unconditionally sorting behind composed or entry readings of a different stem; same-stem literals still move to `leftOut`
  - Requesting `translation: true` now produces `morphOccurrences`, and failed occurrence projections are skipped identically on the wire array and translation input so `translation.readings[].analyses` indices never drift
  - Nouns attach a loose number to an owner that has a person without a number (`["1", "PL"]` gives `"our plank"` instead of `"my planks"`), closed-class English modal verb stems no longer take regular `-s`/`-ed`/`-ing`, and `"not <verb>"` glosses negate with `do`-support or auxiliary placement instead of inflecting `"not"`
  - Label parsing supports `+` as a separator and mixed-case multi-part Leipzig/UniMorph tags (`Sg+Nom`, `Pl+Com`) while keeping English-word protection, and is POS-aware so verbal `POSS` and `LOC`/`LOC.PASS` do not collide with nominal possessive or locative case
  - Unclassified affixes (`CatalogMsaKind::Affix`) stay distinct from derivational affixes (`Kind::Unclassified`) and are reported in `notSaid` without falsely raising `affix-order` doubt
  - `CatalogLexicon` now carries a deterministic `translationRevision` digest computed at compile time from translation-relevant inputs without changing `grammarId`
  - Word translation (`pg-translate`) is now gated behind the `translate` Cargo feature on `pg-service` (on by default for `pg-cli` and `pg-ffi`, off by default in `pg-wasm` to stay within the brotli budget; builds without it return `status: "unavailable"`)

## 0.58.0

Released 2026-12-29.

### Breaking and format changes

- `screen --query` answers the queries first and asks the plain screen only about words some query did not answer `no`, so it takes less than half the instructions per word (measured on North Sámi, 2,000 words); `affected` is unchanged, as is `uses` except that a row whose plain answer is `no` no longer lists a phonological query (its counts drop by that row), and a word every query answers `no` now reads `outcome: undecided` with `reason: screen.not-asked` where it read `yes` or `no` (#1847)
  - A client that reads `outcome` or `counts` from a `--query` run must read `affected` and `uses`, or run the screen without `--query`
- `suggest` and `classify` similarity leave the screen off for a grammar with a phonology rule of more than 64 subrules, where it cost more than it saved, so their suggestions stay at one edit; the answer reads `screen: tooCostly` (#1847)
- No `schemaVersion` changes: the new reason code and the new `screen` value are added to the current versions (#1847)

### Parse results may change

- An affix none of whose allomorphs can match the word's edges is now turned down before it is attempted, so words with many affix rules parse in fewer steps, and a word near a work limit may now finish; readings are unchanged (#1842)
  - `--stats` no longer counts allomorph attempts for an affix turned down this way, and counts each inverse syntactic check once where it could count it twice
  - tree traces and `--partials` are unchanged
  - `edge_index` off turns it off for comparisons
- A head-last compounding rule no longer switches the compound head check off for the whole grammar; the check also admits the roots such a rule can put to the left of the head, so words that stopped at the memory cap can finish with the same readings (#1874)

### Changes

- With a Turkish or Azerbaijani grammar or dictionary, `check`, `parse` and `screen` follow the language's casing without a text policy: `İ` is the capital of `i` and `I` of `ı`, so a wrong `I` is no longer accepted as `i` (#1824).
- For Turkish and Azerbaijani, lexicon search, stem proposals, morpheme statistics, `analyze-text`, dictionary word lists and `wordRange` now lowercase `I` to `ı` and `İ` to `i`, so a capitalised word is found, counted and highlighted like its lowercase form (#1824).
- `suggest` answers misspelled Turkish and Azerbaijani words that start with `İ`, offers `İ` words for a wrong `I`, and a cost table for such a grammar writes `İ` as `i` (#1824).
- `suggest` keeps the typed word's capitals: a title-case word gets title-case suggestions and an all-capitals word all capitals, so accepting one no longer lowercases a name or the start of a sentence (#1825).
- The screen builds again for a grammar whose phonological rule has many subrules writing the same change: those subrules share one replace rule, so the rule's construction is charged for its changes, not its subrules (#1847)
- A look-alike letter from another script (a Cyrillic `о` in a Latin word) is reported and repaired again in a project whose letters include a modifier apostrophe (U+02BC) or another letter that several scripts share (#1850).

## 0.57.0

Released 2026-12-28.

### Parse results may change

- A compounding rule with a head exception feature now drops a split when no root that has the feature can start the head it leaves, so words that reached the per-word memory cap on such a rule can finish; readings are unchanged (#1812)
  - the engine switch `compound_head_gate` turns it off for comparisons
  - `batch --partials` reports splits turned down this way as `compound-head`, up to the limit and only in the slots other summaries leave
  - a tree trace of such a word turns the gate off, so it can reach a cap that the plain parse does not
- A compound's first member is no longer rejected because an earlier stem of its entry might apply to it (#1819).
  - An earlier allomorph now blocks only when the member's features settle the choice, so entries with a conditioned stem between a stem-named one and the default parse again, and some compounds gain the stem-named or default reading.
- The compound head check stays on when a session adds stems (`lexicon` op, `batch --lexicon`), and an added stem of a class with the head feature can start a head; before, one added stem turned the check off, so words that finished without added stems reached the per-word memory cap with them (#1835)

### Changes

- A grammar with a simultaneous rule that merges two or more sounds into one, over an input that can
  overlap itself (such as `aa > d`), now gets the warning `grammar.rule.unsupported-merge-overlap`.
  Write one iterative rule per environment instead, and one per value of the feature if the input uses an
  alpha variable; some words change (`aaa` becomes `da` left to right, or `ad` right to left). Readings
  and exit codes are unchanged.
- A `batch` run with several threads writes each word's `--analyses` line before its TSV row, so a stopped run keeps every finished word; with `--stats` the lines are still written at the end (#1823)
- `queryWords` with `includeAnalyses` says which readings of a `used` word matched the query, as `matched`
  (indices into `analyses`) (#1826)
  - Neither `wordTimeoutMs` nor `maxWork` any longer stops a request before its first word is settled, so resending the rest makes
    progress (#1827)

## 0.56.1

Released 2026-12-28.

- The browser build opens the published Cebuano pack: the untrusted WASM limits are now 80 MiB of runtime, 36 MiB of metadata and 80 MiB for any unpacked section, and an unpacked-size, compression-ratio or corrupt-gzip refusal names the section that failed instead of "foma payload" (#1822)

## 0.56.0

Released 2026-12-28.

### Parse results may change

- Reduplication copy-agreement checking now reads zero-width deletion-star re-reads (`read_span`) and empty captures, aligns copies made only of optional nodes, and collapses identical adjacent trailing deletion stars during shape generation so valid `nullable-copy-partition` shapes are not evicted (#1588)
- An affix or compound rule whose consuming part re-reads a restored deletion and also matches a following restored deletion no longer drops the earlier star when the raw capture span cannot match the part without it (#1732)

### Changes

- `predict` no longer lets zero-count synthesized `preferredFrames` or `preferredClasses` candidates evict attested (`TRNG`) or open-document (`documentStats`) words from `maxCandidates`; their discounts are now bounded tie-breakers (`0.01 * UNIT` and `0.005 * UNIT`) applied only to unseen synthesized candidates, and general prefix mode reserves a bounded tail quota (`min(maxCandidates / 4, 4)` when `maxCandidates >= 4`) for unseen `preferredFrames` matches while keeping leading slots for attested/open-document words (#1545)
- Bound edit-2 `ball_screen` to half the remaining request deadline (matching edit-1, staying unbounded when no deadline is set) and thread cooperative stop callbacks through edit-ball build, NFA reduction/determinisation, pre-image product, and survivor enumeration so `suggest` respects `timeoutMs` without multi-second overshoots (#1545).
- Enable Turkish `İ`/`I` surface-word folding in `suggest_signals` for Turkish grammar sessions so `suggest` ranking matches `TRNG` v2 and open-document surface word counts (#1545).
- Fix `stage_floors[2]` to use two minimum edits (`offset[2] + scaled(2 * min_edit)`) and cap dynamic-signal Stage-2 search after `min(maxSuggestions * 4, 64)` accepted edit-2 candidates once `maxSuggestions` results are held, keeping Stage 1 exhaustive (#1545).
- Unify word splitting under a text policy across `segment`, `check` text mode, `documentStats`, and `count_texts` (#1551)
  - Policy `segmentation.joiners` and `segmentation.strippable_edge_chars` now apply in all four callers, and enabled `urls`, `emails`, and `paths_and_dates` non-word rules match whitespace-separated chunks (after trimming edge punctuation) before splitting.
  - With the default text policy (no extra joiners, no strippable edge characters, and those rules off), output is unchanged.
- `batch` caps its parallel reorder buffer at 64 MiB of pending rows; workers ahead of a slow word wait until earlier rows are written, while the next row in order never waits (#1571).
- Preserve `application` and `subsumed` on `WordAnalysis.morphOccurrences` and add opt-in surface-ordered `morphOccurrences` projection across `batch --analyses --morph-occurrences`, `parse --trace --json --trace-details --morph-occurrences`, and `serve parse` (`analyses: true` or `traceDetails: true` with `morphOccurrences: true`) so repeated affixes and compound members are preserved while default `morphs` stays HermitCrab/FieldWorks-compatible (#1676, #1671)
  - `why-not` now preserves repeated affix applications (collapsing only pieces sharing one application) when matching expected sequences.
  - Output is unchanged when `morphOccurrences` is omitted or `false`.
- `pg-service` (and therefore `pg-wasm`) now caches `templates` replies (bounded to 32 entries / 16 MiB) and finished `parse { traceDetails: true }` replies (bounded to 256 entries / 8 MiB) on `WorkspaceOverlay` using second-chance eviction, keyed strictly on grammar slot, lexicon overlay revision, and all output-affecting request fields, while bypassing explicit bounds and never caching stopped/cancelled parses (#1697)
- Zone reduplication free copies now emit each bounded segment position over the input part's resolved natural-class token set instead of the full unit alphabet, and `MAX_FREE_BOUND` is raised from 4 to 6 so length-5 and length-6 bounded copies stay bounded instead of widening to arbitrary length (#1699)
- Add the `queryWords` serve op on all targets (including `pg-wasm`) for caller-chunked `motif.query.v2` morph queries over up to 10,000 wordforms, backed by `MorphemeIndex` + `VerdictCache`, native `screen` (skipped on `wasm32` or when screen is disabled), and untraced `parse` confirmation (#1747)
  - Supports `entry:`, `entry:ID:MSA` (single-morph precision), `msa:`, `form:`, bare GUID, transitive `root.class:`, bare class/gloss union (gloss, morph kind, inflection class/type), and `or`, returning `queryStatus.members` counts and `absent` status for zero-match class/gloss queries (`unsupported_query` for deferred operators, `query_refused` / `mark.unknown-id` for unknown explicit IDs).
  - Supports `casePolicy`, `scriptFilter` (`ignored` with `reason: "script.outside"` while keeping mixed-script/look-alike words), `[non_word_rules]`, optional `includeAnalyses`, `inputsStamp` echo, and prefix `stopReason` without reporting stopped parses as `not-used`.
  - Adds reusable `MorphemeKeySet` and the `verdict.invalid_shape` symmetry guard in `morpheme_index.rs` / `verdict_cache.rs` (review follow-ups from #1814).
- Publish `pangloss-wasm-web.tar.gz` with each release: the `web` ES module package of `pg-wasm`, built with `pack-gzip` so a browser host can read compressed packs (#1818)

## 0.55.0

Released 2026-12-25.

### Breaking and format changes

- Rename `predict` request field `preferredShells` to `preferredFrames` (and schema type `PreferredShell` to `PreferredFrame`) with no legacy alias, and fix `constrain` `order: "surface"` when a prefix chain precedes a required suffix slot so it returns `valid: true, canEnd: false` with the required suffix slots in `nextSlots` (#1545). Clients calling `predict` must rename `preferredShells` to `preferredFrames`.

### Changes

- Extend the read-only `predict` serve op (`#1545` Slice D) with `maxEdits: 1` Damerau-Levenshtein fuzzy prefix matching (with optional `pangloss.costTable/1` weighting) across official and `pgl_...` supplied root tries and attested `SurfaceWordCounts`, grading final candidate `edits` and `kind` (`"exact" | "prefix" | "edit"`) from the realized surface word so stem-final softening (e.g. `kitab` -> `kitap` -> `kitabı`) returns `edits: 0, kind: "prefix"`. Add a lazily cached, bounded pure-Rust 1–2 edge-prefix surface coalescence table so phonologically fused prefix pairs (e.g. `tu- + a- -> twa-`, `ku- + e- -> kwe-`) match at `maxEdits: 0`.
- Cache `ClassCatalog` inside `EdgePrefixIndex`, replace Turkish `get_folded` linear scan with a sparse `O(1)` `folded_turkish` map in `SurfaceWordCounts`, defer Stage-1 `predict` live parsing to final winning attested candidates (reading `VerdictCache` only during Stage 1), add bounded doc-version-safe `PredictCache` on `WorkspaceOverlay`, align `predict` `complete: true` cap honesty with ADR 0032 (`deadline` wording), protect exact supplied stems ahead of official edit-1 stems in `merge_stems_with_quota` (and query the supplied overlay before official fuzzy trie walks), and merge required-suffix surface prefix states in `constrain` even when another template also accepts the prefix (#1545).
- Activate the shared Layer-1 `A4_4wt` counts-only ranking ratio in `rust/crates/pg-service/weights/default.toml` (`frequency.units_per_nat = 0.033`, `attested_word_weight = 0.662`, `doc_word_weight = 0.032`, `document_weight = 0.0`) so packs carrying `TRNG` v2 `wordCounts` and `suggest` calls supplying `documentId` participate automatically with zero host config (custom files omitting the optional surface-word keys still parse them as `0.0`) (ADR 0032, #1757, #1545).

## 0.54.0

Released 2026-12-25.

- Add read-only `mode: "validate"` to the `textPolicy` serve op: runs the same parser, size cap, language check, and three-layer merge as `set` without mutating session state, `inputsStamp`, or `VerdictCache`, returning `ok`, `errors` (`{message, line?, column?, key?}[]`, collecting multiple errors when TOML syntax parses), and `effectivePolicy` when valid (#1533).
- Add the read-only `constrain` serve op (morphosyntactic and template legality oracle) supporting official roots (`entryGuid`/`msaGuid`), active `pgl_...` supplied roots, abstract `stemClass` (`sig_...`) signatures, `order: "firing" | "surface"`, `includeDerivation`, and `includeCompounding` (`phonologyChecked: false`) (#1545).
- `templates` takes optional `includeDerivation: true` and then also lists `strata` (order and rule order), affix rules outside inflectional template slots (plus any `MoDerivAffMsa` rule placed inside a template slot) with `msaClass`, stratum, kind, and the POS and features they require and produce, every compounding rule (including any referenced in a template slot), and `msaClass` on each template affix (#1545). Without `includeDerivation: true` the answer is unchanged.
- Add the read-only `predict` serve op (`#1545` Slice C) for live exact-prefix (`maxEdits: 0`) and single-root paradigm prediction. `predict` combines sorted NFC attested-word prefix lookup (`TRNG` `word_counts` and open-document `SurfaceWordCounts` with `maxChecks: 0` and Turkish `İ`/`I` case folding), a pure-Rust `wasm32`-clean edge-affix prefix-chain index (`prefixBranches[]`), forward prefix-trie walks across official and `pgl_...` supplied roots (with a reserved supplied-root quota), and bounded `Morpher` synthesis guided by `preferredShells` / `preferredClasses` and `Training::Shape` `top_root_seqs` / `top_class_seqs`, emitting rich `affixes[]` (`{ id, slot, side }`), `alternativeReadings`, and optional `counts.docRootCount`.
- Add `--lexicon <LexiconDocument.json>` to `pangloss batch` and `pangloss generate --requests`, and allow `generate { request }` to accept canonical `pgl_...` ids for active supplied roots in `request.root.entryGuid` (root-only; `morphemes[]` stays grammar-only; unknown/inactive/removed ids fail with `bad_request` and `reason: "unknown_supplied_root"`). `batch --query-fields` now reports `suppliedEntry` as `entry` and in `signature` (`pgl_...:-`). Output without `--lexicon` and for grammar UUID requests is unchanged (#1545).
- Admit compounding rules with `inflectBeforeCompounding` or `deriveBeforeCompounding` in the cascade screen when all allowed non-head affix rules are edge, reduplication, or null shapes (#1658). Non-head blocks are built as a factored `before · P_{<=2} · T_nh · S_{<=2} · after` automaton with independent prefix and suffix bounds (preserving circumfix pairs), per-`(stratum, rule)` backward `syn_fs` closure reusing `pg-rules`'s `Chains` (keeping MPR wide and earlier-stratum roots admitted), boundary-skip edges, `Tag::nonhead` support in `narrow_null_rules`, and `follow::non_head_names` coverage for allowed affix rules' syntactic features; allowed interior non-head affix rules remain refused under `construct.before-compounding-compound-rule-option`.
- Generation replays compound readings whose non-head carries affixes via an optional `WordAnalysis::compoundPlan` field, leaving non-affixed outputs unchanged (#1662)
- Keep unaffected `VerdictCache` entries across whole-entry non-override supplied-root additions and removals in the `lexicon` op via `TopMode::Replace(S_added)`, dropping `stopped()` entries and any entry referencing removed `EntryId`s (including compound non-heads in `morpheme_roots`) and re-stamping surviving entries' revisions (#1698). In-place edits (including `gloss`), overrides, wildcard overlays, `families`, `co_occurrence`, `gloss_language` changes, shared-`SignatureId` mapping changes, compounding non-head eligibility across active roots, and unbuilt/refused/oversized screens fall back to clearing the slot without triggering a screen build.
- Add read-only `mode: "patch"` to the `textPolicy` serve op reusing `toml_patch.rs`: applies atomic edits across `[non_word_rules]` (all 11 boolean flags plus `all_caps_min_len >= 1`), policy string lists (`joiners`, `strippableEdgeChars`, `contactLanguages`: `add`/`remove`/`replace`/`reset`), and `[normalization].equivalences` (`add`/`update`/`remove`/`reset`, emitting `equivalences = []` when emptying a full list), creates fresh `pangloss-text-policy/v1` documents when `document`/`path` is omitted or blank with `language`, works on non-session languages without mutating session state, `inputsStamp`, or `VerdictCache`, preserves comments/layout/CRLF/BOM across standard, dotted, inline, quoted-key, full-array, and `[[...]]` forms, and verifies round-trip equality via `TextPolicyDelta::from_text` (#1746).
- Add read-only `mode: "patch"` to the `wordLists` serve op with a shared lossless, comment-preserving `toml_parser` byte-span splicer (`toml_patch.rs`): applies atomic `add`/`remove` edits (NFD normalization, UTF-8 code point sort order, `onConflict: "move" | "skip"`), creates fresh canonical `pangloss-word-lists/v2` documents when `document`/`path` is omitted or blank with `language`, works for non-session languages without mutating session state, `inputsStamp`, or `VerdictCache`, preserves comments/layout/CRLF/BOM byte-for-byte outside edited spans, and verifies every result via `WordListsDocument::from_text` (#1746).
- Wire live open-document surface-word counts from `documentStats` (including zero-parse `maxChecks: 0`) into `suggest` ranking when `frequency.doc_word_weight > 0`, split `uses_word_shape_document` from `uses_doc_word_counts`, cache lazy `SurfaceWordCounts` snapshots by `word_version` (unchanged across parse steps), and bypass `SuggestCache` read/write when active open-document signals participate so documents cannot contaminate each other or doc-free answers (#1757, #1726). Shipped `weights/default.toml` keeps `doc_word_weight = 0.0`.
- Add `SurfaceWordCounts` (compact NFC-keyed lookup with sparse lowercase fallback), optional `TRNG` `PackMorphemeStats` `schemaVersion: 2` corpus `wordCounts` (preserving `schemaVersion: 1` when absent) with `pangloss pack --word-counts`, static corpus wiring in `suggest`, NaN guards, and non-clamping `max_surface_word_bonus - surface_word_bonus` shifting with sound `stage_floors` early-stop bounds (#1757, #1726). Shipped `weights/default.toml` keeps `attested_word_weight = 0.0` and `doc_word_weight = 0.0`.

## 0.53.0

Released 2026-12-25.

### Parse results may change

- a compounding rule keeps an affixed non-head's root and stacked zero-width affixes when a zero-width or substituting affix takes the root's node (under opt-in `inflectBeforeCompounding` / `deriveBeforeCompounding`), and offsets subsumed non-head child `application` / `observation_occurrence` numbers so stem-name and validity checks still run on the member instead of being bypassed (#1675)

### Changes

- Screen mark queries (affix, grammar-root, category, template, slot, feature, compound-head, mixed, and `pgl_...` supplied-root IDs, with or without `casePolicy`) over active supplied roots through the bounded root-only overlay layer (`ExtraTop`), evaluating all four distributive terms (`Lex ∘ M(Z)`, `S ∘ M(Z)`, `M(Lex) ∘ Z`, `M(S) ∘ Z`) without reusing `Lex`'s `CoReach` or `narrow_null_rules`. Active `pgl_...` IDs mark the supplied entry, superseded IDs delegate to the official entry, inactive IDs resolve as `absent`, official-entry queries also mark active overrides, unknown `pgl_...` IDs keep `mark.unknown-id`, and ineligible overlays still fall back honestly to `undecided(lexicon.supplied-roots)` (#1582).
- Screen plain `screen` requests (without mark queries) with active supplied roots via a bounded (`1 MiB`) root-only overlay layer (`ExtraTop` / `TopMode::Union`), sharing the prebuilt grammar cascade with zero rule-layer recompilation; add `TopMode::Replace` as the seam for `#1698`. Oversized overlays, compounding non-head matches, wildcards, and mark-query requests continue returning `undecided(lexicon.supplied-roots)` (#1582).
- Add optional `casePolicy` (`"written-then-lower"` or `"exact"`) to the `parse` serve op using `check`'s `judge_case_policy` helper and session text-policy locale; replies carry `form` (`"written"` or `"lowercase"`) when `casePolicy` is sent and omit it when absent (#1584).
- Emit structured 1-based `line` and Unicode-scalar `column` fields beside `message` on positioned TOML `bad_request` refusals in `wordLists`, `textPolicy`, and `suggestWeights` (omitted for semantic refusals without a source location) (#1586).
- Add the read-only, serve-only `lexiconSuppliedRoots` op returning the complete, unranked, sorted list of active supplied root IDs matching an optional POS `class` (by name, abbreviation, label, or GUID/id, NFC case-insensitive, including all transitive subclasses) and/or exact whole `gloss` (NFC case-insensitive against the root's single untagged gloss), with live session state and `complete: false` + `stopReason` when stopped early (#1688).
- Add opt-in `groupByStem` and `wordCounts` fields to `stems` proposals mode, returning cross-word NFC-grouped and ranked `candidates` (`stem`, ranked `classes`, `words`, `wordCount`, `tokens`) while omitting `candidates` when `groupByStem` is omitted or `false` (#1749).
- The service schema and `index.d.ts` now mark `ParseAnswer.ruleCosts` and `ParseAnswer.analyses` optional, matching untraced `parse` replies that omit them; `check-skipped-fields-optional.mjs` now also catches `Option` fields with `schemars(schema_with = ...)` and `skip_serializing_if` that lack `serde(default)`.

## 0.52.0

Released 2026-12-25.

### Parse results may change

- Generating from a word's analysis now gives the word back in cases where it did not (#1692).
  - Affixes also go on outermost first on each side of the root, so two prefixes or two suffixes are no longer swapped. When that adds a word, each word is parsed and those with the analysis are kept, so some requests take longer.
  - When no word parses back, or nothing is added, the answer is the same as before.
  - A realizational affix that an analysis or a `generate` request names now applies.
  - Generated words are written with the surface character table.
  - Stem classification and stem detail use the same generation, so their words change the same way.
- A phonological rule with several subrules is now un-applied until nothing new appears, so a word whose
  subrules depend on one another in either order is read; hc.dll gives no parse for such words
  (#1700, sillsdev/machine#701)
- Analysis no longer loses a reading when a swap (metathesis) rule could have applied at more than one place in a word, as when a later rule changes or deletes sounds beside it: every place is now undone, not only the first (#1700).
- A compounding rule in a later stratum now finds non-head roots from its own and earlier strata
  with their raw lexical shape, and the screen includes them (#1701, sillsdev/machine#738)
- Parsing no longer overflows the stack on a realizational rule that adds nothing, shortens or reorders its input: analysis undoes a realizational rule at most once, as often as synthesis applies it (#1704)
- An affix rule that changes nothing is no longer undone more than ten times, so a very large `multipleApplication` count cannot exhaust the stack (#1704)
- Analysis no longer loses a reading when two inputs of a stratum give the same output word and the second stands for merged analyses, for example the second order of two affixes (#1709).
- An affix or compound rule whose part re-reads a restored deletion beside a different restored deletion no longer loses the reading when the raw capture span contains only skipped unmatchable stars (#1711)
- Un-applying a rewrite rule with two or more subrules no longer stops mutually-feeding `Kind::Feature` chains at `rule.subrules.len()` later rounds; `pg_fst::work::consume()` remains the backstop (#1734)
- Narrow rewrite replacement nodes (`Kind::Narrow`) stay bare for morph order while `anchor_keys` advances past deleted nodes and every synthesis entry point soft-deletes (`probe = true`), matching HermitCrab's morph-order nesting for whole-root, partial-root, and cross-edge rewrites in both iterative and simultaneous modes. Morph-span attribution is decoupled via `replaced_key` and `SpanMarks::replaced` so replaced nodes remain attributed to their source morph and cross-edge mergers still report `span_lost_by_rule` (#1735).
- Rules pairing a self-feeding deletion with an expansion or merge subrule no longer spin until
  timeout or work cap during analysis; narrowing now reports a change only when a node's features,
  spelling set, optional flag, or leftover insertions actually change, and skips nodes restored
  within the same rule application (#1736)
- Stop `unapply_subrules` from looping at round 0 on non-star deletions when a rule pairs a self-feeding star deletion with a non-star deletion (#1741), while keeping non-empty `Kind::Narrow` subrules and self-feeding star deletions eligible to re-run across later rounds.
- Deduplicate iterative deletion stars per subrule across other restored nodes in the same gap so multi-round star re-runs do not insert duplicate stars or spin.

### Changes

- `pangloss screen --cache-dir` now stores the finished reduced screen tables and co-reachability bitset (`.pgsr`) beside the uncomposed cascade layers (`.pgcl`), keyed with `ReduceCaps` and `screen_max_bytes`, so warm starts skip layer composition and table construction for both plain and template-stage screens while keeping `.pgcl` for `--query` (#1557)
- Keep Indic dependent vowel signs and viramas during exact/prefix/substring `lexiconSearch` matching, falling back to vowel-sign-stripped matching ranked as an edit (`score >= 1.0`) so typed-vowel prefix matches outrank unrelated words while Latin/Greek diacritic folding is unchanged (#1589).
- Do not let a FieldWorks sense without a gloss inherit the entry-level gloss in `lexiconSearch` (#1590).
- Render parse morph spans (`parse_spans`) with the surface stratum's character table rather than the word's stopping stratum table, matching `generate` (#1705).
- Honor `CARGO_TARGET_DIR` (absolute or relative to `rust/`) in `release.ps1`, `publish-release.ps1`, and `run-conformance.sh` via shared `Get-CargoTargetDir`, and export `pg.ps1 -Mode release` artifacts on Linux even when `Resolve-TargetDir` returns null (#1653)
- `import-fieldworks-words --dir` no longer takes a more general dictionary such as `qaa.dic` for a language named only after `x`, such as `qaa-x-abc` (#1659)
- Prune affix-process candidates early when `AffixAllomorphDef::required_syn_fs` constrains syntactic feature paths that no rule or stem family swap can modify: propagate the generalized common requirement onto `syn_fs` during analysis and reject non-subsumed roots in `lookup_replay` before synthesis (#1691).
- Skip suffix rules whose required environments all demand a following segment when nothing has been stripped to their right and no rule in the grammar can insert or move segments after the suffix (#1691).
- Share the session verdict cache between `check` and untraced `parse` requests with `analyses: true` and `morphSpans: false` when the session uses default parse options and the word is NFD, so repeated `check` and `parse` calls reuse finished readings without re-parsing (#1697).
- Never store a word stopped by a limit or cancel as finished from `parse`, and bypass the cached entry when a `parse` request specifies `maxWork` or `maxMemMib`.
- Forward the request cancel flag and effective wall-clock deadline (including the server's default `wordTimeout`) into each `classificationMatrix` derivation's `SynthesisBudget`, so cancellation and timeouts stop mid-derivation instead of only between derivations (#1708).
- Preserve earlier truncation reasons (such as `timeLimit`) instead of letting `formLimit` overwrite them when truncating `classificationMatrix` output (#1708).
- Add optional `glossWs`, `entryGuids`, `senseGuids`, and `msaGuids` request fields and optional `lexemeForm`, `headword`, `homograph`, `glossWs`, `glosses`, and `matchKind` row fields to `lexiconSearch`, backed by display-only snapshot/pack metadata excluded from `grammarId` (#1715).
- A grammar with a phonological rule part that inserts two or more sounds at once now gets the warning
  `grammar.rule.unsupported-multi-segment-insertion`, naming the rule, what to write instead and where
  to ask for it. Readings and exit codes are unchanged. (#1717)
- `import-fieldworks-words --dir` now lists the tags actually tried from `tag_chain` when no dictionary matches, and `--dir` help notes the private-use fallback rule (#1718)
- Add the `rule-diagnostics <grammar> <output.tsv>` conformance adapter command reporting declined rule shapes (`insert-many`, `change-many-overlap`) once per rule, grade `Won't fix:` reference-defect rows on either the expected or intended answer, and move the conformance pin to `b84221e8` (#1719).
- Warn when a grammar contains an unsupported self-overlapping multi-sound change rule
  (`change-many-overlap`, `grammar.rule.unsupported-change-many-overlap`), naming the rule, how to
  split it into one rule per sound with context, and the issue form link (#1731).
- `generate_words_from_analysis` now shares one parse-back work-step budget across candidates and reports parse-back capping or memory limits in `incomplete_reason` (#1737)
- Skip cross-table earlier strata during compound non-head lookup, avoid single-stratum heap allocations, and precompute overlay root presence per stratum (#1743).
- Bypass the shared `parse`/`check` verdict cache on any request specifying `maxWork`, avoid redundant verdict clones on cache hits/fills, and expand edge-case coverage (#1754).
- Add optional `attested_word_weight` and `doc_word_weight` fields (default `0.0`, byte-identical when off) to `pangloss-suggest-weights/v1` `[frequency]` and wire read-only surface-word count lookups into `SignalStore` and `WeightedLinearScorer` (#1726).
- Emit optional LDML `exemplar`, `auxiliary`, and `punctuation` character sets on `ready.writingSystems` entries (parsed from project-local `WritingSystemStore/*.ldml`, omitted when absent) (#1745).
- Make `msaClass` optional in `generate` requests (and `cell.msas` refs): when omitted or `null`, resolve the MSA class from the compiled grammar using the same path shared with `effects` (#1748).
- Attach `pangloss-service.schema.json` and `pangloss-service-types.d.ts` as GitHub release assets alongside the platform binaries and `THIRD_PARTY_NOTICES.md` (#1750)
- Add read-only batch `lexiconEntry` serve op resolving `entryIds`, `senseIds`, and `msaIds` case-insensitively across `.fwdata`, `.fwbackup`, `.pgpack`, and HC XML grammars with multi-WS `glossWs` filtering, `allomorphs[].markers`, `senses[]` POS labels, and `msas[].kind` (`stem`, `inflectional`, `derivational`, `affix`) (#1751).
- `suggest` and candidate generation preserve Indic combining vowel signs and viramas (10 South Asian scripts) so vowel-sign changes count as edits rather than zero-cost `diacritic` variants (#1761)
- `classificationGuide` honors the server default `wordTimeout`, `classificationMatrix` checks server timeout before seed lookup and reports lowered ceilings in optional `matrix.clampedBudgets` (#1765)
- `batch --screen-first skip|check` now allows `--work-columns`, emitting `0` in `work_steps` for `SCREENED` rows and normal `work_steps` for parsed rows (#1763).
- Resolve `SpanMarks::replaced` owners across `SubsumedChild` records in `Word::span_attribution` so replaced spans owned by subsumed morphs report `nested_morph` instead of `no_morph_owner`, and skip counting live synthesis nodes when `ms.nodes.len() + rhs_len <= 256` (#1770)
- Parsing does less work: a phonological rule is no longer run on a form that has no place where it could apply. The test's own work is counted in work steps, so a word near the work cap can now finish, or now stop, where it did not before.

## 0.51.0

Released 2026-12-24.

### Breaking and format changes

- A word's structured analyses and generation from one of them are service ops, and the separate C calls are gone: `hc_abi_version()` is 8.
  - Instead of `hc_analyze_word_json`, open a service and send `{"id":"1","op":"parse","word":"w","verdict":true}` to `hc_service_call`; the answer's `verdict` is the old `value`.
  - Instead of `hc_generate_words_json`, send `{"id":"2","op":"generate","analysis":{"revision":"rev_...","analysis":{...}}}`, with the verdict's `revision` and one entry of its `structured`; the answer has `revision`, `analysis`, `words`, `complete`, `stopReason` and `completion`. A `cancel` or `wordTimeoutMs` stops it, and then `complete` is `false`. A refusal is an `error` with `code` (`revision_conflict`, or `bad_request` with `reason`).
  - Every request needs an `id`, different from the `id` of every other request then running on any service that shares the grammar handle. An empty `word` is now `bad_request`.
  - `serve` and the browser `call` answer both too.
  - Generating from a parsed word's analysis does not always give the word back; the main engine cause, affixes going on in reverse order, is PanGloss #1692.
- `classificationMatrix` and `classificationGuide` can be cancelled and take `wordTimeoutMs`, so neither can hold `serve`.
  - A stopped matrix has `truncationReason` `cancelled` (a new value) or `timeLimit`. The guide's answer has two new members, `complete` and `stopReason`.
  - Budgets over 262144 derivations or candidates, 4194304 steps or 60000 ms are lowered to those.
  - A guide matrix with more than 128 forms, more than any `classificationMatrix` returns, is `bad_request` with `reason: "invalid_classification_matrix"`.
- Class classification is two service ops that keep no state, `classificationMatrix` and `classificationGuide`, on `pangloss serve`, `hc_service_call` and the browser `call`. The separate calls are gone: `hc_abi_version()` is 9.
  - `hc_classification_matrix_json` and `PanGlossGrammar.classificationMatrix(request)`: send `{"id":"1","op":"classificationMatrix","stem":"w"}` (`known` and `budgets` are optional); the answer's `matrix` is the old value.
  - `hc_classification_guide_new_json` and `new ClassificationGuide(matrix)`: keep the matrix and a list of answers; there is nothing to create or free (`hc_classification_guide_free`, `HcClassificationGuideHandle`).
  - `hc_classification_guide_answer_json` and `answer()`: append `{"formId":...,"judgment":...}` to the list and send `{"id":"2","op":"classificationGuide","matrix":{...},"answers":[...]}`. An unknown form is `bad_request` with `reason: "unknown_form"`.
  - `hc_classification_guide_undo_json` and `undo()`: drop the last answer from the list.
  - `hc_classification_guide_remaining_json` / `remainingSignatures()`, `..._next_json` / `nextForm()`, `..._useful_json` / `allUsefulForms()`: the answer's `remaining`, `next` and `useful`.
  - `hc_classification_guide_selection_json` and `finalSelection()`: `signatures` is the answer's `remaining`, and `exhaustive` its `exhaustive`.
  - `matrix()`: the host holds it.
  - Every request needs an `id`, different from the `id` of every other request then running on any service that shares the grammar handle.
  - A refused answer must be taken out of the list: the old `answer()` left the guide unchanged, but a bad answer kept in the list fails every later request.
  - `invalid_shape` and `invalid_classification_budget` are now `error` answers with `code: "bad_request"` and that word in `reason`.
  - The browser `call` returns the response as a JSON string, where the removed methods returned objects.

### Parse results may change

- Analysis no longer loses a reading when a rewrite rule's left environment can match nothing (for example `V? _`) and other segments come before the target (#1681). The same matcher reads allomorph environments, in parsing and generation: a required one of this kind now holds mid-word, and an excluded one now refuses there, so a grammar with such an environment can also lose a reading that was wrong, including a later allomorph that the earlier one now blocks.
- Analysis no longer loses a reading when a root is deleted whole beside an affix that also loses that segment: the root and the affix now both read the one restored segment (#1682).
- Analysis no longer loses a reading when two or more required affix slots need segments that one restored (deleted) segment stands for: the required-slot look-ahead now lets it stand for any number of them, as the affix rules do (#1683).
- Analysis no longer loses a reading when a rewrite rule with a repeating environment must read a segment that analysis has already widened, as when one rule changes two vowels in a word (#1684).
- A right environment that can match nothing before the word end (for example `_ (x) #`) now holds when only optional segments or boundaries follow the target (#1689). The same matcher reads allomorph environments, in parsing and generation: a required one of this kind now holds there and an excluded one now refuses, so a grammar with such an environment can also lose a reading that was wrong.

### Changes

- `pangloss batch --screen-first` and the `screen` op now use the template stage where it pays: for 800 words or more. It rejects more words that have no analysis and never one that has. `SCREENFIRST` ends with `template_stage=` and the `screen` answer carries `build.templateStage`, both with the reason when the plain screen was used. The op builds the stage in the background on the first long request, and the plain screen answers until it is ready, or for good if that build fails. So the same word can be `no` in a long request and `yes` in a short or an earlier one (neither answer loses an analysis). (#1663)
- A grammar with compounding rules parses with less work: within one word, a compounding rule no longer splits an equal form a second time. Readings are the same (#1685).
- A grammar that sets `inflectBeforeCompounding` or `deriveBeforeCompounding` parses with far less work: PanGloss asks the lexicon first which splits and affixes can lead to a root. On one real grammar the option cost 98 times the work without this and costs 1.2 times with it; on another it costs about what it costs with the option off. A word whose first member can carry many affixes can still cost about 3 times as much. Readings are the same, and a grammar without the options does the same work as before (#934).

## 0.50.0

Released 2026-12-23.

### Breaking and format changes

- `batch --phase-marks` is removed, and `--describe` no longer lists it; a client that passes it must
  drop it, since `batch` now refuses it as an unknown option (#1623)
- Releases publish six program files (`pangloss-win-x64.exe`, `pangloss-win-arm64.exe`, `pangloss-linux-x64`, `pangloss-linux-arm64`, `pangloss-osx-x64`, `pangloss-osx-arm64`) and `THIRD_PARTY_NOTICES.md`. Gone: `pangloss-linux-armhf`, `pangloss-alpine-x64`, `pangloss-alpine-arm64`, `pangloss-wasm.tgz`, the duplicate `pangloss.exe` (download `pangloss-win-x64.exe`), and every `.sha256` file (use the asset digest GitHub shows) (#1623)
- The compound rule options `inflectBeforeCompounding` (FieldWorks LT-22721) and `deriveBeforeCompounding` (our proposal, sillsdev/machine#676) now work (HC XML attributes; snapshot `parserParameters.compoundRuleBeforeCompounding`; both off by default). With one on, the rule's non-head may carry up to two affixes (non-final template slots, or derivational rules), confirmed by forward synthesis; hitting the two-affix bound reports the usual "search capped". The cascade backend refuses such a grammar by rule and option name, and `pangloss screen` answers `undecided` for every word of it, never `no`, so each word needs a full parse. The warning `grammar.compound-rule.before-compounding-not-honoured` is gone: a client that matches that code removes it. A grammar that sets neither option parses as before (#905, divergence 143). **Cost:** with an option on, every word of that grammar costs more work, 1.8x to 2.9x for inflect and about 5x for derive on a large grammar, and a long word can reach the per-word work cap (#934).
- The `pg-assess` library no longer reads or writes assessment reports, suites, comparisons, golden-set diffs, investigation handoffs or certification ledgers, and their JSON Schemas are removed, as are its analysis-identity and projection digests and its re-exports of `pg_parse::identity`; a caller that uses any of these must stay on an earlier version. Its source hashes and model fingerprints are unchanged.
- Serve `parse` with `analyses: true` now gives the reading of a word built on a root supplied by `lexicon`, where it answered `analyses: []`: affixes keep their ids, and the root has `form: null`, `msa: null` and a new member `suppliedEntry` (the `lexiconSearch` id), plus `overridesEntry` for an override of a FieldWorks entry. A client that rejects unknown members or requires GUID `form`/`msa` must accept these before it sends `lexicon`. Trace details gives the same two members on such a morph's `identity`; no version changes (#1582)
- A host adds a user's words through the service only: the `lexicon` op (added stems) and the `wordLists` op. The C ABI
  drops `hc_lexicon_catalog_json`, `hc_lexicon_add_json`, `hc_lexicon_get_json`, `hc_lexicon_list_json`,
  `hc_lexicon_search_json`, `hc_lexicon_update_json`, `hc_lexicon_remove_json`, `hc_lexicon_clear_json`,
  `hc_lexicon_set_gloss_language_json`, `hc_lexicon_set_authority_json`, `hc_lexicon_import_json` and
  `hc_lexicon_export_json`, and `hc_abi_version()` is 7. The browser class `PanGlossGrammar` drops `classCatalog`,
  `addSuppliedEntry`, `getSuppliedEntry`, `listSuppliedEntries`, `searchSuppliedEntries`, `updateSuppliedEntry`,
  `removeSuppliedEntry`, `clearSuppliedEntries`, `setGlossLanguage`, `setEntryAuthority`, `exportSuppliedLexicon` and
  `importSuppliedLexicon`. The host keeps the LexiconDocument and sends the whole of it with `lexicon`; `inventory`
  lists the classes (`stemClasses`).
- `lexicon` takes an optional `expectedRevision` and answers `revision_conflict` when it is stale. It refuses a stem of nothing
  but spaces (`reason` `invalid_stem`). `inventory` answers `grammarName`, and the grammar mismatch error carries it.

### Parse results may change

- A compound whose first member takes a restored (deleted) segment next to the matched span no longer loses readings: the root lookup for that member now covers the restored segment, as the shape built for it does (#1247).
- A compound member or copied part that reads a restored segment at the end of a word a second time is no longer treated as not captured, which lost compound readings (#1247).
- Analysis now accepts odd-length runs of a simultaneous phonological rule whose same-length focus overlaps itself (for example `dd -> tt`), the surface forms synthesis already generates (#1544; sillsdev/machine#727).

### Changes

- The `screen` op takes an optional `casePolicy`, with `check`'s values: it then reads each word as `check` does (the text policy's normalization and non-word rules, and the lowercase form too when it differs, keeping the word if either form is kept; without queries the lowercase form is skipped when the written one is already `yes`), adds `form` to rows that are not ruled out, and answers `ignored` with `ruleId` for a non-word. Without the field, answers are unchanged except as below; an older PanGloss refuses it as an unknown field, so send it only when `interfaces.serveOps.screen.request` lists it (#1526).
- Behaviour change for hosts that send supplied roots: when the session's lexicon adds stems, `screen` answers `undecided` with `lexicon.supplied-roots` wherever it answered `no`, for rows and queries, with or without `casePolicy`. The old `no` could rule out a word the added stem makes parse (#1582).
- `check` can now answer `other-script` for a dictionary whose language tag names no script (`en`, `ru`): a dictionary's scripts come from its own words (those used by at least 1% of its entries). A tag with a script subtag still decides by the subtag alone; a subtag PanGloss does not know (`sr-Cyrs`) counts as none (#1527).
  - A word wholly in another script that was `misspelled` is now `other-script`, so an app that filtered such words itself can stop.
- `pangloss batch --screen-first skip` screens each word with the plain screen first and parses only the words it does not reject; a rejected word has TSV status `SCREENED`, no analyses, and `"screened": true` in its `--analyses` row. `--screen-first check` parses every word and fails when a rejected word has an analysis. `batch --cache-dir` reuses compiled screen layers. Without the flag nothing changes. (#1553)
- A damaged `--cache-dir` entry could give a wrong `no`. `pangloss screen --cache-dir` and `batch --cache-dir` now end each entry in a SHA-256 and verify it: an entry that fails, including one written by an earlier build, is rebuilt and overwritten, with one warning line. (#1553)
- `screen --query` no longer panics, writing no rows, when an affix or class query meets a repeated run of rules whose first rule it does not mark (#1567).
- Contributors: the local full check is gone; test the changed crates and let CI decide. Its saved pass receipts and reports under `~/.cache/pangloss/` are no longer read and can be deleted (#1606).
- `pangloss import <project|snapshot> --digest` prints `grammarDigest`, `grammarDigestSemantics` and `complete` as one JSON line without writing a snapshot, and `batch --analyses` reports the same members on a `GRAMMARDIGEST` stderr line. The digest leaves out the project name, so renamed copies share it. Snapshots now record in `conversionProvenance.writingSystemsRead` whether the writing system files were read whole, `complete` is null for a snapshot without that record, and a truncated `.ldml` now warns that writing-system data could not be read (#1617)
- The Cargo features `foma-tools` (`pg-cli`) and `screen` and `screen-runtime` (`pg-service`, `pg-ffi`, `pg-wasm`) are gone; every native build has what they turned on, so a build command that names one must drop it. `pg-ffi` behaves as its default build did (no `screen` op, no screen in `suggest` or `classify`) and now links the FST compiler. Released `pangloss` binaries and the browser build have the same features as before (#1619)
- Experimental: `pangloss batch --analyses --analysis-facts` adds a `facts` member to each reading: the word's part of speech and features after derivation as authored ids with labels, each root's class id (`null` with `classAbsent` for a guessed root or one with no part of speech); no flag equals the old bytes. Serve op `inventory` takes `includeRootClasses` and then also answers `rootClasses`, the classes of roots no added stem can be stored beside (#1545)
- `pangloss batch --max-words N|all` parses at most `N` words, in file order; a word `--screen-first skip` rejects does not count, and the screen stops once `N` words wait to be parsed. Every later word has TSV status `NOTPARSED` and `"notParsed": true` in its `--analyses` row, which is neither a pass nor a failure, and stderr ends with a `MAXWORDS` line. Leaving the flag out means `all`, as before. Motif sees the new flag in `--describe`.
- The engine build id (`BUILD_REVISION`, carried in `grammarId`) no longer covers test files under a crate's `src/`, so editing a test keeps the id. The id changes once with this release, and results cached under an older id are computed again.
- `stems` tries each guessed stem's word classes in the order its ranking gives, the open document's class counts included. When a request reaches its limit on tries and the document's weight is above 0, it can now offer a different class (#1633).

## 0.49.0

Released 2026-12-21.

### Parse results may change

- Turn `[non_word_rules] no_letter` on in the shipped default (Layer 1) text policy, so `check` and `classify` report tokens with no letter (`123`, `--`) as non-words (`policy.no-letter`) without any policy loaded; a pgpack or workspace layer can still set `no_letter = false` (`#1528`).
- `no_letter` runs before grammar and dictionary evaluation, so a letterless word the grammar accepts reports `ignored`; a grammar whose orthography writes whole words without any letter-category character ships `no_letter = false` in its pack text policy. Lm and Lo marks such as U+02BC (`ʼ`) and U+01C3 (`ǃ`) count as letters (`#1528`).

### Changes

- Carry optional corpus training-text morpheme counts (`pangloss.morpheme-stats/2`) inside `.pgpack` container v2 `TRNG` sections (`#1340`), outside `package_fingerprint` and the Ed25519 publisher signature, with `pangloss pack --training-counts` (including in-place attach/replace on signed `.pgpack` files) and additive `ready.trainingCounts` / `ready.grammars[].trainingCounts` reporting.
- Replay the first same-form allomorph twin's work for later twins among the analysis cascade's free-rule results instead of searching them again (`#1344`); analyses, their order and dedup keys are unchanged, and the work count falls on grammars with such twins.
- Add `PanGlossSession` and `PanGlossSessionBuilder` to the browser wasm (`pg-wasm`), `pangloss serve` in a page (`#917`): load one or more `.pgpack` files (`addPack`, with an optional language tag) or HermitCrab XML, plus Hunspell dictionary packs (`addDictionary`: `aff`, `dic`, `.pgdict.json` text, optional word list), spelling marks and a text policy, then answer every service op through `call` and read the `ready` record with `ready()`. A pack with a `SCRN` section screens `suggest` from its serialized cascade layers (`screen-runtime`, no `foma` or compiler in the wasm); a pack without one falls back to parse-and-filter. `callWithCancel(request, cancelView?, onPartial?)` stops a call mid-flight when `cancelView[0]` (an `Int32Array`, over a `SharedArrayBuffer` when another worker sets it) turns non-zero, answering `cancelled`. `PanGlossGrammar` is unchanged. The builder bounds its input (at most 8 grammars and 8 dictionaries, 32 MiB per XML grammar or dictionary, 128 MiB in all) and refuses past a limit with `session_limit_exceeded`, and `build()` builds each pack's screen up front so a cancel can reach every `suggest`. The wasm size budget moves to 1,764,889 bytes brotli for the screen runtime (about +85 KB brotli) and the pack and dictionary loaders.
- `pangloss screen --query` marks that change a phonological rule (skip track) answer several times faster: the marked chain no longer builds and reduces the pre-image of the layer next to the top, and searches it together with the top layer, as the plain screen already does. Answers are unchanged (#1547).
- `pangloss screen --resource-profile low-memory|balanced|throughput` sets the table byte budget of each `--query` batch (128, 256 or 1024 MiB), as `serve --resource-profile` selects it; memory only, rows and verdicts are unchanged and no flag equals `balanced`.

## 0.48.0

Released 2026-12-19.

### Breaking and format changes

- Bumped `.pgpack` container framing to version 2 (tagged section directory: `MNFT`, `RUNT`, `FOMA`, `META`, `SCRN`, `T0AC`, `TRNG`) while retaining container v1 reads, added Option C runtime payload + separated `META` display catalog, added `pangloss pack`, and added `.pgpack` loading in `pangloss serve` (#138)

### Parse results may change

- The six affix, realizational and compounding synthesis loops are one allomorph walk; readings are unchanged (part of #1271)
  - The standalone uncached `synthesize` also takes the recorded-allomorph exit now; no parse reaches it, so only an API caller with a work cap could see a different stopping point

### Changes

- Expose `unsegmentableAt` (`{ charIndex, offset }` in the word as sent) additively when segmentation stops across `serve parse` (`SKIPPED` and `traceDetails` `search`), `batch --analyses` (`invalidShape`), `screen` (`shape.invalid`), `serve check` (`incomplete` with `invalid_shape`), and `why-not` (`word_not_segmentable`) (#1457)
- Add `pangloss-text-policy/v1` text policy support (`textPolicy` serve op, `--text-policy` on `serve`, `PackManifest.text_policy` Layer 2 baseline, 3-layer sparse delta merge, reversible single-pass `[normalization].equivalences`, locale-aware `case_policy`, and `[non_word_rules]`/`[segmentation].joiners` wiring into `check` and `segment`; fixes non-word rule priority and camelCase JSON schema) (#1460, #1461).
- Add the batch `classify` serve op (`words`, `languages`, `casePolicy`, `includeSummary`, `similarity`, `timeoutMs`) classifying tokens into 12 buckets with 7-stage precedence, coordinate-remapped `evidence`, per-request deduplication, bounded similarity, prefix stop on cancel/timeout, and `inputsStamp`; also remap `CheckResult.unsegmentableAt` back to caller-sent coordinates when `[normalization].equivalences` rewrites a token (#1462).
- Add opt-in sentence-level language detection (`detectLanguages: true`), `text`/`spans`/`hyphens` UAX #29 splitting, optional `CheckRun.language` (refusing partial runs with `reason: "partial_run_language"`), `sentences[]`, and `documentLanguage` summary to serve op `check` (#916)
  - Additive in `pangloss.serve` `schemaVersion: 4`; `detectLanguages: false` (the default) leaves `checks`-mode wire output byte-identical
  - Adds read-only `NgramProfile` / `DictionaryPack::ngram_coverage_percent` in `pg-analyzer` for trigram tie-breaking without blocking on `#223`
- A tam spelling check spends about 4% fewer instructions per word when many words need a deletion star, with readings and order unchanged (#1108 follow-up)
- `pangloss screen --query` cuts peak memory and duplicate work by sharing one `Scratch` arena per worker fork in `QuerySet`, trimming `LabelTable` in `Scratch::trim_excess`, storing 1-byte query answers directly instead of `Cells::Rows`, compacting per-word `needs` masks into bitsets, dropping `WitnessIndex` before full-stack query passes, bounding `QueryEngine` batch tables to 256 MiB by default (counting distinct `Arc<Table>` allocations and guarding parallel wave overshoot with a bounded `sync_channel`), exposing `ResourceProfile::screen_query_table_bytes`, and deduplicating identical canonical `MarkSpec` passes inside `QueryEngine::run_full_passes` (sillsdev/motif#1920)
- Accept repeatable `--grammar` flags on `pangloss serve` (#914)
- A tam spelling check spends 5% fewer instructions in total on vern's 2,842-word replay, with readings and order unchanged; words whose analysis edge is optional spend fewer work steps, so a word near a step cap can now finish (#1305)

## 0.47.0

Released 2026-12-19.

- Harden `.pgpack` container loading for untrusted packs with `PackLimits` (`trusted_v1`, `untrusted_native`, `untrusted_wasm`), `read_pack_with_limits`, streaming gzip-bomb size and compression-ratio bounds on `foma_bytes`, strict `#[serde(deny_unknown_fields)]` manifest parsing, `ResourceProfile::untrusted_pack_limits`, and `pg_wasm::pack::load_pack_with_limits` (#1463).
- `pangloss screen` accepts an opt-in `--cache-dir <dir>` flag to cache compiled cascade layers across runs (#664)
- `serve` / `pg-service` add multi-grammar resident sessions (`N grammars + M dictionaries`): repeatable `--grammar [<language>=]<path>`, `ready.grammars[]` and `"multiGrammar"` capability (omitted when `N == 1`, keeping single-grammar output and hashes byte-identical), optional `language`/`grammarId` selectors on all 12 grammar-scoped ops with fail-closed `grammar_required` / `languages_required` / `language_required` when `N > 1`, per-slot `inputsStamp` (`grammarStamp` on `lexicon` and grammar-bound `wordLists`), per-group `SuggestGroup.screen`, ADR 0020 conflict refusal across all grammars and dictionaries, session-wide `VerdictCache` / `SuggestCache` / `DocumentStatsLimits` budgets with `document_wrong_grammar`, and sequential nice-10 `prebuild_screen()` (#914).
- Admit same-length overlapping simultaneous multi-token phonological rules in the screen cascade via context-gated optional parallel replacement, while keeping length-changing overlapping rules refused.

## 0.46.0

Released 2026-12-18.

- `suggest` with `costTable` now verifies edit-1 before generating edit-2 (even with `maxCost`), skips edit-2 when edit-1 is already settled, generates edit-2 lazily in best-first `(cost, word)` order, and counts `maxCandidates` over unique edit candidates (#1259)
- Added opt-in `detail` (plus `detailStems` / `detailLimit`) on `stems` to generate bounded per-class distinguishing surface forms across candidate classes, and added optional `abbreviation` and `description` fields to `ClassInfo` on `inventory.stemClasses` and `stems.classInfo` without changing `grammarId` (#1262)
- `serve` `inventory` gains `featureAbbreviations` (`standard`, `grammar`, `undefined`) with standard Leipzig Glossing Rules abbreviations and full forms, the grammar's inflectional feature abbreviations mapped onto them, and an `undefined` list for non-standard grammar abbreviations (#1308)
- Add the read-only `templates` serve op returning inflectional templates (including inherited templates), ordered slots, and affix senses for a part of speech (#1309).
- `serve` / C ABI / WASM add read-only `lexiconSearch` op: forgiving NFD search (diacritics, case, token boundaries, Damerau-Levenshtein with optional `costTable`) across grammar senses and active supplied stems with `kind`/`category`/`slot` filters, cross-filter facet `counts`, `didYouMean`, and `matchedSpans` (#1310).
- `lexiconSearch`: populate and match entry `citationForm` (omitted when absent) and return distinct per-sense `gloss` values from runtime-only `Grammar` metadata without changing `grammarId` (#1310).
- `suggest` default `frequency.units_per_nat` is raised from `0.05` to `0.1` (`tier.edit2_offset` stays `101.0`): held-out report-split tuning improved `swh` top-1 accuracy by `+2.6` to `+5.5` points and kept `sme` `>= 0` with zero regressions (#1384).
- `serve` / C ABI / WASM `ready` now reports `hasScriptInventory` (`true` when the grammar's script inventory holds at least one letter, `false` when empty; additive, no `schemaVersion` bump) (#1441), and `import-fieldworks-words` adds `--force` to overwrite an existing `--out` file (#1328).
- `check` now reports `outOfInventoryLetters` for same-script letters outside the grammar's inventory, `encodingDefects` (compatibility ligatures, replacement characters, and control characters, without NFKC folding) on rejected grammar words, and `other-script` for dictionary-only checks whose BCP 47 script subtags (including ISO 15924 composite codes) exclude every letter of the word (#1458).
- Support `template`, `slot`, and `category` (`part-of-speech`) queries in `pangloss screen --query` via sound syntactic reachability marks (`Direct(target) ∪ EnteringRules(target)`), covering template `Disabled`/`Final`, slot `Optional`/membership, and `PartOfSpeech` edits (#1469).
- Extend `pangloss --describe` with per-flag `outputSchema` on `--trace-*` and format-switching flags, and `interfaces.withoutKinds` listing the object kinds accepted by `--without` (#539)
- Add `ResourceProfile` (`low-memory`, `balanced`, `throughput`) in `pg-service` and `pangloss serve --resource-profile` to tune parser (`EngineConfig`), cascade screen (`BuildLimits`), and live document stats (`DocumentStatsLimits`) limits together while keeping `balanced` identical to prior defaults and letting explicit cap flags override (#962).

## 0.45.0

Released 2026-12-18.

- `suggest` and `stems` accept an optional `documentId` referring to an open `documentStats` document (`bad_request` `reason: "document_unknown"` when not open); `suggest` reports `documentCoverage` (`"complete"` or `"partial"`) without waiting for pending words and re-ranks unranked cached candidates on cache hit; `pangloss-suggest-weights/v1` adds optional `frequency.document_weight` (default `0.0` so existing behavior is unchanged until measured) (#1339)
- `serve` gains a `documentStats` op that maintains live per-document word-shape counts (`pangloss.morpheme-stats` 2) across incremental `edits`, `replace`, `close`, stepping (`maxChecks` / `edits: []`) and `include: "stats"`, with tunable `DocumentStatsLimits` via `Session::with_document_stats_limits`, `serve --document-stats-max-bytes` / `--document-stats-max-docs`, and `PanGlossGrammar.withDocumentStatsLimits` (`0` disables live counting explicitly) (#1339)
- `stems` proposals and preview responses now carry a deduplicated `morphemeInfo` map (`{form, gloss?, kind?}`) keyed by each non-root authored morpheme key appearing in `parse.morphemes`, while keeping `parse.morphemes` unchanged for `morphemeStats` joins (#1432)

## 0.44.0

Released 2026-12-17.

### Breaking and format changes

- The word-lists document is now TOML, `pangloss-word-lists/v2`, and the JSON `v1` reader is gone with no converter: rewrite a `v1` file as TOML (`format`, `language`, `accepted`, `ignored`; comments allowed). `import-fieldworks-words` writes the canonical TOML, one word per line, and the serve op `wordLists` takes `document` as a string of TOML text (an inline JSON object is refused) or a `path` to a TOML file; `sourceSha256` is over the canonical TOML text (#1328)
- `stems` orders its choices by one weighted score of morpheme count, class size and how root-like the stem's letters are (a character model built from the grammar's own roots and any added stems), with a credit for a bare root; with few roots the order stays the old one. With `limit`, the answer is the head of the full answer. Every affix in a `stems` parse is now named by its authored morpheme key, the one `morphemeStats` uses; before, a FieldWorks affix came back as an empty string, and a morpheme with no key is now an error (#1342, #1393).
- `pangloss.morpheme-stats` is now version 2 and replaces version 1: it counts word shapes (stem class, root and affix sequence) over types, and a version 1 document is refused; the root rows let a reader reconstruct most distinct words of the counted text, so counts from a private text are private; the `morphemeStats` serve op answers `classRows`, `rootRows` and `parsedTypes` in place of `morphemes`, `groups` and `parsedTokens` (#1389)
- `suggest` ranks by the word's shape score: the `cost` of a candidate with counts loaded adds `frequency.units_per_nat` times the word's surprise (`-ln` of its readings' summed probability), and the search stops early only when no unseen candidate can beat the worst held score; the weights keys `frequency.max_penalty`, `unseen_floor`, `unseen_group_share` and `stays_inside_cost_step` are removed and refused by name, and `--describe` no longer lists `maxPenalty` under `morphemeStats` limits (#1389).

### Parse results may change

- `stems` also offers a root whose last segment the word hides (a deleted final consonant letter or vowel), when the grammar's own roots commonly end in that character; on held-out tam roots the right root is offered for 75% of affixed words, up from 53%. Time per tam word rises by about half (#1394).
- Words whose template battery holds allomorph twins (words that differ only in the allomorph ids of their trail) are analysed once per class and replayed for the other twins, charged `1 + words` work steps; readings, their order and their trails are unchanged, work steps and time fall on ordinary parses, and a traced or stats parse reports the same steps but still searches every twin, with the real work of the word bounded to twice its step limit; the log holds at most 256 KiB per word (#890)
- A simultaneous deletion rule whose subrules each need the segment another subrule deletes is now undone jointly, so a root deleted by two such subrules at once is found (#1135)

### Changes

- New serve op `keyboardCostTable` and command `pangloss keyboard-cost-table`: the `pangloss.costTable/1` of a CLDR keyboard layout (`layout`, or a `language`'s default; neither is US QWERTY), ready for `suggest`'s `costTable`. `pangloss --describe` lists the 61 layouts. An unknown layout or language is `unknown_keyboard` naming the field. The browser wasm does not carry the layouts, so it lacks the op (#1052).
- `keyboardCostTable` and `pangloss keyboard-cost-table` also take a compiled Keyman keyboard: `kmx` (base64) with `keyboardId` and `keyboardVersion` (CLI `--kmx <file> --kmx-id --kmx-version`), exclusive with `layout` and `language`. PanGloss reads the base, Shift and AltGr plain-key rules, and the answer's `kmx` member says how many keys it recovered and which layers it could not; deadkeys and multi-key sequences are skipped and counted. The caller unzips the `.kmp`; a malformed or oversized `.kmx` is `bad_request` with `field` `kmx` (#1052).
- The keyboard cost tables of the CLDR `bn-windows`, `kn-windows`, `ml-windows` and `ta-windows` layouts now include their composed vowel signs (Bengali U+09CB, U+09CC; Tamil U+0BCA, U+0BCB, U+0BCC, U+0B94; Malayalam U+0D4A, U+0D4B, U+0D4C; Kannada U+0CC0, U+0CC7, U+0CC8, U+0CCA), which were dropped as if they were several letters (#1052).
- A simultaneous feature rule with three or more focus nodes no longer shifts its output onto the wrong node when an earlier rule deleted a node inside the matched span (#1245)
- `suggest` offers the words a person accepted and the FieldWorks `correct` marks as suggestions, ranked with the grammar's by kind, edits and cost, each with a `source` of `wordlist` or `fieldworks`; ignored and incorrect words are never offered (#1328)
- New `pangloss morpheme-stats <grammar> <text-file>...` counts the tokens and types of each morpheme and of each grammar-defined group (part of speech, stem class, inflection class, exception feature, affix slot) in text files, as `pangloss.morpheme-stats` 1; a word with several readings splits its count equally over them and keeps the unambiguous count beside it (#1338)
- `serve` has a `morphemeStats` op that holds training counts (a `pangloss.morpheme-stats` 1 document of this grammar), and `suggest` then adds a penalty of under one edit to each suggestion's `cost` from how common its morphemes are; tiers stay strict, nothing is added or removed, and with no counts held every answer is as before (#1341)
- `check` answers `other-script` for a word the language rejects when every letter is in a script the grammar does not use and at least one has no look-alike letter, so an app no longer needs its own filter for foreign-script words; digits, punctuation and combining marks do not count as letters, and a word that mixes scripts keeps its status (#1348)
- `suggest` can insert and substitute a letter that carries a combining mark the grammar lists on its own, such as a Tamil consonant with a pulli (a missing final pulli no longer hides கப்பல்): the edit alphabet adds the letter-plus-mark units that the grammar's own root and affix forms use. A letter written as two pieces whose combining class is 0 (Tamil ஔ, ொ) is one edit unit, so a cost table may list it; a refused cost table names every offending key (#1349, #1313). The grammar's own letter-plus-mark units are limited to the 64 most frequent in its forms (`describe` limits `attestedUnits`); more are dropped, never refused. The alphabet is built once per session.
- `suggest` orders by weights in one TOML file (`pangloss-suggest-weights/v1`, `docs/formats/suggest-weights.md`): a built-in default per language, or the request's own by `suggestWeights` (inline) or `suggestWeightsPath`. The default keeps today's order. `cost` is the score: a two-edit suggestion's `cost` now includes the edit-2 offset (101) and a vouched word's `cost` is its offset, so these values differ from before while order does not; the tier-floor raise of #1052 is gone because the offsets do its work (#1383)
- The embedded CLDR layouts now include the Northern Sami keyboard `se-windows` (Sami Extended Norway, CLDR release 42, generated from the pinned file); the language tag `se` selects it, so `keyboardCostTable` with `language: "se"` gives a table with the Sami letters (#1384).
- `suggest` group replies (`results[].weights`, in both `partial` and final `result` frames) now report `{ "language": "...", "sha": "..." }` naming the `pangloss-suggest-weights/v1` file actually used (for example `"default"` for the built-in default or a custom/per-language file's tag) and the lowercase hex SHA-256 of its raw TOML bytes (#1384).
- `pangloss --version` no longer fails now and then when its reader stops after the first line (`pangloss --version | head -n 1` could exit 141). Any other write error, such as a full disk, is reported and exits 1 (#1388)
- `stems` spends its 512 tries on the likeliest (analysis word, class) pairs first instead of one analysis word at a time, so it offers the right root for far more words that hit the cap (#1395)
- Kannada vowel sign `ೋ` (U+0CCB) stays a single edit unit in both `suggest` and `kn-windows` keyboard cost tables, and `.kmx` keys whose only rules depend on an earlier context fall back to their US key while deadkey and `nul` keys stay unmapped (#1396).
- `pangloss serve`: add a content-based `inputsStamp` to `ready`, every `check` reply, and the `lexicon` and `wordLists` replies, hashed from every session input that affects `check` answers (`grammarId`, `configHash`, writing-system exemplar characters, dictionaries, spelling marks, word lists, and active supplied-lexicon stems/overrides) without counters or request fields (#1397).
- `suggest` takes `maxCandidates`, the deterministic counterpart of `timeoutMs`: it stops with `work_limit` after that many candidates tried, and a `costTable` pool stops making edit-2 candidates after that many edits, so a request can be bounded by count instead of the clock. Answers carry `candidatesMade`. `maxWork` is unchanged. A cost table lookup no longer allocates. The p50 bar is not met: slice 5 gates on a paired p50 on a quiet box (#1052).

## 0.43.2

Released 2026-12-16.

- `serve` has a `wordLists` op that holds a person's accepted and ignored words per language: `check` answers them `accepted` or the new status `ignored` with `source: "wordlist"`, and `suggest` offers nothing for them; a FieldWorks `incorrect` mark still wins (#1328)

## 0.43.1

Released 2026-12-15.

- `pangloss serve` warms the screen in the background when it opens a grammar, and `suggest` no longer waits for the build: while it runs the answer comes at once with `screen: "building"` and the whole `timeoutMs` goes to the search. `screen` now says why it is not in use (`building`, `absent`, `refused`, `rootsSupplied`, `failed`); `unavailable` is gone, so a client shows the state and keeps no count of asks (#1327, #1157).
- `pangloss import-fieldworks-words` reads a FieldWorks added-word `.dic` and writes its words as the accepted list of a new `pangloss-word-lists/v1` document; the format is in `docs/formats/word-lists.md`, and no op loads it yet (#1328)
- `segment` with `mode: "words"` takes `hyphens: "join"`: one hyphen (U+002D, U+2010, U+2011) between two word-forming characters stays inside the word (`rata-rata`, `a-b-c`), so a client no longer re-joins hyphenated words itself. Leaving `hyphens` out keeps today's output, and `analyze-text` is unchanged. `describe` lists the field under `interfaces.serveOps.segment.hyphens`.
- `pangloss ... | head` now ends quietly when its stdout pipe closes, and a panic on the worker thread is reported once with exit code 70 instead of panicking again (#1358)

## 0.43.0

Released 2026-12-15.

### Breaking and format changes

- Release fragments accept a `breaking: true` front matter key; `release.ps1 -Prepare` lists those first under "Breaking and format changes". Any other front matter key still refuses the release (#1276)

### Changes

- `generate` keeps two compounding rules apart that join the same members into the same shape but state a different member form or output a different part of speech, so a word that `parse` accepts is no longer lost when the first rule listed cannot carry a later affix. Machine's `GenerateWords` merges those words and loses the same word (confirmed by running it at the pinned commit), so this is a deliberate difference from hc.dll in `generate` only; and a parse that records rejections (`--trace-rejections`, a serve observer) spends the same work steps as one that does not (#1142).
- The engine build id (`ready.engine.build`, `pangloss --version`'s second line `build ...`, `fstBuildId`, `parserBuild`) now ends in a 40-hex digest of the files that build the engine (crate sources, manifests, lockfile, toolchain; not tests, benches, examples or docs) instead of the git commit id, so a commit or test edit that changes none of them no longer recompiles pg-service, pg-cli or the other engine crates (#1230); an uncommitted source edit changes the id, and a source tarball build still reports `+unknown`
- `suggest` with a `costTable` makes and verifies every edit-1 candidate before it generates edit-2, so a deadline that cuts edit-2 still returns the edit-1 suggestions; a request that finishes answers in the same words, order and costs as before, and edit-2 generation now takes half the time left after edit-1 instead of half of `timeoutMs` (#1285).
- `suggest` takes `firstAnswerMs`: serve sends a `partial` frame with the suggestions found so far, then the final `result` for the same `id` (a client replaces the partial's list with the final one: with a `costTable` the final may re-cost, reorder and drop what the partial showed; without one the partial is a prefix of it); `ready.suggestStaging` says what PanGloss recommends (1000 and 3000 ms), and a session keeps finished suggest answers (16384 entries or 16 MiB). The C ABI and requests without the field are unchanged; the first piece of the one-dispatcher seam (#909).
- A `serve` session now keeps up to 131,072 word verdicts (was 8,192) or 32 MiB of them, whichever comes first, so `check` and `suggest` work done while a person types is not lost; a not-word costs about 130 bytes, and a word that was asked again recently stays longer than one that was not.

## 0.42.0

Released 2026-12-15.

- A circumfix's allomorph environment is now tested around the whole circumfix, not at each of its two halves, so a word the circumfix's environment licenses is parsed (#1141).
- `pangloss screen --template-stage on` takes fewer steps and instructions per word (tam: 41% fewer instructions in the screen, steps 29.35 M to 15.10 M over 2,000 words) by skipping search states that cannot reach acceptance for any word; every decided answer is unchanged (a word that hit a step cap may now be decided, because fewer steps are spent), a table refused by the build budget leaves the stage on and unpruned, and the one-time build adds about 0.05 s (#1170).
- The service schema and `index.d.ts` now mark `truncated` (lexicon), `boundaryMarkers` (match), `limits` (stems) and `uses` (screen) optional, as the wire leaves them out when empty; a non-breaking loosening for clients, and `gen-service-types.sh --check` now fails on a skipped field marked required (#1199)
- Parses skip the FST work of a confirm-pass affix synthesis whose recorded allomorph is absent from the rule or gated out by its own MPR features, so every parse of a word with such a rule (`stems` guesses most of all) costs fewer instructions (#1271)
  - Readings are unchanged except for words a deterministic work bound stopped (`--work-cap`, `maxWork`, stems `work_limit`): the skipped runs no longer spend work units, so such a word can finish or stop later
- Rejected affix allomorphs are found sooner, so a spelling suggestion search that verifies many near misses spends about 15% fewer instructions per verify; readings and order are unchanged (#1290)
- `pg.ps1` heavy modes and preland now re-run themselves as `stile run --class <class> -- pwsh pg.ps1 ...` (new `-Class urgent|normal|background`, default normal) because stile removed `stile admit`, `--release-blocker` and the build-job flags; `-AdmitTimeoutSeconds`, `-ReleaseBlocker`, exit codes 29 and 30, the job ladder, lease re-takes and the receipt's `admit_s`/`admit_jobs` are gone, and `-Jobs` only sets cargo's job count.

## 0.41.0

Released 2026-12-15.

### Parse results may change

- A bound root compounded with itself through one allomorph now parses, as the fixed reference does (sillsdev/machine#694, sillsdev/machine#695; #1288); a bound root alone in a word is still refused
  - The suite words `sassas`, `sussus` and `palapala` gain their intended reading; divergence 144 records the temporary gap

### Changes

- A restored deletion copy takes a root only when the root's segment is one the deletion can delete, so featured grammars no longer look up and synthesise roots the copy could never stand for (#1250)
  - Mbugwe `tewaanjiyɛ`, `teyaanjiyɛ` and `chaanjiyɛ` are back under the 50M native-ABI (FFI) step cap; readings are unchanged
  - Root-trie edges outside the copy's pinned spellings are skipped before they are charged, which also lowers the Indonesian cost of the nasal-deletion star
- `inventory.stemClasses` items carry an `info` object, and a `stems` reply carries a `classInfo` map: `{<class id>: info}`, one entry per distinct class its choices name, keyed by exactly the `id` the choice's `classes[]` entry has (so the info is not repeated on every choice); `classInfo` is always present, `{}` when there are no choices. `info` is `name` (the inflection-class name users know, else the part of speech), `parts` (the part of speech and each inflection class or rule feature, with ids) and `sampleRoots` (at most three citation forms: the grammar's own roots, then added stems of the class, rebuilt when the lexicon revision moves); additive, no protocol or `stems` version change (part of #1262)
- `batch --threads N` (N above 1) writes each finished row to `--out` as it goes, in input order, so a run killed at a time limit or memory cap leaves every row up to the first unfinished word on disk instead of an empty file; the finished file is unchanged (#1263)
- `stems` no longer compiles the rule cache a second time for the wildcard parser: it reads the base parser's, built once per lexicon revision, so the first `stems` after an added stem costs about 1.1 G instructions less on a Tamil grammar and answers are unchanged (part of #1271)
- cost-table keys are documented as what they are, one grapheme (letters, apostrophes, tone letters and symbols) in NFC and lowercase, and the refusal for an uppercase key names the lowercase form to use; valid tables behave as before
- `pangloss screen --template-stage on` answers `no` for more words in grammars with suffix-only affix templates of three or more slots: the screen reads a cascade whose template zones require each template slot at most once, in order, with an ordinary rule between two passes, and the summary's `build.templateStage` reports the stage. No HermitCrab reading is lost. The option defaults to `off`, which leaves every output byte as before (#1170).

## 0.40.0

Released 2026-12-14.

### Breaking and format changes

- `stems` answers `classes` (a ranked list of the stem classes that fit each choice) in place of `class`, one choice per stem; `limit` is optional and unlimited by default (#1269, #1256)
- the browser binding's `analyzeText` and `analyzeWord` exports are removed; use `call(requestJson)` (#1264, #1265)
- the C ABI is version 6: `hc_service_open` takes `sources_json` (#1244)

### Parse results may change

- A one-segment deletion rule is undone as one star per place, so any number of copies of the deleted segment come back (#1036)
  - Readings the grammar generates with two or more copies of a deleted segment are now found at every `DelReapps` setting; no reading is lost
  - A deletion that cannot delete adjacent copies puts back one plain optional copy, so grammars whose deletions never run (Mbugwe) stay cheap
  - Three Mbugwe words (`tewaanjiyɛ`, `teyaanjiyɛ`, `chaanjiyɛ`) roughly double in analyzer work and now stop at the 50M native-ABI (FFI) step cap; their readings are unchanged at the CLI cap
- The screen's feature-bundle closure applies a feature-change rule only to rows its focus class accepts, so a grammar that folds independent cells no longer multiplies their feature variants: the `simultaneous-subrule-genuine-overlap` fixture closes to its 19 attested rows instead of 3,792 and its words are decided instead of refused for `budget.construction`, and `nullable-disagree-bounded-ltr-left` and the `suffixing-vowel-harmony` words the product stopped on are decided; screen rows on tam, sme, swh, etu, sena and amharic are unchanged (#1174)
- a compounding rule keeps the head root's morph record when an earlier zero-width rule (such as a Modify rule that changes nothing) took the root's only node: the analysis has its root morpheme instead of `root_morpheme_index` -1, and such an analysis now also appears as its own signature set, matching the fixed Machine HermitCrab (#1242)
- `stems` answers one choice per stem with the `classes` that fit it, ranked best first, instead of one row per stem and class; `limit` is optional and defaults to every choice found within the deadline, and counts stems (a word that five classes parse whole is one choice, so the choices that strip an affix are reached); the wildcard parser is built once per lexicon revision, not on every request (#1256)

### Changes

- spelling marks (the wordforms a person decided are correct or incorrect) are a source document, `pangloss-spelling-marks/v1` ([spelling-marks.md](docs/formats/spelling-marks.md)): `pangloss export-spelling-marks <project> --out <file>` writes it, `serve --spelling-marks <language>=<path>` reads it (a `.fwdata` still derives the same document in process), `ready.spellingMarks` lists each with its `sourceSha256`, and they apply to a dictionary language as well as a grammar (#1114)
  - the C ABI takes them at open: `hc_service_open` gains `sources_json` and `sources_len`, and `hc_abi_version()` is 6; hosts rebuild against the new header, there is no old open call
  - clients: `serve --project <fwdata>` is unchanged (it still derives the marks, `source: "fieldworks"`); a host that caches final `check` answers keys on `(grammarId, configHash)` plus the sorted `ready.spellingMarks[].sourceSha256` (Vern does this); FFI callers pass `NULL, 0` as `sources_json` to `hc_service_open` for no sources and accept ABI 6; the Rust `Session::with_spelling_overlay` and the `SpellingOverlay` export are gone, which matters only to in-tree users
  - an explicit `--spelling-marks` for the project's own language replaces the document derived from the project; `ready.spellingMarks` then lists only the explicit document's `sourceSha256`
- the `stems` early stop keys on the morphemes a reading will have, the key `stems` ranks by, not on how many rules the analysis word unapplied, and counts only stems it will offer: a rule applied more than once is one morpheme, so `limit` choices are now the best `limit` the search would find unbounded (#1203)
- the browser binding answers service requests and holds spelling marks (#1251, part 2 of #1114): `PanGlossGrammar.call(requestJson)` returns one response JSON through the same dispatcher as `serve` and `hc_service_call` (same ops and errors), `withSources(sourcesJson)` takes the C ABI's `sources_json` (`{"spellingMarks":[...]}`), and `ready()` returns the same `ready` record, `spellingMarks[].sourceSha256` included; marks stay out of `grammarId` and `configHash`
  - clients: a host that held the browser grammar and wanted marks calls `new PanGlossGrammar(xml).withSources(json)` and `call(...)`; `withSources` consumes the grammar object it is called on and returns the new one; `analyzeText` and `analyzeWord` are removed (Closes #1265): a host tokenizes its own text and asks `call` with `check` (one verdict per word, marks applied) or `parse`; the supplied-entry methods are unchanged
- `tools/bench/compare-hermitcrab.ps1` times a published SIL.Machine HermitCrab (NuGet) or XAmple against a published PanGloss release on a list of grammars, in wall-clock time with a time limit and a memory cap, writes CSV and a Markdown table, and computes speed-ups from parse time (wall time minus grammar load) (#1255)

## 0.39.32

Released 2026-12-11.

- `check` reports a rejected word whose letters from another script look like the language's own as `wrong-script` with a verified `fix`, and `misspelled` words with foreign letters carry `foreignLetters`; `suggest` offers the fix first as kind `script` and searches edits from the swapped word (#1051)
- `suggest` with a `costTable` no longer answers `complete: true` when its candidate pool lost edit-2 candidates: `cost_candidates_capped` now gives `complete: false` with `stopReason` `work_limit`, and `cost_generation_stopped` gives `deadline` (or `cancelled`), as the lazy edit-2 tier does without a table; `describe` lists `work_limit` among `suggest`'s `stopReasons`. Clients that treated a costed `suggest` answer as always complete (Motif, Vern) should read `complete` and `stopReason` (#1058, #1224)
- `suggest` suggestions now all carry a required `cost` (lower is better; 0 for case and diacritic variants, 1.0 per edit without a table), so a client validating against the 0.39.x schema must accept the new field; there is no serve schemaVersion bump and no shim. `costTable` (`pangloss.costTable/1`, `docs/formats/cost-table.md`) and `maxCost` are new optional request fields. Candidates are ordered by (tier, cost, word): edit-1 always before edit-2, the table orders only inside a tier, and without a table the order is unchanged (#1058)
- the `stems` op proposes from one wildcard root per class instead of from authored lexical patterns, so it answers for grammars with no `[Any]*` entry (tam, swh, sme, ejg); `status` `unavailable` is gone, an `accepted` answer carries `reason: already_parses`, a bounded search says `stopReason` `classes_capped` with `classesNotTried`, and an answer whose stems left out deletion-reinserted segments says `hidden_segments_left_out` in `limits` (#1080)
- **Breaking, against v0.39.28 (`stems` batch, #1122):**
  - `--describe` limits `stemsTried` (8) and `classesPerStem` (64) are removed; `wildcardSynthesis` (512 (analysis word, class) pairs per word) replaces them.
  - the `stems_capped` limit code is removed; `stems_unwritable` and `hidden_segments_left_out` are new.
  - `limit: 5` can now give 5 choices with `stopReason: max_choices` and `complete: false`, where it gave 4 with `complete: true`.
  - `max_choices` now also means the search settled early: `limit` choices could no longer be outranked, so more may exist.
  - a word's single `stopReason` follows a fixed order: a parse bound, then `classes_capped`, then `max_choices`.
- `pangloss serve` starts building the cascade screen in the background when the grammar is opened, so the first `screen` or `suggest` request finds it built or in flight; one-shot CLI calls stay cold, there is no new flag, and a refused or failed build is reported by the first request exactly as before (#1179)
- A grammar path is sniffed by extension case-insensitively for every kind, so `grammar.JSON` loads as a snapshot instead of failing as HC XML, and a reusable stats identity for `X.FWDATA` hashes the imported grammar as it does for `x.fwdata` (it hashed the file bytes). A snapshot `.json` load now reports the dangling-reference warnings a `.fwdata` load already did, in the same order. Parses are unchanged (#972)
- Retired English realization (#974). Gone with no replacement: `pangloss parse --natural-gloss` and `--realize-map` (an unknown-flag usage error, exit 2); the browser binding's per-analysis `gloss`, `complete` and `residue` fields and the `realize_toml` constructor argument (`new PanGlossGrammar(xml)`, `withoutWorkLimits(xml)`, `withWordMemCapMib(xml, mib)` (renamed so an old `withWordMemCap(xml, toml, mib)` call fails as not-a-function instead of reading the toml as the cap)); the `*-realize.toml` sidecars. Unchanged: `parse --gloss`, the binding's `leipzig` and `morphemeIds`, and each morpheme's `gloss`.
- The screen answers `yes` early when every layer above a pass contains the identity and the top layer can write a string of that pass; a grammar with a large free affix pool (Amharic) screens a word with about 20x fewer steps (#1137, #1223). A `yes` or `no` is never changed, but a word left `undecided` at `budget.screen-steps` may now be `yes`: the early tests' steps (at most 300 000 per pass) count in `steps` but not against `maxSteps`
- `suggest` screens the edit-1 and edit-2 candidates with one ball run per tier instead of one screen call per candidate; suggestions and their order are unchanged, and a tier that cannot use the ball says why in `limits` (#1104)
- The rules crate derives phonetic confusion pairs from the grammar at load (rule, geminate, ruleDeletion and multigraph pairs, each skipped subrule with its reason) and generates phonetic candidate words over grapheme codes read with the engine's segmentation: one-change (capped at 64), two-change (capped at 256) and lazily mixed words. This is library groundwork for phonetic `suggest` tiers: no CLI or serve output changes (#1186, #1187, #1205, #1209)
- `speller-measure` can build phonetic, own-pairs, mixed and real-misspelling typo streams per language, with no-swap counts, alongside the uniform one. This is a measuring tool; the shipped binaries do not change (#1211)

## 0.39.31

Released 2026-12-11.

### Parse results may change

- Analysis now refuses a final template in a stratum whose partial rules no word can reach from its part of speech, where it was off for the whole grammar when any rule was partial: Mbugwe's 1,500-word sample takes 0.29x the work, and the six words main memory-capped now return readings (#1036)

### Changes

- Releases also ship `pangloss-win-arm64.exe`, static musl `pangloss-alpine-x64` and `pangloss-alpine-arm64`, and `pangloss-linux-armhf`, each with a `.sha256` file

## 0.39.30

Released 2026-12-10.

- `pangloss screen --query` answers the marked queries on the same worker threads as the plain pass (`--threads`; blocks of 256 words, deadline and cancel asked before each block), so the marked pass no longer runs on one thread. Rows and per-query counts are unchanged. The `serve` screen op still runs on one thread.
- `pangloss screen --query` composes the layers no query carries in the shared plain chain, as the plain pass and each query's own chain already did, so the marked pass costs about 2.3x fewer instructions per word on swh C2b (730k to 318k, rows and per-query answers identical). The chain had been built one layer at a time since the backward screen landed (#997), which made the per-word marked pass about 4x the 0.39.18 forward pass.

## 0.39.29

Released 2026-12-10.

- `check` accepts a word in any normalization (NFC, NFD or mixed) and keeps one verdict per NFD wordform, and `pangloss serve` on a FieldWorks project applies the project's `SpellingStatus` to `check` and `suggest`: a wordform marked correct is `accepted` and one marked incorrect is `misspelled`, each with `source: "fieldworks"` (#1057)
- `screen` setup minimises composed layers with Hopcroft refinement: composition costs 0.5 G fewer instructions on tam and 3.5 G fewer on sme per run, rows identical (#1152)
- **BREAKING for `pangloss screen` callers.** `pangloss screen` and the `serve` screen op answer with guess roots on instead of marking every word `undecided` with `construct.guess-roots`: guessing is inert in any grammar the cascade builds, which refuses lexical-pattern roots. Rename map: `screen --guess` and `screen --guess=false` are gone with no replacement (an unknown-flag usage error, exit 2); the summary's `guessRoots` object (`effective`, `source`) is gone with no replacement, so a `no` now holds with guessing on or off. `serve --guess` and `batch --guess` are unchanged. `suggest` no longer builds a second no-guess cascade and reads the screen op's, under the screen's own 4 GiB build ceiling. Callers to move in step: Motif `PanGlossRequest.cs:681` and `MarkedScreenSource.cs:119`; vern `cli-screen.ts:106`, its search fixtures and `docs/design/{spellcheck,search}.md`.

## 0.39.28

Released 2026-12-10.

- `screen` also composes tag-writing layers and repeated blocks of up to three copies, and keeps a composition up to 600% of the layers it replaces: instructions per word fall 1.9x on tam and 1.8x on sme with the same rows (#1024)
- `serve`, the C ABI and the browser binding answer a `stems` op: stem and class choices for a list of 1 to 500 unknown words (`words`, `limit` 1 to 5, default 3) from the root-guessing path, one result per word in input order (classes as roots-file `ClassSignature`s); a deadline or cancel returns the finished prefix, so `results.length` is where to resume, and a one-stem preview of whether the word parses with a typed stem; it changes no session state and caches nothing (#1080)
  - A project's part-of-speech catalog id (`CatalogSourceId`) is now part of the grammar's content, so the grammar hash moves once, and so does every id built on it (`grammarId`) for a project whose parts of speech carry one; there is no migration, and a host that pins ids must re-pin.
  - The roots file (`LexiconDocument`) is schema 2: `ClassSignature` writes `canonicalEncoding` and `entryCount` like every other camelCase object. A schema 1 file is refused; there is no reader and no migration, so a host re-exports it. The snapshot format is 4 for `catalogSourceId` on a part of speech; a format 3 snapshot is refused, re-run `pangloss import`.
  - Proposals take `words`, never `word`: a single word is a list of one, and `word` alone is `bad_request`. `word` stays for the one-stem preview (`word`, `stem`, `class`), whose answer is unchanged; there is no alias and no reader for the old proposals shape (#1084).
- The screen of a guessing grammar now builds once per session, in the background, under the session's own limits, never under a request's deadline. A `suggest` or `screen` request waits for it up to its own deadline and answers `screen: "unavailable"` (or `build.status` `stopped`) if the build is not done; the build carries on, so a cold sme session no longer rebuilds it on every request. A build that panics answers an `internal` error and is not retried (#1124)
- The `lexicon` answer carries `grammarFingerprint`, the exact `sourceGrammarFingerprint` a LexiconDocument for the session's grammar should store, so a host's saved roots file loads back with `exactMatch` true; `ready` is unchanged (#1127)

## 0.39.27

Released 2026-12-10.

- `pangloss screen --query` computes each word's plain pre-image chain once for all the queries of a run instead of once per query (#1078)
  - Answers are unchanged. Each query's `screen` counters (`preimages`, `cycleSkips`) now count its marked chain only, and its `runSeconds` is its share of the set it ran in.
- `serve` answers a `lexicon` op that replaces the session's added stems with one LexiconDocument (schema 2, inline or from a `path`), so the next `check` and `stems` see them with no restart and no stale verdict; it refuses a schema 1 document, a malformed one, another grammar's and an unreadable file with typed `lexicon_*` codes, and answers the new revision, the entry count and the inactive entries (#1085)
  - Breaking: `LexiconDocument`, its entries, classes and authority now refuse an unknown key at any depth, so `hc_lexicon_import_json` and the browser `importSuppliedLexicon` answer `invalid_import_json` for a document that carries one; exporters must write exactly the schema 2 keys
- `--describe` no longer panics on `screen --deadline-ms`; a test now covers every flag under the release features (#1098)

## 0.39.26

Released 2026-12-10.

- `pangloss screen --query` answers a query with one chain over the layers instead of one whole screen per layer that carries it (#1023)
  - Answers are unchanged for every query that was answered before. The 16-carrier limit is gone: the reason code `budget.query-carriers` is no longer produced, and a query that was refused with it (for example a rule on every copy of a repeated stratum) now answers.
  - `pangloss.screen` is version 2. Each query's `screen` counters (`preimages`, `cycleSkips`, `tableBytes`) now describe the one chain, not a sum over carrier screens, and `tableBytes` counts each distinct table once. Motif and Vern: accept version 2 and drop `budget.query-carriers` from reason lists.
- `screen` composes runs of adjacent untagged phonology layers once at build, so each word runs fewer pre-images: steps fall 1.6x on tam, 7.1x on sme, 2.1x on swh, with the same rows (#1024)
  - A composition is kept only when its table is at most 300% of the layers it replaces and no input or result has more than 150 arcs per state; a cap or a rule leaves the layers separate and never changes an answer. Amharic is untouched.
- The `inventory` serve op, the C ABI and the browser binding answer `stemClasses`: every class an added stem can be stored in, with the same fields and `sig_` ids as the `class` of a `stems` choice, and `properNoun` from the project's POS catalog (absent means unknown or not a proper noun); the field is absent for a grammar that cannot hold added stems (#1080)
- `serve`, the C ABI and the browser binding answer a `stems` op: up to 3 stem and class choices for an unknown word from the root-guessing path (classes as roots-file `ClassSignature`s), and a one-stem preview of whether the word parses with a typed stem; it changes no session state and caches nothing (#1080)
  - A project's part-of-speech catalog id (`CatalogSourceId`) is now part of the grammar's content, so the grammar hash moves once, and so does every id built on it (`grammarId`) for a project whose parts of speech carry one; there is no migration, and a host that pins ids must re-pin.
  - The roots file (`LexiconDocument`) is schema 2: `ClassSignature` writes `canonicalEncoding` and `entryCount` like every other camelCase object. A schema 1 file is refused; there is no reader and no migration, so a host re-exports it. The snapshot format is 4 for `catalogSourceId` on a part of speech; a format 3 snapshot is refused, re-run `pangloss import`.
- `pangloss screen --deadline-ms <n>` bounds the build plus the run, and SIGTERM and SIGINT stop it the same way. A stop during the build writes no rows and `build.status` `stopped`; a stop during the word loop keeps the rows written as final, and the summary carries `stopReason` (`deadline` or `cancelled`) and `wordforms.done`. Every `--threads` worker observes it, the rows file and the summary are always written, the exit is 0, and a stopped word is never a `no` (#1095)
- `pangloss screen --query` observes the same stop: a query it had not finished is refused with `stopped.deadline` or `stopped.cancelled`, undecided for every row and never `no`, and no word is screened (#1095)
- `suggest` answers a language whose spelling source is a Hunspell pack: the pack's candidates within `maxEdits` (and the manifest's `max_edit_distance`), word-break splits ranked last, each group naming its `source` and its own `maxEditsApplied`; `screen` is absent when no group is a grammar's (#914, #912)
- `screen`: the joint closure answers simultaneous one-token focus, and the net arc cap rises to 1,000,000 with exact plans for iterative and deletion rules, so Amharic goes from all words undecided to 2 of 673 (#1040)

## 0.39.25

Released 2026-12-09.

- `pangloss screen --query` rows are `pangloss.screen-row` version 2: the per-row `queries` map is gone and a refused query (for example `budget.query-answers`) adds nothing to any row, which took one sme run from 46 GB of rows to a size proportional to the words (#1035)
  - Read `uses` (the `maybe` queries), `affected` and `queryReasons` (the `undecided` ones that were not refused); a followed query in neither answered `no`. A refused query, or every query of a refused build, is in the summary only. The `screen` serve op is version 2 with the same row change.
- `pangloss screen` refuses a grammar whose phonology nets would blow up (Mbugwe) in about a second and under 100 MB instead of after 24 s and 1.4 GB: each foma operation is charged against a per-operation cap before it runs, and a net over an arc cap ends the build. The refusal is still `budget.construction` and every word `undecided`; its detail now names the rule that tripped the budget (not the one after it) and the alphabet size, rows against attested (#1049)
- The `screen` op's first build now stops for a `cancel` or the request's `wordTimeoutMs`: it checks both between its construction operations (foma operations, layer charges and each layer's reduction) and answers `build.status` `stopped` with `reason` and `stopReason` `cancelled` or `deadline`, no rows. A stopped request is never `no` (#1072); since #1124 the build itself carries on in the background and is not lost
- `serve`, the C ABI and the browser binding answer a `suggest` op: spelling suggestions for one word, made from case, diacritic and edit-1 and edit-2 variants over the project's own letters and each verified by the grammar, with a total `timeoutMs`, a `maxSuggestions` cap and a `complete`/`stopReason` report; a build with `screen` skips candidates the screen proves unparsable (#912)
- `pangloss serve --dictionary <language>=<prefix>` (repeatable) holds Hunspell packs beside the grammar in one session, one spelling source per language: a second source for a language is refused at start naming it, `ready` lists the packs and their licences, and `check` results carry `source` (`grammar` or `dictionary`) (#914)
- `pangloss screen` admits a simultaneous phonological rule with a multi-token focus whose sites cannot overlap (a block rule with its environments dropped, still a superset of HermitCrab), where it refused the whole grammar with `construct.overlapping-simultaneous-multi-token-focus`; a focus that can overlap itself still refuses. The `construct.guess-roots` refusal detail now says to pass `--guess=false` (#941).

## 0.39.24

Released 2026-12-08.

### Parse results may change

- One word verdict now answers "is this word right" for the CLI text loop, the C ABI and the browser: the same statuses (`accepted`, `misspelled`, `incomplete`; `unknown-language`, `mixed` and `skipped` are named for the resident check), never a guess, and a lexicon root added through any adapter is seen by `parse` on every other (#961)
  - Browser: `analyzeWord` and `analyzeText` never return guessed analyses (they did when the grammar enabled root guessing); `analyzeText(text, profile)` no longer takes or returns a caller cache (`newCacheEntries` is gone, as are `fromCache`, `candidatesAccepted` and `parseMs`, replaced by `checkMs`); each word token carries the full verdict (`status`, `analyses`, `structured`, the stop flags, `revision`) plus `glosses`, in place of its own `analyses` array
  - C ABI: `hc_analyze_word_json` no longer retries with guessing when a word has no analysis, and its answer gains `status` and `captureCapped`; a grammar whose supplied lexicon cannot be built now fails `hc_grammar_load` with `HC_ERR_GRAMMAR_LOAD` rather than `HC_ERR_PANIC`
  - Supplied-lexicon export: `sourceGrammarFingerprint` is now derived from the grammar's semantic hash, so an export made before this release no longer matches exactly

### Changes

- `pangloss screen --threads N` screens a word list on N threads (default the logical CPUs, at most 8), one screen per thread over shared layer tables; rows and counts are identical to one thread and in input order (#1000)
  - A `screen` request now also honours `maxMemMib`: a word whose working automata pass it is `undecided` with `budget.screen-bytes`.
- `screen` now charges and checks its step and byte caps inside Moore refinement, the top-layer search, the raw pre-image and the layer-table read, so a word that passes a cap there ends `undecided` (`budget.screen-steps` or `budget.screen-bytes`) instead of running on (#1022)
  - Rows are unchanged on tam, swh and sme; the summary's `screen.steps` now also counts the top-layer search (up to 1.1% more on the lane samples).
- `screen` summaries no longer say `built` or `followed` for what was refused: a screen that refuses its layer tables (`budget.screen-bytes`) is `build.status` `refused` with `wholeCorpus` true, and a query stopped by the carrier limit, an unbuildable marked layer or a refused build is `queries.<name>.status` `refused` with its `code`, counted in `queriesRefused` (#1026)
  - Only the values change: rows, field names and schema versions are as before.
  - Motif: these `refused` values now reach readers that branch on `status == "refused"` (`MarkedScreenSource.cs`, lines 83-94), so its fallbacks now fire for a screen refused after build and for a query stopped by the carrier limit, where they saw `built` and `followed` before.
- `serve`, the C ABI and the browser binding answer a `check` op: one status per check (`accepted`, `misspelled`, `unknown-language`, `mixed`, `incomplete`, `skipped`) with the language that decided, each distinct wordform asked once per request, an ordered language set with the sentence's detected language first, and a `casePolicy` that defaults to the written form then its lowercase (Motif ADR 0019 D9); it carries no suggestions (#911)
- `screen` is now a service op: `pangloss serve`, the C ABI and the browser grammar answer `{"op":"screen","words":[...],"queries":[...]}` with the rows `pangloss screen` writes, from a cascade built once per session (#958)
  - The outcome rules and reason codes (ADR 0017) moved out of `pangloss screen` into one module in `pg-service`; the command is an adapter over it and its rows and summary are unchanged on tam, swh and sme.
  - `ready.capabilities` lists `screen` only on a build that has it: `pangloss` with foma-tools (every released binary), and the C ABI and `pg-wasm` when built with their `screen` feature.
  - The `ScreenRow` and `ScreenAnswer` types are in the service schema and `packages/service-types`; the op is experimental.

## 0.39.23

Released 2026-12-08.

### Parse results may change

- A grammar built from a FieldWorks project now computes each simultaneous phonological subrule's self-opaquing flag as `load` and HermitCrab do; before, a feature-changing simultaneous rule whose environment contradicts its output was treated as not self-opaquing, so its analysis stopped after one un-application pass and could miss a root behind a chain of changed segments (#970)

### Changes

- `pangloss screen` and `screen --query` now answer each wordform by a backward pre-image screen with per-wordform cycle detection over identical layers, replacing the forward product screen (#949)
  - A grammar with an unordered stratum of many copies decides far more wordforms, in milliseconds; `no` is still never a wordform HermitCrab parses, and a cap gives `undecided`.
  - Summary counters change (experimental): `budgets.screen` is `maxStates`, `maxBytes`, `maxSteps`; `screen` is `tableBytes`, `preimages`, `cycleSkips`, `peakStates`, `steps`. The `budget.screen-tuples` reason is gone.
  - Breaking surface change: the `budget.screen-tuples` reason is removed, and `budget.screen-states` now bounds the states of one pre-image automaton, not a DFA.
- One owned session now loads the grammar for `pangloss serve`, the C ABI and the browser grammar, so each reports the same `grammarId` for the same grammar and one named engine configuration (`cli`, `native_abi`, `browser`) sets each adapter's caps (#960)
  - C ABI: a service no longer has to be freed before its grammar handle (a compatible loosening; do not free a service while a call on it is in flight), and `ready.limits` and `configHash` now include the per-word memory ceiling, so a host's cached `configHash` changes once
  - Browser: `PanGlossGrammar` has read-only `grammarId` and `configHash` getters
- Every service op takes the same bounds (`maxWork`, `wordTimeoutMs`, new `maxMemMib`) and a new `cancel` request stops an in-flight request by id; a stopped run answers a result with one stable `stopReason` (#962)
  - Additive: `maxWork` and `wordTimeoutMs` keep their names and meaning on `generate`, `inventory`, `match`, `effects` and batch rows; `parse` and `segment` now take them too, and `generate` now honours the request bounds. `schemaVersion` stays 4
  - New stop reasons `memory_limit` and `cancelled`; every existing code is unchanged. `segment` answers a partial result with `stopReason` when stopped
  - `cancel` is answered on serve's stdin-reader thread and on the calling thread over the C ABI; the browser build takes only a cancel that arrives before its target and has no mid-flight cancel yet

## 0.39.22

Released 2026-12-08.

- `serve` reports the project's vernacular and analysis writing systems on its `ready` line (optional `writingSystems`: tag, direction, default font, `default` on the first of each), read from the project's current writing systems and their LDML; `schemaVersion` stays 4 (#898)
- `serve` and the C ABI answer a `segment` op: `isWordForming` and `joinsWords` per writing system, and the words of a decoded text with UTF-16 ranges mapped back to raw text through an offset map; apostrophes and zero-width joiners between letters stay in a word (Motif ADR 0026) (#913)
- Grammar facts list the feature GUIDs a compound rule states for its members as `required_features` references and `left_features` / `right_features` feature structures; only a non-head's are `applied`, a head's and an exocentric side's are `ignored` (#969)

## 0.39.21

Released 2026-12-08.

- A compound non-head root no longer has its required stem name enforced, and its excluded stem names are checked against its own features, not the inflected word's, so left members keep both their default and their stem-named allomorph under any head cell (#884, sillsdev/machine#663, divergence 142).
- A compound non-head root's stem name now answers to the features of the member it sits in: its entry's, plus the inflection features the compound rule states for that member (read from the rule's member MSA and carried in the snapshot as the new optional `features` on a compound-rule side). A required stem name passes when a region is compatible with them, the default allomorph is ruled out when they lie inside another allomorph's region, and a bare member the rule says nothing about still takes any stem. `export-hc-xml` refuses a snapshot that states member features (#939, sillsdev/machine#663, divergence 142).
- The C ABI (`pg-ffi`) is now an adapter over the service contract (#909, fixes #208): `hc_service_open`, `hc_service_call` and `hc_service_free` replace `hc_parse_word`, `hc_parse_batch`, their `_opts` siblings and `hc_generate_words`, and `hc_abi_version()` is 5. Hosts send the same JSON requests as `pangloss serve` and read the same responses; the binary result format and `HcStr` are gone.

## 0.39.20

Released 2026-12-07.

- `pangloss serve` answers `generate`, `inventory`, `match` and `effects` through the `pg-service` core too (#909, slice 2 of #908); `serve` now names no op but `shutdown`. Wire bytes and `schemaVersion` 4 are unchanged.
  - A refused `generate`, `inventory`, `match` or `effects` request now carries the message of the shared validation: an unknown field is `bad_request` naming the field, a mistyped field is named by path.
  - An empty `id` is `bad_request` (#931). A request is refused in this order: `unsupported_version`, `unknown_op`, `bad_request`.
  - The schema (`docs/formats/pangloss-service.schema.json`) and the TypeScript types now cover the four ops' answers and their error codes.
  - A JSON `null` for an optional field (for example `"maxWork": null`) now counts as absent; before it was `bad_request`.
  - The unused `detail` member is gone from the `ErrorBody` schema type; op-specific error members (`token`, `offset`, `near` ...) are documented in serve-protocol.md.
- `pangloss serve` reports a `grammarId` and a `configHash` in `ready` and on every `result` (#910). `grammarId` is `pg1:<semantic>:<writing systems>:<engine build>`, hashed from the data the parser uses (the semantic grammar snapshot, the writing-system definitions and the engine build), never from `.fwdata` bytes or mtime, so editing a text or note leaves it unchanged. `configHash` hashes the limits and parse options that change answers. Additive; `schemaVersion` stays 4.
- Releases now ship `pangloss-osx-arm64`, `pangloss-osx-x64` and `pangloss-linux-arm64` beside the Windows and Linux x64 files, each with a SHA-256 file and a `--version` plus tiny-parse smoke test on its own runner (#921).
- `release.ps1 -Prepare` runs a lane-corpus sample check (last release vs the new build, fixed word samples per lane grammar, undeclared lost or gained readings stop the release) when a local lane config exists, and fragments with `semantics: true` front matter lead the release notes under "Parse results may change" (#940)

## 0.39.19

Released 2026-12-07.

- A compound rule can now carry two options, `inflectBeforeCompounding` (FieldWorks LT-22721) and `deriveBeforeCompounding` (our proposal, sillsdev/machine#676) (HC XML attributes; snapshot `parserParameters.compoundRuleBeforeCompounding`), both off by default. This release only reads and carries them: a grammar that sets one is refused by name, and every grammar that does not is unchanged. The engine support, so a compound whose non-head carries a class prefix parses as in XAmple, follows (#905, divergence 143). **Motif sees:** a new optional snapshot key; `export-hc-xml` refuses a snapshot that sets it.
- `pangloss serve` answers `parse` through the new `pg-service` core (#909, slice 1 of #908).
  - `ready` gains `engine` (`version`, `build`), `capabilities` (the ops this server answers) and `limits` (the per-word ceilings the flags set); a `parse` result gains `op`.
  - A request may carry `schemaVersion`; a number greater than the server's is `unsupported_version`.
  - An unknown field in a `parse` request is now `bad_request` and names the field; before, it was ignored. A mistyped field's message now names it by path.
  - The request and response shapes are published as `docs/formats/pangloss-service.schema.json`, generated from the Rust types, with TypeScript types in `packages/service-types`. `schemaVersion` stays 4.
  - Every morph span and unattributed run in `morphSpans` (serve and `batch --analyses --morph-spans`) gains `wordRange`: the half-open UTF-16 range of the request's word, `null` when the surface is not its NFD lowercase.
  - `status` gains `CANCELLED`: the caller cancelled before the word started and nothing was parsed.
- `explain` no longer panics when a variant's main entry has only abstract stem allomorphs; the variant now parses as FieldWorks' `LoadLexEntryOfVariant` does (#926). The selection-recorder invariant failure is now a grammar error naming the entry, so bad data cannot panic `explain`. **Motif sees:** `explain` succeeds on such projects, and a bookkeeping failure surfaces as an error naming the entry.

## 0.39.18

Released 2026-12-07.

- Reverted: a compound non-head root's stem name is checked against the whole word's features again, as hc.dll does; the 0.39.17 change lost North Sámi compounds whose first part takes its genitive stem (#884).
- `serve` `parse` takes the opt-in fields `analyses` (each reading's morphs in the `pangloss.parse-analysis` shape `batch --analyses` writes, with no trace tree) and `morphSpans` (per-morph surface spans as `batch --morph-spans`); `schemaVersion` stays 4 (#895, #897)
- `pangloss serve` now answers every request already read when stdin reaches end of input, then exits 0, instead of exiting at once and dropping them. `shutdown` or killing the process still cancels (#896).
- `docs/pangloss-screen-queries.schema.json` is the JSON Schema of the `pangloss screen --query` file, with `kind` left open, and a test keeps it equal to the parser's accept/reject set (#899).

## 0.39.17

Released 2026-12-07.

- A compound non-head root's stem name is now checked against the member's own features, not the inflected word's, so a left member's default allomorph is no longer excluded by the head's case (#884, sillsdev/machine#663).
- Parsing undoes a deletion rule that removes one segment as "any number of copies" at each gap, so roots such as `kaniia`, `ttti`, `iptt` (also without the rule that follows), `TUIIIIKI` and an allomorph that generates the word are found whatever other rules exist and at every `DeletionReapplications`; `--remove-redundant-deletion-unapplications=false` turns this and the pruning off (see `docs/deletion-unapplication.md`). A morphological rule matches a deletion star at most once, so a root and an affix do not share deleted copies at one place (sillsdev/machine#670).

## 0.39.16

Released 2026-12-05.

- Rejection trace: compounding failures now reach `pangloss.diagnostic` (#879). New events for reasons already in the registry; `pangloss.diagnostic` stays at schemaVersion 3 and no tuple is new. Synthesis: `head_pattern` and `nonhead_pattern` (an `observe` per failing subrule, then one `reject` on the rule carrying the last pattern failure once every subrule has failed), `head_required_syntactic_features`, `nonhead_required_syntactic_features` and `head_productivity_features` (rule-level gates, `reject`). Analysis: `nonhead_productivity_features` (`observe`, one per subrule). `subject` is the compounding rule, `constraint_owner` the subrule where one applies; operands are `shape` or `features`. The rule's reject is a rejected path, so it can stand as a word's stop beside `pattern_no_output` at phonology, which stays an observe. **Motif sees:** more paths in the default capture (the observes share the four-per-row compound quota), and `rejected` paths whose stop is a compound reason. Parse answers and trace-off work are unchanged. Documented in `docs/formats/rejection-trace-v1.md`.

## 0.39.15

Released 2026-12-05.

- The parser now prunes redundant deletion unapplications, as sillsdev/machine#655 does (#874). It is on by default and cuts Mbugwe parse work by 35% and lets 27 words that used to hit the memory cap answer; `--remove-redundant-deletion-unapplications=false` (on `batch`, `parse` and `serve`) restores the unpruned search. The only readings dropped are those that exist because an unrelated rule's optional node adds a position (`ti` reading as the root `taai`); set `DeletionReapplications` to allow a repeated deletion on purpose. See `docs/formats/hc-mechanics.md` and divergence 140.

## 0.39.14

Released 2026-12-04.

- pg-wasm `analyzeText` now requires a segmentation profile and throws without one, as `pangloss analyze-text` requires `--profile`. The silent empty default since #213 split words at apostrophes, U+2019, ZWJ and ZWNJ that the writing system may configure as word-forming (ADR 0011). Callers derive the profile from the writing system; pass it as the third argument (#577).
- The stats cache writer and the FST emitter no longer write to stderr: `pg-stats` returns what a batch write did (stale staging files swept, whether it waited for the cache write lock) as `WriteNotices` and `WriteNotices::waited_for_lock`, which `pangloss` echoes (the lock-wait notice stays live through a caller-supplied notifier); the `PANGLOSS_TRACE_EMIT_STAGES` trace is removed because stage times are already in the compile profile; `pg-foma` census tests skip a missing corpus silently; the allow-list shrinks by two files (part of #642).
- Rejection trace: a compound analysis dropped because its first member is not a root allomorph now records `compound_nonhead_not_root` (#867). New reason code only; `pangloss.diagnostic` stays at schemaVersion 3. It is an `analysis` `observe` event in stage `morphology`; its `subject` is the compounding rule, its `constraint_owner` the subrule, and the `shape` operand holds the first dropped non-head as a pattern (`requested` null) with optional `occurrences` (splits dropped) and `examples` (up to three distinct shapes). One event per subrule per analysis word, at most four per row, never taking a reserved slot; the first rejection of each analysis-side reason (such as `lookup_no_seed`) now shares a reserve of an eighth of the row's limits. **Motif sees:** path `route` can now be null for these paths, events whose operands carry no `root` or `slot`, and `truncatedBy` can name `paths` when the quota omits compound stops. Parse answers and trace-off work are unchanged. Documented in `docs/formats/rejection-trace-v1.md`.
- The compiled foma proposer is quarantined behind the off-by-default `old-fst` cargo feature (ADR 0019): `batch --engine fst`, `batch --prefilter`, `grammar-health --fst`, `make-report`, `recipe-optimize`, readiness and health reports, the backend report, pack building and the pg-ffi `FomaProposer` path no longer exist in default or released builds. `pangloss screen` and the lazy cascade are unchanged. Motif sees `--describe` without `--prefilter` and `grammar-health --fst`; `--engine` accepts only `hc` (#869).

## 0.39.13

Released 2026-12-04.

- Four library crates no longer write to stderr: the root-search cache counters (`PG_ROOT_CACHE_STATS`), the FST candidate debug line (`HC_DEBUG_CANDIDATES`), the oracle-preparation progress lines and the unregistered-warning-code notice are gone (the last is already carried by `ImportWarningCode::Unregistered`); the stderr allow-list shrinks by four files (part of #642).
- A phonological rule that excludes several inflection classes now excludes a stem of any one of them, as FieldWorks means "none of these", instead of only a stem carrying every one (sillsdev/machine#668, divergence 139).
- The cascade layer build no longer slows quadratically on a state with very many token arcs: a rewrite rule over a large alphabet built its layer in about 50 s per rule and now takes under 5 s (provisional figure, measured on a loaded WSL host), with the same layers (#823)

## 0.39.12

Released 2026-12-04.

- `screen --query` marks a compound rule only for words whose head root can reach the rule's head requirement (the closure of the root's features under the grammar's affix, realizational and compounding rules): on a tam copy with one noun+noun rule the marked share falls from 77.3% to 29.4%. A syntactic feature a requirement checks is refused as `mark.unfollowable.category-track` where that restriction excludes roots (#832).

## 0.39.11

Released 2026-12-04.

- The cascade product walks each layer and token once per expansion instead of once per chain above it, so a word no longer pays about 0.4 s of pre-pass even under a small step budget; fuzz seed 85 runs in 1.9 s instead of 25.5 s (WSL, provisional), and on 500 Tamil words 306 products complete instead of 70, with the same graphs where both complete (#765).
- The `screen --query` oracle gate now follows an MPR feature whose only holder is a phonological subrule and compares the marks with HermitCrab (#835); the mutation cases for the other holder kinds of #829 were already in (#833).
- The environment gate's witness has new unit tests: class membership by unification (a planted member-list mutation is caught), rows written as nothing, and a fixture contrast showing the authored two-sided text refutes a word the compiled environment admits; the screen tests keep an infix pass of an environment query marked beside an unqueried one (#839).
- Allomorph environment lists now compare as sets, as Machine's `HashSet.SetEquals` does: an allomorph that lists a structurally equal environment twice free-fluctuates with a sibling listing it once, so the sibling is no longer blocked (#848).

## 0.39.10

Released 2026-12-04.

- `screen --query` marks a compound rule only for words whose non-head is a root HermitCrab can take: one of the rule's own stratum whose syntactic features unify with the rule's non-head requirement; before, any root counted. Following a syntactic feature that a non-head requirement names is now refused as `mark.unfollowable.non-head-restriction` (#832).
- `screen --query` on an environment query answers `no` for a word with no witness for any surface environment the query touches, when every per-run condition of the design holds, and reports the outcome as `envGate` in the summary (#839).
  - Ledger: n/a (screen precision)

## 0.39.9

Released 2026-12-04.

- Rejection trace: every retained path now names the event that stopped or observed it (#836). **Format change for Motif (`rejection-trace-v1`, `pangloss.diagnostic` schemaVersion 2 to 3):** path outcome `unresolved` is gone (observations are `observed`), outcome `cut` is new, `firstRejectEventId` is set for every outcome but `accepted`, each path carries a `route` naming its part of speech, and new event reasons `path_cap`, `budget`, `cut_unattributed` (kind `cut`, stage `search`), `validity_rejected`, `environment_unmet` (an allomorph whose required environments none matched; `operands.unmet` lists each environment with the failing side `left`, `right` or `both`) and an analysis-side `template_ineligible` record the paths a ceiling, a validity gate or an ineligible template used to drop silently. Reason codes are documented in `docs/formats/rejection-trace-v1.md`.

## 0.39.8

Released 2026-12-04.

- The `pangloss` binary now allocates with mimalloc, which cuts parse instructions by about 13% to 15% (12.9% to 15.4% measured) on the Swahili, Tamil and North Sami test grammars with byte-identical output. Each worker thread keeps its own heap, so peak memory grows with `--threads`; lower `--threads` if RAM is short (#548).
- A metathesis rule with a middle node now also lets a context node match an optional segment a deletion restored, so `asa` gets `R0` in `t s t a -> t a t s` with `t -> 0` and `p -> 0` (hc.dll generates it, its parser misses it; divergence 132, sillsdev/machine#649); `PRE+R0` for that word is still a known miss (#786).

## 0.39.7

Released 2026-12-03.

- When an allocation fails, `pangloss` now exits 75 and writes one `pangloss.error` line with code `run.out-of-memory` and `detail.requestedBytes` to stderr, instead of the allocator's abort text (`memory allocation of N bytes failed`) and SIGABRT or a fail-fast status; a host that matched that text must match exit 75 or the code instead. `--describe` names both under `interfaces.error` (#710).
- A root that an infix splits has its own environments and its disjunctive allomorph environments evaluated over the whole root, in both directions, as the fixed Machine does: a candidate `_ V` that holds only at the first piece no longer blocks, so `ginabas` parses as `ROOT+INF` where hc.dll gives no parse; a candidate `# _ #` that holds only over the whole root now blocks and `ginabs` parses; and `zuexbu` and `zuixdu` parse (divergence 138, sillsdev/machine#630) (#782, #804).

## 0.39.6

Released 2026-12-03.

- A root that an infix splits is no longer blocked by an earlier allomorph whose environment fails over the whole root, so `ginabas` parses as `ROOT+INF` in the infix-split suite grammar where hc.dll gives no parse; the root's own environments stay per piece, the hull never blocks what hc.dll lets pass, and two roots of one allomorph in a compound stay separate (divergence 138, sillsdev/machine#630) (#782).
- Compound parsing does less work on grammars whose compound head is a self-looping tail (`[h0 ANY+]`): on North Sámi 500 words 15% fewer work steps and 16% less CPU, analyses and their order unchanged. A word near a work cap may now finish where it used to hit the cap (#789).

## 0.39.5

Released 2026-12-03.

- A metathesis rule with a middle context node now analyses a word whose middle node a deletion restored as an optional node, so `asa` gets `R0` and `PRE+R0` in `s t a -> a t s` with `t -> 0` and `p -> 0`; hc.dll generates those words but its parser misses them (divergence 132, sillsdev/machine#649) (#763).

## 0.39.4

Released 2026-12-03.

- `pangloss screen --query` marks a phonological rule's words more tightly: an iterative epenthesis or deletion rule that has an environment marks only the words with a site where its first application can start, not every word. On tam the four epenthesis rules whose layers are built without their environments go from 247 of 247 words to none and the iterative deletion from 208 to 52; swh's widest rule from 487 to 157 (#774).
- Right-to-left metathesis: a boundary between the middle context node and the later switch stays in place, so it gives the fixed answer (#769).

## 0.39.3

Released 2026-12-03.

- `pangloss screen --query` follows `phon-rule` objects (and the classes and features phonological rules name): a word is `maybe` when the rule could have fired on it, fired or not, so a deleted or edited rule marks the words it changed and the words that gain a parse. A deleting rule beside partial rules and a rule with no layer stay `undecided` (#728).
- Right-to-left metathesis synthesis gives the fixed answer on confirmed hc.dll defects, with the oracle rule and the right-to-left metathesis boundary (#725).

## 0.39.2

Released 2026-12-03.

- `pangloss screen --query` follows `natural-class`, `environment` and `feature` objects by marking every entry and rule that references them; a reference it cannot place exactly stays refused by name (`mark.reference-unresolved`, `mark.unfollowable.*`) (#738).
- screen: the cascade admits one-token or empty-focus simultaneous phonological rules whose subrules overlap, built as a parallel replace; multi-token simultaneous focus is still refused by name. sme's screen goes from all words undecided to none undecided (#761, #735).

## 0.39.1

Released 2026-12-03.

- v0.39.0 was tagged but never published (its publish job was skipped, fixed by #764), so 0.39.1 is the first published build with 0.39.0's changes.
- Metathesis analysis keeps both pairings when its match skips an optional node a deletion restored between the switches: the switch with the other switch and the switch with the skipped node, so a prefixed word whose second prefix segment is that node (`pp+aspa` as `asa` in the `metathesis-skipped-optional-both-pairings` fixture) parses next to the root that needs the clean pairing (#392).

## 0.39.0

Released 2026-12-03.

- Batch: `--analyses --rules-fired` adds `rulesFired` to each reading, the keys of the morphological, affix-process, compound and phonological rules its derivation applied in firing order and the template and slot each affix filled, for Motif's Regression Selection (#672). It runs in the same pass as `--stats --cache`. Rows without the flag keep their exact bytes, `schemaVersion` stays 1, and no reading, order or work counter changes.
- `pangloss screen --query queries.json` answers `maybe`, `no` or `undecided` per wordform and named query of roots, morphological rules, phonological rules and compounding, without parsing the words (#699).
- Grammar load: an allomorph whose spelling cannot be segmented against the phoneme inventory (an unclassifiable control character, or a letter that overlaps a multigraph) is dropped with one `grammar.allomorph.unsegmentable` warning instead of refusing the whole load, as FieldWorks HCLoader drops it (ADR 0018, #709). `pangloss serve` now answers `ready` with the warning in `diagnostics`, where it answered `fatal` with none; `--diagnostics-out` and the MCP carry it too. The `substrate.classification-ambiguous` code, which described the refusal, is removed. An affix-process allomorph whose insert text cannot be segmented is dropped under `grammar.allomorph.process-build-failed`, and a form-based affix that fails in every environment records an environment-build-failed issue per environment (one `grammar.allomorph.environment-build-failed` warning) before its single unsegmentable warning.
- `pangloss screen --guess[=bool]` overrides the project's `GuessRoots` as `batch --guess` does: `--guess=false` screens a guess-roots grammar (a `no` is then relative to guessing off) instead of refusing it, and the summary records `guessRoots` (`effective`, `source`). With no flag a guessing project is still refused (#734).

## 0.38.0

Released 2026-12-02.

- CLI: every command except `serve` and `fst-verify` now takes a bare `--json` that prints a failure as one `pangloss.error` document on stdout, usage errors found before any output path is known included (`analyze-text`, `batch`, `generate`, `import`, `grammar-health`, `stats-cache`, `phonology-examples`, `fst-health`, `make-report` and `recipe-optimize` gained it; the commands that already had it are unchanged). Stderr keeps the same line (#678, #642).
- A phonological-rule node naming a phoneme, boundary marker or natural class that was never loaded is left out with one `grammar.rule.node-dropped` warning instead of refusing the project, as FieldWorks does; an allomorph naming an environment that does not exist drops it with a `grammar.environment.invalid` warning (the `grammar.environment.unresolved` code is removed); an HC XML rule, environment or affix allomorph naming an undefined character definition or class degrades the same way (#695, ADR 0018). The refusals that remain are listed in the ADR.
- Diagnostics: a saturated `--trace-rejections` row now keeps synthesis-stage stops. A quarter of the path and event limits is held back for the first synthesis rejection of each reason (disjunctive-allomorph blocking, an allomorph environment failure, a surface mismatch, a completion stop), so the analysis-side observations that precede synthesis no longer fill the row and leave Motif at "no stop recorded". `why-not` names the pinned allomorph whose input pattern missed during synthesis when the derivation ends in an unnamed `PartialParse` (#702). Analyses, their order and work counters are unchanged; the rejection schema is unchanged.
- The cascade yes/no screen composes each run of adjacent layers that write no tags into one reduced layer, so a grammar's many small phonology layers stop multiplying into the screen's tuple width; every answer is unchanged and a state, arc or work cap ends a run.

## 0.37.2

Released 2026-12-02.

- Parsing: the first-member root search of a compound rule is now one lazy root-trie walk per start within a rule application, instead of a search from the root for every split. Each split still asks the per-word root cache first and, on a miss, takes the walk's roots and work and stores them as the search would (#626). Analyses and their order are unchanged and no word does more work; work counters fall 13.3% on a six-rule North Sámi variant's 491-word sample and 1.6% on the base grammar, and no grammar measured does more work.
- `pangloss screen` decides more words and is far faster on North Sámi: a simultaneous deletion rule keeps its environment in the cascade (#693), and a determinised layer with at most `2 * raw_states + 16` states is kept instead of the raw nondeterministic one (#697). On a 60-word North Sámi sample undecided words fall from 51 to 0, and a 4,200-word list that took about 35 minutes, mostly undecided, screens in about 2.25 s with 0 undecided; yes/no answers and other grammars' rows are unchanged. The cascade backend also admits more grammars by building interior rules (infix, bounded truncation, reordering) in its layers (W9, #433): refusals drop for amharic, aweti, mbugwe and ceb, and sena and swh are admitted.

## 0.37.1

Released 2026-12-02.

- A segment natural class that contains a skipped phoneme is dropped whole, as FieldWorks' HCLoader drops it, and a rule pattern node naming the dropped class (or a skipped copy) is omitted while the rule keeps its other nodes, each drop with its own `grammar.rule.node-dropped` warning; a metathesis rule that loses a switch node is dropped whole; none refuses the load (other lost rules still do). (#640)

## 0.37.0

Released 2026-12-02.

- Parsing: a compound rule's FST traversal now drops an instance on the arc that closes the first member when no eligible root can end there, instead of walking it over the whole suffix and discarding the finished match (#437). Analyses and their order are unchanged; work counters fall 53% to 70% on the North Sámi samples, 3.7% on Indonesian and 0.5% on Sena, and every other grammar measured keeps identical work.
- An allomorph environment passes a segment with several values for a pinned feature only when the pin contains all of them, as hc.dll's `SymbolicFeatureValue.IsSupersetOf` requires; a segment with `place: lab cor` no longer passes a `[place:lab]` environment. Rewrite and morphological rules keep their matching (#634).
- `pangloss screen` answers yes, no or undecided per wordform of a `wordform<TAB>count` list from the FST alone, with a streamed `pangloss.screen-row` file and a `pangloss.screen` summary; `--morphemes sets` is refused until it is implemented (#635).
- A phoneme or boundary marker whose spelling is already taken no longer fails a load: the first definition keeps it, the later one is skipped whole and reported as a warning (also for hand-authored HC XML, which used to refuse). The standard morpheme boundary and the built-in null and syllable boundaries keep their spellings in either order. Grammar health now rates the collision a warning, not an error. A natural class that names a skipped copy loses only that member, and a rule that names one is dropped, each with a warning; neither refuses the load (other lost rules still do). (#640)
- `--diagnostics-out <path>` on every command that loads a grammar (`batch`, `parse`, `generate`, `why-not`, `import`, `analyze-text`, `phonology-examples`, `readings-histogram`, the foma-tools commands) writes the load diagnostics as one `pangloss.diagnostics` 1 document: the same `GrammarHealthDiagnostic` records as `grammar-health` 6 and serve's `ready.diagnostics`, with `count`, `byLevel` and every item, unbounded. The file also carries `outcome` (`ok` or `failed`) and is written when the command fails, with the compile failure's diagnostics when the grammar did not compile; an earlier file at the path is removed first. The stderr echo is unchanged, so every line Motif parses keeps its text (#642).
  - Motif consumer note: nothing to change, no Motif pin moves and no default bytes change. Motif can read grammar warnings for a batch run from this file instead of matching `warning:` and `capability:` lines on stderr; do that only after a structured replacement for the unsupported-grammar decision exists, because those stderr lines stay in place until then.
- `pangloss serve` 4: the `ready` line carries a required `diagnostics` array of the `GrammarHealthDiagnostic` records that `grammar-health` 6 lists for load warnings, including a boundary marker or phoneme skipped for a duplicate representation (`grammar.boundary.nfd-collision`); a clean grammar has `[]`. `pangloss.serve` goes from 3 to 4, so a client that needs the diagnostics can tell an old server from a clean grammar. The stderr echo of the warnings stays (#642, #640).
  - Motif consumer changes: FakePanGloss's `ready` line carries `"schemaVersion":4` and `"diagnostics":[]`; the serve client (WarmPanGlossPool) requires version 4 and reads `ready.diagnostics` (each record is a `grammar-health` 6 diagnostic: `level`, `code`, `description`, `subjects`); re-pin `contract/motif/serve.json` and `describe.json`.
- The cascade yes/no screen determinises, trims and minimises each layer once per grammar before building its subset construction, which cuts the cold screen time per word by about three orders of magnitude on a large Bantu grammar without changing any yes/no answer (#669).
- The FST path now builds against foma-rs 0.5.2 (was 0.4.2). The upstream fix for lexc multichar symbols containing an escaped `%0` is included; behaviour on the Sena cascade and batch rows is unchanged.

## 0.36.1

Released 2026-12-01.

- Compounding-rule analysis skips each split whose first member ends where no eligible root can end, before the root search and the shape build; analyses, their order and traces are unchanged, work and stats counters drop, and long North Sami compounds do less work (#437)
- `pangloss grammar-health` warns (`grammar.rule.loose-deletion`) about a phonological deletion rule whose input class is no tighter than its neighbouring context and has no variable tying the two, such as `C → ∅ / C __`, which deletes any consonant after any consonant instead of only a geminate; analysis restores a consonant at every such position. No schema change (#626).
- An allomorph environment now fails on a segment that has no value for a feature the environment pins, as hc.dll's subsumption does: an archiphoneme with no place no longer satisfies a root's `[place:lab]` left environment, so `edge-cases/archiphoneme-environment-surface-input` `Nka` has no analysis (#629).

## 0.36.0

Released 2026-11-30.

**Breaking — consumers must act on** (#552; nothing old is read, accepted or aliased):

- Exit codes follow one table (`docs/formats/error.md`): 0 ran (honest non-answers included), 1 ran and failed, 2 usage, 3 missing prerequisite. A `parse` stopped at a work cap, timeout or invalid word shape now exits 0 (serve `parse`'s `exitCode` too); the verdict is in the data or the stderr note. Flag conflicts and bad values that exited 1 now exit 2; `facts` and `cost-compare` exit 3 for a missing prerequisite. Under `--json` a failing command prints one `pangloss.error` document on stdout (`{type, schema, schemaVersion, command, code, message, hint?, detail?}`); serve's `fatal` codes `bad_arguments` and `load_failed` are `usage` and `grammar_load_failed` (#537, #538).
- Outputs are flags: the main output of `batch`, `import`, `grammar-health`, `fst-health`, `coverage`, `plan-diagram`, `make-report`, `recipe-optimize`, `phonology-examples` and suite-mode `why-not` is `--out <path>` (stdout when absent); extra outputs are `--<thing>-out`. `stats --format jsonl` and `parse --trace-format json` become `--json`; `fst-verify --json <path>` becomes `--report-out <path>`; the `describe` subcommand is removed (`--describe` stays). Every old spelling is a usage error (exit 2) naming the new flag (#540).
- Every JSON document carries `schema: "pangloss.<name>"` and an integer `schemaVersion`, replacing the mixed ids: `pangloss.trace-details` is 7 (was `.v5`/`.v6`), the `batch --analyses` rows are `pangloss.parse-analysis` 1 (was `fieldworks-parse-analysis/v1`), serve is `pangloss.serve` 3, grammar-health is `pangloss.grammar-health` 6. Input documents follow too: the facts context is `{"schema":"pangloss.facts-context","schemaVersion":1}` (was `format`/`version`) and the `phonology-examples` request `version` is `schemaVersion`; the old fields are refused (#546).
- `--describe` `facts.contextFormat` and `contextVersion` are now `contextSchema` and `contextSchemaVersion` (#546).

The "Migrating from 0.35 to 0.36" entry below gives the old-to-new mapping for every flag, exit code and schema id. The full Motif and fieldworks-parser-conformance lists are on https://github.com/sillsdev/PanGloss/issues/552.

**Also in this release:**

- `pangloss readings-histogram <batch.tsv> --grammar <grammar> [--limit N]` also reports, for each Reading of the run, the kinds of object it uses (`lex_entry`, `morph_rule`, `guessed_root`, `unresolved`, joined into a `shape`) with the object key `stats --group object` uses, and for every extra Reading of a word the morphs it adds and lacks against the first entry of the sorted signature (#396, #619); the flags are new and the default output is unchanged, and no `batch` or parse work changes. See `docs/formats/batch-tsv.md`.
- Releases now include `THIRD_PARTY_NOTICES.md`, generated from `Cargo.lock`: every third-party crate in the `pangloss` binary, `pg-ffi` and the WebAssembly module with its licence text, the MPL-2.0 source notice for Spellbook, and the statement that Dictionary pack data is user-supplied and not bundled; the lint gate fails when it is stale (#222, #617).
- `generate`'s pick for an underspecified segment is documented and pinned by a test (#229, #616).
- The retired conformance copies are gone: tests read the conformance suite's survivor cells instead (#610).
- Rust CI runs one lint job, folds conformance into build + test, and no longer repeats on the push to main (#613).

**Details of the breaking changes:**

- Every command now exits by one table (`docs/formats/error.md`): 0 ran, honest non-answers included; 1 ran and failed; 2 usage; 3 missing prerequisite. Each command declares its `exitCodes` in `--describe`, and a test fails when a command returns a code it does not declare. Breaking exit changes: a `parse` stopped at a work cap, timeout or invalid word shape (also `serve` `parse`'s `exitCode` and `batch` with `--trace` on one word) now exits 0; in plain-text mode its verdict is only the `parse incomplete` note on stderr, and in the `--trace` JSON document, the `serve` response and the `batch` status column it is in the data; flag conflicts and bad flag values that exited 1 now exit 2 (`batch`, `parse`, `why-not`, `stats`, `grammar-health`, `generate`, `make-report` and others); `facts` and `cost-compare` exit 3 for a missing prerequisite (#537).
- Under `--json`, a failing `why-not`, `export-hc-xml`, `facts`, `coverage`, `plan-diagram`, `readings-histogram` or `cost-compare` prints exactly one `pangloss.error` document on stdout (`{type, schema, schemaVersion, command, code, message, hint?, detail?}`) and exits by the table; stderr text is unchanged for these commands, except that `export-hc-xml` and `facts` lead with their typed code. Codes are `usage`, `missing_prerequisite`, `grammar_load_failed` (compile report nested in `detail`), `bad_request` and `internal`, plus the typed codes `export-hc-xml` and `facts` already printed; `--describe` declares them per command in `errorCodes` and `interfaces.error`. `export-hc-xml --json` on a refused export now prints that error document (code `bad_request`, refusals in `detail`) instead of a `status: refused` document, and `serve`'s startup `fatal` line uses the codes `usage` and `grammar_load_failed` (were `bad_arguments` and `load_failed`; its stderr line no longer leads with the code, and a plain-text argument error is `internal`) (#538).
- Breaking: the main output of `batch`, `import`, `grammar-health`, `fst-health`, `coverage`, `plan-diagram`, `make-report`, `recipe-optimize`, `phonology-examples` and `why-not` (suite mode) is now `--out <path>` (stdout when absent) instead of a positional argument; extra outputs are `--<thing>-out`. `stats --format jsonl` and `parse --trace-format json` become `--json`; `fst-verify --json <path>` becomes `--report-out <path>`; the `describe` subcommand is removed (`--describe` stays). An old spelling is a usage error (exit 2) that names the new flag (#540).
- Breaking: every JSON document now carries `schema: "pangloss.<name>"` and an integer `schemaVersion`, replacing the mixed ids (`pangloss.trace-details.v5`/`.v6` is `pangloss.trace-details` 7; `pangloss.diagnostic.v1` is `pangloss.diagnostic` 2; `pangloss.whynot.v1` is `pangloss.whynot` 2; grammar-health `schema_version` 5 is `pangloss.grammar-health` 6; compile errors, describe, serve ready line, `pangloss-retire/v1` and the fst, coverage and plan-diagram reports likewise; `batch --analyses` rows were `fieldworks-parse-analysis/v1` and are `pangloss.parse-analysis` 1). Input documents follow the same rule: the phonology-examples request `version` is `schemaVersion`, and the facts context `format`/`version` are `schema: "pangloss.facts-context"` and `schemaVersion`; the old fields are refused. The facts SQLite file keeps `pangloss-grammar-facts`. Streams, the batch TSV and SQLite files declare their schema and version in the `outputSchema` rows of `--describe`. No reader accepts the old ids (#546).
- Every `pangloss` command now reads its arguments through one shared parser driven by the same flag declarations `--describe` and `--help` print. Unknown flags, missing or empty values, wrongly typed values, repeated flags and wrong argument counts are usage errors on stderr with exit 2 (they were exit 1 with command-specific wording). `--` ends flag parsing, so `parse g.xml -- --help` parses the word `--help` instead of printing help. Flags and positionals may be mixed in any order on `generate` and with `--result-cache`. `--describe` now declares `--guess` and `--always-enforce-final-templates` as optional-value flags (`=false` is accepted), declares `generate`'s root morpheme id as optional, and lists flags the commands already accepted but did not declare (`--fst-*` on `grammar-health` and `fst-health`, the `cost-calibrate` mode flags) (#540, #537).
- Also changed by the shared parser: `stats` with no arguments now exits 2 (it printed the option list and exited 1); `--allow-unproven` is an unknown flag (exit 2) in builds without developer tools; `diagnostic`'s typed `bad_request` errors for a repeated or valueless trace flag are now generic usage errors (exit 2, no `PANGLOSS_DIAGNOSTIC_ERROR` line); and `--guess` and `--always-enforce-final-templates` now take an optional value (`--flag` or `--flag=true|false`) in `--describe` (#540).
- Migrating from 0.35 to 0.36 (#552; the full Motif and fieldworks-parser-conformance lists are in [the S7 comment](https://github.com/sillsdev/PanGloss/issues/552#issuecomment-7295598496) and [the S8 comment](https://github.com/sillsdev/PanGloss/issues/552#issuecomment-7298304048)). No old spelling or id is accepted; an old flag is a usage error (exit 2) that names the new one.
  - Flags: `batch <g> <w> <out.tsv>`, `import <p> <out>`, `grammar-health <g> <out>`, `fst-health`, `coverage`, `plan-diagram`, `make-report`, `recipe-optimize`, `phonology-examples` and suite-mode `why-not` take the main output as `--out <path>` (stdout when absent); extra outputs are `--<thing>-out`. `stats --format jsonl` and `parse --trace-format json` become `--json`; `fst-verify --json <path>` becomes `--report-out <path>`. The `describe` subcommand is gone; use `--describe`. Only `-h` and `-V` are short forms, and `--` ends flags.
  - Exit codes: 0 ran (a `parse` stopped at a work cap, timeout or invalid word shape is now 0, as is serve `parse`'s `exitCode`), 1 ran and failed, 2 usage (flag conflicts and bad values that exited 1), 3 missing prerequisite (`facts`, `cost-compare`, `stats` on a word-only cache). Under `--json` a failure is one `pangloss.error` document on stdout. Serve `fatal` codes `bad_arguments` and `load_failed` are `usage` and `grammar_load_failed`.
  - Schema ids: every JSON document carries `schema: "pangloss.<name>"` and integer `schemaVersion`. `pangloss.trace-details.v5` and `.v6` are `pangloss.trace-details` 7; `pangloss.diagnostic.v1` is `pangloss.diagnostic` 2; `pangloss.whynot.v1` is `pangloss.whynot` 2; grammar-health `schema_version` 5 is `pangloss.grammar-health` 6; compile errors and `--describe` `schema_version` become `schemaVersion` (compile-error 2); `pangloss-retire/v1` is `pangloss.retire` 2; `fieldworks-parse-analysis/v1` is `pangloss.parse-analysis` 1; the `facts --json` result is `pangloss.facts-result` 1 and its old `schemaVersion` 10 is `factsSchemaVersion`; the stats manifest is `pangloss.batch-stats-manifest` 3.
  - `--describe`: `interfaces.serveProtocol` and the serve ready line's `protocol` are `interfaces.serve.schemaVersion` and `schemaVersion` (3); `interfaces.batchTsv` is an object (`schemaVersion` 5); `facts.contextFormat` and `contextVersion` are `contextSchema` and `contextSchemaVersion`.
  - Input documents: the facts context is `{"schema":"pangloss.facts-context","schemaVersion":1}` (was `format` and `version`); the `phonology-examples` request field `version` is `schemaVersion`; the old fields are refused. The generate request is unchanged.
  - Unchanged: batch TSV 5, serve ops, the facts and stats SQLite files (`pangloss-grammar-facts` 10, `pangloss.stats-cache` 13).

## 0.35.8

Released 2026-11-30.

**Consumers must act on:**

- Grammar facts schema 9 becomes 10 (`FactsSchemaVersion`): the new `entry_ref` table holds one row per `LexEntryRef`; regenerate facts files, v9 is no longer read (#266, #607).
- Snapshot format 1 becomes 2: a saved snapshot JSON is refused; re-run `pangloss import` (#607).
- `pangloss --help` and `pangloss <command> --help` now print to stdout and exit 0 (sillsdev/motif#721).
- New command `pangloss export-hc-xml` (#565).
- `parse --trace` text output gains a `work:` line after the signature line (#599).
- Allomorph forms, phonemes and insert-phones are read only in the default vernacular writing system, as FieldWorks' HCLoader does: an entry whose only form is in another vernacular writing system is no longer read through it, and a phoneme with an empty default representation is dropped. A project that has forms but no vernacular writing system now fails to compile with a clear error (#594, #603).

- Facts schema is now 10: the new `entry_ref` table has one row per `LexEntryRef` of every entry, in full and light files, so a variant ref with no component or type, and a complex-form ref on an entry with senses, can be found (#266). Facts v9 is no longer written or read.
- `pangloss --help` and `pangloss <command> --help` (also `-h`) now print usage to stdout and exit 0. Each command's help lists its positionals, every flag with its value type, default and level, exit codes and an example, rendered from the same table `--describe` prints, so the two cannot disagree. A bare `pangloss` or unknown command still prints the long usage to stderr and exits 1 (#536).
- `pangloss --describe` now declares, per flag, `valueType` (or `enum`), `default`, `valueForm`, `repeatable` and `level`; per command `level`, `outputSchema`, `exitCodes`, `errorCodes` and `example`; and a top-level `environment` list. All new keys are additive and experimental; a gate test fails when the inventory in `docs/formats/INTERFACES.md` and `--describe` disagree (#539, #542).
- The native `pg-ffi` confirming parser now carries the ABI v1 work cap (50,000,000 steps) instead of running unbounded, so a runaway confirmed word reports `capped` (#560).
- A reusable `batch --stats` cache is capped at 512 MiB: past it the oldest runs are evicted (words and facts), the file is vacuumed and the eviction is reported on stderr; stale `pangloss-stats-*` staging files older than 24 hours are removed (#561).
- `pangloss export-hc-xml <snapshot.json>` writes the HermitCrab XML the C# loader reads for a snapshot (`--out`, `--json`), and refuses with a typed reason what XML cannot express, such as provisional segments (#565).
- `parse --trace` in its default text format prints a `work:` line (`work:<TAB><W> of <N>`) after the signature line for every word, finished or capped, where W is the work-step count `--work-cap` bounds and N is the cap or `unbounded` (#599). `--trace-format json` and `--trace-details` are unchanged (the latter already reports `search.workSteps`); `batch --work-columns` and serve `workSteps` already report it per word.
- Facts `entry_ref.ref_kind` is now FieldWorks' `LexEntryRef.RefType`, so a complex-form ref with no types reads `complex_form` instead of `variant` (#607). The snapshot format is now version 2: every `EntryRef` carries a required `ref_type`, and version 1 snapshots are no longer read.

## 0.35.7

Released 2026-11-30.

- Compounding-rule analysis skips a rule whose first member cannot end in any eligible root, answering the question with one walk of the root trie; results and traces are unchanged and a North Sami word list does 39% less work in total, with single long compounds 39-88% less (#437)
- A word is no longer stopped as `MEMCAP` because duplicate stratum outputs kept their memory charge, the root-answer table is charged to the word's memory meter, and the early root check is bounded by the word's timeout and a step allowance of its own instead of running unmetered (#553).
- `batch --result-cache` eviction no longer deletes folders it didn't create: only 64-hex key folders holding the cache's own marker are removed, a non-empty root without the marker is refused, and the key now covers a `.fwdata`'s sibling `WritingSystemStore/*.ldml` files.
- Affix un-application now runs a register-free acceptance pass over each allomorph's automaton before the full traversal and skips the traversal when no accepting state is reachable, so parses of Dravidian-class grammars do far less work; analyses and their order are unchanged (#579). The pass holds the live states of a position in one machine word, allocates nothing, evaluates each constraint once per position and charges one work step per evaluation. Windows instruction counters (5 repeats, 100 words per grammar): Tamil p145 heaviest 24 words -84.94%, Swahili -4.03%, Sena -0.30%, Mbugwe -0.24%. Linux work steps (deterministic counts, not time): Tamil 3.9x to 7.5x fewer, Swahili +1.6%, Sena +0.6%, Mbugwe 0%, and a few small test words' `work_steps` rise 1% to 6%. An automaton of more than 64 states or constraints is not tested: the pass answers true, so the traversal runs as before.
- Parsing no longer multiplies the search when an affix has several derivational MSAs with different From inflection classes: adjacent affix pairs whose inflection-class gate no synthesis could pass are dropped during analysis, with identical analyses (#584). Linux work steps fell by about 575x on one Swahili grammar; this is a provisional work-step count, not a speed measurement.

## 0.35.6

Released 2026-11-27.

- `pangloss generate --requests` can write all rows to `--out <rows.jsonl>` with a bounded stdout summary, address a root by `target` (entry, sense or MSA; every stem MSA when none is named) with `status` and `cause` on each row, and take an explicit `cell` of affix MSA combinations with `comboKey`, `cellIndex` and a shared work budget (sillsdev/motif#278).
- `--without <rule guid>` on a real FieldWorks project (`parse`, `batch`) is no longer always refused as a dangling reference: the check ignores `conversionProvenance`, which lists every record guid (#397).
- Fix four doc and code mismatches in the API surface (#543): the `serve` summary lists all ops, USAGE lists `stats-cache` and the `--trace-rejections` flags, `docs/formats/trace-details-v2.md` is renamed `trace-details.md` with no stub, and `recipe-optimize --oracle-word-timeout-ms` is removed (use `--oracle-liveness-net-ms`). Breaking (dev tooling only): the removed flag and the renamed doc path.
- Removed the `pangloss serve` ops `health` and `shadowedAllomorphs` (they now answer `unknown_op`) and their `--describe` entries; use `pangloss grammar-health <project> [--shadowed [--include-selectable]]` instead (#544).
- `batch --stats` no longer aborts and loses every measured word when one word's object work exceeds its budget or a feature predicate has no owner (both now count a warning in the run summary), duplicate input forms and words taken over by a later run no longer inflate run word counts, `--cache-pack` held up by a reader warns instead of failing a committed run, `mixed_settings` ignores runs that own no words, duplicate approved analyses no longer read as missing, `grammar-health --snapshot-out` is written atomically, and `stats` ignores unknown counter kinds instead of panicking.

## 0.35.5

Released 2026-11-27.

- Added Rust tests mirroring the required-slot look-ahead cases machine #575 gained after the port (boundary-only infix, empty unbounded run, optional node before a prefix, inner material inside the outer suffix); the look-ahead already behaved the same, so no behaviour changes (#25).
- The conformance suite pin moves to babd5f4 and the two narrowing-boundary alpha-lhs fixtures now come from it instead of conformance-staging (#33).
- Rejection trace names `required_slot_uncoverable` when a template's required slot cannot be filled by the target's affixes, so such target rows are no longer `unknown` with `owner_unobserved` (#364).
- `pangloss readings-histogram <batch.tsv> [--json]` counts the words of a `batch` run by Readings per word (0, 1, 2, ...), with words that did not finish `ok` listed apart (#396); new command only, no existing output changes. See `docs/formats/batch-tsv.md`.
- Added negative tests proving `pangloss why-not` leaves the owner `unknown` for a category clash across several rules, an empty required slot with two applicable templates and a surface mismatch, and documented that new failure kinds may appear within v1 and unknown kinds must be read as `unknown` (#397).
- `pangloss why-not` now names the owning object for a stem-requirement feature clash (`feature_clash`, the affix rule), an empty required slot (`required_slot_empty`, the template and a new `slot` field), a family block (`other_gate` gate `family_block`, the blocking entry) and a failed `require` co-occurrence rule (new kind `required_co_occurrence`), additively in the report schema and `--describe`; a surface mismatch, a clash between rules and every other failure stay `unknown` because no single object is proven (#397).
- `parse` and `batch --without` now also leave out phonological rules, compound rules, affix templates and ad hoc co-occurrence rules, parsing exactly as a grammar with that rule deleted; an affix template slot or any other object is refused with its kind (#397).
- `pangloss generate` can force a root or stem form with `formGuid` (only that form's seeds run, an affix `formGuid` stays refused) and mark each surface `attested` against a word list with `--requests ... --attested <words.txt>` or the `serve` `generate` fields `attestedWords` / `attestedWordsFile`; output is unchanged without them (#398).

## 0.35.4

Released 2026-11-27.

- A WordMaker exemplar set whose pattern opens with `[:` is now refused as an unsupported Unicode set property, as LibLCM (ICU 70.1) refuses every such pattern that is not a valid property (#221). `[:]`, `[:a\:]`, `[:L]` and `[::]` used to load as literal characters; a colon after whitespace, an escape or other characters (`[a:b]`, `[{c:h}]`, `[ :]`) is still a literal. Valid properties such as `[:L:]` were already refused because property sets are not computed.
- Release notes are now fragments (#377): a pull request adds one `changes/unreleased/<issue>-<slug>.md` bullet instead of editing `CHANGELOG.md`, and `rust/tools/release.ps1 -Prepare` folds them into the new version section in file-name order and deletes them, so open pull requests stop conflicting on `## Unreleased`. A legacy `## Unreleased` section is still folded in first.
- Divergence 132's status now points at machine#649 and #392 instead of the closed #381.
- `pangloss parse --rule-costs[=N]` and the `serve` `parse` field `ruleCosts` now list the objects that reserved the most work steps for one word, so a word the parser stops on shows which rule spent the budget; with `--trace-details` or `traceDetails` the document becomes trace-details v6 and carries them, and without the request trace-details stays v5 (#390).
- Rust CI and Conformance CI now run on the GitHub merge queue (`merge_group`), with every required job reporting, a per-group concurrency key and the docs-only skip decided from the queue's own diff.
- `pg.ps1` heavy modes now wait for `stile admit` themselves (new `-AdmitTimeoutSeconds`, `-ReleaseBlocker`; exit 29 stile failed, exit 30 wait timed out) instead of relying on callers to run it first.

## 0.35.3

Released 2026-11-26.

- `pangloss generate <grammar> --requests <file.jsonl|->` answers a JSONL batch of generation requests (#398): one `serve` `generate` request per line, one response per line in input order, each equal to what `serve` returns because both run the same code. A bad line is an error row (`malformed_json`, `bad_request`, `unsupported_form_selection` and the other serve codes) and the batch continues; exit 0 once every line is answered, 1 for a bad argument, unreadable input or grammar that fails to load. New flag only; `--request` and the positional form are unchanged. No paradigm or forced-allomorph mode: `formGuid` is still refused. See `docs/generation.md`.
- `pangloss stats --group object|allomorph` ends each row with `words` (and a `words` field in `--format jsonl`), the number of distinct input words in which the object or allomorph has at least one use (#396); `uses` still counts appearances, so a word with two readings that use an object is 2 uses and 1 word. Existing columns and their order are unchanged. Counts this Rust parse only, not hc.dll. See `docs/optimize-grammar-with-stats.md`.
- `pangloss serve` has a `health` op (#384): one process that loaded a grammar answers `health` and `parse` requests without loading again, and `health` returns the report `pangloss grammar-health` prints for that grammar, from the same code. Request fields `shadowed`, `includeSelectable` and `storedAnalyses` (`bounded`, `all`, `off`) mirror the command's options; `--fst`, `--fw-project`, `--snapshot-out`, `--facts-out` and `--log-guids` are not offered, and an unknown field is a `bad_request`. New op only: existing ops and the command's output are unchanged. See `docs/formats/serve-protocol.md`.
- `pangloss parse <grammar> <word> --without <guid>[,<guid>...]` and `pangloss batch ... --without <guid>[,<guid>...]` parse with the named lexical entries or allomorphs left out and return the ordinary analyses (#397), through the grammar reduction `batch --retire` uses; a guid naming any other kind of object, or no object, is an error, never ignored. Needs a `.fwdata`, `.fwbackup` or snapshot `.json` grammar. New flags only: output without them is unchanged, except that for `--retire` an MSA guid listed next to its own entry is now refused instead of silently skipped, and repeated `--without` or `--retire` flags merge their guids instead of keeping the last. See `docs/retire-format.md`.
- `pangloss grammar-health` now reports the other half of the stored-analysis comparison (#399): a parsed Reading that no approved analysis matches is a `grammar.stored-analysis.extra-reading` info finding, and the JSON gains `stored_analysis_words`, one row per compared wordform with an `outcome` (`same`, `missing`, `extra`, `missing_and_extra` or `incomplete`) and its counts. Existing findings and codes are unchanged. An extra can come from a recorded Rust-versus-C# parser divergence (127, 132, 133) and is reported anyway; guessed roots are not counted; the "same morphemes, different cuts" outcome needs spans on the stored side and is not reported yet. See `docs/grammar-diagnostics.md`.
- `pangloss serve` `match` takes `boundaryMarkers`, an array of the boundary kinds a word may hold, so a word that mixes kinds (morpheme `+` and clitic `=`) is segmented and matched instead of `unsegmentable` (#462); each listed kind is transparent to the pattern, `+` still stands for `boundaryMarker` alone, and a request without the field behaves as before. See `docs/formats/serve-protocol.md`.
- Divergence 133 now also records the swapped affix's own right environment (#380): after a cross-morph metathesis, hc.dll reads the segment after the swapped prefix as end of input (`AnnotationList.FindDepthFirst` never visits the rebuilt root that holds it), PanGloss reads the real segment, and 32 of 168 probe grammars differ on `t+sa` and `tsa`. Recorded, not emulated (sillsdev/machine#650); pinned by `pg-parse/tests/metathesis_prefix_right_env.rs`. No engine change.
- `grammar-health --shadowed` no longer drops a `grammar.allomorph.shadowed` finding when the alternate's owner cannot be resolved (#500): the finding is emitted with its GUIDs and a note that its owner could not be resolved, so a proven shadowed alternate is never hidden.
- Pull-request CI is cheaper: a new push cancels the superseded Rust CI and Conformance CI runs, `coverage (codecov)` runs only on pushes to main, and draft or docs-only pull requests (every changed file a prose `.md` outside `rust/` or a top-level `LICENSE*`, excluding the `.md` files tests read) skip every job, which reports skipped so required checks still pass. CI starts when a draft is marked ready. Pushes to main always run everything.

## 0.35.2

Released 2026-11-26.

- Releases ship Windows and Linux executables only; macOS builds still run but are not published. They run in a separate `build-macos` job that never blocks the release, and the release now carries six files, not ten: `pangloss-win-x64.exe`, `pangloss-linux-x64`, the legacy `pangloss.exe`, and a `.sha256` for each. `pangloss-osx-arm64` and `pangloss-osx-x64` are no longer published.
- An allomorph environment after a cross-morph metathesis swap now reads the morph extent C# does (#380): C# rebuilds each swapped morph as its leftmost child to its rightmost, so a root can wrap a prefix and its right environment sees what follows the root's last segment. Rust ended the root at the segment before the prefix, so it found no parse for `tsa` and `t+sa` where a root `ta` requires a word-final right environment, and accepted `tsaa` for a root `taa` requiring a following segment. The word model now records a morph's last node after a swap where the next morph's start would not imply it. Pinned by suite fixture `edge-cases/metathesis-allomorph-env-after-swap` (conformance pin 57929476b, nine rows from hc.dll at Machine ba6dfa106) and `pg-parse/tests/metathesis_allomorph_env_extent.rs`. #388 and #391 are unchanged.
- Divergences 132 and 127 now record the words of #411 (`+sp +spa sp spa spaa +spaa`) and #388 (`tps tp+s t+ps`), which hc.dll cannot parse and PanGloss does, against the suite fixtures `edge-cases/metathesis-swap-then-gap` and `edge-cases/metathesis-middle-context-emptied-edges` (conformance pin 0b7db29). No engine change.

## 0.35.1

Released 2026-11-26.

- `pangloss grammar-health <grammar> [<out.json>] --shadowed [--include-selectable]` gives the command line the shadowed-alternates report that only `pangloss serve` had (#469; `shadowedAllomorphs`). It runs the serve op's own code, so verdicts, reasons and GUIDs are identical (a test compares the two on the fixtures): each proven `shadowed` alternate is a new `grammar.allomorph.shadowed` warning that names the covering alternate and its `removableGuids`, and the whole report (`maybe_shadowed`, blockers, `deadContinuations`; with `--include-selectable` also the selectable rows) is written under the report's `shadowed_alternates` key. Act only on `removableGuids`. Opt-in and additive: without the flag the report is unchanged and stays schema version 5. See `docs/grammar-diagnostics.md`. Replaying proven verdicts against C# HermitCrab is still open in #469.

## 0.35.0

Released 2026-11-25.

- Analysis matching is shared across the parent paths of one word through a per-word shape graph (#481; it replaces the per-word match memo of #480 (#477), which landed on main and was swapped out before this release, so no tagged version carries the memo): when several unapplication paths reach the same shape, a rule's patterns are matched once and every later arrival reads the stored row. It is a bounded per-word table keyed by shape and rule id (rows are at most distinct shapes times rules; nothing is evicted and no entry waits for a second miss), covers affix and realizational rules and not compounding, and, under a word memory cap, is charged in real heap bytes to the word memory meter as optional state (at most an eighth of `--word-mem-cap-mib`; without a cap there is no byte charge and only the work cap bounds it; it never changes whether a word is `MEMCAP`, and a refused charge drops it for the rest of the word). **Work counts and capped outcomes change:** `work_steps` falls for words that repeat matches (a row read is charged one unit plus one per output, never more than the search that made the row), and words that used to stop at `CAP` may now finish; a word that completes without the graph never caps with it. Parses that complete are identical, in the same order. See `docs/formats/batch-tsv.md`.
- The batch morph-span gate seeds its generation in derivation order (#483, #484): `ParseSpans` carries the rules and allomorphs an analysis unapplied, outermost first, and the head root allomorph. Test and gate plumbing; parse output is unchanged.
- Landing a performance optimization now has a documented workflow (one-core sweep, worktree, build and rerun steps; #482, #487). Docs only.
- `shadowedAllomorphs` docs and `--describe` now say to act only on `removableGuids`, never on another guid in `sourceAllomorphGuids`, and that `proven` verdicts are not yet replayed against C# HC.
- `pangloss serve` `effects` rows carry `outputMatchPattern`: where the rule's output sits immediately after the rule applies, as `match` text (the environment with the target replaced by what the rule writes, built from the engine's rewrite: the right side's features overlaid on the target, or the right side alone for a deletion, insertion or length change; an alpha variable only when the environment binds it). Motif searches corpus outputs, and `matchPattern` finds input sites, so `/t/ / [V] _` finds `kat` but not `kad`; `/d/ / [V] _` finds `kad`. A row that cannot be exact has `outputMatchPattern: null` and an `outputUnprintable` entry (`part` `outputMatchPattern`, a typed `reason` such as `output_not_single_class`, `alpha_not_in_environment`, `metathesis`; never approximate text). `outputMayBeAltered` is true when the rule is `nonLocal` a later rule in the same or a later stratum could rewrite a segment the pattern covers, the rule's own written segments can satisfy or overlap its own environment (`selfInteraction`: with `u -> i / u _` on `uuu` the first site changes the second's environment), or a later stratum has a morphological rule that is not a plain prefix or suffix (`laterMorphology`), all conservative, so `true` is the common case. `selfInteraction` decides overlap by the segments a node accepts: in a grammar with no authored features a literal matches by its char def and a segment-list class by its members, so `t -> d / [V] _` is not flagged while `t -> d / t _` is; features-based nodes meet by lanes, and an insertion is flagged when a side has two or more nodes. Over one CEB project's 111 rewrite rows, 23 have an output pattern, 23 are `outputMayBeAltered` (later rewrites and insertions dominate) and the `selfInteraction` rows fall from 22 to 10 with the narrower test. `laterRewrite` and `laterInsertion` use the same segment test: a later rule on `k` does not alter `/d/ / /a/ _`, one rewriting `d` does, and a later insertion counts only when its environment can accept two adjacent covered nodes. On CEB all 23 printable rows stay altered because later rules really rewrite the `/a/` and `/i/` their environments hold; 81 of the 88 rows without a pattern are `output_underspecified_segments`; `outputMayBeAlteredReasons` is `[{reason, rule}]`. Merged bundles (`[+back +round]`) print on XML-loaded grammars, whose classes carry a `Type` pair the printer leaves out because both sides are segments. Tests check, over the conformance grammars, that applying each local rule alone and matching its output pattern on the output word reports every place it rewrote (every subrule on its own, multi-site words, insertions and deletions included, over the conformance grammars and four XML grammars: 16,700 edits, 0 misses on the rows not flagged `selfInteraction`; the three self-interacting review grammars miss 1,130 times unflagged; the input pattern as a mutation gives over 14,000), and that every pattern reads back as the features the rewrite leaves. Declared in `--describe` and `docs/formats/serve-protocol.md`.
- `pangloss serve` op `shadowedAllomorphs` (#469) reports, for each entry or affix rule with several alternates, which alternate can never be selected (`shadowed`, proven; `maybe_shadowed` with reasons; `selectable`) and the earlier alternate responsible, for example an unconstrained passive `w` before `liw`. The same op reports `deadContinuations`: a stem allomorph after which no affix can attach because every following affix requires another inflection class, MPR feature or stem name (`proven` or `maybe`, naming the requirement), the Swahili case of a VC-A root before an applicative that needs VC-B (an alternate that needs a following `i` also lists, as `neighbourRejections`, the affixes that reject its class). A row is one HC allomorph (one environment pass of one MSA); `shadowed` and `proven` are reported only when every HC copy of the same FieldWorks allomorph (`removableGuids`; a circumfix copy counts toward both its prefix and suffix) has that verdict, otherwise the row is downgraded and `siblings` names the live copies. Static and report-only: parse output is unchanged, and a gate over every conformance fixture checks that no word selects a `shadowed` or `proven` allomorph. Declared as `interfaces.serveOps.shadowedAllomorphs`. See `docs/formats/serve-protocol.md`.
- `pangloss batch <grammar> <words> <out.tsv> --retire <guid>[,<guid>...] --retire-out <path>` is a what-if-retire evaluation (#472): it parses the words on the grammar and again on the same grammar with the named lexical entries or allomorphs deleted in memory, and writes one `pangloss-retire/v1` row per word with `status` `unchanged`, `lost`, `reduced`, `gained`, `changed` or `incomplete`, the lost and gained readings with the entry guids each depends on, and for lost, reduced and changed words a cause (`no-alternative-reading`, `alternative-route` or `replaced`) naming the retired entries or allomorphs; a word with a reading that cannot be projected is `incomplete` with a `reason`; ad hoc prohibitions that name a retired item lose the reference as in FieldWorks; `--retire-out` refuses the grammar, word list and `<out.tsv>` paths. It is an exact re-parse, so an allomorph retirement that unblocks a later allomorph shows as `gained`; a test compares every row with a real parse of a grammar copy with the ids deleted. Entry retirement re-parses only words whose baseline readings use a retired entry; allomorph retirement, or any retire after which the rest of the grammar differs (a shrunk ad hoc prohibition, a template slot dropped because its last affix went), re-parses every word. Needs a `.fwdata`, `.fwbackup` or snapshot `.json` grammar. New flags only: output without them is unchanged. See `docs/retire-format.md`.
- `pangloss batch --analyses <path> --query-fields` adds, for Motif Query (#471): `readingCount` per row, a typed `failure` (`noParse`, `workCap`, `captureCap`, `memoryCap`, `timeout`, `invalidShape`, with `workSteps` and `workCap`) for a word with no reading, and per morph `entry` (the LexEntry guid) and `signature` (`entry:msa[:inflType]`, built only from source guids, so stable across re-runs, thread counts and unrelated grammar edits), plus a per-reading `signature`. Opt-in and additive: without the flag rows keep their exact bytes. Declared in `--describe` and in `fieldworks-parse-analysis-v1.schema.json`.
- `pangloss batch --result-cache <dir|auto> [--result-cache-max-mib N]` replays rows of an unchanged grammar (keyed by the grammar bytes, the version, the running executable's bytes and every output-changing option) instead of parsing again, so a re-run on an unchanged grammar skips the parse and, when every word hits, the grammar load. Opt-in, size-bounded (default 256 MiB, least recently used grammar evicted first), refused with `--stats`, `--cache`, `--partials`, `--start`, `--prefilter`, `--engine`, `--cost-column`, `--phase-marks` and `--trace-*`; nothing is stored when the grammar changes during a run; a failed cache write warns and the outputs are still written. A cached run also refuses an `<out.tsv>` or `--analyses` path that is the grammar or word list. See `docs/parse-analysis-format.md`.
- The conformance pin moves to `0cc9787` and then to `df2b0e7` (#485). `0cc9787` carries `edge-cases/affix-multiple-application` (an unordered stratum, as HCLoader writes it; `katelish` parses KAT+APPL+CAUS): the staged copy is removed. `df2b0e7` retires `edge-cases/family-blocked-generation` from the suite (a family is not FieldWorks-producible), so that fixture and four sibling staged fixtures are kept in `conformance-staging/`; divergence 134 and the known-divergence ledgers point at the staged copies. No parse behaviour changes.
- FieldWorks projects can let an affix apply more than once (#470, #476, FieldWorks LT-22699 / FieldWorks PR #1263): `<ParserParameters><HC><AffixRules><AffixRule guid="<affix MSA guid>" maxApps="N"/></AffixRules></HC>` loads N into that affix rule's HermitCrab `multipleApplication`, as C# `AffixProcessRule.MaxApplicationCount`. Matches FieldWorks' HCLoader: N is clamped to 1..10 (0, negatives and 1 mean once; 11 and more mean 10); a guid or count that does not parse is skipped and the affix applies once; an unknown guid is ignored; a repeated guid takes the last valid entry. The snapshot gains `parserParameters.affixRuleMaxApplications`. See divergence 135 (temporary: PanGloss applies the stored `maxApps` while FieldWorks HCLoader reads it only in the unmerged FieldWorks PR #1263). Cost on a Swahili project with CAUS and APPL at 2 (3,000-type corpus sample, work steps): +3.0%, one new parse, 35 words gain extra analyses.

## 0.34.0

Released 2026-11-24.

- **Behaviour change:** `pangloss serve` `parse` with `traceDetails:false` (the default) no longer builds or sends the JSON rule-trace tree: `result` is now `<word>\t<signature>\n` (plus the `guessed:` line under `--guess`); `exitCode`, `status` and `workSteps` now come from the untraced parse: `workSteps` equals batch `work_steps` and cold untraced `parse` (the reference), while traced counts (`ruleTrace:true`, `traceDetails:true`) can differ in either direction (measured: lower for most words, higher for 43 of 2,993 upstream words by up to 45%), so a word near `--work-cap` can differ either way (`niyidtan` in `prefixal-discontinuous-slot-dependency` at `--work-cap 300` is `CAP` plain and fully analysed with `ruleTrace:true`). Send `"ruleTrace":true` to get the old text byte for byte; `traceDetails:true` is unchanged and ignores it. Declared in `--describe` as `interfaces.serveOps.parse`. Motif only sends `traceDetails:true`. See `docs/formats/serve-protocol.md`.
- `pangloss batch --analyses <path> --morph-spans` adds `morphSpans` to each reading in the sidecar (for Motif's `realizes(M, attested)` over corpus parses): where each projected morph sits on the surface, in `generate`'s shape and units (`segmentCount`, `morphemes` `{item, spans, reason, rule}`, `unattributed`, with `item` the index into the reading's `morphs`), plus the NFD `surface` and a `text` substring on every run. It reuses the span logic of `serve generate` on the synthesized word that verified the parse, so a morph the engine cannot place soundly has null `spans` with the same typed `reason`s (`span_lost_by_rule`, `span_unknown_truncation`, `span_ambiguous_copy`, and so on), and each half of a circumfix gets its own run; a reading with no span answer has `morphSpans: null`. Opt-in and additive: without the flag rows keep their exact bytes, and the flag is refused without `--analyses`, with `--stats`, `--partials`, `--engine fst`, `--prefilter` or a diagnostic run. Measured on the 44,801-type CEB corpus at `--threads 4`, overhead was within run-to-run noise (about +3% user CPU). See `docs/parse-analysis-format.md`.

## 0.33.0

Released 2026-11-24.

- `pangloss serve` `effects` rows carry the rule as text `match` reads: `lhs`, `environment` (`left _ right`), `matchPattern` (`lhs / environment`), `rhs` and the `boundaryMarker` a `+` needs, each printed exactly or `null` with a typed `unprintable` reason (never loose text), plus `nonLocal` and `nonLocalReasons` (`unboundedQuantifier`, `alphaAgreement`, `iterativeSpreading`, `iterativeLengthChange`). A test checks, over the conformance grammars, that `match` of `matchPattern` reports every position an equal-length rewrite changes for rules not flagged `nonLocal` for iteration, and that such iterative rules give the same output as one simultaneous pass; a rule that is `nonLocal` may still be rewritten at positions `matchPattern` does not show. `serve-protocol.md` also lists every op in the `unknown_op` row, which named only `parse`, `generate` and `shutdown`.
- `pangloss serve` op `generate` with `trace: true` reports, per surface, the surface spans of each requested morpheme (`morphSpans`, for Motif Query P5 slice 5), taken from the engine's own morph ranges on the final shape: a list of `[start, end)` runs per morpheme (an infix splits its root into two), in the same segment and NFD byte-offset units as `match`. A morpheme the engine cannot place soundly has null `spans` with a typed `reason` (`span_lost_by_rule` naming the rule for a metathesis across a morpheme edge or a merger across one, `nested_morph`, `compound_unsupported`, `repeated_morpheme`, `morph_not_recorded`, `segments_not_aligned`, `span_unknown_truncation`, `span_ambiguous_copy`), and segments no morpheme claims (an epenthetic segment, `inserted_by_rule`) are listed as `unattributed` runs, so the spans and the unattributed runs tile the surface. Additive: no existing field changes; `surfaceFields` gains `normalized` and `morphSpans`, and `--describe` declares `morphSpanFields`, `morphemeSpanFields`, `spanFields`, `unattributedFields` and `spanReasons`. Engine side, a traced generation seed now records which rewrite inserted a node and which morph runs a rewrite or metathesis made ambiguous; untraced generation and parsing are unchanged. See `docs/formats/serve-protocol.md`.

## 0.32.0

Released 2026-11-24.

- A word lost because an earlier suffix allomorph's input pattern matched and stopped synthesis before the recorded allomorph (a FieldWorks alternate form with a left-context environment ahead of the lexeme form, Motif #316) now names the stop. `parse --trace-rejections` records `allomorph_blocked` at stage `morphology` (subject the recorded allomorph, `blocker` the earlier one; new tuple `["synthesis","reject","morphology","allomorph_blocked","none"]` in `interfaces.diagnostic.eventTuples`), the tree trace gains a `Failed [DisjunctiveAllomorph]` node, and `why-not` answers `rejected` with kind `other_gate` and a new `gate` field `disjunctive_allomorph` (`hc_reason` `DisjunctiveAllomorph` only where C# raises it, the validity-check form of the rule, which is also named now) instead of `unknown` with an unnamed PartialParse; `interfaces.whyNot.kinds` now lists `other_gate`. The trace-details evidence gains `allomorphBlocked` (`blocker`); validity-site `DisjunctiveAllomorph` nodes change from `unavailable` to `captured` context. The suite fixture `disjunctive-folded-env-blocks` (conformance pin moves to 3bb2ee17) pins C# and PanGloss agreeing on the four words; the report schema declares the optional `gate` field. No parse output changes (#444).

## 0.31.0

Released 2026-11-24.

- `pangloss serve` op `inventory`: each class row also carries `fullName`, the natural class's Name in the analysis writing system, or `null` when the grammar has none (a FieldWorks class with no Name, or any grammar loaded from HermitCrab XML, which has one label). `name` is unchanged and stays the Abbreviation for a FieldWorks project, so a host can resolve the full Name a user copied (`Vowels`) to the label `match` takes (`V`); `match` still accepts only the `token`. Declared in `--describe` as `interfaces.serveOps.inventory.classFields`. See `docs/formats/serve-protocol.md`.
- **Behaviour change:** `pangloss serve` `match` tests a target's segments the way rule application does by default: a literal matches every segment with its feature bundle and a segment-list class matches by the union of its members' features, so every position a rule rewrites is a reported span (it used to miss them); an environment side is still exact, as in rule application, and spans may include positions the rule leaves unchanged. The old exact test is kept as the request key `segmentTest:"identity"` (`"engine"` is the default); `--describe` lists `segmentTests` and `defaultSegmentTest`, the way to detect the new default (the protocol version is unchanged); an inventory `token` now selects the class's feature union unless `identity` is sent. A request that relied on exact matching of a literal or class must send `segmentTest:"identity"`.
- `generate`: serve-protocol.md now says an unnamed affix-process rule has `ruleName:null` and a step `rule.name:null`.
- `pangloss serve` `effects` matches each phonological rule's left-hand side against the allomorph's own form and says `notOnForm` (`reason:"no_lhs_match"`) only when the target has no match inside it or across either morpheme edge and nothing earlier can feed it, so it never means "cannot change". A form that holds the target is `unknown` with `lhsSpans`; anything unproven stays `unknown` with a named reason, among them `lhs_may_straddle_edge`, `lhs_boundary` (a boundary or anchor in the target), `underspecified_segments` (a segment with no value for a feature, where rule application is more permissive), `may_be_fed` (an earlier rule may apply, or an affix modifies stem material) and `form_partly_unmodelled` (a reduplicating, copy-only or modifying affix). `--describe` lists the `reasons`.

## 0.30.0

Released 2026-11-24.

- `pangloss serve` has a read-only op `inventory` that lists the loaded grammar's natural classes (`token`, `name`, `id`, `kind` `segment` or `feature`) and phonological features with their values, so a host can offer completion without reading the project itself. `token` is exactly what `match` accepts between brackets; `match` takes a class name first and then its xml id, the first of two equal names owns the name, and a name beats another class's id, all now pinned by tests and documented, including a test that matches `[token]` for every class of a fixture with spaces, brackets and non-ASCII in names and checks it selects that class, and the `token: null` case. The model keeps one label per class (the FieldWorks Abbreviation for a project), so there is no separate `abbreviation`. It runs under `maxWork` and `wordTimeoutMs` and stops with typed `work_limit` or `deadline`, never a silent partial list. Declared as `interfaces.serveOps.inventory` in `--describe` (a test checks that what it declares is what it emits); the serve protocol stays 2. See `docs/formats/serve-protocol.md`.
- `pangloss serve` `match` takes `target / left _ right`: it returns the target's span where both sides hold, with the semantics of a phonological rule's environment (`#` at the left edge of the left side and the right edge of the right, optional `( )` and `( )*` groups, transparent boundaries unless the side names `+`). The sides are compiled and checked by the engine's own rule-environment code, not a new matcher, and a cross-check test confirms that for twelve rules over forty-one words (`( )*` contexts, a two-segment target, a boundary, an insertion, bundles, alpha variables, and two rules of the conformance grammar `word-boundary-affix-rewrite`) the rule's own environment text marks the positions where the rule applies (a match is where the pattern matches; rule application can differ for a literal against an underspecified segment and for a partial segment class). Every span where the sides hold is listed, overlaps included (a rule applies leftmost and non-overlapping). An empty side holds, and an empty target is an insertion point that reports a zero-width match where the sides hold. The work budget and deadline (`maxWork`, `wordTimeoutMs`; `work_limit`, `deadline`) cover the sides. `environment` moves from gated to supported in `--describe`. A `_` with no `/`, a `/` with no `_`, and a `#` in the target are `pattern_parse` errors, where they were `unsupported_construct`. See `docs/formats/serve-protocol.md`.
- `pangloss serve` `match` takes feature bundles (`[+voice -son]`) and alpha variables (`[αvoice]`, `[-αvoice]`), through the engine's own pattern compiler and alpha agreement rather than a new matcher: a bundle compiles as a natural class made from its valued features, and alpha variables are bound by the walk a rule's environment runs, in a rule's order (target, then left, then right), so one variable agrees across every position of one match and two letters agree independently. The cross-check test covers four rules with bundles or alpha variables, a counter-case grammar (segments with no value for a feature, a three-valued feature, reversed symbol order, with and without a `defaultSymbol`) checks bundles and alphas against rule application, and a sweep feeds every simultaneous alpha rule of the conformance suite to `match` and asserts none of its changed positions is missed. A segment with no value for a feature is selected by both `[+f]` and `[-f]`, as rule application does. One letter on two different features (`[αvoice] _ [αson]`, `[αvoice αson]`) is typed `unsupported_construct` with `construct` `alphaAcrossFeatures`, listed as gated in `--describe`, since it would compare the symbols of unrelated features. A feature without `+` and `-` symbols is typed `unsupported_construct` with `construct` `featureValue`; `featureBundle` and `alphaVariable` move from gated to supported in `--describe`. See `docs/formats/serve-protocol.md`.
- `pangloss serve` has a new op, `effects`, the start of Motif Query v2's rule-effect facts for one morpheme. This first slice resolves `morpheme:{entryGuid,msaGuid,allomorphId?}` to a stem or affix morpheme (typed `unknown_morpheme`, `ambiguous_identity`, `authored_identity_unavailable`, `bad_request`), lists its allomorph forms and segments (an affix's form is the segments its process inserts, `formPartial` when it also copies stem material), and lists every phonological rule and subrule with its stratum and ordinal for each requested edge (a rule the grammar did not load, a failed build or a metathesis rule with unset switches, is listed with `status` `not_compiled` or `disabled`, never dropped) as `mayApply:"unknown"`, `reason:"not_analysed"`. It never claims a rule cannot change a form without proof, and says nothing about feeding or bleeding between rules. `maxWork` (at most the server `--work-cap`) and `wordTimeoutMs` bound the scan; a stop returns the effects so far with `complete:false`, `partial:true` and `stopReason` `work_limit` or `deadline`. Declared as `interfaces.serveOps.effects` in `--describe`; serve protocol stays 2. See `docs/formats/serve-protocol.md`.

## 0.29.0

Released 2026-11-23.

- The FST route refuses with typed `junction_deletion` a grammar that has an affix rule and a rewrite that writes fewer nodes than it matches (an empty output or a narrowing such as `o t -> t`), with or without an environment, and with typed `reduplication_before_later_affix` a grammar with a peelable whole-stem reduplication and another affix rule in a template slot, in the reduplication's own stratum or in a later one. Both are sound fallbacks for holes where the proposer loses analyses that Rust HC finds: a deletion can remove a segment of one morph because of its neighbour (root `lip` plus suffix `ot`, delete `o` before `t`: `lipt` is missed, also when the deletion has no environment, is a narrowing, or is fed by a change; prefix `ko` plus root `tip`: `ktip`; #415), and a reduplication followed by another affix (`loplopt`, `loplopkor`, and without a template `lopkolopkotr`; #416). A rewrite that deletes only morph-boundary markers (`+b -> m` after a nasal: plain input and output, no boundary in the output, one output segment per input segment) is not refused, since no segment disappears. The refusal is broad on purpose: a deletion inside one morph is refused too, and `junction_deletion` is narrowed in #430. The issues stay open for a proposer fix that would move these rows back. Scoreboard: `oracle_exact` 172 to 160 and `refused` 154 to 166; twelve rows move from exact to refused: `lexical-lookup-sibling-allomorphs`, `boundary-leftover-in-narrowing-lhs-strrep`, `merge-subrules-pos-ltr-template`, `merge-subrules-pos-rtl-template`, `merge-subrules-pos-simultaneous-template`, `adjacent-nullable-copies`, and `nullable-copy-partition-alpha-ltr`, `-alpha-rtl`, `-ltr`, `-reject-ltr`, `-reject-rtl` and `-rtl`. The random-grammar sweeps' older-gap lists shrink, since the refused grammars leave them. Among the real grammars measured, Sena stays admitted and byte-identical, and Amharic, Aweti and Indonesian stay refused.
- `pangloss serve` has a new op, `match`: it applies HermitCrab pattern text over a list of words (`words` or `wordsFile`) with Rust HC's own synthesis pattern matcher and returns, per word, every match span as half-open segment indices and UTF-8 byte offsets, or `unsegmentable` for a word the surface table cannot segment. It takes natural classes `[V]`, literal segments `/ŋ/`, optional `( )` and repeated `( )*` groups, `#` word edges, and `+` when the request names a `boundaryMarker` for pre-cut words (a `+` pattern on unmarked words is a typed refusal). Feature bundles, alpha variables and the `target / left _ right` form return `unsupported_construct` until conformance fixtures exist. Parse errors name the token, offset and expected kinds; every word runs under a work budget (`maxWork`) and a deadline (`wordTimeoutMs`), and every cap gives `complete:false` with a `stopReason` (`match_cap`, `total_match_cap`, `work_limit`, `deadline`); patterns that can match nothing report their zero-width matches; unknown request fields are `bad_request`. The op is declared under `interfaces.serveOps.match` in `--describe`; the serve protocol stays 2. The matcher is `pg_rules::pattern_match`, the seam a later rule-effects query will reuse; its compile step now returns an error instead of panicking on a pattern it cannot compile. See `docs/formats/serve-protocol.md`.
- `pangloss serve` has a `generate` op that returns one result per seed: the allomorph each morpheme chose, each surface, and with `"trace":true` the rule steps (stratum, rule, input, output, subrule) that produced it. A cap, deadline, trace limit or seed limit returns the seeds found so far with `complete:false` and a typed `stopReason` (`seed_product_exceeds_budget`, `work_limit`, `deadline`, `trace_limit`, `seed_limit`), never a silent partial; the trace sink is bounded (`TreeTraceSink::with_node_cap`), and the cold `generate` path and its output are unchanged. It needs authored identity (`authored_identity_unavailable` otherwise) and is declared as `interfaces.serveOps.generate` in `--describe`; serve protocol stays 2. A surface's `steps` are attributed from the trace tree's own structure and checked to chain from the seed to the surface; when several distinct derivations reach a surface they are returned as `alternatives`, and when none can be proven `steps` is empty with `stepsUnresolved:true`, never a guess.

## 0.28.1

Released 2026-11-23.

- Generating a derivation blocked by a stem-family relative returns the relative's word, as C# does, instead of nothing (#423); `Word.MorphologicalRuleApplied` steps the rule index only while a rule is pending. PanGloss reports the family-blocked `aat` once where hc.dll reports it twice (divergence 134).
- v0.28.0 was tagged but never published: its release gate failed on rustdoc, because two doc comments in `pg-parse`'s `why_not.rs` linked to private items (`engine`, `Progress`). This release carries all of 0.28.0's changes plus that fix: the two links are plain code spans, and `cargo doc --no-deps --locked` with `-D warnings` is clean across the workspace.

## 0.28.0

Released 2026-11-23.

- The FST route refuses with typed `partial_rule_deletion_or_reduplication` a grammar that has a partial affix rule and also a peelable reduplication (in any stratum) or a rewrite that writes fewer nodes than it matches (an empty output or a narrowing such as `o t -> t`) in the partial rule's stratum or a later one. This is a stopgap for the two upstream fixtures `partial-rule-deleted-material` and `partial-rule-wrapped-material`, which the pin to c1141d41e adds and which compiled and missed analyses (`lipkt`, `lipktr`; `lopkolopkotr`, `kalopkaloptr`, `lopkolopkontr`). The holes underneath do not need a partial rule: a deletion that removes affix material at a junction before a template-slot affix, and a peelable reduplication before a later affix. Both are admitted today without a partial rule and still lose analyses; they are tracked in #415 (deletion across a morph junction) and #416 (whole-stem reduplication before a template-slot or later-stratum affix) and are not fixed here. It reuses the deleting-rewrite test of `emptied_morph_reorder` and no longer depends on the stratum order of the reduplication. Scoreboard: `oracle_exact` 167 to 172 and `refused` 150 to 154 with the nine rows the pin adds; no existing row moves.
- Rust HC now orders morphs as C# does after a deletion or epenthesis followed by an affix rule in a later stratum (#405, #406). A node a rewrite deleted before a morph group blocks the optional-boundary fold of the next affix rule's copy, as `CollectSkippedOptionalNodes` does, so an affix whose own nodes were deleted is subsumed by the new morph; and a node a rewrite inserts at a morph's edge belongs to no morph, so it no longer keeps that morph from being emptied. The FST route refuses, with the existing typed `emptied_morph_reorder`, a grammar where a deletion (or a change feeding one) before the last affixing stratum meets a root, a literal an affix writes before it copies, or a rewrite output that can hold a boundary or optional node, or where an insertion before it meets an affix with no segment of its own, since the surface skeleton tags morphs in lexical order and would miss the new order; no existing fixture is newly refused, and the three new staged fixtures are (scoreboard: `refused` 141 to 144, `oracle_exact` 163, `compiles_but_misses` 0). Five words in the random-grammar sweeps' older-gap lists leave with the grammars that are now refused (160 to 159 and 267 to 263). An allomorph environment now reads a morph span that ends before an inserted node at its right edge, as C# `AllomorphEnvironment.IsMatch` does, so a morph beside an epenthetic segment is no longer matched against the segment; a metathesis rule keeps the bare-node marks it remapped and leaves the deleted-node gaps where they were, and an affix rule that rebuilds the shape keeps the bare marks of the nodes it copies, and a compounding rule keeps those of the head's nodes only, so a later affix rule still sees an epenthetic node as outside every morph. The FST refusal reads literals and roots only from strata before the last affixing one.
- `parse --trace-rejections` records a typed `allomorph_blocked` stop (synthesis, reject, validity) when HermitCrab's allomorph precedence rejects a path because an earlier eligible allomorph of the same root or affix would also fit the span. The subject is the used allomorph and the object with role `blocker` is the earlier one, both named as every allomorph reference is (compiled key, form guids on a snapshot). Before, the lost path showed no stop and 0 outputs. `pangloss --describe` lists the tuple `["synthesis","reject","validity","allomorph_blocked","none"]` in `interfaces.diagnostic.eventTuples`, and the record schema gains the reason and the `blocker` role (additive, still `pangloss.diagnostic.v1`). No parse output changes (#413).
- `pangloss why-not` answers for Motif #386 instead of stubbing: it reparses the word with the expected morphs pinned and answers `accepted`, or `rejected` with the first failing constraint (`no_morph_match`, `environment_unmet` with the actual context, `adhoc_prohibition` with the two morphs), or `unknown` with a stop reason when the failure is another kind or the search cannot finish. `id@allomorph`, `--allomorphs` and the JSON `allomorph` pin allomorphs by grammar.xml id; `--work-cap` and `--word-timeout-ms` now bound the search; a supplied guid is honoured on a unique id; a choice and its `guid` object in a report may carry extra fields (input stays strict). `no_morph_match` is answered only when the trace shows no other cause; a category clash, an empty required slot, a family block, a `require` co-occurrence rule or a surface mismatch answers `unknown`. `pangloss why-not <grammar> <queries.jsonl> <output.jsonl>` runs the shared conformance suite's why-not queries; the pinned conformance driver cannot run it yet, so the conformance scripts declare no `why-not` capability until the suite pin has PROTOCOL section 11. `pangloss --describe` declares `interfaces.whyNot` (`schema`, `ids: "grammar-xml"`, `suiteRows`, and `kinds`, the failure kinds answered today, read from the engine) so a host can refuse an older PanGloss. Every id in a report is a `grammar.xml` id or a typed absence: morphs carry `guid {entry_guid, msa_guid}` when the grammar has them, an accepted `analysis` is `{morphs, root_index, category, guessed}` instead of the engine's ordinals, an `adhoc_prohibition` names a typed `rule` object with a null id (grammar.xml gives these rules none), and `plain` names morphemes by id and text. Contract: `docs/formats/why-not.md`. No ordinary parse output changes.
- `pangloss why-not` reports on a `.fwdata` snapshot carry the FieldWorks targets to edit: `environment_unmet` adds the failing allomorph's `MoForm` guid (`object.guid`, `morphs[].form_guid`) and `environment.guid` and `environment.text` (for example `/ _ #`, also in `plain`); `adhoc_prohibition` reports the `MoAdhocProhib` guid in `object.guid` and lists every member morph in a new `members` array. Co-occurrence rules keep that guid (`source_guid`). On grammar.xml these fields are absent, never invented; an `id` authored on a grammar.xml `<Environment>` (the HC DTD has none) is never reported as a guid, because only the snapshot compiler sets the new `EnvironmentSource.guid`. When an allomorph's environments all fail, `environments` lists each with guid, text and index and `plain` names them. A prohibition guid is found by primary and full member set, and is null when two equal prohibitions make the fired one unknowable. The suite output carries the same fields; its schema allows them.
- `pangloss why-not --expect-json` accepts a choice with only a `guid` (`{"guid": {"entry_guid", "msa_guid"}}`), resolved exactly as `--expect-guid` is, so one call can mix id and guid candidates. A choice with both an id and a guid errors when they disagree; a choice with neither, or half a guid and no id, errors.
- `pangloss --describe` adds `interfaces.whyNot.expectGuidChoices: true` (`--expect-json` accepts a guid-only choice). On a `.fwdata` snapshot the `plain` sentence of a why-not report names a morph by form text and gloss (`-ak 'PL'`) instead of a raw guid or `<formguid>#0` key; the JSON id fields keep their guids. The `position` of an `adhoc_prohibition` is documented: the owner of the rule (`morphs[0]`).
- A loaded grammar keeps each allomorph's `grammar.xml` id (`Grammar::allomorph_xml_key` and `allomorph_by_xml_key`), so tools can name allomorphs the way the author did. Snapshot-compiled grammars get opaque per-grammar keys. No parse output changes (#395).
- `Morpher::work_cap()` reports the per-word work cap the morpher was built with (`usize::MAX` when unbounded), so a caller can refuse an unbounded cap (#421).
- `pg_foma_runtime::confirm::confirm_pin_groups` reparses one word once per caller-supplied pin group (head roots plus rules) under one shared word allowance and returns HC's analyses with their multiplicity; any stop empties the analyses and sets the unioned stop reasons. `confirm_unfiltered` is the same checked reparse with no filters, and `ApplyDimension` gains `ProductStates`, `ProductArcs`, `ProductSteps`, `ProductBytes` and `PinGroups` for the cascade backend (#419).
- A new gate, `staged_fixtures_have_upstream_pr_or_not_producible_reason`, fails a `conformance-staging/` fixture whose STAGING.md has no `upstream:` line (a suite PR URL or `not-producible: <reason>`). The 149 fixtures lacking one are listed in `conformance-staging/upstream-baseline.txt`, which may only shrink.
- Rust HC now matches pinned C# HermitCrab (Machine 1ddef2bd) on metathesis whose switches sit on either side of a morpheme boundary (#374), left-to-right and right-to-left: the swap steps over optional boundary nodes, and each skipped boundary joins the group of the pattern node matched just before it, whether that node is a switch or a context node; C# then moves only segments, so boundaries stay where they are and segments move past them; a rule that writes a literal boundary marker still steps over any extra boundary; a morph with no segment, such as a null prefix `^0+`, keeps its boundaries while the segments move past them; a rule whose `leftSwitch` names the earlier node, which FieldWorks never writes, swaps its groups first as C# `ApplyRhs` does; and the analysis lists morphs in surface order after the swap. After a rewrite changes the length of the shape, each morph is re-anchored to where its nodes sat in the rule's input, as C# keeps deleted nodes in place, so a deletion before the swap keeps C#'s morph order and a morph the deletion empties does not move with a swap inside its neighbour, whether or not the swap crosses a morph boundary; a morph whose first segment the deletion removed keeps its start unless the swap moves one of its segments in front of that start. Like C#, each search after a match resumes past the node that ended it, context included (#382, #389); at one start the match that reaches furthest wins; and a deletion's analysis restores the deleted segment just before the next segment, past any boundary. Unlike C#, analysis pairs only the nodes the two switches consumed: C# adds an optional node the matcher steps over, such as a segment a deletion restored, to the preceding switch's capture and pairs the captures node by node, so the restored segment takes a switch's place and C# cannot parse words it generates itself (q3f `ats`; 432 analyses of 312 review words, every one generated by C#). This is divergence 132, sillsdev/machine#649, the mechanism of sillsdev/machine#520 (#381). In one review grammar C#'s pairing finds analyses this pairing misses (#392). Known differences from C#: an allomorph environment read after such a swap uses a morph extent Rust infers from the morph's post-swap start (#380); a swap that reaches across a whole middle morph gives Rust an analysis C# does not, also on v0.27.0 (#388); after a swap moves a segment out of its morph, C# rebuilds overlapping morph annotations and later rules see neighbours in that tree's order rather than the shape's, which Rust does not copy (divergence 133, sillsdev/machine#650, #391; its ledger entry says how often this happens: 6 of 35 random metathesis-plus-deletion grammars, 17%); a context node between the switches stays the known ledger divergence 127 (sillsdev/machine#619), 7 words in 3 review grammars. The FST route now refuses with typed `metathesis_across_morphs` every metathesis grammar unless it proves that each match lies inside one boundary-free run of one morph's segments: it reads each pattern node as the segments it can match (a segment natural class as the union of its members' features, as C# builds it), splits every root and affix literal into boundary-free runs, takes each run's possible first and last segments (any segment of a run a switch can match, and segments a one-node deletion can expose), and refuses when some neighbouring pair of pattern nodes can match the last segment of one run and the first segment of a run that can follow it in a word. It also refuses when some morph can be left with no segment (a null, zero or copy-only affix, including one in a template slot, a compound, or an affix or root a deletion can empty) and some run can start or end with a segment a switch matches, since that morph can change sides of a swap. A grammar in which every word is one boundary-free root (no stratum lists an affix or template, and no root or rewrite writes a boundary) is admitted whatever its other rules, as `merge-then-metathesis` and `multi-table-metathesis-shared-representation` are. Otherwise it also refuses a pattern node that is not a segment literal or a simple context, a metathesis rule listed in more than one stratum, another phonological rule that does more than delete one segment, morphology other than whole-stem copies plus literal affixes, and more than one character table. Against v0.27.0 this refuses every grammar in which a match can reach across a morph or a boundary, including ones that were exact there, such as `pos-scoped-deletion-blocks-metathesis` (scoreboard: `oracle_exact` 164 to 163, `refused` 124 to 141 with the sixteen new staged fixtures, `compiles_but_misses` 0); a metathesis that stays inside one morph, such as `fw-metathesis-switch-indices`, still compiles. A seeded random-grammar test checks that every admitted grammar gives exactly Rust HC's analyses over 1,500 grammars with prefixes, suffixes, circumfixes, copy-only and null affixes, template slots, compounds, roots with a boundary, deletions of a segment or a class with or without a context, segment changes, epenthesis, two metathesis rules and one rule listed in two strata; it excludes no grammar shape, and a word whose difference recurs in a control grammar with the metathesis rules unlisted or replaced by an epenthesis that never fires (an older FST gap such as #385, #386 or #387) is excused only when the gate's explicit list names it, which is empty at the shipped seed; the same 1,500 grammars with their metathesis rules unlisted must match Rust HC except 159 listed words in 79 grammars whose FST rows are identical on v0.27.0; and named probes cover an exposed morph edge, an emptied prefix, a zero affix in a template slot and a vanishing root. Narrowing the refusal is #383. The conformance suite pin moves to 79370809, which graduates 69 staged fixtures; fifteen new staged metathesis fixtures replay identically on C# and Rust: thirteen are proposed upstream in sillsdev/fieldworks-parser-conformance#50, and two are engine-only because FieldWorks cannot write them (a boundary inside a root, and a `leftSwitch` naming the earlier node). A sixteenth, `metathesis-deletion-restores-segment-between-switches`, pins divergence 132 with rows derived by forward synthesis; hc.dll misses four of them, recorded in `oracle-conformance-known-divergences.json`. Its suite copy in sillsdev/fieldworks-parser-conformance#50 records those four as `expect_fail`; new `pangloss_expectations` rows in the same file let the conformance gate excuse exactly PanGloss's four parses on the pinned copy, and fail once the suite row no longer needs them. Rust HC's other disagreements with C# on the review grammars are unchanged since v0.27.0 (#393).
- Two changes from #374 reach every grammar, not only ones with metathesis. After any synthesis rewrite that deletes or inserts nodes, Rust HC re-anchors each morph record to where its nodes sat in the rule's input (`Word::remap_morph_orders`); a morph the rewrite empties becomes an empty annotation, and a later stratum's affix copy orders it after the copied stem as C# does, so a prefix deleted in an earlier stratum than a suffix now gives C#'s `R0+PR0+SU1` where v0.27.0 gave `PR0+R0+SU1`. A deletion's analysis now restores the deleted segment just before the next segment, past any boundary (`ana_narrow_deletion`). Bisect here first if a grammar without metathesis changes.
- The FST route refuses with typed `emptied_morph_reorder` any grammar in which the deletions of the stratum that adds a root, an affix or one half of a circumfix, or of a later stratum, can remove all of its segments before a still later stratum lists a morphological rule or template. Rust HC then orders the emptied morph after the stem, and the surface skeleton, which tags morphs in lexical order, missed that analysis. The test is conservative: every segment a deleting rewrite's input can match counts as deletable, whatever its context; so does every segment an earlier rewrite in those strata can change, since the change may produce a segment a later rule deletes; a morphological rule that modifies copied segments before any deletion makes every segment deletable; and an inserted natural class, a part copied twice or a segment with no single spelling counts as emptyable whenever any deletion exists. Eighteen review grammars of this shape, seven of them where a rule first changes a segment into one a later rule deletes, compiled and missed these analyses; a seeded random-grammar test draws that shape over 1,500 grammars and must match Rust HC except 267 listed words whose FST rows are identical on v0.27.0. The backend scoreboard is unchanged (#374).
- The two-stem singleton FST route no longer compiles and misses in two shapes. It refuses with typed `singleton_root_boundary` any grammar whose lexical entry spells a boundary inside a root, with or without a compounding rule. It refuses with typed `compound_junction_phonology` a grammar with a staged compounding rule and a stratum phonological rule that can span a stem junction: any metathesis, any deletion or epenthesis, any rewrite that reads or writes more than one node or has a left or right environment with a segment, and any rewrite with a quantified node. A one-node change with no environment or only a word-boundary environment is not refused. The three-stem route is not checked. Each shape previously compiled and missed analyses that pinned C# accepts. A double quote in segment or affix text is already escaped by #367; this adds a unit test for it. No persisted-artifact cache key exists in this repository to version (#366).
- Plain HC `batch` no longer pays an allocator double-free check on every freed morph buffer that trace slice 2 introduced: the synthetic 96-input grammar returns from 1.076x to 1.002x the v0.25.0 instruction count, with unchanged output (#369).
- A word whose FST confirmation stops on a work cap, word timeout, word-memory cap, capture cap or invalid shape is reported incomplete instead of Complete with its analyses silently dropped. `analyze_word_budgeted` returns `Incomplete` with the new `ApplyDimension::Confirmation(StopReasons)` and no analyses; `analyze_word`, `analyze_words` and `confirm_proposed_words` return no analyses and `FomaOutcome::confirmation_stop`; `confirm_batch_checked` exposes the flag on the public confirm entry. In pg-ffi `hc_parse_word`, `hc_analyze_word_json` and `hc_parse_batch` the stop surfaces per word through the existing `capped`, `word_mem_capped`, `capture_capped`, `timed_out` and `invalid_shape` flags, so a word that previously returned fewer analyses with no flag now reports why (#394).

## 0.27.0

Released 2026-11-19.

- HC `batch --stats` batches fact inserts and overlaps writing with parsing. A batch killed or failed before the cache commit keeps none of its newly measured words, including earlier 500-word chunks. Previously committed words survive (#371, #362).

## 0.26.0

Released 2026-11-19.

- HC rejection diagnostics match GUID selectors against ordinary parse results and retain bounded lineage for terminal decisions and deduplication. The [v1 format](docs/formats/rejection-trace-v1.md) covers split morphs, merged senses, interrupted searches, independent capture limits, and the unavailable cost marker in traced batches (part of sillsdev/motif#277; #363).
- FST spelling admission covers proved recursive compounds up to four stems and checks junction tokenization. Singleton-spelling grammars now emit proved boundary spellings at two stems and require the recursive proof from three stems onward. Unsupported recursive shapes and unproved spellings receive typed refusals. Reusing a compiled proposer with a confirming parser above its covered stem cap yields typed incompleteness (part of #136; #367).
- HC `batch --stats --stats-profile word-only` records word timing, work and completion for correctness runs. Frozen manifests identify the profile, and object and gate queries report when those facts were not collected. The default full profile keeps its existing cache format (#361; #368).

## 0.25.0

Released 2026-11-18.

- HC batch stats overlaps parsing with bounded reusable cache writes, uses a smaller temporary spool encoding, and streams the frozen model fingerprint. Recorded counters, cache schemas, and manifest fields retain their existing contracts (#359).
- `pangloss parse` and `pangloss batch` can publish bounded HC rejection observations and accepted output identities with `--trace-rejections`. The opt-in [JSONL artifact](docs/formats/rejection-trace-v1.md) records owner decisions, output counts, search stops, and capture omissions (#358; part of sillsdev/motif#277).

- Preland runs the package set of CI's `FST nextest (ci profile)` and doctest steps (pg-foma, pg-foma-runtime, pg-foma-backend and pg-cli with `--features pg-cli/foma-tools`, nextest `ci` profile) whenever the diff touches those crates' dependency closures, the data pg-cli's tests read, or shared build inputs, so a dependency change can no longer pass preland and fail `inferred_segment_engine_parity_gate` in CI; `preland.ps1 -Plan` prints each gate's decision without running anything (#351; follows #336, #348).
- Text analysis v2 attributes Dictionary suggestions by method and keeps them from turning a completed joined grammar miss for another language into a misspelled Occurrence. A completed joined miss counts once in the grammar's summary whenever any accepted split depends on contact evidence, including when a grammar-only split also succeeds (#357; part of #200).

- FST spelling admission now covers proved compound routes: compounds whose subrules copy the head and non-head parts once each in order (boundary insertions only, non-recursive, either output order when each stem is licensed in both slots, MPR-restricted only when no rule adds MPR features) are admitted, and emission carries the proof, including explicit boundary spellings between stems. Anything outside the proof keeps the typed spelling refusal; no default limit changes (part of #136).
- FST compound admission is bounded by HermitCrab's own stem limit instead of the rule-count ceiling: a proved compound route is built and proved for `min(ceiling, max stem count)` stems, so grammars with many distinct compounding rules in one stratum (default stem limit 2) are admitted, a suffix applied to the head before it compounds is now proposed, and a confirming parser whose stem cap exceeds what the proposer was built for reports every word incomplete (`stem cap above the proposer's stem bound`) instead of complete-with-misses. Grammars whose stem limit is three or more keep the typed spelling refusal.
- FST proposal recovers identities lost by repeat normalization: tag paths that repeat a morpheme (two allomorphs of one entry, a reused or alternative affix allomorph, a root separated by other tags) now propose every tag-preserving merge, so HC confirmation keeps the parser's multi-occurrence identities that were previously erased. The extra alternatives are counted against the existing candidate allowance as a named `repeat-normalization alternatives` dimension; no default limit changes and the compound spelling refusal is unchanged (part of #136).

## 0.24.0

Released 2026-11-18.

- Preland runs pg-cli’s source and dependency guards through the same Cargo test target as CI, including fixture pin checks (#336, #348).

- FST admission accepts witnessed spelling coverage for supported no-phonology literal/copy routes, including aliases and compatible partial-feature definitions. Emission consumes the certified spellings; ambiguous copies use bounded structural synthesis, and spelling prefilters retain explicit boundaries. The new certificate excludes compounding; independent recall gaps retain their refusals (part of #136).
- **Default HC parsing can now return more analyses.** Featured literal insertions are matched by feature unification instead of being pinned to one char-def ID, recovering C# affix/slot analyses that HC previously lost for compatible omitted-feature and same-bundle spellings. This is a behaviour change for every grammar with featured literal insertions, with no flag. Featureless literal identity remains enforced; the spelling-coverage fixtures reproduce the lost analyses (#350; part of #136).
- `pangloss batch --engine=hc|fst` selects an engine and adds opt-in completion metadata; omitting it preserves HC output. FST requires `foma-tools`, one thread, and explicitly unbounded HC work/capture/word-memory controls. Stats/cache, partials, work/cost columns, timeouts, prefiltering, guessing, and template overrides are unsupported. **FST has no per-word deadline or process RSS bound; use an external watchdog with a deadline and memory ceiling.** See the [batch engine contract](docs/formats/batch-tsv.md#engine-selection) (part of #136).
- FST compile diagnostics and `fst-verify` JSON publish typed capability causes and strategy-tagged proposal-recall witness occurrence counts before deduplication, while preserving the first-witness diagnostics and admission decisions (part of #136).

- FST confirmation retains self-compound analyses when repeated root tags collapse to one identity.

- **Grammars may now declare more than 64 MPR features.** MPR identities widen to 32 bits and wide feature sets are shared, admitting inflection class inventories above 64 while preserving the inline path for ordinary grammars. POS and symbolic value caps remain unchanged (#150, #340).

- Validate host generation MPR IDs against the loaded grammar before expanding their wire lists into dense sets, including supplied-root payloads, so short invalid requests cannot force large bitmap allocations.

- Add a C#-verified 303-feature grammar with 74 parse and 50 generation controls across MPR word boundaries (#150).

- The backend ratchet golden records the mpr-wide fixture's admission outcome (#347). The FST gotchas doc is restored with current runtime and admission guidance (#349).

## 0.23.0

Released 2026-11-17.

- HC `batch --stats` records required and excluded feature gates in schema 13/14 caches, with authored feature identities (including inverse required/output predicates and realizational comparisons), explicit measurement state, compact/packed support, and `stats --group gate` replay (#306).

## 0.22.1

Released 2026-11-17.

### Fixed

- `facts --stats --stats-manifest` accepts the batch writer's per-word memory cap (including disabled/null), verifies it against the cached run, and preserves it in exported batch metadata. Facts also recognizes the writer's compound-subrule locators through shared identity construction. Real CLI round-trip and rejection tests run in preland and CI.

- FST compilation refuses known proposal-recall gaps with typed representability causes instead of returning incomplete analysis sets. Rewrite admission requires singleton concrete spelling closures, including all representations and partial-feature classes; unsupported variable and structural forms refuse conservatively. The backend scoreboard forbids every compile-but-miss cell, and generated small inventories check admitted proposal recall (#136; related #80, #87, #182).

## 0.22.0

Released 2026-11-17.

- `batch --stats` bounds pending fact memory with a 4 MiB spill buffer and opens write transactions only when flushing, so slow parses do not lock out concurrent cache writers. Full and compact rows, 500-word reusable run groups, and atomic frozen runs are preserved. Frozen cache hashing also streams the file.

- Rust CI and Release explicitly test the FST compiler, runtime, backend and CLI with `foma-tools`, including the scoreboard, faithfulness, capability and seam gates (#137).
- Preland caches the pin-matched C# conformance driver outside worktree build folders and publishes a temporary source export on a cache miss, including source from the local Machine submodule. `-Jobs` now reaches preland child builds.
- Calibration tooling adds report-only Windows PMC instruction counts alongside saved callgrind measurements, with per-word phase markers and reports of ratios, ladder drift and round spread.
  Parser-work weights and existing calibration gates stay unchanged (part of #240; #333).
- `pangloss fst-verify <grammar> <words>` (`foma-tools`) writes per-word FST versus plain HC-Rust analysis-set verdicts, missing/extra identities, and JSON provenance and totals. Incomplete words are incomparable; mismatches exit nonzero (#140).

## 0.21.0

Released 2026-11-16.

- `pangloss batch --partials=K` (K 1–3) adds an opt-in JSON column with bounded rejection summaries for unanalysed words; requires `--prefilter off` (#305).
- `batch --stats-compact` writes smaller opt-in stats caches by combining allomorph and stratum dimensions. Object, kind, morpheme and word reports remain available; allomorph views and stratum filters are unavailable. JSONL headers identify compact caches and their unavailable views; full-cache output stays unchanged (#307).

- Opt-in `batch --stats --cache-pack` compresses retained statistics in one SQLite
  file while keeping word rows directly readable. Stats replay and frozen facts
  export expand facts transparently; `stats-cache unpack --out` supplies plain
  copies for direct fact readers. Full and compact modes remain available (#307).

- Re-measured the standing parser-work calibration set after #301 without changing weights. The allomorph-explosion ladder is report-only for drift: its small 1x rung may be dominated by a fixed per-word cost the model does not count. Other ladders retain the 7% gate (part of #240).

## 0.20.0

Released 2026-11-14.

**Reported parser work shifts again**, so `batch --cost-column` totals and `cost-compare` baselines from 0.19.6 must not be compared with this version: Amharic +0.5%, Indonesian +0.5%, Aweti +1.5%, Sena +1.7%, Mbugwe +1.8%, Cebuano +2.6%, Swahili +3.4% (first 300 words at a 3M cap; #301). Recalibrate any parser-work threshold. `--prefilter auto` decisions can move with it.

**A word can now stop with `MEMCAP` at 100 MiB of parser state** (#303). `MEMCAP` already existed for the 256 MiB affix capture-state ceiling; the new per-word budget makes it reachable on runaway words that previously grew to many gigabytes. The batch continues past such a word. Hosts that treat `MEMCAP` like `CAP` need no change; `--word-mem-cap-mib 0` restores the old behaviour.

Loading needs much less memory: on a 36,614-entry `.fwdata` project the load heap peak falls from 535 MiB (0.19.6) to 248 MiB, a loaded grammar keeps 45 MB instead of 98 MB, and a warm `serve` session keeps 119 MiB instead of 222 MiB. None of the load changes alters a parse result on the measured grammars.

- Warm `serve` sessions retain only the source fields needed for rich traces, and snapshot hashes are streamed without allocating a complete JSON string (#322). On a Cebuano project, live heap after load fell from 180.8 MB to 125.2 MB; the measured whole-load heap peak was unchanged at 260.5 MB.
- HermitCrab XML loading avoids a second full document scan, and grammar compilation avoids allocating a string for every segmentation candidate (#320).
- Plain `.fwdata` and `.fwbackup` loads now omit facts-only recorder and lineage work, and snapshot JSON loads release the source text before the grammar-only compile. On the Cebuano project, a one-word batch process takes 25.060 to 15.709 billion instructions and its sampled useful heap peak falls from 529.9 to 338.5 MiB; `serve` loadMs median fell from 10,926 to 4,140 in five runs under shared load. Cebuano, Swahili and Tamil batch output, including reported parser work and cost, is identical apart from elapsed time.
- A per-word parser-state memory budget defaults to 100 MiB and stops a word with `MEMCAP` while the batch continues. Set `--word-mem-cap-mib 0` to disable it; this budget is separate from the affix capture-state ceiling (#303).
- Literal segment groups now include HermitCrab’s trailing epsilon, and deterministic matchers minimize their automata with its partitioning and construction order (#300). The conformance pin moves to `a0094a3f` for a required allomorph-environment case. On 2,556 completed in-repo fixture and evidence words, reported parser work rises 0.00014%; the six measured real-grammar samples are unchanged (first 300 words available, 3M cap). Completed analyses and stop statuses match before and after in these samples.
- Calibration tooling can measure a before/after grammar edit against the same words and records both grammar hashes; the standing pairs include a phonological-cascade edit, an optional-slot edit and a root-cache switch. The last two are report-only: the slot edit exposes a prediction gap and the cache pair did not move on these words (part of #240).

- The conformance pin moves to `24c62b3a`, which carries `edge-cases/infix-ambiguous-site` (fieldworks-parser-conformance #45) and marks `ginabas` in `infix-split-root-allomorph-environment` as an oracle no-parse (#46; machine#631 was closed unmerged): the oracle-verified infix site choice that #299 fixed now runs from the suite, and the staged copy is removed.
- The C# oracle pin includes machine #627, aligning lexical lookup with PanGloss: `bu` in `lexical-lookup-sibling-allomorphs` no longer parses through an unmatched sibling allomorph.

- Reported parser work now counts trail slab bookkeeping and amortized slot bytes, with no weight changes (#301). On the first 300 available words at a 3M search cap, totals for words completed on both versions shift: Amharic +0.5%, Indonesian +0.5%, Sena +1.7%, Mbugwe +1.8%, Aweti +1.5%, Swahili +3.4%, and Cebuano +2.6%. Recalibrate parser-work thresholds; completed analyses and stop statuses match in these samples.
- Loaded grammars and their Morphers retain less memory by trimming lexical vectors and trie nodes and keeping optional rule matchers out of empty slots. On the Cebuano project, live allocations after construction fall from 97.7 MB to 45.2 MB, while the 355.0 MB load peak is unchanged (#316).
- Loading `.fwdata` uses a compact record graph: repeated names and GUIDs are shared, nodes store only needed attributes and exact-size children, and skipped fields leave no placeholders (#315).

## 0.19.6

Released 2026-11-13.

**Reported parser work shifts on some grammars**, so `batch --cost-column` totals and `cost-compare` baselines from 0.19.5 must not be compared with this version: Amharic -55.7%, Indonesian -22.2%, Sena -1.8%, Mbugwe -1.8%, Aweti -0.5%, Swahili +0.1%, Cebuano 0.0% (first 300 words at a 3M cap). Recalibrate any cost threshold written for Amharic or Indonesian. `--prefilter auto` decisions can move with it.

- At an ambiguous infix site the engine now picks the same site as C# HermitCrab (the greedy `any*` match) instead of the first vowel (#297). The cause was in matcher construction, not the result tiebreak: quantifier NFAs now carry C#'s arc priorities and insertion order, and the subset construction keeps C#'s epsilon-closure order, so the determinized matcher prefers the same branch. Unbounded `{n,}` environments with `n` above zero chose the wrong site before this (14 of 175 differential cases, none now). No analysis changed on the in-repo grammars or the real grammars outside this case. Parse work is flat to lower on most grammars (amharic -56%, indonesian -22%, in-repo total -0.5%), but the nullable-copy fixture `adjacent-nullable-copies` costs 32% more instructions (`ttp`, `ptt`) because the NFA now has C#'s extra epsilons; its traversal arc visits stay at 61% of C#'s.
- The parser-work weights are now scored on a standing calibration set: the synthetic `calibration/` families of `fieldworks-parser-conformance`, pinned at `3ba5db1`, stored as word-free counts files under `rust/tools/calibration/` (part of #240). `calibration-set.ps1 -Measure` writes them, `-MeasurePair` stores a before and after pair (two builds, or one build under two environments) as per-family totals, `-Score` scores any weights on them with no measurement (per-family error, per-rung linearity with a 7% drift limit, a real-grammar guard on the scale-free error, and each pair's predicted against measured change in points with sign agreement; it exits 1 when a gate fails), and `retune-parser-work.ps1` prints that report for the current and candidate weights. No weight changed. At 200 / 1.25 / 0 / 150 the mean family error is 13.2% (`cal-prefilter-scale`, whose filter walks cost does not count, is left out of the means), every ladder is linear within 7% (largest 6.8%), and the gating pairs `HC_RSL=off` and #275 read a mean change error of 0.25 and 0.39 points; the #284 slab pair, a constant-factor edit, reads 3.17 and is report-only.
- `cost-calibrate` takes `--work-cap N`, `--keep-capped` and `--prefilter on`, and `pg-conformance-fixtures` gains tests that fail if fixture enumeration ever returns a `cal-` fixture or a `words.yaml` opening with the CALIBRATION ONLY header.

## 0.19.5

Released 2026-11-13.

The release script now cuts a release through a pull request, so no release step commits to local `main`. `release.ps1 -Prepare -Version X.Y.Z` branches `release/vX.Y.Z` from `origin/main`, renames `## Unreleased` to `## X.Y.Z` with a `Released <date>.` line, stamps the workspace version and `Cargo.lock`, runs the locked check, commits, pushes and opens the PR; after the squash merge, `release.ps1 -Tag -Version X.Y.Z -Push` creates and pushes the annotated tag on the merged release commit.

- **Breaking for the release procedure only:** `release.ps1 -Version X.Y.Z` with no mode no longer commits on `main` or tags, and `git push --atomic origin main vX.Y.Z` is gone; `-Prepare` and `-Tag` are required. New exit code 35 means a push, PR or tag-push failure; 31 now covers a missing fetch or an existing `release/vX.Y.Z` branch rather than "not on main". The Release workflow is unchanged.
- Loading a `.fwdata` grammar for `batch` (without `--stats-manifest`) and the other commands that do not export facts peaks lower: on the Cebuano project the heap peak falls from 804 to 614 MiB (-24%) and the process RSS from 1,055 to 703 MiB, with the same snapshot JSON, batch output and parser work. The import skips the import-stage inventory and decisions that only the facts export reads, skips lexicon fields no importer code reads, and shares element names across records (#261).
- `instruction-compare` now counts the parse apart from the grammar load, so a grammar whose load dwarfs its parse (Swahili, Cebuano) no longer reads load noise as a change (#277, #278). Callgrind collects only inside `Morpher::parse_word_opts`. The Windows counters cut the parse at two marker threads that the new `pangloss batch --phase-marks` (with `--threads 1`) starts and joins before the first word and after the last; with a binary that lacks the flag the run subtracts an empty-list run as before and refuses a grammar whose load exceeds `-MaxLoadRatio` (default 4) times its parse. The trace reader no longer refuses a trace because a context-switch gap touched an earlier process that had reused a measured process id (#269).

## 0.19.4

Released 2026-11-13.

Parser work now counts allocator calls and weighs them, which fixes the over-prediction on Cebuano's heavy words: on the ceb.fwdata words costing 20M instructions or more (callgrind), the predicted total moves from +27.6% to +1.0% of the measured one. The weights are 200 per work unit, 1.25 per byte requested and 150 per allocator call (alloc, realloc, alloc_zeroed), replacing 113 / 2 / 45 over work, bytes and FST registers copied; registers are still counted, at weight 0, because once allocator calls are in they add nothing. Parses, analyses, their order and `work_steps` are identical (checked on Amharic 673 words, Mbugwe 1,645, Swahili 6,346, Cebuano 5,000 at a 2M cap).

- **Reported parser work shifts per grammar**, so `batch --cost-column` totals and `cost-compare` baselines from an earlier version must not be compared with this one. The same words, at a 2M cap, over the words that parse `ok`: Amharic -13.6%, Mbugwe -3.2%, Aweti -9.1%, Indonesian -7.4%, Sena +1.1%, Swahili (fwdata) +13.1%, Cebuano (fwdata) -10.0%. A cost threshold written against the old scale needs recalibrating for the grammar it guards.
- `pangloss batch --prefilter auto` prices a word's parse with the new weights, so its admission decisions can move with the shift above; its gate tests are unchanged.
- `cost-calibrate --counts-out` writes an allocations column, and `--fit-counts` fits four terms (work, bytes, registers, allocator calls). `rust/tools/retune-parser-work.ps1` and the retune skill no longer tie work to registers at 113 : 45.

## 0.19.3

Released 2026-11-13.

A heavy word's trail steps take 20 bytes each instead of 48, from a per-thread refcounted slab with a free list, which cuts the peak on the heaviest Mbugwe word from 163 MB to 117.5 MB at a 1G work cap with identical analyses, order and parser work. Reported parse cost shifts slightly (0.017% in total on Amharic) because a trail step is charged at its former 40 bytes and `Word` is 8 bytes smaller (#284).

## 0.19.2

Released 2026-11-13.

Loading a grammar holds less memory with identical output: Cebuano fwdata now peaks at 830 MB, down from 1,224 MB, and Swahili at 92 MB, down from 126 MB (#282). A Try a Word trace now reports a skipped lexical lookup as `LexicalLookupFeatures`, matching machine#627; parse results do not change (#271).

- Loading a `.fwdata` grammar peaks lower with an identical grammar: the importer no longer keeps a second copy of the conversion provenance, and the parsed XML tree is stored at exact capacity (#261, #282). **Breaking for Rust callers of `pg-fwdata` only:** the public field `pg_fwdata::ImportReport.provenance` is removed; read `Snapshot::conversion_provenance` instead. The CLI's behaviour is unchanged.
- A Try a Word trace reports a lexical lookup skipped for a syntactic-feature mismatch as `LexicalLookupFeatures`, as machine#627 does (#271). Parse results are unchanged.

## 0.19.1

Released 2026-11-12.

A word's parse holds still less memory with identical analyses, order and parser work: a stratum's output words are stored as differences from its input, and the morpher takes the set the stratum built instead of copying it into a second buffer, which cuts the peak on the heaviest Mbugwe word from 196 MB to 164 MB at a 1G work cap (#275).

- A stratum's output words are stored as their differences from the stratum's input (shape, syntactic features, trail, template state and alternatives, 56 bytes where a whole word is 168) and built as whole words when lexical lookup or the next stratum reads them; a word that differs anywhere else is held whole. The morpher takes the set the stratum built, buffer and index, instead of moving every word into a second set and keying it again. On the heaviest Mbugwe word the peak falls from 26 MB to 23 MB at a 50M work cap, from 72 MB to 61 MB at 200M and from 196 MB to 165 MB at 1G, with identical analyses, order and parser work.

## 0.19.0

Released 2026-11-12.

`pangloss batch --prefilter auto|on` now works in the shipped binaries: all four release targets are built with the `foma-tools` feature (#274); the default stays `off`, the plain parse. A word's parse holds still less memory with identical analyses, order and parser work: a template battery stores each output as its difference from the input, a rule-trail step is 40 bytes instead of 48, and a rule's output shape is built in one buffer, which cuts the peak on the heaviest Mbugwe word from 281 MB to 196 MB at a 1G work cap (#272).

- Release binaries (all four targets) are built with the `foma-tools` feature, so `pangloss batch --prefilter auto|on` works in shipped builds instead of refusing.
- A template battery stores each of its outputs as the fields a slot rule changes (shape, syntactic features, trail, template state) against the battery's input, 40 bytes where a whole word is 168, and rebuilds the word when the stratum takes it; an output that differs anywhere else is held whole. A rule-trail step is packed into a 40-byte allocation instead of 48. On the heaviest Mbugwe word the peak falls from 32 MB to 26 MB at a 50M work cap, from 111 MB to 71 MB at 200M and from 281 MB to 196 MB at 1G, with identical analyses, order and parser work. Building a rule's output shape fits every node's feature row into one buffer where each node allocated its own, which takes about 5% of the instructions off that word at a 5M cap.

## 0.18.0

Released 2026-11-12.

A word's parse holds 3 to 6 times less memory with identical analyses and parser work: on the heaviest Mbugwe word the peak falls from 1,152 MB to 82 MB at a 50M work cap and from 774 MB to 479 MB at 1G (#249, #250, #262). `pangloss batch --prefilter off|auto|on` adds an opt-in load-time gate for the rule-admission filter and tiled acceptor; the default `off` is the plain parse byte for byte, and `auto` and `on` need the `foma-tools` build feature, which the release binaries do not include (#251, #254). Building the prefilter tables needs far less memory, 22 MiB instead of 858 MiB on Amharic (#257). Lexical lookup proposes only the matched root allomorph and skips syntactic-feature mismatches, as machine#627 does (#270). CI is green on Rust 1.100 again (#267) and the pmc-setup task-spec cases are skipped off Windows (#253).

- Lexical lookup proposes only the root allomorph the search matched and skips one whose entry's syntactic features do not unify, as machine#627 does (#270).
- Main builds and passes CI on Rust 1.100 (#267); the pmc-setup task-spec cases are skipped off Windows so WSL tool-tests pass (#253).

- In the last stratum analysed, once a word's search is large, a word that no root matches no longer keeps the other derivations that reach it: nothing can be synthesized from it, so they were never read. The check spends none of the word's work, its answers are kept by shape for that one word in a table held to 4 MB, and the root lookups run afterwards as before, so analyses, their order, parser work and which words reach the cap are identical; a trace and the root guesser keep everything. On the heaviest Mbugwe word the peak falls from 126 MB to 112 MB at a 200M work cap and from 479 MB to 281 MB at 1G.

- The search's visited set for a stratum holds a position into the words already found, compared field by field against the stored word, instead of an owned state key per word. On the heaviest Mbugwe word the peak falls from 35 MB to 32 MB at a 50M work cap, from 158 MB to 126 MB at 200M and from 558 MB to 479 MB at 1G, with identical analyses and parser work.

- A template battery and a stratum hand their word buffers back as they are emptied instead of holding them until the last word is consumed, and each template's output set is freed once it has been merged into the battery. On the heaviest Mbugwe word the peak falls from 41 MB to 35 MB at a 50M work cap, from 165 MB to 158 MB at 200M and from 601 MB to 558 MB at 1G, with identical analyses and parser work.

- A word's rule trail is one parent-linked list shared with the words it was derived from, instead of two vectors and a map per word, and the parts few words use (compound non-heads, applied realizational and phonological rules, a runtime root's identity) sit behind one pointer, so a word in the search is 168 bytes instead of 320. On the heaviest Mbugwe word the peak falls from 267 MB to 165 MB at a 200M work cap and from 774 MB to 601 MB at 1G, with identical analyses and parser work.

- A folded alternative that differs from its canonical word only by rule trail, allomorph trail and syntactic features is stored as that difference and rebuilt on demand, any other alternative is held whole, and template and stratum outputs are held once instead of copied. On the heaviest Mbugwe word the peak falls from 389 MB to 267 MB at a 200M work cap, with identical analyses and parser work.

- Within one parse, equal shapes and syntactic feature structures produced by separate rule applications share one allocation, found by hash and confirmed by full comparison. On the heaviest Mbugwe word the peak falls from 1,152 MB to 389 MB at a 200M work cap and from 199 MB to 82 MB at 50M, with identical analyses and parser work.
- Add `pangloss batch --prefilter off|auto|on` (default `off`, which is the plain parse byte for byte): a load-time gate, `pg_foma::admission::gate`, decides by a short calibration in parser work whether the rule-admission filter and the tiled acceptor run for the batch. It samples the batch evenly (96 distinct indices `floor(m * N / 96)`, so an ordered word list does not skew the projection), parses 64 of those words plainly, builds the filter under a budget of a sixty-fourth of the projected remaining work (the nominal bound on a refused build, 1.6% of the batch; the stop is at a foma operation boundary, so a refused build can spend more, and its spent units are reported as cost), compares plain and restricted parses of K = clamp(N / 64, 8, 32) of the other 32 sampled words (about 1/64 of the batch), and keeps the filter only where the saving outweighs its cost; the tiled stage is decided on the same sample. The decision prints one `PREFILTER` line on stderr and a `PREFILTER-TOTAL` line states the whole run's cost in parser work at the end, the batch TSV and its version (5) do not change, and the analyses equal those of `off` on every word whose parse completes in both modes (a word that is incomplete in either mode, at the work cap or the capture cap, can have a different partial list). Root guessing does not turn it off: with no lexical pattern in the grammar guessing cannot produce anything and counts as off; with patterns, the staged parse runs without guessing and a confirmed lexical miss is followed by one `guess_only` parse, which a pg-parse test pins to equal the one-call `guess_root` parse. That path is covered by synthetic grammars only; none of the nine measured grammars has a lexical pattern. It stays off, with the reason, for a batch under 512 words or when the `Morpher` carries a supplied root (new `Morpher::has_supplied_roots`). `auto` needs the `foma-tools` build feature, allows `--work-columns` and `--cost-column` (the work the selected pipeline spent); `auto` turns the pg-cost meter on with or without `--cost-column`, so the gate's parse cost is the full parser work and the `PREFILTER` line does not depend on the column (it turns the meter off again after the calibration unless `--cost-column` is given) and is refused with `--stats`, `--word-timeout-ms` and the `HC_*` per-word diagnostics. A restricted parse that disagrees with the plain parse during calibration stops the batch with an error naming the word. `--prefilter on` is a verification and measurement mode: no warm-up, calibration, budget or minimum batch length, every stage that is valid for the grammar runs on every word (a stage that is not valid is off with its reason, as under `auto`), the whole construction is paid whatever the batch length, and the `PREFILTER` and `PREFILTER-TOTAL` lines are the same.
- `instruction-compare` decides from Welch's t: a 95% interval on per-round parse counts plus a 0.5% minimum effect, printed on every comparison, with a new INCONCLUSIVE verdict (exit 11). It runs 5 rounds per side on the Windows counters by default, and the same-binary run is now an instrument check rather than a noise floor (#241).
- `pangloss batch --no-flush` keeps `--threads 1` rows buffered instead of flushing after every word; the file is the same at exit. `instruction-compare` passes it when both binaries have it, which removes the 3M to 21M instruction bursts that per-word flushes added to some Windows runs, and it now counts only the last process to hold each measured process id, so an earlier process that reused the id no longer adds its instructions (#260).
- Cut the peak memory of building the `--prefilter` tables: minimizing a non-deterministic net (`pg_foma::admission::subset`) holds the determinized net in compact rows of six bytes an arc and refines it there instead of as a foma net, tries the reversed net within a bound first (Brzozowski), and concatenation no longer determinizes inside foma. The finished tables are the same on the nine measured grammars; the tiled build peaks at 22 MiB instead of 858 MiB on Amharic, 112 instead of 607 on the Cebuano project and 72 instead of 444 on the Cebuano export, and the admission build at 42 MiB instead of 113 on Mbugwe and 29 instead of 129 on the Cebuano export. Every subset construction is charged to the build, the reverse try that does not end and the one inside concatenation included, and the unit weights are refitted to the new builder with callgrind on the nine grammars (`ADMISSION_UNIT_WEIGHT` 1000 to 1100, `TILED_UNIT_WEIGHT` 1600 to 750). Build cost in parser work falls on eight grammars (Amharic 60.5e9 to 23.2e9, the Cebuano project 49.4e9 to 27.7e9, the Cebuano export 95.0e9 to 80.3e9, Aweti 213e9 to 111e9) and rises on Mbugwe (27.5e9 to 33.8e9: its measured instructions fall from 25.5e9 to 19.9e9, and the estimate rises with the admission weight and the charged reverse tries). A build refused at its budget now stops within 65,536 units instead of finishing the determinized net, so it reports fewer units.

## 0.17.0

Released 2026-11-12.

Reduplication parses do far less work: a copy-agreement and alignment prune refuses matches whose copies cannot agree, cutting parser work 37.2% on a 4,279-word Cebuano sample and 74.1% on six reduplication words with identical readings (#238, #247), and the affix matcher enumerates one tiling per run of identical optional nodes instead of multiplying a word's work (#237). Rewrite narrowing matches C#'s captured-output guard (#224). Parsing is faster again: shared frozen feature entries cut instructions 7.8% on Cebuano and 8.5% on Swahili (#244), and a single feature-lane shift for shape insert/delete cuts 30% on Amharic (#243). The plain-parse accumulator holds about 25% less memory (#246). The report-only parser-work weights are now 113 / 2 / 45 (#233). New analyzer APIs: `analyze_text` and `pangloss analyze-text` with language detection and segmentation alternatives, plus rule-admission and tiled-acceptor library APIs.

- Feature structures share frozen entries and shapes store their content hash, giving 7.8% fewer instructions on Cebuano and 8.5% on Swahili with identical analyses (#244). Shape insert and delete shift the feature-lane row once, giving 30% fewer instructions on Amharic (#243).

- The plain-parse accumulator holds about 25% less memory: shapes store char-def sets sparsely, so the common shape allocates no set column, and dedup indexes hold a hash and position instead of a second copy of every word's key (#246).

- Rewrite narrowing matches C#'s captured-output guard: unresolved analysis variables on captured nodes are preserved so the narrowing zipper stops before union (#199, #224).

- Refuse reduplication matches whose copies cannot agree, including copies that hold optional (restored) nodes, and refuse an empty copy of a repeated part (divergence 049, PanGloss#235). A conservative alignment never refuses a match C# keeps, so readings are identical on the Cebuano list; parser work falls 37.2% on a 4,279-word sample and 74.1% on six reduplication words, with no word doing more.
- Change the parser-work weights from 676 / 2 / 268 to 113 / 2 / 45 (work / bytes / FST registers): work and registers keep their ratio, because word lists cannot split them, and bytes stay at 2, so bytes carry a larger share. Report-only: no cap, deadline or parse reads them, and `work_steps` is unchanged. On the change pair that splits work from registers (`HC_RSL=off`, seven grammars, callgrind) the predicted change of grammar totals is off by 0.28 points on average, against 0.78 for the old weights; on #232 the two tie at 5.3 points. Costs from different versions are not comparable.
- The analysis affix matcher enumerates one tiling per run of identical optional nodes (restored deleted segments) and refuses end-anchored arcs that cannot reach acceptance, so a reduplication allomorph no longer multiplies a word's parser work (divergence 130, PanGloss#236). Readings are identical: 0 differences on a 3,180-word Cebuano sample (live grammar) against the same tree without the change. The gain shows on words with long restored-vowel runs (toy `ttuu` 167,166 to 6,915 parser work, `thhaa` 858,997 to 4,570); on the Cebuano sample the total falls 1.1% and Pintahag by 90 (93,282 to 93,192).
- Add language detection to `pg_analyzer::analyze_text` and `pangloss analyze-text`: an additive `detection` field on each text and on the corpus proposes which languages the text contains, with Occurrence and Wordform counts from Language Pack and Dictionary pack evidence plus a character-trigram profile built when a Dictionary pack loads (no bundled model or data). It is a proposal, never a verdict on an Occurrence: a language is `proposed` only when at least 5 Occurrences are explained by it alone, and short or shared input stays `ambiguous`. The thresholds are untuned initial values. The schema stays `pangloss-text-analysis/v1`; consumers ignore unknown fields.
- Add the tiled acceptor library API (`pg_foma::admission::build_tiled`) and `--tiled` in the examples `admission_measure` and `admission_conformance`: one table per grammar of the surface words that affix pieces around a lexical root can spell, so a word it does not accept has no analysis and skips the restricted confirm parse. It applies only when the parse does not guess roots and no rule outside its model is admitted, and is inactive, with the reason, otherwise. The production FST strategy does not use it yet.
- A parse's synthesis cascade attempts only the rule its trail expects next (or a compounding rule for an unspecified slot) instead of every rule and refusing the rest, so plain parses spend 24 to 30 fewer work steps per synthesis cascade and the per-rule attempt counters count only attempted rules. Analyses, their order and the counter semantics version (8) are unchanged; a word near `--work-cap` may now complete where it was capped.
- Add Segmentation alternatives to `pg_analyzer::analyze_text`: a word-forming apostrophe or hyphen also yields splits (`l'` + `homme`, `l` + `homme`). Every part is parsed, `readings` lists the primary split, then all-parts-analysed alternatives, then the rest, and an Occurrence is valid when any reading is, so statistics still count Occurrences and Wordforms only. `--max-alternatives N` (default 16) bounds them, they are skipped when the primary split is already analysed unless `--all-readings` is given, and a reading valid in different languages per part is analysed but never ambiguous; a capped Occurrence is incomplete with the new `alternatives_capped` limit. Words without such characters cost no extra parser work.
- Add the analyzer entry point `pg_analyzer::analyze_text` and `pangloss analyze-text`: text, a Segmentation profile and Language Pack grammars in; per-Occurrence evidence (valid, no analysis, incomplete including capped, timed out and invalid shape, or unattempted) with resource identities, and Occurrence and Wordform counts per text and per corpus out as `pangloss-text-analysis/v1` JSON (`docs/text-analysis-format.md`). The parser is unchanged.
- The FST proposing phonology cascade widens each alpha output to one any-value lane instead of one row per subset of the feature mask, so the retained rows no longer grow with the mask width. Iterative multi-token foci and the simultaneous one-token foci the shape check rejects compile as a block relation whose outputs come from HermitCrab's own synthesis (widened past 65,536 focus tuples), and the closure is seeded with rows affix rules can create. The Cebuano and Amharic proposing cascades now compile. Metathesis, iterative empty focus and the other typed refusals are unchanged.
- The FST proposing phonology cascade compiles an iterative rule with an empty focus (epenthesis) instead of refusing it: the first insertion into a gap keeps the rule's environment and insertions fed into the same gap are widened to any replacement row, so the net still holds every output synthesis makes.
- FST rule nets relate each focus row only to itself or to what synthesis makes of it, instead of every focus row to every output row; in a grammar without phonological features a literal or segment-list node stands for the rows sharing its spelling. A row no attested segment matches spells as nothing.
- Add the rule-admission library API (`pg_foma::admission::build_rule_admission`) and the examples `admission_measure` and `admission_conformance`: a transducer from a surface word to a superset of the affix rules that can take part in an analysis, confirmed by one restricted HermitCrab parse. The production FST strategy does not use it yet.
- Raise the FST intermediate feature-bundle closure charge bound from 1 MiB to 100 MiB; the work-vector row limit rises from 4,096 to 65,536 for the measured Cebuano and Amharic grammars. The token-domain limit remains in force. Incomplete construction still refuses.

- The affix matcher's visited set stores each capture configuration as a compact record holding only the registers that differ from the configuration it came from, instead of a separate register block per entry (#189). Parses, their order and parser work are unchanged; the public repeated-copy stress now completes within the default 256 MiB capture ceiling (185 MiB peak RSS, previously `MEMCAP` at 290 MiB, and 939 MiB when uncapped).
- `rust/tools/retune-parser-work.ps1` no longer accepts a refit for fixing the level alone. Cost is read only as a ratio, so the tool now decides on the shape (per-word error with the level divided out), on the change of each grammar's total that the weights predict against the measured one, and on per-word direction; the level is printed. The developer-only `cost-calibrate --fit-counts` solves the fit exactly in one step, reports how much worse the fit is with work, bytes or registers left out, and gives the fit with work and registers at their current ratio, which the tool proposes when the words cannot split the two. `--weights` and `-MaxFitRounds` are removed with the chained fit. The weights are unchanged.

## 0.16.2

Released 2026-11-06.

Rewrite-rule synthesis matches hc.dll in two more cases: subrules are tried in order at each site (#195), and ambiguous intermediate segments and bound alpha variables are checked by subsumption (#196). The FST phonology proposer gains an explicit inclusion contract: it either includes every HermitCrab output or refuses with a typed reason (#197). #189 part 2 (complete parses of the heaviest F2 nasal-assimilation words) does not ship: pinned hc.dll cannot parse those words either, so 0.16.1's `MEMCAP` status remains the behaviour.

- Phonological rewrite synthesis now checks ambiguous intermediate segments and bound alpha variables against the full required feature set, matching hc.dll when later rules inspect generated segment classes. Analysis continues to use unification, and missing feature values retain their partial-grammar behavior.

- Retain unspelled intermediate feature bundles in permissive FST phonology, with bounded atomic refusal and explicit construction coverage. Iterative empty-focus insertion now refuses atomically because fed insertions within an original gap are outside that construction; simultaneous insertion remains supported.

- The proposing phonology relation keeps independent choices at each rewrite site, widens alpha agreement and material outputs, and preserves iterative and cross-subrule feeding. Explicit replacement-or-unchanged material choices retain expansion outputs that foma's native optional replacement loses; RTL iterative batches mirror the operands and reverse the result to retain expansions with processed right contexts. Staged C# controls cover single and multiple sites, literal contexts and final anchors. Unsupported cascades, including simultaneous multi-token focus, return a typed refusal with no partial net. Production morphology composition remains a later stage.

- FST construction reports retain the existing pre-expansion and chain-depth environment controls. Explicit depth configuration overrides the environment; the report records the resolved bounds, and compound refusals name the working CLI option.

- Phonological rewrite synthesis tries subrules in order at each site, matching hc.dll when a later subrule feeds an earlier one at a following site. Right-to-left epenthesis advances correctly after insertion, and inapplicable rules skip target traversal. Staged fixtures check the corresponding analyses and negative controls.

## 0.16.1

Released 2026-11-06.

Affix capture state is bounded (#189, part 1): a word that used to exhaust memory now stops at the default 256 MiB ceiling with the new `MEMCAP` status. #189 is not fully fixed: some highly ambiguous words combining deletion subrules and reduplication copies still stop at the cap with no parses; hc.dll also grows without bound on the public synthetic repro.

- FST construction can be selected as `surface-enum`, `factored` (typed not-implemented refusal), or ordered `auto` within TunedSurfaceProbed. Both compile routes share the dispatcher, configurable finite bounds, and attempt evidence. The health CLIs and streaming per-strategy differential expose compile outcomes, proposal recall, confirmed multiplicities, and incomplete words.

- Affix capture state is bounded (#189, part 1). The matcher packs its registers and accounts the capture configurations it retains; a word whose retained state reaches the ceiling stops with the new `status` value `MEMCAP` (batch TSV and serve; `capped` is also true, and `MEMCAP` ranks below `TIMEOUT` and above `CAP`), where such a word used to run until memory ran out. The ceiling defaults to 256 MiB on every `Morpher`; `pangloss batch --capture-cap-mib <n>` sets it. It counts accounted register blocks and visited entries, not process memory, so real use can be a multiple of it. Consumers that switch on `status` must handle `MEMCAP`; the status vocabulary is documented in `docs/formats/batch-tsv.md` and `docs/formats/serve-protocol.md`. Adjacent plain single-use input copies in an affix process are also captured as one group when empty captures restore no material, so a stem is no longer enumerated once per internal split (fewer duplicate-stem results; the staged fixture `adjacent-nullable-copies` replays on hc.dll). The native FFI carries the memory-cap reason into its parse outcome, but its binary wire format and JSON envelope (shared with the wasm binding) still report a memory-capped word as `capped`; they have no MEMCAP field. `interfaces.batchTsv` stays 5 (a new `status` value, no layout change).
- A metathesis rule with a middle context keeps that context in its analysis pattern again (#162), so `kita` recovers root `tika` for `t i k -> k i t`. PanGloss 0.16.0 had copied hc.dll dropping it, which is a C# bug (sillsdev/machine#619); PanGloss now differs from hc.dll there until the fix lands (divergence 127), and the staged fixture `metathesis-middle-context` is a known oracle mismatch. The 0.16.0 featureless-phoneme matching fix stays.
- Partial-feature grammars: 0.16.0's alignment with hc.dll on #121 and #180 is reverted by owner decision (2026-11-05), because PanGloss deliberately covers featureless (XAmple-style) grammars, full HermitCrab feature grammars and everything between, and a phoneme gains features one at a time. Undoing a `ModifyFromInput` through a segment class in a featureless grammar no longer restricts the node's spelling, so `kikata`-like words recover root `kata` as in a featured grammar (divergence 128; the FST part of #187, which keeps a node's spelling set, stays). A segment with no value for a feature satisfies a `[feature:-]` condition again in synthesis targets and environments, as before 0.16.0, so `N+ata` surfaces as `mata` (divergence 129). Both are recorded as true divergences with the policy in `docs/divergences/README.md` and `docs/adr/0009-partial-feature-grammars.md`; the staged fixtures `featureless-modify-from-input`, `unspecified-feature-minus-environment` and `unspecified-feature-minus-target` now record PanGloss's answers and are known divergences from hc.dll.

## 0.16.0

Released 2026-11-05.

- Metathesis matches hc.dll in two cases (#162): between featureless phonemes the matcher now compares segment spelling, so `a t k -> a k t` reorders only `atka` instead of every root, and analysis unions the two spelling sets as `FeatureStruct.Union` does; a rule with a middle context drops that context from its analysis pattern, as hc.dll does (divergence 127), so PanGloss no longer finds the `kita` analysis of root `tika` that hc.dll misses. Staged fixtures `metathesis-featureless-phonemes` and `metathesis-middle-context`.
- `pangloss grammar-health` can write the grammar snapshot and the facts database from its one import: `--snapshot-out <p>` writes the bytes `import` writes, and `--facts-out <p> --facts-context <p> [--facts-light]` writes the file `facts` writes from that snapshot (so `source_sha256` is the snapshot file's hash), saving a host two further imports and the facts compile (#176; the facts reuse the run's compile when the snapshot round-trips equal, else they compile for themselves). `.fwdata`/`.fwbackup` input only; a project `import` refuses gets neither file. Additive: no schema version changes (grammar-health 5, facts 9).
- HC-Rust matches hc.dll when it undoes a `ModifyFromInput` through a segment class in a featureless grammar (#121): the node keeps its own spelling united with the class's, so a root is recovered only when its spelling is already in that set, where PanGloss used to widen the node and parse `kikata`-like words hc.dll rejects. Grammars with a feature system are unchanged. The FST backend no longer renders a node modified to a segment class as the first segment of the table (it under-proposed `kitas`-like words); it keeps the class's spellings. Fixture `featureless-modify-from-input` staged.
- A segment with no value for a feature no longer satisfies a `[feature:-]` pin in a synthesis rewrite rule, in its target or its environments, as in `hc.dll` (#180): synthesis matches by subsumption, which fails when the segment lacks the feature and the feature has no default. Analysis still matches by unification. The visible effect is on stems that begin with a segment unspecified for the tested feature: `N+ata` surfaces as `Nata` instead of `mata`. Staged fixture `unspecified-feature-minus-environment`.
- FST derivation chains honour `multipleApplication` (#151): a chain's depth is the sum of `max_apps` over its non-realizational rules (realizational rules count one level), a sound upper bound (every level offers every rule, so mixed rules can over-propose and confirm prunes; a realizational rule is ungated in HermitCrab but counts one level), so a rule allowed N applications no longer loses analyses HermitCrab finds. A chain over 200 levels (`HC_DERIV_CHAIN_DEPTH_BUDGET`) is refused with a typed `derivation chain depth` budget reason instead of being truncated; a malformed `HC_DERIV_CHAIN_DEPTH_BUDGET` is refused too, not ignored. No shipped grammar sets an affix `max_apps` above 1, and the FieldWorks import always sets 1.
- FST structural closure removes redundant commuting rule orders after checking the engine's full annotated result, and shares speculative boundary paths. Configurable work and retained-output budgets refuse incomplete construction with the bound named, instead of allowing unbounded permutation growth (#177). `HC_STRUCTURAL_CLOSURE_BYTES_LIMIT` (16 MiB) is a conservative charge, about four times the measured retained size, so a compile refuses when real retained data is roughly a quarter of the stated limit; raise it by the `retained_charge` the trace reports, not by expected memory.
- Grammar-health owns the “blocks FST” label and retained-construct reasons, with optional `--fst` inspection and explicit incomplete-check status. FST refusals share its diagnostic pages; alpha environments stay unlabelled and retain the temporary compiler refusal pending #177. Grammar-health JSON is schema 5 and FST-health is schema 10 (PGF0018 replaces PGF0016); the facts schema is unchanged. Unsupported emission no longer produces a partial FST tier. (#145)

## 0.15.2

0.15.1 was tagged but never published: its Rust CI failed on the staged variant fixtures `variant-clitic-typed-form` and `variant-complex-form-ref-senseless-entry`, whose `exercises` tags (`LexicalEntry`, `MorphologicalRule`) were not known construct ids in the machine submodule's `constructs.txt`. 0.15.2 is the content of 0.15.1 plus #132, which resolves that: PanGloss now reads conformance grammars from the pinned `fieldworks-parser-conformance` suite (`conformance.commit`, fetched by `rust/tools/conformance.ps1` or pointed at with `HC_CONFORMANCE_SCOPE`/`HC_CONFORMANCE_SUITE`), and staged fixtures take their construct ids from `conformance-staging/constructs.txt`, which lists those tags. The `machine` submodule remains only as the pinned `hc.dll` oracle. 0.15.2 also supersedes the unpublished 0.15.0 and 0.15.1; see their sections below.

## 0.15.1

0.15.1 replaces the unpublished 0.15.0: the v0.15.0 tag exists, but its release workflow failed on a `pg-facts` test and no GitHub release was published. Everything in 0.15.0 below ships in 0.15.1. Main added since the 0.15.0 tag (9d89ff83):
- #173: the `pg-facts` rejected-owner test uses a literal simulfix, because a bracket-pattern form now loads (this was the failing test).
- #171: HCLoader parity for affix processes (#164, #165, #166).
- #174: variant building as `HCLoader` does (#169, #170).

### FieldWorks import
- An affix process whose input part is a bare word boundary (or an iteration of one) is now skipped with `grammar.allomorph.process-build-failed`, as `HCLoader` rejects it, instead of being imported with an empty pattern (#164). A boundary inside a sequence is still ignored, as in `HCLoader`.
- A circumfix pairs only prefix and suffix halves, as `HCLoader` does; interfix and clitic halves are no longer paired, and an entry left without a valid half reports `grammar.circumfix.missing-half` (#165).
- A `MoInsertPhones` phoneme whose first code has no form in the default vernacular writing system no longer borrows another writing system's form; the process is rejected as in `HCLoader` (#166).
- A sense-less entry whose only entry ref is a complex-form ref is now built as a variant of its component, as `HCLoader` does (it walks every entry ref of a sense-less entry). Before, a word FieldWorks parses through that entry had no analysis (#169).
- A variant entry with clitic-typed forms now gets its stem copy and clitic rule in the Clitics stratum, and a variant's rule loop includes stem MSAs (a clitic rule), as `HCLoader` loads each stratum's forms against the main entry's MSAs. Before, only the Morphology stratum was built (#170).

### Interface changes

- The Templated underlying tokens (`templated-underlying-tokens`) and Plan composed (`plan-composed`) FST backends are deleted; Tuned surface probed (`tuned-surface-probed`) is the only backend. `EmissionStrategy::from_label` no longer accepts the two removed labels, so a stored backend report, progress row or recipe that names one is refused instead of read. `pangloss recipe-optimize` evaluates the one remaining strategy: its candidate set shrinks to the baseline, and winner ids carry `@tuned-surface-probed`. The advice catalog drops its `plan-composed-missing-subtrees` entry.
- The FST scope is unchanged by this: the FST adds no capability that only a grammar already carrying a grammar-health error or warning would need (partial morphemes, for example), and grammars with unrelated warnings still get an FST.

### Parse results

- None. The Tuned surface probed outcome on the 169 conformance fixtures is unchanged: the counts (143 exact, 12 miss, 20 refused) and every pinned fixture cell match `main`.

### Internal

- The backend trait, `ALL_BACKENDS`/`backend_for`, `ALL_STRATEGIES`, the strategy-aware capability envelope, the coverage ledger and the scoreboard gate stay generic, so a backend can be added back or a comparison backend added. `docs/fst-plan/removed-backends.md` names the deleting commit, lists the paths removed and says how to restore or add a backend (`git revert <sha>`).

## 0.15.0

### Parse results
- Entries flagged `DoNotUseForParsing` are imported and parsed again. FieldWorks never reads the flag in ParserCore, HCLoader or XAmple, so the 0.11.0 exclusion made a PanGloss Trial lose words that FieldWorks still parses after Apply (#154). Re-import snapshots made by 0.11.0 to 0.14.0 to restore those entries; the `doNotUseForParsing` reason code remains readable but is no longer written, and a malformed flag value no longer refuses import.
- In a grammar with no phonological features, a rewrite rule written with segment natural classes now changes the surface and is unapplied in analysis, as `hc.dll` does. Before, a rule such as `[k t] -> [s z] / V _ V` did nothing: it missed parses `hc.dll` finds (`asa`) and accepted surfaces the rule should change (`aka`). Rules written with literal segments, and grammars with features, are unchanged (#120).
- Analyses for one word now come out in a deterministic first-seen order: the order each distinct analysis is first produced, with the same container semantics as C#'s `HashSet<Word>` at `MaxDegreeOfParallelism` 1 (C#'s parallel path has no defined order; not yet confirmed by replay). Before, the final list and every intermediate set were iterated in hash-table order, which was undocumented and changed with the table layout. Guessed analyses keep their stable descending-morph-count order. The set of analyses and their count are unchanged; `work_steps` are unchanged for uncapped words, and a word that hits a cap or timeout can stop with different analyses found, because the scan order inside a stage changed (#64).

### Grammar health
- A grammar over a bitset cap now fails with its own error instead of `grammar.compile.failed`: `grammar.limit.parts-of-speech` (more than 63, every subcategory at every depth counted), `grammar.limit.feature-values` (more than 63 values in one morphosyntactic or phonological feature, naming the feature) and `grammar.limit.mpr-features` (more than 64 inflection classes including subclasses, exception features and entry inflection types, with the three counts). Each names the cap, the actual count and what to reduce. The caps themselves are unchanged; the decision on #150 is to widen them only if a real project nears one.
- FieldWorks custom strata are built, not replaced by the default layout (#147). The `Strata` parser parameter is read the way `HCLoader.ParseStrataString` and `CreateStrata` read it: one stratum per parenthesised group or bare name, inserted before Clitics; `Phonology`, `CompoundRules`, `Templates`, `Clitics` and `Morphology` collect the remaining rules of that kind; any other name moves the phonological rule, morphological rule, affix template or entry of that name; empty strata, Surface included, are dropped. `grammar.strata.custom-unsupported` is gone; `grammar.strata.unknown-rule` (warning) reports a name that matches nothing, as C# logs it. A name that moves an item keeps it in the stratum the string names, where C# leaves the item with a null stratum (divergence 120, sillsdev/machine#618). A project whose `Strata` field is set can parse differently from 0.14.0.

### FieldWorks import
- Simulfix and suprafix allomorphs written as affix processes now load, as in C# HermitCrab (`HCLoader.IsValidRuleForm` accepts any `MoAffixProcess` with more than one part, whatever its morph type). Before, the importer skipped them with `fwdata.unsupported-morph-type`; that code is gone. A simulfix or suprafix written as literal text is not loaded, as in C#, and now reports `grammar.allomorph.morph-type-unsupported` (#149).
- FieldWorks metathesis rules now run. The importer read `StrucChange` from the wrong XML child, so every rule got both switches at index 0, and the compiler then dropped the rule. It now reads the five `StrucChange` indices as LibLCM does, and the compiler loads the rule as `HCLoader` does: the context at `RightSwitchIndex` is the engine's left switch, a word boundary at either end becomes an anchor, and a rule with either switch unset is skipped without a finding. A switch naming no context, or both switches naming one, is a fatal `grammar.rule.build-failed`. The findings `fwdata.metathesis-approximation` and `grammar.rule.metathesis-unsupported` are gone; a `StrucChange` that is not five indices is `fwdata.missing-required-field` and skips the rule. On a LibLCM-authored project with a left-environment rule, all 11 test words give the analysis counts hc.dll gives. A rule with a middle context still differs from hc.dll (#146).
- An affix form written as a reduplication bracket pattern, such as `[C^1][V^1]` with environment `/ _ [C^1][V^1]`, now loads as a process allomorph, as C# HermitCrab loads it, instead of being skipped. A `[...]` form (`ta[...]`) loads as the stem copied around its literal text and needs no environment; any other bracket form needs a valid environment, or it is not a rule form. A malformed pattern is skipped with the new warning `grammar.allomorph.reduplication-invalid`, as C# logs `InvalidReduplicationFormException`. `grammar.allomorph.reduplication-unsupported` and `conversion.unsupported-construct`, which both reported this one limit, are gone (#148).
- An environment class may carry a reduplication index (`[C^1]`); the index must be digits, as in FieldWorks' environment recognizer.
- A `.fwdata` feature structure holding a negated value (`FsNegatedValue`) is now refused with the new error `grammar.feature.negated-value-unsupported` instead of the value being skipped with a `fwdata.unexpected-class` warning. It says to remove the negated value or rewrite it as a positive one; FieldWorks' own HermitCrab (`HCLoader`) fails to load such a project too (#82, divergence 026).

### Breaking and format changes
- Snapshot `MorphType` gains `simulfix` and `suprafix`; the facts `allomorph.morph_type` column accepts them, and `stats_allomorph_source.role` can read `simulfix` or `suprafix`. Format and schema versions are unchanged: a reader that rejects unknown enum values rejects a snapshot or facts file that contains one.
- Removed warning and error codes (described in the entries above): `fwdata.unsupported-morph-type`, `fwdata.metathesis-approximation`, `grammar.rule.metathesis-unsupported`, `grammar.strata.custom-unsupported`, `grammar.allomorph.reduplication-unsupported` and `conversion.unsupported-construct`.
- Rust API break: the public `ImportWarningCode` variants `AllomorphReduplicationUnsupported` and `UnsupportedConstruct` are removed and `AllomorphReduplicationInvalid` is added; crates that match on them must be updated. A stored snapshot that carries the old code strings reads back as an unregistered code.

## 0.14.0

This release breaks consumers. `steps` is gone and every cap is on work: the running total of work steps a word spends.

### Interface changes

- Removed `--step-cap` from `batch`, `parse` and `serve`; it is refused like any unknown option. `--work-cap N|unbounded` is the one per-word cap, and its default is 5,000,000,000, the work cap the old 50,000,000 `--step-cap` default implied (100 work steps per attempt). Hosts passing `--step-cap N` should pass `--work-cap` with 100 times N for the same limit.
- `interfaces.batchTsv` is 5: `--work-columns` writes only `work_steps` (it wrote `steps` and `work_steps`), and `--cost-column` now always writes `work_steps` before `cost` so `cost-compare` can tell the two apart by field count. The default 5- and 6-column layout is unchanged.
- `serveProtocol` is 2: results and the trace-details `search` object no longer carry `steps`. Trace details are `pangloss.trace-details.v5`.
- The phonology-examples request and result are version 2: `limits.stepCap`, the row `steps` and the `StepCap` reason are gone, and `stepAllocation` is `workAllocation`.
- The stats cache schema is 11 (no `word.attempts`, `run.work_cap` replaces `run.step_cap`) and a cache of another version is wiped; search-budget semantics are 3 and an older cache is refused. The facts schema is 9 and the stats manifest is version 2 (`batch.work_cap` is a string, `batch.step_cap` is gone).
- Rust: `AnalysisPolicy.step_cap` is `work_cap` (browser default 10,000,000, native ABI v1 50,000,000, `without_limits` unchanged) and the policy gains an explicit `generation_cap` (browser 100,000, native 500,000, `without_limits` unlimited); `Morpher::with_generation_cap` sets generation's own limit, which no longer follows the parse work cap, and `OracleOpts.generation_cap` defaults to 20,000. `Morpher::new` takes a work cap and `with_work_cap` is gone; `StepBudget` is `WordBudget`; `pg_stats::StepCap` is `WorkCap`; `Score.confirmation_steps` is `confirmation_work`; `oracle_step_cap` is `oracle_work_cap` (default 2,000,000); `SynthesisBudget::step_capped` is `work_capped`. `hc_abi_version` is 4: no signature or buffer layout changed, but a grammar handle's per-word cap is now a work cap (50,000,000 work steps) with confirmation allowed one sixteenth more, so a word can report `capped` where it did not and the reverse. A host that matched capped results against ABI 3 must be rebuilt against 4. Generation keeps its 500,000 limit.
- The backend report schema is 6 and the deterministic score schema is 3 (`confirmation_steps` became `confirmation_work` and the ranking key changed). The `corpus-exclusion-ledger` hash prefix is `-v3` because the hash covers `oracle.work_cap`, whose unit and default changed.
- `pangloss facts --light` writes a smaller facts file for readers that only need the Motif-read subset: it leaves out `conversion_item`, `conversion_stage`, `source_object`, `object_state`, `compiled_form_segment`, `sense_text` definitions, `statement_reference` rows that do not target an environment or natural class, unread `load_fact` rows and columns, and eight unused indexes, and computes none of them. It is schema v9, like a full file; `artifact_meta.light_omissions` lists what is missing, and the sections that cover the omissions (including `load_accounting`) are `partial` with reason `light`. Without the flag the file is unchanged by `--light`. On seven real grammars it takes 19-64% fewer instructions and writes a 61-81% smaller file (Cebuano 614 MB to 118 MB), one run each.
- `pangloss stats --group object` reports each object's `work_steps` in jsonl rows and as a `--wide` column. It is the raw count of work steps, the unit `--work-cap` bounds, not weighted parser work; no other group changes, and no interface version covers `stats` output, so a reader detects the field by its presence (#130).
- `rust/tools/retune-parser-work.ps1` and the `retune-parser-work` skill test whether the parser-work weights still fit after a parser change, and print ACCEPT, KEEP or REFUSED. The developer-only `cost-calibrate` command gains `--parse-only`, `--counts-out`, `--fit-counts` and `--weights` (a starting point for the fit), and now parses with the grammar's own template and root-guess settings, as `batch` does. The weights are unchanged. `instruction-compare.ps1` on Linux now reads real callgrind output (blank lines) and accepts pinned repeats that agree within 0.005%.

### Performance

- `pangloss batch --stats` writes its cache with 9.5-55% fewer instructions across seven real grammars, with identical cache contents, measured at schema 10 before this release moved it to 11. Cebuano gains least, because its remaining cost is a second grammar compile (#129).

### Parse results

- A word that completes under the old defaults gives the same analyses and the same `work_steps`. Words that used to stop at the analysis-attempt cap now run until the work cap, so many finish (`CAP` becomes `ok`) and some keep a different partial result. Analysis may spend the whole work cap; confirmation of what it found may spend up to one sixteenth more (no reserve under a cap of 16), so a word's `work_steps` is at most `cap + cap/16`. A word whose total work is at most the cap is never stopped. See divergence 052 for the measured counts.
- Parsing the default-cap Mbugwe sample costs 2.3% more instructions than v0.13.0 (the other four sample grammars are within noise); the cause is not yet found. Results are unchanged.
- The optimizer ranks candidates by confirmation work plus 5 work steps per raw proposer path (measured: 3.2 to 5.5 instructions ratio on four grammars) instead of attempts plus raw paths.

## 0.13.1

### Performance

- `pangloss facts` no longer scans every compile decision per reference: 91% less CPU on Cebuano, 1,560 s to 135 s, one run each; 0.06-14.2% fewer instructions on the six other real grammars measured (#125).
- `pangloss facts` parses each insert once and checks constraints at verify: 31-54% fewer instructions on seven real grammars (#127). Peak memory falls on large grammars and rises by up to 33 MB on small ones, as a transient.

### Parse results

- Parse results are unchanged. Grammar facts output is byte-identical apart from the recorded build revision.

## 0.13.0

### Interface changes

- `pangloss batch --cost-column` adds a deterministic `cost` as the last numeric field of each row: work plus bytes allocated plus FST registers copied, at fixed weights (676, 2, 268). `--stats` with it is refused. `pangloss cost-compare <before.tsv> <after.tsv> [--json]` gives a better-or-worse verdict from two such runs, totals only words that finished `ok` on both, and reports `inconclusive` if any word's status changed. Cost is a report; it reads no differently on a loaded machine and decides nothing in a parse. It sees changes in counted work, not constant-factor speedups. See `docs/design/parse-cost.md`. `batchTsv` stays 4.
- `withoutWorkLimits()` on the WASM binding and `AnalysisPolicy::without_limits()` turn off the work cap for a deployed grammar. The default keeps it: an uncapped word can run for minutes or exhaust WASM memory.
- `pangloss` now uses a counting global allocator; it counts only when `--cost-column` is set. The rest of the default path measured about 1% or less more instructions, which is within the noise of a no-change control on these runs.
- Building with the `cost-calibration` feature adds a developer `cost-calibrate` command for retuning the fixed weights. Release binaries do not include it.
- `rust/tools/instruction-compare.ps1` compares two `pangloss` binaries per grammar in retired instructions, with a go/no-go line (#124).

### Performance

- FST traversal hashes its visited set with FxHash, doing the same work 16-48% cheaper (#123).
- Disagreeing reduplication copies are pruned in grammars with no phonological features (#122).

### Parse results

- Completed parse results are unchanged by this release's cost and speed changes.

## 0.12.3

### Parse results

- Ad hoc allomorph prohibitions on a stem with several stem MSAs now apply to every copy of the stem, as `HCLoader.LoadAllomorphCoOccurrenceRules` does, instead of only the last copy. Words that used another copy and were wrongly analysed now have fewer analyses (#99).
- Parse results change for ad hoc allomorph prohibitions on an affix allomorph: the prohibition now holds on every copy that C# `HCLoader` registers (one per MSA of its entry, per environment of the allomorph, and per prefix and suffix pairing of a circumfix, which is indexed under the circumfix lexeme form), not only the first. Parses it should have blocked no longer produce analyses, as in C# (#100, #102). A prohibition that names a circumfix half (rather than the circumfix) emits no rule and is reported as a warning, as in C#, instead of refusing the grammar.
- Parse results change for ad hoc morpheme prohibitions: a prohibition on a main entry's MSA now also holds on the variant entries that borrow that MSA, as in C# (#102). It only removes analyses.

## 0.12.2

### Parse results

- Parse results change for grammars whose char defs author a full feature set (every symbol of a feature): rewrite defaults no longer replace that explicit set, so they now match C# (#85).

### Interface changes

- A per-word root-search cache retains immutable index results with a 1 MiB cap. Completed parse
  results are unchanged and work totals fall. With the #95 edge index, Cebuano base and g use
  5,392,090 and 6,265,316 work steps (5,395,400 and 6,340,178 without the cache); Sena uses
  138,405,255 work steps (182,297,249 before the edge index and cache).
- Analysis indexes affixes and clitics by mandatory edge segments. Rules rejected by the index
  no longer increment per-word `steps`, so a word near `--step-cap` may search further or return a
  different partial result. Completed parse results are unchanged.
- Counter semantics are version 8. Cascade attempts, lexical lookup bookkeeping, and
  allomorph validation work steps now follow their owning objects. Named synthetic parser
  rows account for candidate expansion, stratum transitions, and surface matching. Per-word
  work totals are unchanged; consumers must gate on the counter-semantics version.
- Facts may now contain `lex_entry` rows without an allomorph and `morph_rule` rows with zero
  attempts that carry only work or self time. The `parser` object kind appears in the stats cache
  and detailed trace but is excluded from facts. Trace JSON adds
  `categories.parser.workStepsByPhase` for the three parser work categories.

## 0.12.1

### Interface changes

Downstream tools such as Motif must gate on these versions.

- Counter semantics are version 7 (was 6). Final allomorph-environment work steps are attributed
  to the owning lexical entry or morphological rule, and LexEntry synthesis self-time is now
  measured. Statistics caches with semantics 6 are not reused; consumers should gate on version 7.

### Alpha-variable environments

- Environment matching mirrors HermitCrab C#: target bindings first, the left environment
  right-to-left, the right environment left-to-right, with bindings cloned per branch.
- Unapplying no longer widens an identical alpha variable (C# `SubtractImpl`).
- This recovers lost parses, for example Mbugwe `aanda`. Some Mbugwe words now reach the default
  step cap; C# needs comparable or more work on them.
- FST backends refuse grammars with alpha-variable environments (divergence 116, "broken until the
  alpha variable FST fix"). The default engine handles them.

### Machine ports

- Ports Machine #548 (synthesis filtered to the allomorphs used), #560 (cutoff at the chosen
  allomorph) and #474 (a RealizationalRule applies at most once per word in synthesis), as PR #13.

## 0.12.0

### Interface changes

Downstream tools such as Motif must gate on these versions.

- Trace details profile is `pangloss.trace-details.v4` (was v3).
- Statistics cache schema is 10 (was 9). Counter semantics are version 6 (was 5).
- Health schema is 9 (was 8). It adds finding `PGF0017` `BackendCoveragePartial`: a backend
  covers only part of the grammar, reported as nonblocking.
- The existing `work` segment counter and batch TSV interface version 3 keep their meanings.

### Work steps per object and kind

- Traced words and the stats cache report `work_steps` per grammar-object kind and per object.
  An explicit unattributed remainder makes each word's total reconcile exactly to its word total.

### Parser performance

- Template-walk partials whose required slots cannot be satisfied are pruned early, so the walk
  does less work. Ordered and edge checks and final-template safety gates guard the pruning.
- Analysis prefilters: an edge-segment prefilter and lookup replay skip affix allomorphs and
  lexical-lookup alternatives that cannot match, leaving analyses and traces unchanged.

### FST compiler and rewrite fixes

- Grammar-derived FST paths return refusals instead of panicking or printing. Unparseable rule
  text skips the rule, compound depth is computed per rule, and apply refusals are recorded.
- Declared lexc tags stay in the compiled alphabet through mainline emit.
- Metathesis matches across optional nodes recovered by another rule's unapplication, so a
  POS-scoped deletion no longer blocks it.
- Quantified focus and replacement are refused categorically by the rewrite compiler, as the
  other permanent variant refusals are.
- Floor refusals for constructs other than process morphology no longer carry process-morphology
  advice.

### Testing and conformance

- CI runs tests with nextest while keeping doctests.
- Conformance submodule drift is detected and reported more clearly.
- Conformance fixtures for the rewrite work carry a FieldWorks-producible verdict, and a
  multi-child bounded quantifier has an oracle-verified staged fixture.

## 0.11.0

### Parser work and stop status

- `serve` results now include an optional `status` identifying a completed parse, a work or
  attempt cap, a timeout, or an invalid shape. The same status decision is used by `batch`;
  its optional work columns keep their existing layout. `interfaces.batchTsv` is 3; the work
  columns are available from version 2 onward. Serve protocol version 1 is unchanged.

### FieldWorks entry exclusions

- FieldWorks entries marked `DoNotUseForParsing` are excluded from the parser inventory; re-import
  existing snapshots to apply the flag. Snapshot provenance records exclusions with the new
  `doNotUseForParsing` reason code. Older PanGloss readers cannot deserialize snapshots containing
  that code.
- Ad hoc prohibitions involving an excluded entry's MSA or allomorph are omitted as whole rules,
  since their complete prohibited sequence cannot occur. Other prohibitions are retained.

### Expansion rules survive an interposed Optional

- An expansion rule (one whose right-hand side has more segments than its left, such as `u -> i i`)
  now analyses correctly when a deletion earlier in the cascade leaves an Optional between its
  right-hand-side segments. The parse was lost before this fix; narrowing rules already handled
  the case, and the C# HermitCrab never lost it. See divergence entry 104.

### Part-of-speech gated subrules reach the FST backends

- Both FST backends now try every part-of-speech gated subrule. Previously a noun subrule could
  preempt a verb subrule in an ungated cascade, and the fusion probe ignored the word's part of
  speech. For `merge-subrules-pos-rtl-template`, both strategies now propose `TA_V+S`.

## 0.10.0

### FieldWorks projects guess roots, as FieldWorks does

- A FieldWorks project now guesses roots by default, as FieldWorks does: a word the lexicon cannot
  analyse is retried against the project's lexical-pattern roots (forms such as `t[V]*d`). A
  project that sets `Guess roots` (`<HC><GuessRoots>`) to false does not guess, and a value
  FieldWorks could not load fails the import. A project without a lexical-pattern root parses
  exactly as before, and so does a HermitCrab XML grammar, which never guesses unless asked. See
  divergence entry 098.
- `batch`, `parse` and `serve` take `--guess=false` to turn guessing off; `--guess` or
  `--guess=true` still turns it on. Without the flag the project's setting applies.
- Output layouts change only when `--guess` is passed: without it `batch` keeps its 5-column rows
  and `parse` its stdout, so the conformance driver and other adapters read the same layout.
  Guessed analyses are still marked: `batch --analyses` reports a guessed morph with the lexical
  pattern's form and MSA and the matched text as `guessedString`, as FieldWorks records it (it
  was reported unavailable before); `serve` results carry a new optional `guessed` field; `parse`
  notes a guess on stderr. The `guessed` column, `serve`'s `guessed`, and the `guessed` flag the
  FFI (`hc_parse_*_opts`, the JSON API) and WebAssembly bindings report now mean the guesser found
  the analyses, not merely that it ran.
- `batch --stats` records whether guessing was on, so a FieldWorks project's cached words are
  measured once more after upgrading.

### Equal grammatical info is merged, as in FieldWorks (`MergeMSAs`)

- When an entry has two or more grammatical-info records (MSAs) that FieldWorks considers equal
  (same category, inflection class, features, slots and so on), the parser now loads them once, as
  the first of them that a sense uses, exactly as FieldWorks does unless the project turns
  `Merge MSAs` off. Such a word used to get one duplicate analysis per equal MSA; it now gets one,
  naming the representative MSA. Projects without equal MSAs parse exactly as before, and a
  project with `MergeMSAs` false keeps the old behaviour. See divergence entry 099.
- grammar-health's stored-analysis comparison and `generate --request` accept a merged MSA's GUID
  and treat it as its representative, as FieldWorks' parser filer does.
- Snapshots record which MSAs are equal (`lexicon.msaEquality`). A snapshot written by an earlier
  version is refused, with a message asking to re-import, only when merging is on and some entry
  has two MSAs of the same kind; re-import the project to fix it.
- A value of `Merge MSAs` FieldWorks could not load (not true/false) fails the import, naming the
  setting and the value.

- The conformance runner now replays named project-settings variants against complete expected parse
  identities. A persistent synthetic `.fwdata` fixture covers `MergeMSAs` through import,
  compilation and parsing, including enabled/disabled behavior and positive/negative controls.

`MaxAlternatives` remains a long-term parity exception (entry 097); this release makes no
implementation commitment.

## 0.9.0

### Clitic rules and blocking strata, as in HermitCrab (Machine #529)

- A morphological rule marked `isCliticRule="true"`, or any affix rule in a stratum named
  `Clitics` when the attribute is absent, is now a clitic rule: it keeps the affix-template state
  during analysis and skips the template checks during synthesis, so a clitic can attach outside a
  final template. Template state now resets only on entry to a blocking stratum (one with
  phonological rules, or the last stratum in use). FieldWorks projects already put clitics in a
  stratum named `Clitics`, and the tested projects parse exactly as before. An `isCliticRule`
  value other than true/false refuses the grammar, naming the rule. See divergence entry 102.
- The conformance suite now pins sillsdev/machine PR #480's head (`72dbd4f9`): 16 new upstream
  fixtures, and 14 fixtures that had been staged here now come from upstream.

### FieldWorks "Deletion reapplications" is honoured

- A project's `<HC><DelReapps>` setting now runs deletion rules up to 1 + that many passes during
  analysis, as FieldWorks does. The default, 0, parses exactly as before. A value that is not a
  whole number fails the import, naming the setting and the value. See divergence entry 093.

### Less parser work for grammars whose affix templates share trailing slots

- When several affix templates end in the same slots, analysis now runs each shared slot's rules
  once per template check instead of once per template. Parses are unchanged. Sena needs 11.5% less
  work to parse its words, Mbugwe about 18% less; grammars with one template are unaffected. The
  same change is proposed for HermitCrab as sillsdev/machine PR #546. See divergence entry 095.

### Faster parsing with deletion rules over a natural class, in projects without phonological features

- When a phonological rule deletes any member of a natural class (for example "p or b is lost
  after m") in a project that defines no phonological features, the parser now restores only the
  class's members where the segment was lost, as FieldWorks' own parser does. Before, it tried
  every letter there, looked up roots that could never match and then rejected each one. Parses are
  unchanged. On a private project with two such rules, its 7,206-word list needs 94.7% less parser
  work, and the 16 words that used to hit a one-second limit need 99.9% less. Divergence entry 103.

### Parser work per word, for comparisons that do not depend on the computer

- New `pangloss batch --work-columns` appends two columns to every result row: `steps`
  (analysis attempts) and `work_steps` (parser work, every work unit the word reserved). Both are
  deterministic for a grammar, word, cap settings and PanGloss version, so "8% less work to parse
  these words" means the same thing on any machine. A row stopped by `--word-timeout-ms`
  (`TIMEOUT`) still has wall-clock dependent counts; a `CAP` row's are deterministic. Without the
  flag, rows keep the 5-column layout (6 with `--guess`) that external adapters depend on.
  Layout: `docs/formats/batch-tsv.md`.
- `pangloss --describe` keeps `"schema_version": 1` and adds `"interfaces": {"batchTsv": 2}`
  to signal that `--work-columns` exists. Pass the flag only when that value is at least 2.
- The `batch --stats` cache records each word's work in a new `word.work` column (`word.attempts`
  is unchanged). Cache schema version 9: an older cache is wiped and recreated on the next run.
  `stats --group word` shows `work` and `work%`. A word's `fact.work` rows count shape segments
  examined and do not add up to `word.work`; the batch-tsv format document gives the measured
  relation.
- `pangloss serve` results carry `steps` and `workSteps` beside `result` in both modes, not only
  inside `traceDetails`. These fields are optional and add to protocol version 1.

### Faster parsing on large featureless letter inventories

- On a project with no phonological features and more than 64 letters, an affix's literal
  segments now match only themselves during analysis, as in HermitCrab. Parses are unchanged; a
  featureless Cebuano project took about 50x fewer steps across three word lists. See divergence
  entry 090.

### FieldWorks HermitCrab parser parameters are honoured

- A FieldWorks project's `Maximum roots` (`MaxRoots`), `Make partials final`
  (`MakePartialsFinal`) and `Merge analyses` (`MergeAnalyses`) now apply as they do in FieldWorks,
  in every command that loads the project. A project that sets none of them parses as before.
  A value FieldWorks itself could not load (not a number, not true/false) now fails the import,
  naming the setting and the value. See divergence entries 094, 096 and 101.
- `batch --always-enforce-final-templates` now overrides the project's `MakePartialsFinal`;
  `--always-enforce-final-templates=false` turns it off. Without the flag the project's value
  applies.
- `MaxAlternatives`, `GuessRoots` and `MergeMSAs` are still not honoured; entries 097-099 say
  what each would take.

## 0.8.11

### `pangloss serve`: a resident parser for try-a-word

- New `pangloss serve --project <path>` loads and compiles a project once, then answers
  line-delimited JSON `parse` requests on stdin with the same output `pangloss parse` prints plus
  its exit code, so a host pays the 7-9 s load once instead of per word. Protocol version 1 is
  specified in `docs/formats/serve-protocol.md` and declared as `interfaces.serveProtocol` in
  `--describe`. Parse output and the cold `parse` path are unchanged.

### Faster trace rendering

- Rendering a rich trace no longer dominates large traces: `--trace-details` on katigulangan
  dropped from 89.7 s to 11.4 s. The rendered document is unchanged.

## 0.8.10

### Publish the featured segment-identity fix

- 0.8.9 was tagged but not published: the Rust CI backend scoreboard ratchet still pinned the pre-fix
  counts, and the fix improved one cell in each of the tuned-surface and plan-composed strategies.
  The ratchet is now updated. 0.8.10 carries the 0.8.9 fix, described below.

## 0.8.9 (tagged, never published)

### Keep segment identity on featured grammars

- Featured grammars with more than 64 character definitions now keep each segment's identity in
  allomorph and rewrite environments instead of losing it.
- Featured rewrite environments had no segment identity at any grammar size; they now do.
- Three Aweti words that used to time out now parse. See divergence entry 091 (C# parity is not yet
  verified).

## 0.8.8

### Publish the suffix allomorph left-environment fix

- 0.8.7 was tagged but not published: the PowerShell tool tests on Windows refused the new
  `slotted_suffix_left_environment.rs` regression-test source because it was not registered in the
  consolidated test-source map. It is now registered. 0.8.8 carries the 0.8.7 fix, described below.

## 0.8.7 (tagged, never published)

### Fix a suffix allomorph's left environment on wide featureless grammars

- A suffix allomorph's left environment was ignored in featureless grammars with more than 64
  characters, so an allomorph restricted to follow certain sounds could apply after any sound
  (CEB-14). Affix and allomorph-environment matching now keeps each segment's identity on wide
  featureless tables, and the environment is enforced again. See divergence entry 090.

## 0.8.6

### Publish the phonology and authored-generation features

- 0.8.5 was tagged but not published: the PowerShell tool tests on Windows refused two
  unregistered regression-test sources. Both are now registered in the consolidated test-source
  map, which still requires every original source to be included exactly once.
- 0.8.6 carries the bounded `pangloss phonology-examples` producer and exact authored MSA
  generation through `pangloss generate --request`, with the limits, refusals and overhead result
  described in the 0.8.5 section below.

## 0.8.5

### Check underlying and expected forms against ordered phonology

- `pangloss phonology-examples <grammar> <request.json> [<out.json>]` applies ordered
  phonological rules to authored underlying forms in an explicit lexical context: an HC XML
  entry ID, or a FieldWorks `entryGuid`/`msaGuid` pair with `msaClass: "MoStemMsa"`.
  Results distinguish completed `agree` and `disagree` from `unavailable`, with separate
  `complete`, `incomplete` and `notStarted` facts. Agreement requires every authored expectation
  to match; an empty lexicon or unresolved context is unavailable, and hitting a cap never passes.
- Version 1 requests accept 1–500 examples with 1–16 expected forms each. Positive request-wide
  `limits.stepCap`, `limits.workCap` and `limits.timeoutMs` are bounded at 50,000,000 steps,
  5,000,000,000 work units and 600,000 ms. Step and work budgets are divided by request order,
  with no redistribution; one shared deadline starts after grammar and cache preparation.
  Request and result JSON are each limited to 32 MiB. Oversized or malformed requests, unknown
  fields and options, unsupported context tags, and attempts to overwrite an input are refused.
- Results bind the exact grammar, request bytes and copied writing-system dependencies, and
  retain declared, visited and applied rule IDs separately. Each rule list is bounded at 1,024
  entries per example, with 4,096 entries across the result; oversized evidence is refused rather
  than truncated. This command measures phonology only, without a readiness verdict.

### Generate from exact authored FieldWorks identities

- `pangloss generate <snapshot.json|project.fwdata|project.fwbackup> --request <request.json>`
  resolves exact `entryGuid`, `msaGuid` and `msaClass` selectors, preserving the authored
  `morphemes` array order. It refuses missing, ambiguous, wrong-owner or wrong-class identities
  without falling back to spelling, display text or numeric IDs. HC XML positional generation
  remains available. See `docs/generation.md` for the version 1 request shape.
- Requests are limited to 64 KiB and 64 selected morphemes including the root. A non-null
  `formGuid` returns `UnsupportedFormSelection`: version 1 selects MSAs, not a particular
  allomorph. Mixing `--request` with positional selectors or adding unknown fields is refused.
- Allomorph enumeration is lazy and shares the finite 50,000,000-unit generation allowance
  with synthesis. Products that overflow or exceed the allowance are refused before enumeration.
  Stopped request generation returns `GenerateRequestResourceLimit`; positional generation
  returns `GenerateResourceLimit`. Both emit no surfaces on resource refusal; successful output
  remains a list of forms without an explicit completion witness.

### Ordinary parse and generation overhead

- Ten interleaved pairs per command found no measurable difference on the fixed 300-word parse
  and generation controls: median paired wall-time changes were −1.6% and +3.8%, respectively,
  with loaded-host spread too wide to resolve small changes.

## 0.8.4

### Batch statistics identify the allomorph owned by each object

- `pangloss batch --stats --cache` resolves the collector's owner-local allomorph position to
  the corresponding lexical or affix allomorph identity. Compounding subrules use a stable
  locator based on their rule and position. This prevents the registry panic for a grammar with
  one allomorph and incorrect labels when several owners have multiple allomorphs. The stats
  counter semantics version is now 5.
- Per-allomorph reports refuse matched HC named-allomorph facts recorded with semantics other than
  version 5; filters that exclude those facts remain usable. Rule-level `NONE` facts and Foma rows
  remain reportable. Run a new Assessment, or a fresh `batch --stats` into a new cache, to recreate
  older allomorph evidence. Other report groupings remain available.

### Writing a facts file is about 25 times faster

- `pangloss facts` creates its SQLite schema in the same transaction as the facts rows, so a write
  makes one commit instead of about 124. Measured per write: 423 ms to 17 ms on Windows with
  Defender scanning the output folder, 723 ms to 22 ms on Linux.
- The stored schema and facts are unchanged. Only the SQLite header's two commit counters differ, so
  `output_sha256` for the same input differs from 0.8.3's.

## 0.8.3

### Grammar health always finishes and always writes its report

- `pangloss grammar-health` no longer exits with an empty report when one wordform's stored
  analysis reaches the parser's analysis cap. That wordform is reported as
  `grammar.stored-analysis.incomplete` (warning), naming the wordform and the cap, and the remaining
  wordforms are still compared. The aweti and mbugwe sample projects previously returned no report.
- The stored-analysis comparison now stops by default after a fixed total amount of parse work, so
  grammar health stays fast on large projects. The wordforms it did not reach are reported in one
  `grammar.stored-analysis.budget-reached` finding (info). `--stored-analyses all` compares every
  wordform, and `--stored-analyses off` runs only the checks that do not parse.
- Both codes are additive within grammar-health schema version 4. Reports for projects that
  completed before are unchanged.

### Grammar health and FieldWorks import are faster

- `pangloss grammar-health` compares stored analyses on parallel workers and folds the results in
  wordform order, so reports are unchanged: about 4.4x faster on the amharic sample, 3.0x on
  indonesian and 1.4x on sena. Peak memory rises while workers parse at the same time.
- FieldWorks import drops a quadratic load-decision lookup and some redundant bookkeeping, which
  speeds up every `.fwdata` import. The imported snapshot is unchanged (divergence 088).

### Development

- `rust/tools/pg.ps1` lints with the Cargo features you select, so code behind `developer-tools`
  is linted before tests run.
- The build-slot tool test asserts the commit limit only where the kernel enforces it, so it no
  longer fails on a busy Linux host.

## 0.8.2

### Grammar facts account for the reserved FieldWorks word boundary

- The importer records the reserved word-boundary marker as represented (it becomes the word
  edge), so `pangloss facts` reports `load_accounting` as complete again. In 0.8.0 and 0.8.1 that
  marker had no import decision, which made `load_accounting` partial on every FieldWorks project.
  The facts schema (v8) and stats cache version (8) are unchanged.

### Bare word-boundary environments and right-to-left rules match HermitCrab

- A bare `#` environment now skips optional segments at the word edge, as HermitCrab does, so a
  segment that a deletion rule re-inserts during analysis no longer hides the edge.
- A right-to-left rule with a multi-segment left-hand side now fires; its target was compiled
  unreversed and matched only its mirror image. Some words parse that did not, and some that did
  no longer do, matching HermitCrab.
- The FST backends still miss one such parse; the coverage ratchets record it.

## 0.8.1

### Words built by merging rules parse faster

- Undoing a narrowing rule during analysis now merges each left-hand-side segment into the surface
  segment it matched, adding only the leftovers as optional segments, instead of making the whole
  match optional. Words built from merges (for example consonant plus vowel into one syllable
  character) explore far fewer paths. Results are unchanged (divergence 087).

### A narrowing rule no longer loses a parse across an optional segment

- Analysis of a narrowing rule used to drop a match wider than its right-hand side, so a word
  whose underlying form had an optional segment between two right-hand-side segments did not
  parse. It now does. C# HermitCrab has the same defect (divergence 083).

### The Windows binary builds again

- v0.8.0 was tagged but never published: its Windows build failed. The Windows file check behind
  the frozen-batch hard-link refusal now builds, and its tests run on Windows as well as Unix.

## 0.8.0

### Projects with incomplete phonology run, with provisional definitions

- A FieldWorks project whose phonology leaves something undefined now parses anyway. A letter with
  no segment definition, a phoneme with no features, or an environment naming a missing natural
  class no longer stops the grammar. PanGloss supplies a provisional definition and reports each
  one as an Info finding naming what was undefined and what it assumed. This holds whichever
  parser FieldWorks has selected. See `docs/adr/0008-provisional-definitions.md` and divergences
  072–078.
- A provisional letter, and a phoneme with no features, belong to no natural class that names
  letters or requires a feature value. A class with no conditions still matches them.
- An environment that names a missing natural class is dropped whole, as FieldWorks and HermitCrab
  drop it, and grammar health now says so (divergence 077).
- Phonological rules the author wrote apply even where XAMPLE never ran them (divergence 078).

### Grammar health names the rule behind a stored analysis that no longer parses

- When a project's stored analysis no longer parses, grammar health reports
  `grammar.stored-analysis.no-longer-parses`. The finding names the wordform, the stored morphs and
  the authored phonological rule whose application changes the form. A loss no rule explains, or a
  synthesis that reaches its step budget, is reported as unattributed with the reason
  (divergence 086).

### Parses now match HermitCrab in four more rule shapes

- A literal rewrite rule in a project whose phonemes have no features now analyzes its output, as
  forward synthesis produces it. HermitCrab has the same defect; the fix is proposed upstream in
  sillsdev/machine#538 (divergence 071).
- Analysis binds an alpha variable from a rule's effective target (divergence 069), a rewrite
  environment that can be empty matches at a word edge (divergence 065), and alpha agreement holds
  inside repeated environments (divergence 058).

### The FST proposer covers more rewrite rules

- Rewrite rules with repeated alpha variables, ambiguous alpha disagreement, and classes that list
  only some segments now compile into the FST proposer. HermitCrab confirms every proposal, so
  results are unchanged (divergences 066, 067, 079).
- Rule shapes FieldWorks cannot author, or HermitCrab cannot load, stay refused, and each refusal
  names its reason (divergences 059, 068).

### Assessment commands are removed from the CLI

- `pangloss compare`, `golden-diff` and `investigate` are removed. The `pg-assess` library and the
  schemas in `docs/grammar-assessment-schemas.md` remain for existing artifacts.
- Readiness verdicts reject malformed inputs and refused or ambiguous assessment states, and report
  only the thresholds they measured.

### Import refuses fatal source problems

- `pangloss import` refuses to write a snapshot when the project has fatal or malformed source
  issues, and reports them in the same JSON shape as a compile error (`docs/compile-errors.md`).

### Statistics record phonological rule uses and reject unknown identities

- `batch --stats` records which phonological rules each accepted parse used.
- An unknown stats identity is an error, not a guessed allomorph, and a frozen stats cache is tied
  to the run that produced its counters.

### Boundary and affix forms use the selected writing system

- Boundary markers and affix forms are read in the project's selected vernacular writing system.

### Development

- `rust/tools/pg.ps1 -Mode gc` now works on Linux and WSL. It reaps orphaned build processes that no
  live managed build owns, reports each process it left alone and why, and reports bytes freed.

### Process allomorphs of inflectional affixes keep their inflection classes

- A process allomorph of an inflectional affix now requires its inflection classes, as HermitCrab does;
  earlier releases accepted it with any class.

### Inflectional circumfixes require their prefix half's inflection classes

- An inflectional circumfix now requires its prefix half's inflection classes, as HermitCrab does;
  earlier releases ignored them. Suffix-half classes stay unread, as in HermitCrab.

### Grammar facts schema v8 is a breaking change

- `pangloss facts` writes schema v8, and no v7 reader remains. Motif reads exactly v8, and
  `describe --json` reports `8`. The artifact is rebuilt from source; there is no migration.
  `docs/grammar-facts-format.md` ("Changes from v7") lists every table a v7 consumer must port.
- `msa_feature_structure` is removed; MSA features are `feature_structure` rows with owner `msa`.
- `compiled_mapping` and `compiled_allomorph_order` are reshaped around `compiled_output`, which
  every compiled object's `output_id` joins.
- New tables cover the compiled outputs and their form segments, object state, statement
  references, allomorph gates, stem names and region features, exception features, variant links,
  irregular inflection types, affix-process parts, compound rules, rewrite roots, environment sides
  and their members, and category and inflection-class ancestors.
- The source census keeps grammar objects only. `source_class_count` and the census total still
  count every occurrence.
- Every GUID column and every key that embeds a GUID is lowercase. Free text and JSON values, and
  `source_object.raw_guid`, keep the source spelling.
- `conversion_item`, `load_fact`, `source_object`, `sense_text` and `compiled_mapping` are
  `WITHOUT ROWID`, so each composite key is stored once.

### Stats object and allomorph keys join compiled output, and the stats cache is version 8

- `batch --stats` object and allomorph keys use the `compiled_output` spelling, and the stats
  tables carry `output_id`. A stats cache written by an earlier release is recreated, not reused.

### Environments no compiler path consumed publish as not attempted

- Grammar facts no longer report an environment that the parser never consumed as used.

### Frozen batch runs refuse hard-linked files

- `batch --stats-manifest` refuses a stats cache or manifest that is a hard link to another file,
  so a validated cache cannot be changed through a second name.

### Reserved FieldWorks word boundaries survive `.fwdata` import

- The importer now recognizes `LangProjectTags.kguidPhRuleWordBdry` by GUID even when a FieldWorks
  export stores it as an owned `PhBdryMarker` record. It excludes that reserved marker from the
  ordinary marker table while preserving user-defined literal `#` markers.
- Divergence 054 records the importer correction and its FWData regression coverage.

## 0.7.0

### `pangloss facts` publishes what the parser actually loaded

- **New command.** `pangloss facts <snapshot.json> --out <facts.sqlite> --context <context.json> [--json]`
  writes one immutable SQLite artifact describing the grammar exactly as PanGloss loaded it: project,
  categories, entries, senses and MSAs; templates, slots and allomorphs with the compiler's effective order;
  ad hoc prohibitions and their groups; phonemes, features, natural classes, environments, phonological rules
  and pattern trees; and the source census. Every object carries a typed load decision with a reason, and
  compiler-made objects carry typed synthetic keys rather than invented GUIDs. Each section states whether it
  is complete, partial, unavailable or not requested; an absent table never means an empty grammar. The
  contract is `docs/grammar-facts-format.md` (schema version 7); ADR 0036 explains why facts are derived
  parser evidence and hold no design opinions.
- **Stats can be frozen and joined.** `batch --stats --stats-manifest <path>` freezes one stats run with its
  exact source, compiler and counter identities, and `facts --stats <cache> --stats-manifest <manifest>`
  projects those counters into the facts artifact, bridged to source objects. Counter semantics are version 3,
  so caches made under the old attribution are refused rather than reused. The manifest format is
  `rust/docs/batch-stats-manifest.md`.
- Motif's Parsimony review reads this artifact; PanGloss itself makes no recommendations.

### Grouped ad hoc rules in `.fwdata` projects are enforced

- The `.fwdata` importer dropped every `MoAdhocProhibGr`, so a prohibition placed inside a group never blocked
  a parse. It now reads every concrete morpheme and allomorph prohibition however the rules are grouped, as
  FieldWorks' HermitCrab loader does. Divergence 053 records the fix and why conformance missed it.

### Compound side MSAs are accounted for

- An MSA reached only through a compound rule's side was recorded as represented but never as considered or
  selected, which tripped the import accounting invariant in debug builds (the Amharic sample grammar). It is
  now recorded consistently; parse output is unchanged.

## 0.6.2

### Analysis attempts and inner search have separate limits

- `--step-cap N|unbounded` retains its analysis-attempt unit, including for existing Motif
  callers. New `--work-cap N|unbounded` bounds inner traversal, lookup, alternative expansion
  and synthesis confirmation deterministically. Both limits report `CAP` when exhausted;
  interrupted work never becomes a confirmed analysis. The independent word timeout remains.
- An omitted work cap is 100 times the configured step cap, with saturating arithmetic;
  an unbounded step cap derives an unbounded work cap. An explicit work cap overrides that
  default independently. Thus `--step-cap 200000` permits 20 million work units. The multiplier
  covers the measured 19.7 million maximum among 94 completing Maasai sample words; it does
  not promise completion for every grammar or constant latency. See
  `docs/research/per-word-search-work-cap.md` for the evidence and synthetic bounds.
- `STEPS` and detailed trace `steps` report analysis attempts; `WORK_STEPS` and `workSteps`
  report search work. `batch --stats` records the effective work allowance and refuses caches
  made with another allowance or older search-budget semantics before reusing words.

## 0.6.1

### Invalid environments no longer refuse the whole grammar

- **FieldWorks' fallback.** An environment expression PanGloss can't read (for example `/`, `_#`
  or an unknown natural class) is now a `grammar.environment.invalid` warning, matching FieldWorks'
  HermitCrab loader: a root ignores that restriction and keeps its valid ones, an ordinary affix
  also gets one unrestricted pass, and an infix needs at least one valid position or is skipped.
  Unresolved references and other fatal conversion issues still refuse. FieldWorks' Maasai-Parser
  sample, refused by 0.6.0, compiles.
- **Compile refusals are JSON.** A command whose grammar can't compile writes one stderr line,
  `{"schema_version":1,"status":"compile_error",...}`, carrying each issue's code, kind, object,
  field, text, advice and whether it is fatal, in place of a Rust `Debug` dump. `grammar-health`
  writes its version 4 report even when compilation is refused. The shape is in
  `docs/compile-errors.md`.

### Advice names the FieldWorks tool and field

- Every finding's guidance names the FieldWorks area, tool and field to check, researched against
  FieldWorks' interface (`docs/grammar-advice-research.md`). Advice that cannot name a field
  records why.

## 0.6.0

### Traces carry reasons from the deciding evaluator

- **Trace details v3.** `--trace-details` emits `pangloss.trace-details.v3`, with rejection
  operands captured by the evaluator that made the decision. It adds lexical-family replacement
  identity, lookup completion and candidate counts, template slot paths, partial-parse causes,
  and typed feature, MPR, co-occurrence and environment evidence. Legacy display strings remain.
- **Unavailable causes stay unknown.** The renderer does not replay a gate or infer a cause from
  nearby trace nodes. Step IDs identify nodes within one document; they do not link a node to a
  result analysis or establish a unique prior cause. Empty authored IDs stay unavailable or use
  the identity owner's grammar-local locator. Single-source prefix/suffix environments preserve
  authored GUIDs and text; composite environments remain unavailable. Ordinary traces retain
  their existing fields and can include the new compound-rule analysis attempt event.

### Grammar health owns advice and source subjects

- **Report schema 4.** Every registered finding carries PanGloss-owned explanation and guidance,
  optional CommonMark background, and any verified FieldWorks tool and field destinations. The
  report supplies an explicit locale. The 88-code catalog ports and corrects Motif's warning
  and parser help text.
- **Structured source subjects.** Import and snapshot findings name their owners and fields;
  compiler attachment and expansion failures retain their source owner. Live objects, unresolved
  references and project settings are distinct; unresolved references carry unavailable navigation.
  Missing template slots retain their template and slot field; importer references preserve
  absent or wrong-class phoneme sets and unknown MorphType targets. Specific compiler causes
  survive instead of being replaced by a generic missing-form message.
- **Version-pinned help.** Every code has a generated page at `docs/diagnostics/<code>.md`, linked
  from the reference index and checked against the runtime catalog. Help needs no JSON catalog
  export or separate release asset. An affix outside every template slot can remain partial;
  metathesis is skipped by the snapshot compiler, even after an importer approximation.

### Consumer migration

- **Motif and other readers must support both new schemas.** Explicitly accept
  `pangloss.trace-details.v3` and grammar-health `schema_version: 4`; reject unknown future major
  versions. Read the trace's optional typed evidence and preserve captured identities, labels and
  writing systems. Keep unavailable evidence unknown; do not reconstruct reasons from display
  strings, adjacent nodes or a live project. Lookup counts are materialized root candidates, not
  successful analyses.
- **Display PanGloss's advice.** Read `locale`, `explanation`, `guidance`, `help_body`,
  `fieldworks_places`, and subject `status`, `field` and `source_class`. Replace duplicate consumer
  warning remedies with the producer's text. Distinguish missing references and project settings
  from live objects, and show the supplied unavailable-link reason. Pin help links to the parser
  tag using `https://github.com/sillsdev/PanGloss/blob/<tag>/<help_path>`.

### Build and test

- The Linux managed launcher streams child stdout while returning a scalar process exit code.
  A failing build or test can no longer appear successful because its output was returned as
  exit-code data. Both lanes' output-visibility and failing-exit-code regressions are retained.
- Conformance trace tests load fixtures through runtime discovery instead of compiling
  staging paths into the binary. The fixture-pin guard also scans nested
  unit-test source modules and integration tests.

## 0.5.2

### HC runtime, interfaces and evidence

- Native option APIs use the supplied-lexicon analysis owner for add, override and remove,
  with the requested guessing option. Rich JSON generation retains complete analysis identity,
  validates supplied roots against their revision, and rejects stale or forged requests. Legacy
  numeric generation explicitly rejects supplied-root sentinels; authored-root ABI v3 remains.
- WASM text analysis uses the grammar's orthographic inventory, preserving NFC/NFD spellings,
  supported punctuation, combining marks, whitespace boundaries and exact cache keys.
- Plain and ordinary trace parsing report incomplete searches and return failure after writing
  their results. Complete-result stdout remains compatible; HC step-cap and timeout options
  are exposed without changing default budgets.
- Successful auto-create phonology carries the compiler's substrate evidence through the CLI,
  including warning-free inferred boundaries. Selected grammar constraints are retained.
- Statistics reuse each word only when its owning run has matching effective options and
  counter semantics. Replacement is atomic, per-word counters reset, exports include complete
  status/filter evidence, and persisted build identity belongs to the executable.
- Assessment and oracle readers reject corrupt, ambiguous or incomplete evidence. Native,
  executable, PowerShell and actual JavaScript/WASM seam regressions accompany the fixes;
  HC WASM transport is a required CI job.
- The Machine submodule advances to `18cf242f`, repairing PR 480's template trace callback while
  preserving its failure reason. Existing shared C# divergences and the catalog classification
  backlog remain recorded in the architecture review.

### Scope and known limits

- Optional Foma tooling is disconnected from default builds and requires explicit selection.
  Foma/FST architecture and readiness work remains deferred. HC's internal `pg-fst` is required.
- Rich generation reports completion as `notAssessed`: the synthesis owner does not yet expose
  aggregate stop outcomes. This release does not certify generation completeness or full C# parity.

## 0.5.1

### PanGloss now ships for Windows, Linux and macOS

- **Four release assets.** Each release publishes `pangloss-win-x64.exe`, `pangloss-linux-x64`
  (built on Ubuntu 22.04 for glibc reach), `pangloss-osx-arm64` and `pangloss-osx-x64`, each with a
  `.sha256`. `pangloss.exe` is still published and is byte-identical to `pangloss-win-x64.exe`, so
  existing consumers keep working.
- **Every asset is smoke-checked before publishing.** Each target's binary must report the release
  version from `--version` on its own platform, and the publish job verifies the full asset inventory
  and every checksum before it commits the version stamp or pushes the tag.
- **Build-only dry run.** Dispatching the release workflow with `publish: false` runs the gates and
  all four builds and checks without committing, tagging or publishing.
- **Parsing is unchanged.** No parser, grammar or output change since 0.5.0.

## 0.5.0

### Grammar health: known-bad grammar items are errors

- **New `error` level.** A diagnostic is an error when a restriction is silently dropped, two items
  become indistinguishable, or a whole morpheme is lost. That covers all partial morphemes (a stem
  with no category, an inflectional affix with no slot, an unclassified affix), duplicate segment
  feature bundles, and 23 import codes. `docs/grammar-diagnostics.md` gives the rationale for each
  class and the report format.
- **`pangloss grammar-health` exits non-zero when there is any error.** It still writes the full
  report first. The completion line now counts errors, warnings and info separately.
- **Report schema version 3.** It adds the `error` level; readers of version 2 must be updated.
- **Generated reference.** `docs/grammar-diagnostics-reference.md` lists every code with its level
  and fix. It is generated from the diagnostic metadata, and a `pg-grammar` test regenerates it
  and fails while the checked-in copy is stale.
- **Parsing is unchanged.** Only the reported level changed; what the grammar loader keeps or drops
  still follows HermitCrab's loader.

### Reduplication pruning no longer costs grammars without copies

- v0.4.0 built a map of repeated parts for every affix allomorph match, even when nothing repeats.
  An allocation-free scan now runs first, and the map is built only when a part actually repeats.
  Against v0.4.0, Aweti takes about 0.63x the time on the words both complete; Mbugwe and Amharic
  are unchanged. Analyses are identical (`retired divergence 049 (docs/divergences/README.md#retired-entries)`). The
  4-12% slowdown first reported for v0.4.0 on Sena, Amharic and Mbugwe was mostly machine-load
  noise.

### Conformance pin follows the rebased Machine branch

- The `machine` submodule moves from 34215889 to f412c252, the head of `integrate-conformance-framework`
  after it was rebased on 2026-09-26. The old pin is no longer on that branch. The fixture words
  and ground truth are unchanged; the new commit updates coverage ledgers and edge-case metadata.

## 0.4.0

### Reduplication is analyzed without chasing copies that cannot match

- **Disagreeing copies are pruned by default.** When a rule copies part of the stem more than once
  (full or partial reduplication), analysis used to try every way of splitting the word into copies
  and let synthesis discard the ones whose copies differ. It now drops a split whose copies cannot
  unify segment by segment, before any further search. On grammars built around full-stem
  reduplication this is most of the analysis work; grammars without such rules are unaffected.
- **Results are unchanged.** A copy containing an optional segment (an undone deletion), or one the
  rule itself modifies, is always kept, so only splits synthesis would reject are removed. The
  whole conformance suite and the C# port tests pass with pruning on and off. It mirrors
  sillsdev/machine#519; `Morpher::with_prune_disagreeing_copies(false)` restores the old search.
- **New conformance cases.** The `machine` submodule advances to 34215889, adding reduplication x
  phonology words (a copy changed by later voicing or deletion, and a fixed-vowel reduplicant). The
  FST backends' `tuned-surface-probed` route misses one of them (`hasaasa`, a copy altered by
  deletion); the scoreboard and faithfulness ratchets record it as a known proposer gap.

### Grammar health v2

- **Diagnostics with levels.** Report items are `diagnostics`, each `warning` (change something in
  FieldWorks) or `info` (the parser left something out; nothing to fix). `level` replaces
  `severity` and `audience`.
- **FieldWorks names and links for every diagnostic.** Natural classes show their FieldWorks name,
  and every subject links back to the FieldWorks tool that owns it. `pangloss` reports the v2
  format, and imports carry structured diagnostics.

### Traces and stats

- **Single-word trace details as JSON.** `pangloss parse <grammar> <word> --trace
  --trace-format=json --trace-details` writes one `pangloss.trace-details.v1` document with the
  compact trace, parse result, analyses, completion and cap state, step count, and counters grouped
  by parser category, including search `elapsedNs` and category `selfElapsedNs`. It is opt-in and
  single-word; ordinary parse and trace output are unchanged. (Prepared as 0.3.3, which was never
  published.)
- **Stats cover more of the work.** Overlay time splits into search, gate and materialize;
  phonological synthesis, metathesis and root lookups are timed; stats batches parse each word once.

### Build and test

- Integration tests are consolidated into far fewer binaries, builds size themselves to the machine,
  and tests link with rust-lld, so a full test run compiles much less.

## 0.3.2

Documentation only: no engine, API or behaviour change. Cut so that a consumer pinning to a release
tag can link to these documents, which is the point of them existing.

### docs/formats/, written for outside readers

- **New directory, new audience.** `docs/research/`, `docs/history/` and `docs/divergences/` are
  written for the people porting HermitCrab. `docs/formats/` is written for someone who has never
  seen this project -- a linguist, or a chat model reading a Motif Handoff -- and says so in its own
  README.
- **`grammar-format.md` and `hc-mechanics.md` move here from Motif.** A format's explanation lived
  in a different repository from the code producing it, so the two were free to drift. They are not
  new documents; they are the same ones, now next to what writes them.
- **`trace-format.md` is new.** `parse --trace` has never had a reader-facing description. It
  catalogues all 21 trace-node types and all 23 failure reasons in plain language, with a worked
  example captured from a real run rather than reconstructed from the renderer. It also states the
  two things a caller most needs and cannot otherwise learn: a traced parse runs unmerged and so
  explores more than an ordinary one, and `parse --trace` uses the parser's finite default step cap,
  reporting whether it fired in the detailed JSON envelope.
- **A stale count, corrected in passing.** `pg-rules/src/trace.rs`'s own module comment says the port
  carries 19 trace types. The enum has 21, and `FailureReason` has 23. The new document uses the
  enum, not the comment.

## 0.3.1

One change, measured: the analysis memoization layer is gone. It stopped paying for itself when the
port of upstream #494 + #493 removed the redundant work it existed to cache, and on a step-capped
pathological grammar it had become a net cost.

### Analysis memoization removed

- **The `pg-memo` crate is deleted**, along with the scope threaded through `pg-rules`/`pg-parse`
  (the `analyze_stratum` entry points lose the `_scoped` infix with the parameter),
  `Morpher::with_memo`, `--memo=on|off`, the `HC_MEMO_*` knobs, `AnalysisPolicy::memo`,
  `Word::replay_onto`, and the memo columns of `HC_WORD_STATS`.
- **The evidence, not an assertion.** Bisected on the memo's own value (`t_memo_off / t_memo_on`,
  paired and interleaved in one binary, 300 Sena words, uncapped): 1.471x before the #494/#493 port,
  1.001x after. A step probe over the same boundary: the memo avoided 772,784 steps before and
  65,542 after, a 91.5% reduction in the work gap a cache exists to close. On Aweti (44 words,
  200k step cap) the memo was a net cost -- 21,262 ms / 362.7 MB peak with it against
  9,683 ms / 43.4 MB without, each step about 3x dearer work-for-work.
- **The cost, which is not zero.** The memo saved steps, so under a step cap it is what let some
  words finish at all: 8 of the 44 Aweti words completed only with it on. They now hit the cap and
  return a partial result, and no flag brings them back.
- **`AnalysisStateKey` and `MorphHistoryKey` survive** in `pg-rules/src/analysis_state_key.rs`:
  `AnalyzerConfig::merge_equivalent` (C# `Morpher.MergeEquivalentAnalyses`) keys its fold on them,
  which is semantics rather than caching. No longer crossing a crate boundary, `status` and `state`
  are typed as `MorphStatus` and `FinalTemplateState` instead of opaque `u8`s.
- **Three gates were deleted rather than adjusted** -- `pg-rules/tests/memo_gate.rs`,
  `pg-parse/tests/memo_parity_gate.rs` and `pg-foma/tests/memo_corpus_gate.rs` existed only to
  compare memo-on against memo-off, and with one execution strategy left they can assert nothing but
  a tautology. The three `csharp_port_morpher.rs` cases that had been re-pointed at a memo A/B now
  compare two independent `Morpher`s over one grammar, which is what the C# `MorpherTests`
  originals assert. `rust/tools/memo-measure.ps1` is deleted for the same reason: its only job was
  driving a flag that no longer exists.
- **Ledger and upstream.** New divergence entry
  [045](docs/divergences/045-memoization-removed.md) supersedes 031 and 032 and moots 023 and 025;
  024 survives, since `state_key` saturation now serves the merge fold alone. Proposed upstream as
  [sillsdev/machine#509](https://github.com/sillsdev/machine/issues/509); no correctness bug is
  claimed against C#. The five measurement write-ups are preserved under `docs/research/`.

## 0.3.0

The release theme is the FieldWorks project as the input that matters: what PanGloss compiles from
an `.fwdata` file must be the grammar FieldWorks itself would build, every loss on the way must be
named, and every remaining difference from the C# oracle must be pinned by a fixture FieldWorks
could have produced.

### FieldWorks conversion, lossless and measured

- **`.fwbackup` is accepted wherever `.fwdata` is**, with its LDML exemplar sets read for the
  alphabet; plain `.fwdata` imports read sibling `WritingSystemStore/*.ldml`, and an unreadable store
  is distinguished from a missing one.
- **Conversion provenance is recorded end to end.** A `SelectionRecorder` shared by the fwdata
  extractor and the grammar compiler records every owner selection, reference resolution and
  rejection as a typed inventory; finalizers revoke the atoms they compact away; every reject is
  preceded by a select. The conversion-loss delta is derived from that inventory and gated.
- **Typed lossless-conversion policies.** `compile_project_with` takes a `SemanticLossPolicy`;
  the default refuses semantic loss during conversion and names the construct, `MeasureOnly` keeps
  every issue non-fatal so real projects can be measured. Duplicate and missing GUIDs are censused
  and refused as typed issues; dangling template-slot and compound references are fatal when active.
- **A featureless character substrate is completed from authored usage** (affix literal text,
  environment tokens, phoneme codes), so XAmple-shaped projects with no phonological features
  segment the way FieldWorks does. Position-remap mismaps are refused as a class rather than
  re-inferred. Real Sena 3 and Amharic compiles are gated differentially before and after.
- `ActiveParser` and the XAmple cap block are carried on the snapshot and exposed as
  `AnalysisCaps` on the grammar (`None` for XML-loaded grammars); parser parameters report which
  caps parsed.
- **Circumfixes are built the way `HCLoader` builds them** (divergence 039): one allomorph per
  prefix-half x suffix-half x environment combination, each half's stem-side context embedded in the
  stem pattern and only the outer contexts kept as an environment. The previous environment-union
  encoding parsed fewer words than FieldWorks for the real Aweti entry shape.

### The XAmple oracle

- **`XampleProjector`**, a FieldWorks 9 helper that projects a conformance fixture back into a real
  FieldWorks project, runs the HC and XAmple engines against it, and captures deterministic,
  mode-scoped, self-checking results. It refuses before creating a project when the input is not
  fully consumed, and exits 5 naming the failing step.
- **Phonology-mutation manifests** drive LibLCM phoneme counterfactuals through the real XAmple
  engine; a witness-drift probe compares reference wiring, not literal content.
- **The XAmple migration differential gate** compares PanGloss against XAmple on stable GUIDs,
  counting duplicates, canonicalizing hvos instead of blinding them, and splitting the
  compared / XAMPLE-only / HC-only headline by phase. It refuses to run silently: an absent witness
  is an explicit opt-out, never a skip.

### Oracle alignment

- **The divergence catalogue** (`docs/divergences/`, 44 entries) records every known C#/Rust
  difference with kind, status, both sites, the pinning fixture and the upstream issue; a gate keeps
  ids unique and indexed. Every open HC-Rust correctness entry has a `sillsdev/machine` issue
  (#504, #505, #506, #510). The `oracle-alignment` skill states the evidence discipline.
- **Ported from upstream**: the analysis syntactic-feature fold is `PriorityUnion` with state-keyed
  merging (Machine #493/#494), with an exact-inverse variant kept behind the ledger; zero-width
  morpheme identity is pinned as already correct.
- **Fixed in HC-Rust**: iterative epenthesis now walks C#'s one-node cursor, with inserted nodes
  eligible and the 256-node runaway cap (014); natural-class membership is decided by table kind;
  feature-only class membership and synthesis stratum match hc.dll; `Word::alternatives` is shared
  rather than deep-cloned and `apply_mrules`/`apply_templates` stream instead of concatenating.
- **Every fixture states whether FieldWorks could produce it.** Seven staged grammars were rewritten
  into the shape `HCLoader` emits (unordered strata, template slots, inflection-class groups,
  exclude-only co-occurrence, the `IsCircumfix` cross-product) and re-verified against the oracle;
  the five that remain engine-only carry a permanent verdict with the `HCLoader.cs` citation.
  Upstream gained oracle-verified fixtures for per-piece environment checking, simultaneous versus
  iterative application, and iterative epenthesis, each proven to fail with its fix reverted.
- **Fixtures are pinned by name, never by place.** The retired v1 layout is gone; `require_fixture`
  fails loudly instead of skipping when a named fixture is absent, and a gate refuses the three
  shapes of location pinning (`docs/design/fixture-pins.md`).
- The founding-oracle wrapper runs over the filter-pass fixtures too; six staged grammars were made
  loadable by hc.dll; the known-divergence list is empty apart from one rules-attribution artifact.

### Engine and CLI

- **Final-template pruning** with a policy threaded through `Morpher`, dense prune counters, and
  deterministic prune rows; partial grammars are rejected at production admission.
- **A finite default step cap** (`--step-cap`, 50,000,000) replaces the `usize::MAX` sentinel; a
  capped word is typed `CAP` in batch output, never `ok`, and a stats report refuses to span two caps.
- **Grammar health checks** ported from HermitCrab as a `grammar-health` command.
- One `COMMANDS` table drives dispatch and `--describe`; every command consults its own spec for
  unknown flags.
- Analysis memoization gained a per-table byte budget and retained-word bound, measured and tuned;
  its removal is in progress on a branch and is not part of this release.

### Backends

- `pg-health`, a wasm32-safe crate holding the compiler report vocabulary; `pg-wasm` and `pg-pack`
  depend on it instead of `pg-foma`.
- One `Backend` trait with three adapters replaces the dispatch matches; `BackendSelection` owns a
  single fail-closed admission decision; 28 research workbench modules are gated behind
  `test-support` and 31 examples collapsed into `examples/lab`.
- Partial-FST readiness is enforced across every backend and partial recall is measured rather than
  assumed; the templated route compiles pattern roots in token space and proposes every order of a
  small unordered rule set; plan-composed emits realizational allomorphs like any affix rule.
- The backend scoreboard runs over every fixture in both roots and lists each non-exact cell by name.

### Tooling

- `CLAUDE.md` rewritten as instructions with the mechanism moved to `docs/design/`; three gates keep
  the agent docs honest (paths resolve, skills never instruct bare Cargo, catalogue indexed).
- Managed builds: `gc` reaps orphaned scanners and governors and reclaims target dirs by effect, a
  backgrounded build is refused, the managed wait is bounded on tree liveness, and the tree is
  rustfmt-clean so builds stop reflowing it.
- `comment-hygiene.ps1` enforces the one-line implementation-comment cap and checked references;
  `parse_compare.py` gives a `CAP` status its own bucket.

## 0.2.0

The release theme is honesty made mechanical: the capability envelope, the C# founding oracle, and
the measurement gates that keep both from drifting.

### Backends and capability

- **The capability envelope is authoritative before any compile.** Every backend consults
  `refuse_unless_admitted` and refuses with typed `CapabilityDiagnostic`s naming the predicate,
  construct, and witness — never a free-text failure after the fact.
- **All five reference grammars now have an accepted backend** (previously Aweti and Mbugwe had
  none, and Sena's PlanComposed was refused). The unlocking fixes:
  - `REP_VARIANT_CAP` (a count cap that silently discarded root spellings) replaced by an advisory
    breadth threshold plus a byte budget, reported through `VariantLimit` — representability,
    readiness, and containment each answered separately. A complete enumeration is emitted in full
    however large; only an unbounded `*` shape or the byte budget can drop a spelling, and each is
    reported.
  - **Circumfix cross-product loading**: a FieldWorks circumfix entry (prefix-typed x suffix-typed
    halves) now builds one allomorph per pairing, with both halves' environments and positions
    unioned per C#'s own `HCLoader` behavior. Per-side conditioning works via per-run environment
    anchoring (W3.3). Open, documented: N-way cross-products sharing a literal half still
    over-generate versus C#'s disjunctive-allomorph re-check.
- Backend scoreboard (61+ fixtures x 3 backends) extracted from an example into
  `pg_foma::scoreboard` with typed per-cell outcomes, gated by a both-direction ratchet: a worsened
  count is a regression, an improved one fails until the constant is deliberately updated.
- Every capability predicate owes a negative witness (a fixture whose refusal cites it);
  the unwitnessed backlog is ratcheted and cannot grow.

### The C# founding oracle

- **The oracle hierarchy is now stated and enforced**: C# `hc.dll` is the founding oracle;
  HC-Rust (`pg_parse::Morpher`) is a port under test and never a source of truth. Every staged
  conformance fixture declares `# oracle-provenance:`; the rust-only backlog is ratcheted.
- `rust/tools/oracle-conformance.ps1` runs the C# self-check over both fixture roots with a
  commit-matched executable and a reasoned known-divergence baseline. Both this and the existing
  HC-Rust gate pinning the same committed `words.yaml` means HC-Rust and C# agree on the exact
  analysis set — over- and under-generation both caught.
- Found by that gate: six staged grammars the founding oracle rejects as schema-invalid (their
  correctness had never been knowable), and nine `filter-passes` fixtures the C# harness cannot
  discover — all named in the baseline rather than silently green.

### Conformance suite

- Submodule pin moved to `f42d9591` (`integrate-conformance-framework`), a squashed suite on
  mainline v3.9.3 — resolving the pin/tip schema incompatibility and the rebased-away pin.
- Conformance runs must claim their scope (`-Scope local|all`); fixture discovery panics on an
  unclaimed scope rather than guessing.

### Tooling

- `rust/tools/release.ps1`: gated release entry point (clean tree, zero hygiene violations,
  rustdoc, full suite, oracle differential) that stamps, tags, and builds — and never pushes.
- Comment-hygiene reaches zero violations and the release gate holds it there.
- `pg.ps1`: `-Mode check`/`quick`/`run`/`conformance-test`, memory-proportional spawn gates,
  kernel-enforced job objects, and the build-slot mutex fleet (see CLAUDE.md).

## 0.1.0

Initial tagged state: the `hc-*` to `pg-*` rename (`728ffd33`), the frozen HermitCrab model,
the foma-backed propose-and-confirm engine, and the four reference grammars.
