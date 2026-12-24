# HC-Rust / hc.dll permanent differences

This folder lists only the places where `pg-parse`/`pg-rules`/`pg-featstruct`/`pg-grammar` (the Rust
port, "HC-Rust") differs from the founding oracle, `SIL.Machine.Morphology.HermitCrab`'s C#
implementation (`hc.dll`), and is **planned to stay different**. Each entry is an intentional,
long-standing difference.

- Upcoming fixes, speedups and unproven equivalences are GitHub issues in
  [sillsdev/PanGloss](https://github.com/sillsdev/PanGloss/issues), not entries here.
- Retired entries (fixed, optimized, moot, or moved to an issue) live in git history; see
  [Retired entries](#retired-entries).
- Per the repo rule, HC-Rust must never produce a different parse than C# without that difference
  being documented here (and, if Rust believes its behaviour is an improvement, reported in a Machine
  issue). A new difference that is meant to stay gets an entry; one that is work-in-progress gets an issue.

## The oracle rule and reference defects

`hc.dll` stays the oracle, with one exception (owner decision 2026-12-02, #725): on a **confirmed
reference-defect row** PanGloss gives the answer a fixed Machine will give, and never reproduces the
defect. A row is confirmed when a `sillsdev/machine` issue names the defect and the conformance
suite's `status.yaml` carries a `reference-defect` row for the word. Every such difference is a
**temporary** entry here (status "remove when machine#N lands and the oracle pin moves"), its fixture
pins the intended answer, and the harness grades those words against the intended answer instead of
`hc.dll`'s row. Entries 132, 137, 138, 139, 141, 142, 144 and 146 are of this kind.

## What counts as an entry

One entry per distinct mechanism-level difference between the two engines that is planned to stay,
traceable to a specific C# file/method and a specific Rust file/function.

## Kinds

- **`behavioural`**: the two implementations can produce different parses for some input.
- **`efficiency`**: same observable parses, different work or memory.
- **`representational`**: same behaviour, different data model or API shape.
- **`unported`**: a C# feature/branch Rust does not implement; the entry says what happens if reached.
- **`diagnostic`**: a Rust-only report or tool behaviour with no parse difference.

## File naming

One file per entry: `docs/divergences/NNN-short-slug.md`, `NNN` a zero-padded three-digit number
assigned in discovery order. Numbers are never reused or renumbered; retired numbers stay listed in the
table below, so the gaps in this folder are expected.

## Finding the entry for a file

- **From a C# file or Rust module:** grep this folder's `## C# site` / `## Rust site` lines, or use
  `by-module.md`.
- **From the status table below:** every entry is listed with both sites, kind, status and pinning
  fixture in one row.

## Partial-feature grammars (policy)

PanGloss deliberately covers three kinds of grammar and everything between them: **featureless (XAmple-style)** grammars whose phonemes are bare spellings, **full HermitCrab feature grammars**, and **partial-feature grammars** in which only some phonemes carry some features. A phoneme gains features one at a time, and every stage must parse without a complete feature set (owner decision 2026-11-05; `docs/adr/0009-partial-feature-grammars.md`).

hc.dll was built for the fully featured end. Where its behaviour on a featureless or partial grammar comes from a *missing* feature (a built-in spelling that survives only on featureless segments, a subsumption test that fails when a segment lacks a value), PanGloss keeps the generous behaviour a grammar with the feature would show, and records it here as a true divergence. Entries: 128, 129. The policy covers rewrite rules and morphological rules (entries 128, 129) only; allomorph environments match by hc.dll subsumption and fail a segment that lacks a pinned feature (#629) or whose values the pin does not all contain (#634). Rules for adding one: the difference must come from the missing feature; it needs a staged fixture whose `words.yaml` records PanGloss's answers (`# oracle-provenance: forward-synthesis`) and an `oracle-conformance-known-divergences.json` entry pinning hc.dll's mismatch; and the FST must not under-propose relative to the parser. Other differences stay parity bugs.

## Status table

| id | title | kind | status | C# site | Rust site | pinning fixture/test |
|---|---|---|---|---|---|---|
| 020 | [Bounded `Quantifier` spanning a whole LHS/RHS: silently inert, not refused](020-bounded-quantifier-whole-pattern-unsupported.md) | unported | permanent (wont-fix) | rule-spec constructors (cast every LHS/RHS child to a non-quantifier type; throws on load) | `pg-rules/src/rewrite.rs::width_matches` and callers | none |
| 024 | [Analysis memo key saturates unapplication counts; C# does not](024-memo-key-count-saturation.md) | representational | permanent | `AnalysisStateKey.cs:14-34` | `pg-rules/src/stratum.rs::state_key` (reader is now the merge fold) | `pg-rules/tests/unapplied_rule_counts_reader_gate.rs` |
| 026 | [Syntactic-domain feature structures are provably variable-free; phonological variables live in a separate mechanism](026-featstruct-variable-domain-split.md) | representational | permanent | `FeatureValue`/`SimpleFeatureValue` (shared variable machinery for both domains) | `pg-featstruct/src/{tree,ops}.rs` vs `pg-rules/src/rewrite.rs` (`bind_or_check`) | none — argued sound by construction in `ops.rs`'s module doc |
| 027 | [Guesser matcher bypasses the FST engine, and is bug-compatible with C#'s single-owning-entry fabrication](027-guesser-bypasses-fst.md) | representational | permanent | `Morpher.MatchNodesWithPattern`/`Morpher.LexicalGuess` (Morpher.cs:522-625) | `pg-parse/src/guess.rs` | `pg-parse/src/guess.rs` unit tests (ported from `MorpherTests.TestMatchNodesWithPattern`) |
| 028 | [Confirmation-free accuracy screen: an unmeasured-until-now soundness hazard](028-confirmation-free-accuracy-hazard.md) | efficiency | permanent | (no C# equivalent — Rust-only evaluation harness) | `pg_foma::recipe_accuracy`, `pg_foma::parity::IdentityDivergence` | `parity_divergence_census.rs`; `candidate_only_identities` measured 0 on current fixtures |
| 045 | [Analysis memoization removed from HC-Rust](045-memoization-removed.md) | behavioural under a budget | permanent (removed-in-rust) | `AnalysisScope / AnalysisStateKey` | `pg-memo` deleted; `pg-rules/src/analysis_state_key.rs` keeps the merge key | `-Mode test` + `-Mode conformance-test -Scope all`; `docs/research/memo-sena-bisect.md` and four companion measurement docs |
| 049 | [Copy-agreement pruning of reduplication matches](049-copy-agreement-prune.md) | efficiency | permanent while the empty-copy rule differs from C# (`machine#634`; PR `machine#645` merged on `master`, awaits `fpc` `reference.commit` / oracle pin refresh `sillsdev/fieldworks-parser-conformance#224`) | `AnalysisMorphologicalTransform.HasDisagreeingCopies`, `TryGetSegmentCopies`, `CanAlign` | `pg-rules/src/morph.rs::copy_agreement_refuses_match`, `copies_can_align` | `pg-parse/tests/copy_alignment_optional.rs`; `pg-parse/tests/copy_agreement_featureless.rs`; `conformance/edge-cases/nullable-copy-partition-{ltr,rtl}`; `conformance-staging/edge-cases/nullable-copy-partition-alpha-{ltr,rtl}` |
| 052 | [One per-word work cap covers analysis, inner search and confirmation](052-shared-search-work-cap.md) | behavioural | permanent | `TraversalMethodBase`, `Word.ExpandAlternatives`, `Morpher` | `pg-fst::work`, `WordBudget`, `Morpher` | synthetic FST/stratum/trie/alternative and parse gates; measured on five local grammars |
| 059 | [Construct variants FieldWorks cannot author stay refused by the fast path](059-fieldworks-unauthorable-variants.md) | unported (fast path only) | permanent refusal; LT-22826, LT-22827 | `HCLoader.cs` (`LoadMetathesisRule`, affix-process loading); `AnalysisMetathesisRuleSpec.cs` | `pg-foma/src/capability/variants.rs::permanent_refusal_reason` | `pg-foma-backend/tests/conformance_coverage_gate.rs`; staged `realizational-reduplication-no-proposal-route` |
| 070 | [Feature-defined classes in allomorph environments bind, where XAMPLE loses them](070-xample-feature-class-environment.md) | behavioural (XAMPLE) | permanent; FieldWorks export defect LT-22825 | FieldWorks XAMPLE export (`FxtM3ParserToXAmpleADCtl.xsl`, `NatClassStringToHvo`); no C# difference | `pg-grammar/src/compile/environment.rs::load_environment_pattern` | staged `underdefined/06-feature-class`, `11-distinct-feature-class` |
| 076 | [Underdefined natural-class membership decision](076-underdefined-natural-class-membership-decision.md) | behavioural | permanent; upstream discussion open in sillsdev/machine#537 | constrained-class subsumption / analysis-side unification | `pg-grammar-model/src/membership.rs`, `segment.rs`; rule bridges and Foma owner calls | constrained/list membership, unconstrained wildcard, `chained-output-feature-override-loss:zudi`; separate-lane witnesses 07 and 12 |
| 077 | [Missing natural classes drop the whole environment and produce Info](077-missing-natural-class-environment-info.md) | diagnostic | permanent; no parse divergence | FieldWorks environment export / `HCLoader.InvalidEnvironment` | `pg-grammar/src/compile/mod.rs::Ctx::environment_resolution`; `pg-snapshot` diagnostic metadata | staged `underdefined/05-missing-class`; named whole-drop, repaired-control and Info regression |
| 078 | [XAMPLE minimum: authored phonology outranks XAMPLE](078-xample-minimum-authored-phonology.md) | behavioural | permanent under ADR 0008 | XAMPLE ignores authored phonology; FieldWorks/HC discard unreadable literal environments | fwdata compiler and authored phonology; `pg-cli/tests/underdefined_stored_keys_gate.rs` | seven exact minimum exceptions; twelve profile-v2 structured-identity/status tables |
| 086 | [Grammar health reports stored analyses lost to authored phonology](086-stored-analyses-lost-to-authored-phonology.md) | diagnostic | permanent; no new parse divergence | XAMPLE ignores authored phonology; ADR 0008 requires reporting stored analyses that no longer parse | `pg-fwdata` stored-analysis extraction; `pg-cli/src/stored_analysis_health.rs`; `pg-parse` traced synthesis | staged 08 and 12 cases; control, unattributed, and synthesis-cap regressions; revert checks and final gates in lane report |
| 089 | [Grammar health finishes when a stored-analysis comparison cannot](089-grammar-health-bounded-stored-analysis-comparison.md) | diagnostic | permanent; no parse divergence | none — grammar health is a Rust CLI facility | `pg-cli/src/stored_analysis_health.rs::check_with_options`, `compare_words_in_order`, `compare_word`; `pg-cli/src/grammar_health.rs` | `grammar_health_reports_a_capped_wordform_and_compares_the_rest`; `stored_analysis_comparison_stops_at_its_work_budget_identically_at_every_thread_count`; `stored_analysis_comparison_reports_every_capped_wordform_at_every_thread_count`; `grammar_health_stored_analyses_flag_selects_the_comparison` |
| 097 | [FieldWorks `<HC><MaxAlternatives>` is a documented PanGloss parity exception](097-hc-max-alternatives.md) | behavioural | permanent (accepted-divergence) | FieldWorks `HCParser.cs` (`LoadParser`, `ProcessParseException`); `Morpher.cs` (`Synthesize*`), `AnalysisStratumRule.cs`, rule cascades | `pg-fwdata/src/parser_params.rs` (setting omitted); `pg-parse/src/morpher.rs` (separate resource caps and incomplete outcomes) | `pg-conformance-fixtures` unsupported-setting and incomplete-result tests; no positive-value parity fixture by design |
| 120 | [A named `<Strata>` move keeps the item in its new stratum](120-named-strata-move-keeps-the-item.md) | behavioural | permanent (accepted-divergence) | FieldWorks `HCLoader.cs` (`MoveMatchingItems`); machine `Stratum.cs` | `pg-grammar/src/compile/strata.rs` (`create`) | `custom_strata_move_a_named_entry_and_fold_the_predefined_names`, `named_strata_move_rule` |
| 121 | [`DoNotUseForParsing` is ignored, as in FieldWorks](121-do-not-use-for-parsing-ignored.md) | decision record | permanent; no parse divergence | FieldWorks `HCParser.cs`/`HCLoader.cs`/XAmple never read the flag (only `LiftExporter.cs`, `LiftMerger.cs`) | `pg-fwdata/src/extract/lexicon.rs` (flag not read) | `pg-parse/tests/adhoc_fieldworks_witnesses.rs`; `conformance-staging/edge-cases/do-not-use-for-parsing-flag-ignored` |
| 124 | [A reduplication form token with no usable `^` index skips the allomorph in PanGloss, and crashes or dangles in C#](124-reduplication-form-token-without-index.md) | behavioural (loader only) | permanent | `HCLoader.cs` (`LoadReduplicationPatterns`, `LoadReduplicationOutputActions`) | `pg-grammar/src/compile/reduplication.rs` | `pg-grammar/src/compile/tests.rs::form_token_without_an_index_is_skipped_with_a_warning` |
| 125 | [PanGloss applies the stored `maxApps` of an exocentric compound rule; HCLoader ignores it](125-exocentric-compound-max-applications-honoured.md) | behavioural (loader only) | permanent (accepted-divergence) | `HCLoader.cs` (`LoadExoCompoundingRule`; endocentric lookup at 1943-1945); machine `XmlLanguageLoader.cs` honours it | `pg-grammar/src/compile/compounding.rs` | source reading only |
| 126 | [A pattern member that cannot be converted refuses the allomorph or rule in PanGloss; HCLoader drops the member](126-malformed-pattern-members-refuse-the-allomorph-or-rule.md) | behavioural (loader only; malformed input) | permanent (accepted-divergence) | `HCLoader.cs` (`LoadPatternNode`, `LoadRewriteRule`) | `pg-grammar/src/compile/affixes.rs`, `rules.rs` | source reading only |
| 128 | [Undoing a featureless `ModifyFromInput` recovers every root, where hc.dll restricts the spelling](128-featureless-modify-from-input-keeps-every-root.md) | behavioural (partial-feature grammars) | permanent; owner decision 2026-11-05 | `AnalysisMorphologicalTransform.cs:34` (`AddCapturedPartNodes`); `HermitCrabExtensions.cs:29` (`AntiFeatureStruct` copies the built-in `StrRep`); upstream sillsdev/machine#686 | `pg-rules/src/morph.rs` (`generate_shape`) | `pg-parse/tests/featureless_modify_from_input.rs`; staged `featureless-modify-from-input` |
| 129 | [A segment with no value for a feature satisfies a `[feature:-]` pin in synthesis](129-unspecified-feature-satisfies-minus-pin.md) | behavioural (partial-feature grammars) | permanent; owner decision 2026-11-05 | `SynthesisRewriteRule` (`MatchingMethod.Subsumption`); `FeatureStruct.SubsumesImpl` | `pg-rules/src/rewrite.rs` (`pattern_defaults_ok`, synthesis target and environment matching) | `pg-rules/tests/rewrite_gate.rs`; staged `unspecified-feature-minus-environment`, `unspecified-feature-minus-target`; suite `edge-cases/simultaneous-partial-segment-focus` |
| 130 | [An affix match enumerates one tiling per run of identical optional nodes, where hc.dll enumerates them all](130-optional-run-canonical-tilings.md) | efficiency | permanent | `TraversalMethodBase.Advance`; `Fst.Transduce` (all matches) | `pg-fst/src/traverse.rs::interchangeable_runs`; `pg-rules/src/morph/optional_runs.rs` | `pg-parse/tests/optional_run_tilings.rs`; `pg-fst/tests/canonical_tilings.rs`; `pg-fst/tests/feasibility_prune.rs`; `pg-rules/src/morph/optional_runs.rs` (unit tests) |
| 132 | [hc.dll pairs a metathesis switch with an optional segment a deletion restored; PanGloss keeps both pairings](132-metathesis-analysis-pairs-a-switch-with-a-restored-segment.md) | behavioural (C# defect, machine#649, the mechanism of machine#520) | temporary: remove when machine#649 lands and the oracle pin moves; suite copy in fieldworks-parser-conformance#50 | `TraversalMethodBase.Advance`; `AnalysisMetathesisRuleSpec.ApplyRhs` | `pg-rules/src/metathesis.rs` (`analyze_with_pattern`) | `conformance/edge-cases/metathesis-deletion-restores-segment-between-switches`, `conformance/edge-cases/metathesis-skipped-optional-both-pairings`, and `conformance/edge-cases/metathesis-swap-then-gap` (`+sp +spa sp spa spaa +spaa`, plus cell `pos` folded from retired `pos-scoped-deletion-blocks-metathesis` in `fpc` PR `#186`, hc.dll rows `expect_fail`) (known oracle mismatches); `pg-parse/tests/metathesis_match_order.rs` |
| 133 | [After a swap moves a segment out of its morph, hc.dll rebuilds overlapping morph annotations; PanGloss keeps shape order](133-metathesis-overlapping-morph-annotations.md) | behavioural (C# defect) | permanent until hc.dll changes; machine#650 | `SynthesisMetathesisRuleSpec.ApplyRhs` (`newMorphAnn`); `AnnotationList.FindDepthFirst`; `AllomorphEnvironment.IsMatch`, `Matcher.GetStartAnnotation`, `AnnotationList.Find` (swapped affix's right environment) | `pg-rules/src/metathesis.rs` (`synthesize_with_permutation`); `pg-rules/src/word.rs` (`reorder_morphs`) | review probes v12-056, v12-100, v12-333, d54-058; #380 probe PRE-RA-req-none (32 of 168 grammars; `pg-parse/tests/metathesis_prefix_right_env.rs`); no fixture |
| 134 | [hc.dll reports a family-blocked derivation and the relative's own lookup as two analyses; PanGloss reports one](134-blocked-seed-duplicates-the-lookup.md) | behavioural (multiplicity) | permanent until Machine seed equality changes | `Word.CheckBlocking`; `Morpher.SynthesizeSequential` (`Word.ValueEquals`) | `pg-rules` `WordKey` dedup (`morpher.rs` `dedup_key`) | `conformance-staging/edge-cases/family-blocked-generation` (`aat`) |
| 135 | [PanGloss applies the stored per-affix `maxApps`; FieldWorks HCLoader reads it only in an unmerged draft](135-affix-max-applications-honoured.md) | behavioural (loader only) | temporary: remove when FieldWorks PR #1263 (LT-22699) merges | `HCLoader.cs` (no read of `HC/AffixRules`); machine `AffixProcessRule.cs` (`MaxApplicationCount`), `XmlLanguageLoader.cs:868-870` | `pg-fwdata/src/parser_params.rs`; `pg-grammar/src/compile/affixes.rs` | `pg-grammar/tests/affix_max_applications.rs`; suite `edge-cases/affix-multiple-application` (`fieldworks_producible: true`, pinned to FW #1263 @ `0ead571c`) |
| 136 | [A duplicate phoneme or boundary representation is skipped with a warning; hc.dll throws](136-duplicate-representation-warn-and-skip.md) | behavioural (loader only) | temporary: remove when oracle pin refreshes past merged `sillsdev/machine#665` (`sillsdev/fieldworks-parser-conformance#224`) | machine `CharacterDefinitionTable.cs:60-66` | `pg-grammar/src/compile/chardef.rs` (`build_raw`) | `pg-grammar/src/compile/tests.rs::duplicate_phoneme_and_boundary_representations_load_with_a_warning_and_the_first_wins` |
| 137 | [Right to left, hc.dll hands a skipped boundary to the wrong switch group (between the switches, after the context before them, or after the middle context node) and moves it across the swap; PanGloss keeps it in place](137-rtl-metathesis-synthesis-boundary-between-switches.md) | behavioural (C# defect, machine#649) | temporary: remove when machine#649 lands and the oracle pin moves | `TraversalMethodBase.Advance` (lines 282-291); `SynthesisMetathesisRuleSpec.ApplyRhs`/`MoveNodesAfter` (112-113) | `pg-rules/src/metathesis.rs` (`switch_groups`) | suite `edge-cases/metathesis-deletion-restores-segment-between-switches` (fieldworks-parser-conformance#109, #113); `pg-parse/tests/metathesis_match_order.rs` and `conformance_fixtures_gate.rs` tests |
| 138 | [hc.dll tests a root's or circumfix's allomorph environments at each piece; PanGloss tests them over the whole span, in both directions](138-infix-split-root-allomorph-environment-whole-root.md) | behavioural (C# defect, machine#630; PanGloss #1141, PR #1314) | temporary: remove when machine#630 lands and the oracle pin moves | `Allomorph.IsWordValid` (`Allomorph.cs` 105-140) | `pg-rules/src/validity.rs` (`application_span`) | suite `edge-cases/infix-split-root-allomorph-environment` (incl. cell `circumfix`), `-word-boundary-environment`, `-compound`, `discontinuous-morph-environment`; `conformance_fixtures_gate.rs`; `infix_split_application_gate.rs` |
| 140 | [PanGloss drops the readings that need an accidental second deletion unapplication; Machine merged #655 on master, oracle pin awaits refresh](140-redundant-deletion-unapplications.md) | behavioural (speedup that removes quirk readings) | temporary: remove when oracle pin refreshes past merged `sillsdev/machine#655` (`sillsdev/fieldworks-parser-conformance#224`) | `RewriteRuleSpec.MatchSubrule`, `RedundantMatch`; `AnalysisRewriteRule` | `pg-rules/src/rewrite.rs` (`redundant_deletion_gap`, `ana_narrow_deletion`) | `pg-parse/tests/deletion_unapplication_pruning.rs`; `pg-conformance-fixtures` `deletion-prune-optional-sites`, `deletion-later-insert-between` |
| 141 | [PanGloss undoes a one-segment deletion as "any number of copies" (plus joint simultaneous unapplication, #1135 / PR #1378); hc.dll puts back at most one per place and pass](141-deletion-star.md) | behavioural (finds readings hc.dll misses; `machine#670`, `#679`, `#701`) | temporary: remove when the Machine change giving deletion unapplication `Annotation.Iterative` (`machine#670`) and joint simultaneous unapplication (`machine#701`) land and the oracle pin moves | `NarrowAnalysisRewriteRuleSpec.Unapply`, `AnalysisRewriteRule` (`44-118`), `TraversalMethodBase.Advance` | `pg-rules/src/rewrite.rs` (`star_deletion`, `del_reapps`, `same_star`), `pg-rules/src/rewrite/joint_deletion.rs`, `pg-fst/src/traverse.rs`, `pg-parse/src/root_trie.rs`, `overlay.rs` | `pg-parse/tests/deletion_unapplication_pruning.rs`; `pg-conformance-fixtures` `kana`, `t`, `deletion-dead-trigger-stack`; suite `edge-cases/convergent-deletion-optional-reduplication` (`xsub`) |
| 142 | [hc.dll checks a compound non-head root's stem name against the whole word's features; PanGloss checks it against the features of the member the root sits in](142-compound-nonhead-stem-name.md) | behavioural (C# defect, machine#663) | temporary: remove when machine#663 lands and the oracle pin moves | `RootAllomorph.CheckAllomorphConstraints` (`RootAllomorph.cs`) | `pg-rules/src/validity.rs` (`stem_name_scope`) | suite `edge-cases/compound-nonhead-stem-name`; `compound_nonhead_stem_name.rs`; `compound_member_features.rs` |
| 143 | [A compound rule can let its non-head carry affixes (FieldWorks LT-22721 options); hc.dll takes only a bare root](143-compound-non-head-before-compounding.md) | behavioural (opt-in extension, finds readings hc.dll cannot) | permanent unless Machine adds the option | `AnalysisCompoundingRule.Apply` (`AnalysisCompoundingRule.cs:61-66`), `SynthesisCompoundingRule.Apply` | `pg-grammar/src/compile/compounding.rs`, `pg-grammar/src/load.rs`; engine `pg-rules/src/morph/affixed_non_head.rs`, `pg-rules/src/morph/analysis_compound.rs`, `pg-rules/src/stratum/synthesis_slots.rs`; `pg-foma/src/cascade_intersect/refusal.rs` | `pg-grammar` `load::tests`; `pg-snapshot` `morphology::tests`; `pg-parse` `compound_affixed_nonhead_gate` |
| 144 | [Four suite reference-defect cases where the reference gives a wrong or missing answer](144-reference-defects-awaiting-machine-fixes.md) | behavioural (C# defects) | temporary: `#500`, `#691`/`#692`, `#687`, `#727` open | `FeatureSynthesisRewriteSubruleSpec.cs` (`:30-34`), `HCLoader.cs` (featureless letters), compounding with metathesis (`machine#500`) | `pg-conformance-fixtures/tests/conformance_fixtures_gate.rs` (`PENDING_REFERENCE_DEFECT_ROWS`), `pg-rules` synthesis rewrite | suite `edge-cases/compound-metathesis-root-drop`, `edge-cases/simultaneous-rule-deleted-node-shift`, `edge-cases/underspecified-phoneme-cells-featureless`, `edge-cases/simultaneous-subrule-genuine-overlap`; `zero_width_root_morph.rs` |
| 145 | [generate keeps compounding rules apart that join the same shapes with different output parts of speech or member forms](145-generate-words-compound-output-pos.md) | behavioural (generate only) | temporary: remove when `sillsdev/machine#700` lands and the oracle pin moves (`PanGloss #1142`, `PR #1336`) | `Morpher.GenerateWords`; `Word.MorphologicalRuleApplied`, `ValueEquals` | `pg-rules/src/stratum/synthesis_slots.rs` (`guided_synth`), `pg-rules/src/word.rs` (`WordKey`, `non_heads_mut`) | `pg-parse/tests/compound_member_features.rs`; suite `edge-cases/fieldworks-compound-rules` (`ParseWord` guard only) |
| 146 | [analysis unapplies a swap rule at every matching place](146-swap-unapplied-at-every-place.md) | behavioural (C# defect) | temporary: `#649`, `#740` open | `AnalysisMetathesisRule.Apply`, `IterativePhonologicalPatternRule.Apply` | `pg-rules/src/metathesis.rs` (`analyze_with_pattern`) | `pg-parse/tests/metathesis_every_place.rs` |
| 147 | [PanGloss undoes the subrules of a rewrite rule in rounds](147-subrule-rounds.md) | behavioural (finds readings hc.dll misses; `machine#701`) | temporary: remove when the Machine change for `machine#701` lands and the oracle pin moves | `AnalysisRewriteRule.Apply` | `pg-rules/src/rewrite/analysis.rs` (`unapply_subrules`) | `pg-parse/tests/subrule_rounds.rs` |
| 148 | [generate from an analysis also puts affixes on outermost first and keeps the words that parse back](148-generate-from-analysis-affix-order.md) | behavioural (generate only) | temporary: compare again when `sillsdev/machine#736` lands (`PanGloss #1692`, `PR #1710`) | `Morpher.GenerateWords`, `PermuteRules` | `pg-parse/src/morpher/generate.rs` (`walk_analysis`, `settle_orders`) | `pg-parse/tests/csharp_port_generation.rs`; `pg-service/tests/analysis_round_trip.rs` |
| 149 | [A compounding rule searches its own and earlier strata for non-head roots](149-compound-non-head-earlier-stratum.md) | behavioural (finds readings hc.dll misses; `machine#738`) | temporary: remove when the Machine change for `machine#738` lands and the oracle pin moves | `AnalysisCompoundingRule.Apply` | `pg-rules/src/morph/analysis_non_head.rs`, `analysis_compound.rs`, `affixed_non_head.rs`, `pg-parse/src/morpher/non_head_lookup.rs`, `pg-parse/src/overlay.rs`, `pg-foma/src/cascade_intersect/lex.rs` | `pg-parse/tests/compound_stratum.rs`; `pg-foma` `non_head_sets` |

## Retired entries

These entries were removed from this folder. Their latest pre-retirement files are intact at commit
`995cb27a` (for example `git ls-tree 995cb27a docs/divergences/` then
`git show 995cb27a:docs/divergences/<file>`). Entries that
went to an issue are open work, not permanent differences. Evidence under `evidence/` and `history/` is kept.

| id | title | went to |
|---|---|---|
| 001 | Analysis syntactic-FS fold: Add vs PriorityUnion | Superseded by Exact fold (149f88df); residual is 002; git history |
| 002 | Analysis syntactic-FS fold: exact inverse of synthesis | #26 |
| 003 | Compounding homophone-disjunction collapse | Fixed in Rust (or not a bug); git history |
| 004 | `Word::current_non_head()` index vs last-element | Fixed in Rust (or not a bug); git history |
| 005 | Prefix-commutes-with-compounding misdiagnosis | Not a bug; git history |
| 006 | Discontinuous-morph environment anchoring (W3.3) | Fixed in Rust (or not a bug); git history |
| 007 | `ModifyFromInput` char-def staleness | Fixed in Rust (or not a bug); git history |
| 008 | Morph-attribution drop on input-morph subsumption | Fixed in Rust (or not a bug); git history |
| 009 | Analysis-side `char_def` staleness in rewrite rules | Fixed in Rust (or not a bug); git history |
| 010 | Root lookup needs unification, not char-def identity, on feature-bearing tables | Fixed in Rust (or not a bug); git history |
| 011 | Missing word-initial epenthesis synthesis site | Fixed in Rust (or not a bug); git history |
| 012 | RTL analysis direction inversion for multi-node targets | Fixed in Rust (or not a bug); git history |
| 013 | Boundary node counted as a spurious epenthesis site | Fixed in Rust (or not a bug); git history |
| 014 | Iterative epenthesis cascading | Fixed in Rust (or not a bug); git history |
| 015 | Deletion-composition loses candidates behind an interposed Optional | Fixed in Rust (or not a bug); git history |
| 016 | `RewriteMode::Simultaneous` real semantics | Fixed in Rust (or not a bug); git history |
| 017 | RTL + bounded quantifier: shallow-reverse mirror risk | Code fixed; status text under #36 |
| 018 | Realizational-FS diff: failed unify nulls the FS in C#, kept in Rust | #29 |
| 019 | Root-allomorph trie previously mis-indexed pattern allomorphs | Fixed in Rust (or not a bug); git history |
| 021 | Guesser FFI symbols could return an unmarked guessed analysis | Fixed in Rust (or not a bug); git history |
| 022 | `Morpher.MaxStemCount`: hardcoded then made configurable | Fixed in Rust (or not a bug); git history |
| 023 | `AnalysisStateKey` representation: interned ids vs live references | Moot after memoization removal (045); git history |
| 025 | Two in-flight re-entrancy guards where C# has one | Moot after memoization removal (045); git history |
| 029 | Declared morpheme tags can vanish from the compiled lexc alphabet at depth | #30 |
| 030 | Disjunctive-allomorph / free-fluctuation re-check (W3.2), formerly deferred | Fixed in Rust (or not a bug); git history |
| 031 | Analysis cascade memoization | Moot after memoization removal (045); git history |
| 032 | Template-battery memoization | Moot after memoization removal (045); git history |
| 033 | Final-template analysis pruning | #27 |
| 034 | Stratum analysis-state merging | #26 |
| 035 | Template/slot feature collisions and widening | #26 |
| 036 | Zero-width morpheme identity preservation | Machine #500/#556 attribution port from PR #9; suite fixtures and `truncate_morphotactic_identity.rs`; see [conformance suite](../design/conformance-suite.md) |
| 037 | Oracle annotation ordering instability | #64 (machine#506); corrected Machine #500/#556 semantics ported from PR #9, with complete occurrence/application-order regressions; see [conformance suite](../design/conformance-suite.md) |
| 038 | Edge-segment prefilter | Optimized in Rust; git history; Machine PR #574 |
| 039 | fwdata circumfix conditioning encoding | Fixed in Rust (or not a bug); git history |
| 040 | FST rewrite/metathesis compilation was blind to cross-table shared representations | Fixed in Rust (or not a bug); git history |
| 041 | Oracle-side (`pg-rules`) phonological/metathesis/allomorph resolution defaulted to table 0 | Fixed in Rust (or not a bug); git history |
| 042 | Metathesis relocation left a stale origin-table char-def identity at the surface-match gate | Fixed in Rust (or not a bug); git history |
| 043 | Synthesis-direction stratum reassignment diverged from hc.dll's surface rendering | Reverted in Rust to match hc.dll; git history |
| 044 | RTL rewrite-rule FST construction refused `Segments`-shaped patterns entirely | Fixed in Rust (or not a bug); git history |
| 048 | `batch --stats` parsed each HC word twice | Optimized in Rust; git history |
| 050 | A part-of-speech-scoped deletion blocks metathesis analysis of other words | Fixed in Rust; still open upstream (machine#520); #28 |
| 051 | Invalid snapshot environments refused the whole grammar | #35 |
| 053 | Grouped ad hoc prohibitions were omitted from `.fwdata` imports | Fixed in Rust (or not a bug); git history |
| 054 | `.fwdata` word-boundary identity was inferred from a missing marker record | Fixed in Rust (or not a bug); git history |
| 058 | Repeated environment alpha variables lose agreement in HC-Rust | Fixed in Rust on main (7638a6e5) |
| 065 | A nullable environment is rejected at the word edge | Fixed in Rust on main (7638a6e5) |
| 066 | Repeated alpha environments require optional FST proposals | Lower-level proposal work fixed; whole-backend admission superseded by 116 |
| 067 | Ambiguous disagreement requires confirmed membership proposals | Lower-level proposal work fixed; whole-backend admission superseded by 116 |
| 068 | Permanent refusal reasons for unauthorable rewrite variants | #31 |
| 069 | Analysis binds an alpha feature overwritten by the replacement | Fixed in Rust on main (7638a6e5) |
| 071 | Literal rewrite unapplication needs StrRep identity | Accepted upstream (machine#538); git history |
| 072 | Provisional letter units | #32 |
| 073 | Provisional letters excluded from classes with conditions | #32 |
| 074 | Featureless phonemes excluded from classes requiring values | #32 |
| 075 | Provisional definitions always apply | #32 |
| 079 | Partial explicit classes in ambiguous-disagreement proposals | Fixed in Rust on main (7638a6e5) |
| 081 | Inflectional process allomorphs require their classes | Fixed in Rust (or not a bug); git history |
| 082 | Inflectional circumfixes require the prefix half's classes | Fixed in Rust (or not a bug); git history |
| 083 | Narrowing unapplication loses an RHS match across an interposed Optional | Accepted upstream (machine#540); stale text under #36 |
| 087 | Narrowing unapplication unions the LHS into the matched RHS nodes | #33 |
| 088 | Grammar health compared stored analyses serially and import repeated provenance work | Optimized in Rust; git history |
| 090 | Morphological and allomorph-environment matching lost segment identity on wide featureless tables | Fixed in Rust (or not a bug); git history |
| 091 | Featured grammars lost segment identity in allomorph and rewrite environments | Fixed in Rust (or not a bug); git history |
| 092 | Compounding analysis trace nodes: `CompoundingRuleAnalysis` with the subrule index where C# master emits `MorphologicalRuleAnalysis` | #34 |
| 093 | `Morpher.DeletionReapplications` was never read: deletion unapplication always ran one pass | Fixed in Rust (or not a bug); git history |
| 094 | FieldWorks `<HC><MaxRoots>` was never read: every project compounded at most two stems | Fixed in Rust (or not a bug); git history |
| 095 | The untraced affix-template battery runs a slot batch once for every template that shares it | Optimized in Rust; git history |
| 096 | FieldWorks `<HC><MergeAnalyses>` was never read: analyses were always merged | Fixed in Rust (or not a bug); git history |
| 098 | FieldWorks `<HC><GuessRoots>` was never read; PanGloss guessed only on `--guess` | Fixed in Rust (or not a bug); git history |
| 099 | FieldWorks `<HC><MergeMSAs>` was never read: equal MSAs loaded as separate morphemes | Fixed in Rust (or not a bug); git history |
| 100 | A malformed HCLoader boolean is a warning in PanGloss but loads no parser in FieldWorks | #35 |
| 101 | FieldWorks `<HC><MakePartialsFinal>` was never read: final templates were enforced only by a CLI flag | Fixed in Rust (or not a bug); git history |
| 102 | Clitic rules and blocking strata (Machine #529) were unported | Fixed in Rust (or not a bug); git history |
| 103 | A re-inserted segment-class node had no identity on a featureless grammar | Fixed in Rust (or not a bug); git history |
| 104 | Expansion unapplication loses an RHS match across an interposed Optional | Fixed on main; git history |
| 105 | Lexical-lookup alternatives are replayed against stem-name and MPR gates before synthesis | Optimized in Rust; git history |
| 109 | Required-slot look-ahead | Optimized in Rust; git history |
| 110 | Shared template walk dead mask for required-slot look-ahead | Optimized in Rust; git history |
| 111 | Ordered required-slot look-ahead | Optimized in Rust; git history |
| 112 | Unbounded-run purity for required-slot look-ahead | Optimized in Rust; git history |
| 113 | Analysis-selected affix allomorphs guide synthesis | Optimized in Rust; git history |
| 114 | Realizational rule synthesis application cap | Fixed in Rust; git history |
| 115 | Alpha-variable environment matching loses alternatives | Fixed in Rust in PR #13; git history |
| 116 | FST alpha-variable environment support | Planned: broken until the alpha variable FST fix; tracked in [#80](https://github.com/sillsdev/PanGloss/issues/80); git history |
| 117 | Ad hoc allomorph prohibitions covered only the last MSA copy of a multi-MSA stem | Fixed in Rust (PR #101, issue #99). Source: the Rust port's fwdata compile step (`pg-grammar/src/compile/lexicon.rs` kept one allomorph id per GUID; `compile/mod.rs` `strata_assign_co_occurrence` attached the rule to it). C# verdict: `hc.dll` and `HCLoader.LoadAllomorphCoOccurrenceRules` (`Src/LexText/ParserCore/HCLoader.cs:2212-2238`, `Permute` 2240-2258, FieldWorks commit `620cd9903f46941ee85947615dba15c8888c8e7a`) keep every copy and emit one Exclude rule per copy and per combination; an `hc.dll` replay of the equivalent XML (rule on the last copy only parses, on every copy no parse) confirms C# is correct and HC-Rust was wrong. Case `pg-parse/tests/adhoc_allomorph_copies.rs`; git history |
| 118 | Ad hoc allomorph prohibitions covered only the first copy of an affix allomorph: one MSA, one environment pass or one circumfix pairing | Fixed in Rust in PR [#102](https://github.com/sillsdev/PanGloss/pull/102) (Rust port, fwdata compile step; the compiler indexed one copy per allomorph guid): every affix copy is indexed, one per MSA rule and per environment pass (`HCLoader.cs:1167-1178`), and every circumfix pairing is indexed under the circumfix lexeme form, never a half (`HCLoader.cs:1100-1122`); refusal and lineage handle several copies; C# verdict: `HCLoader.LoadAllomorphCoOccurrenceRules` (`HCLoader.cs:2212-2238`, FieldWorks `620cd9903f46`) attaches a rule to every registered copy, `hc.dll` (machine `aab4c598`) replay of the two-MSA affix case matches, a prohibition naming a circumfix half emits no rule and only warns, as HCLoader does (the `adhoc-prohibition-affix-environment-copies` case, with a half-only `ga` control, parses on `hc.dll`); environment-pass parity is by source reading only; cases `pg-parse/tests/adhoc_affix_copies.rs`; git history |
| 119 | Ad hoc morpheme prohibitions reached only the main entry, not the variant entries that borrow its MSA | Fixed in Rust in PR [#102](https://github.com/sillsdev/PanGloss/pull/102) (Rust port, fwdata compile step; `msa_guid_index` was keyed by `xml_key`, which a variant stem makes `{variant}#{msa}`): morphemes are indexed under their source MSA and every copy gets a rule per cross-product choice; C# verdict: `HCLoader.AddEntry` (`HCLoader.cs:730`) registers variants under the main MSA and `LoadMorphemeCoOccurrenceRules` (`HCLoader.cs:2262`, FieldWorks `620cd9903f46`) attaches to every copy, `hc.dll` (machine `aab4c598`) replay of the variant case matches; case `pg-parse/tests/adhoc_morpheme_variant_copies.rs`; git history |
| 122 | Metathesis between featureless phonemes: hc.dll finds `akta` (1 analysis), PanGloss found none | Fixed in Rust in [#162](https://github.com/sillsdev/PanGloss/issues/162) (Rust port: the metathesis matcher ignored segment spelling on a featureless grammar, so its natural classes matched every segment); C# verdict: `hc.dll` (machine `4d9b454d`) replay of `conformance-staging/edge-cases/metathesis-featureless-phonemes`; git history |
| 123 | Metathesis rule with a middle context: hc.dll finds neither `tika` nor `kita`, PanGloss finds `kita` | Fixed in C# by [machine#619](https://github.com/sillsdev/machine/issues/619) (fix `293f6f8d`, sillsdev/machine#620), included in the oracle pin at fpc `790536a1`; see 127 below; git history |
| 127 | hc.dll drops the middle context of a metathesis rule in analysis; PanGloss keeps it | Fixed in C# by [machine#619](https://github.com/sillsdev/machine/issues/619) (fix `293f6f8d`, sillsdev/machine#620); the conformance pin bump to fpc `790536a1` (#1017) moved the reference to the intended answer, so `edge-cases/metathesis-middle-context` and `-emptied-edges` are ordinary parity; `pg-rules/tests/metathesis_gate.rs::metathesis_middle_context_node_round_trips` stays; git history |
| 131 | Lexical lookup proposes only the matched root allomorph | Fixed in C# by [machine#627](https://github.com/sillsdev/machine/pull/627), included in oracle pin `1ddef2bd`; `edge-cases/lexical-lookup-sibling-allomorphs` and `pg-parse/tests/lexical_lookup_matched_allomorph.rs` cover the behavior. The former pin `4d9b454d` parsed `bu` as `BU|bu`; the new pin and PanGloss reject it. |
| 139 | hc.dll excludes from a group of inflection classes only a word carrying every excluded class; PanGloss excludes a word carrying any one | Fixed in C# by [machine#668](https://github.com/sillsdev/machine/issues/668) (sillsdev/machine#669); the conformance pin bump to fpc `c07a4ed` brought the fixed reference, and `edge-cases/excluded-classes-any-of` is now plain rows. |

Issue numbers are in [sillsdev/PanGloss](https://github.com/sillsdev/PanGloss/issues); the `#NN` entries
above refer to work tracked there.

## Evidence and upstream reporting

For each active shared concern, record a Machine issue link, any fix PR or posted PR comment,
Rust implementation status, exact fixture location, and what was actually run at which commits.
An issue is not a fix PR; a posted comment is not a patch; a unit test is not a conformance grammar.
A green test with the fix disabled is not evidence that the fix is necessary. A grammar mutation
proves fixture sensitivity, not an engine fix-removed regression. Compare complete identity
multisets and statuses; skips, caps, missing rows and timeouts are not alignment passes.
Rust-only implementation bugs need not become Machine issues. Shared semantic concerns and
C# oracle dependencies do; classify hypotheses and coverage gaps without presenting them as bugs.

Audit: PanGloss `0006b938` (including Exact `149f88df`); Machine conformance base `8bad1934`;
Machine #493 merged at `52d069f8`. Live PR states checked 2026-09-15; 049 and 050 added 2026-09-25 against PanGloss `6ca152d0` (v0.4.0) and Machine conformance `34215889` (pin moved to `f412c252` on 2026-09-26, after #480 was rebased). Historical notes below
`history/` are dated evidence, not substitutes for checking the current head.
