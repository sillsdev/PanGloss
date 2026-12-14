# 141: PanGloss undoes a one-segment deletion as "any number of copies"; hc.dll puts back at most one per place and pass

Kind: behavioural (finds readings hc.dll misses; never loses a correct reading; the metathesis `PRE+R0` and `PRE+R2` readings that a shared star gave are dropped; machine#679's generation-truth ruling keeps them as intended, so dropping them is a gap PanGloss#1102 closes, not a correction).
Status: temporary: remove when the sillsdev/machine change that gives `Annotation.Iterative` to deletion unapplication lands and the oracle pin moves past it. Then delete this entry; the flag stays. Owner decision 2026-12-05 (no setting; the existing `--remove-redundant-deletion-unapplications=false` returns hc.dll's behaviour). Machine change: sillsdev/machine#670 (stacked on #655). PanGloss follows it exactly, so both engines give the same readings.
Reference-defect rows: `edge-cases/convergent-deletion-optional-reduplication`, `edge-cases/deletion-cells-affix`, `edge-cases/deletion-cells-cascade`, `edge-cases/deletion-cells-compound-three-roots`, `edge-cases/deletion-cells-infix-compound`, `edge-cases/lexical-lookup-sibling-allomorphs`, `edge-cases/metathesis-context-and-middle-restored-optional` (sillsdev/machine#670, #679). Each row is a temporary divergence from hc.dll; delete a case from this line when its row closes.

For a reader who wants the rule and the examples without the code, see [../deletion-unapplication.md](../deletion-unapplication.md).

## Decision

To undo a deletion rule whose target is a single segment, `ana_narrow_deletion` re-inserts the segment as a Kleene-star node (`Iterative` and `Optional`) at every place where the rule could have applied, once, in one pass. A star next to the same star is the same star, so a gap that already holds one gains nothing. Phonological rules, root lookup, the overlay, the FST traversal and the acceptance prefilter (`may_accept`) consume a star any number of times, including at the end of the word; a morphological rule (affix, realizational affix, compounding analysis) matches a star at most once, as it matches any optional segment, so a root and an affix cannot both take deleted copies at one place (sillsdev/machine#670; repeating the star there made Aweti 100x slower in C# and Mbugwe about 13% slower here); the lexicon decides how many copies are real and the existing re-generation check keeps only candidates that give the word back. `DelReapps` is not consulted for these rules: a one-segment deletion gets one pass, because nothing is left for a second pass to add.

The pruning of machine#655 (`redundant_deletion_gap`, divergence 140) runs for every one-segment deletion subrule, not only for one-subrule rules, because a star next to a star is still a star, so the skipped place can no longer lose a reading.

hc.dll puts back "zero or one" copy per place and pass. A word that needs two or three copies in one place is found only when another rule happened to leave a placeholder there (the accident of divergence 140), so the answer depended on unrelated rules and on `DelReapps`.

## What PanGloss now gives that hc.dll does not

Every row below is also a row the grammar generates (forward synthesis of the root gives the word), re-checked by the parser's own confirmation. hc.dll's answers are in the suite's `words.yaml`.

| Case | Word | hc.dll | PanGloss |
|---|---|---|---|
| suite `deletion-cells-affix` (DelReapps 1 and 0) | `tuki` | TUKI, TUIIKI, TUIIIKI (DelReapps 1); TUKI (DelReapps 0) | all four roots TUKI, TUIIKI, TUIIIKI, TUIIIIKI at every DelReapps |
| suite `lexical-lookup-sibling-allomorphs` | `bu` | no parse | BU (its allomorph `buii` generates `bu`) |
| local probe, `delT` without `delP` | `ip` | no parse | RIPTT |

These are recorded in `rust/tools/oracle-conformance-known-divergences.json` (`pangloss_expectations`) and `rust/tools/known-conformance-divergences.txt`. The readings hc.dll finds only by accident are kept: kana R6, t R313, RIPTT for `i`, and RKBB and RKBBB (all pinned below). The metathesis readings `PRE+R0` and `PRE+R2` that a star shared between prefix and root would give for `asa` and `+asa` are not given today: the prefix and the root would share one star, which machine#670 removes in both engines. The suite's intended answers for `asa` and `+asa` still include them (machine#679 generation truth), so those two rows wait for PanGloss#1102.

## Not covered

- Deletion rules whose target is two or more segments (for example `ae -> 0`): they still put back one copy per place per pass, `DelReapps` still decides, and the pruning does not run for them. They need a star over a group, a new matcher feature in both engines.
- An affix of two or more deleted copies (suffix `tt`, every `t` deleting, read from `ka`) and a restored copy that creates a new deletion site (`aitiki` read from `atki` under simultaneous `i -> 0 / _ C i`): PanGloss and hc.dll both miss them today; pinned by `an_affix_of_two_deleted_copies_is_not_read_from_the_stem_alone` and `restored_copies_do_not_create_new_deletion_sites`, open with sillsdev/machine#670 review findings F2 and F1.
- Narrowing rules (for example `ie -> i`): the lost segment is still put back as zero or one per pass and `DelReapps` applies.

## C# site

`NarrowAnalysisRewriteRuleSpec.Unapply` (sets `Annotation.Iterative` on the re-inserted node, as Maxwell's `useKleeneStar` branch does), `AnalysisRewriteRule` constructor (`ReapplyType.Deletion` and `Subrules.Count == 1`), `TraversalMethodBase.Advance` (re-adds an iterative annotation after an arc, including the last annotation, when `MatcherSettings.RepeatIterativeAnnotations` is true; false for affix, realizational-affix and compounding analysis; `!optional` guard).

## Rust site

`pg-rules/src/rewrite.rs` (`star_deletion`, `del_reapps`, `same_star`, `ana_narrow_deletion`; `MutNode::iterative`), `pg-shape` flags (`ITERATIVE`), `pg-fst/src/traverse.rs` (`Segment::iterative`, the re-add with C#'s `!optional` guard, a trailing star repeating, `may_accept` following a star to a fixpoint), `pg-rules/src/morph.rs` (`segs_of` builds a plain optional segment, so morphological rules match a star once), `pg-parse/src/root_trie.rs` and `overlay.rs` (a star consumed again from each node it reached, in `search`, the prefix walks and `eligible_prefix_ends`). The flag `--remove-redundant-deletion-unapplications=false` turns the star and the pruning off together.

## Regression coverage

- `pg-parse/tests/deletion_unapplication_pruning.rs`: `ti`/`taai` probes at DelReapps 0, 1 and 2 on and off; the `delT` pair with and without `delP` (`ip`, `i`); suite `deletion-cells-affix` (all four `tuki` roots at every DelReapps; hc.dll counts off); suite `lexical-lookup-sibling-allomorphs` (`bu`).
- `pg-conformance-fixtures/src/tests.rs`: `kana` (R6, R7), `t` (R313), `deletion-dead-trigger-stack` (RK, RKB, RKBB, RKBBB), each also replayed against hc.dll's rows with the star off.
- `pg-parse/tests/metathesis_match_order.rs` `a_context_node_and_a_middle_node_may_both_match_restored_optional_nodes`: `asa` and `+asa` lose `PRE+R0` today (the counterpart of C# `DeletionStar_RootAndAffixDoNotShareStar`; red when morphological rules repeat a star); the loss is the gap tracked by PanGloss#1102, not the intended answer; the other `skipped-*` grammars.
- `pg-parse/tests/csharp_port_rewrite.rs`: the C# `DeletionRules` ports run with the star off (hc.dll's answers); `deletion_star_reaches_the_repeated_deletion_without_reapplications` is the default.
- `pg-parse/src/root_trie/tests.rs`: the prefix walk equals `search` on random queries with stars.
- The conformance gate (`conformance_fixtures_gate`) replays the whole suite; the words it still differs on are the `pangloss_expectations` above: the settings runs (`#variant=del-reapps-*`) of the four deletion families have no reference-defect row of their own and are graded on hc.dll's answer, so their words are listed there against PanGloss#1036.

## Rule edits and the deletion cells

The nightly phon-rule edit differential (`pg-cascade-gates` `cascade_phon_edit_differential`) grades an edit to one rewrite rule by equal hc.dll parses of every word the rule's query does not mark. On the pinned `edge-cases/deletion-cells-affix` it finds six misses, all for the cell-`sta13` word `θζ`: `delD_sta12` reordered, and `prHiatusI_rea14` narrowed or widened (`DropLeft`, `DropBoth`), each read in both directions. The grammar before gives `θζ` {PAD, PA}; after the edit hc.dll gives {PAD, PATT, PA}. The rule's query answers `no` for `θζ` both times, which is right, because its letters belong to another cell. The reference's reading set for a word depends on the placeholders that other deletion rules leave (the fixture README, "Interaction"; sillsdev/machine#679, #670; PanGloss#1036, #1102), so hc.dll's parse equality is not a sound oracle for these words.

The sweep therefore lists exactly these six misses (`KNOWN_MISSES` in `cascade_phon_edit_differential.rs`) and fails on any other miss and on a listed miss that stops happening. Delete the entries when the pinned hc.dll gives `θζ` the same readings whatever other cells' deletion rules do. The other three `deletion-cells-*` fixtures of the pinned suite show no miss.
