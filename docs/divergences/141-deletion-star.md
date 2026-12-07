# 141: PanGloss undoes a one-segment deletion as "any number of copies"; hc.dll puts back at most one per place and pass

Kind: behavioural (finds readings hc.dll misses; never loses a correct reading; the metathesis `PRE+R0` and `PRE+R2` readings that a shared star gave are dropped, and they were wrong).
Status: temporary: remove when the sillsdev/machine change that gives `Annotation.Iterative` to deletion unapplication lands and the oracle pin moves past it. Then delete this entry; the flag stays. Owner decision 2026-12-05 (no setting; the existing `--remove-redundant-deletion-unapplications=false` returns hc.dll's behaviour). Machine change: sillsdev/machine#670 (stacked on #655). PanGloss follows it exactly, so both engines give the same readings.

For a reader who wants the rule and the examples without the code, see [../deletion-unapplication.md](../deletion-unapplication.md).

## Decision

To undo a deletion rule whose target is a single segment, `ana_narrow_deletion` re-inserts the segment as a Kleene-star node (`Iterative` and `Optional`) at every place where the rule could have applied, once, in one pass. A star next to the same star is the same star, so a gap that already holds one gains nothing. Phonological rules, root lookup, the overlay, the FST traversal and the acceptance prefilter (`may_accept`) consume a star any number of times, including at the end of the word; a morphological rule (affix, realizational affix, compounding analysis) matches a star at most once, as it matches any optional segment, so a root and an affix cannot both take deleted copies at one place (sillsdev/machine#670; repeating the star there made Aweti 100x slower in C# and Mbugwe about 13% slower here); the lexicon decides how many copies are real and the existing re-generation check keeps only candidates that give the word back. `DelReapps` is not consulted for these rules: a one-segment deletion gets one pass, because nothing is left for a second pass to add.

The pruning of machine#655 (`redundant_deletion_gap`, divergence 140) runs for every one-segment deletion subrule, not only for one-subrule rules, because a star next to a star is still a star, so the skipped place can no longer lose a reading.

hc.dll puts back "zero or one" copy per place and pass. A word that needs two or three copies in one place is found only when another rule happened to leave a placeholder there (the accident of divergence 140), so the answer depended on unrelated rules and on `DelReapps`.

## What PanGloss now gives that hc.dll does not

Every row below is also a row the grammar generates (forward synthesis of the root gives the word), re-checked by the parser's own confirmation. hc.dll's answers are in the suite's `words.yaml`.

| Case | Word | hc.dll | PanGloss |
|---|---|---|---|
| suite `deletion-reapplications` (DelReapps 1 and 0) | `tuki` | TUKI, TUIIKI, TUIIIKI (DelReapps 1); TUKI (DelReapps 0) | all four roots TUKI, TUIIKI, TUIIIKI, TUIIIIKI at every DelReapps |
| suite `lexical-lookup-sibling-allomorphs` | `bu` | no parse | BU (its allomorph `buii` generates `bu`) |
| local probe, `delT` without `delP` | `ip` | no parse | RIPTT |

These are recorded in `rust/tools/oracle-conformance-known-divergences.json` (`pangloss_expectations`) and `rust/tools/known-conformance-divergences.txt`. The readings hc.dll finds only by accident are kept: kana R6, t R313, RIPTT for `i`, and RKBB and RKBBB (all pinned below). The metathesis readings `PRE+R0` and `PRE+R2` that a star shared between prefix and root would give for `asa` and `+asa` are not given: the prefix and the root would share one star (a wrong reading, removed in both engines by machine#670).

## Not covered

- Deletion rules whose target is two or more segments (for example `ae -> 0`): they still put back one copy per place per pass, `DelReapps` still decides, and the pruning does not run for them. They need a star over a group, a new matcher feature in both engines.
- An affix of two or more deleted copies (suffix `tt`, every `t` deleting, read from `ka`) and a restored copy that creates a new deletion site (`aitiki` read from `atki` under simultaneous `i -> 0 / _ C i`): PanGloss and hc.dll both miss them today; pinned by `an_affix_of_two_deleted_copies_is_not_read_from_the_stem_alone` and `restored_copies_do_not_create_new_deletion_sites`, open with sillsdev/machine#670 review findings F2 and F1.
- Narrowing rules (for example `ie -> i`): the lost segment is still put back as zero or one per pass and `DelReapps` applies.

## C# site

`NarrowAnalysisRewriteRuleSpec.Unapply` (sets `Annotation.Iterative` on the re-inserted node, as Maxwell's `useKleeneStar` branch does), `AnalysisRewriteRule` constructor (`ReapplyType.Deletion` and `Subrules.Count == 1`), `TraversalMethodBase.Advance` (re-adds an iterative annotation after an arc, including the last annotation, when `MatcherSettings.RepeatIterativeAnnotations` is true; false for affix, realizational-affix and compounding analysis; `!optional` guard).

## Rust site

`pg-rules/src/rewrite.rs` (`star_deletion`, `del_reapps`, `same_star`, `ana_narrow_deletion`; `MutNode::iterative`), `pg-shape` flags (`ITERATIVE`), `pg-fst/src/traverse.rs` (`Segment::iterative`, the re-add with C#'s `!optional` guard, a trailing star repeating, `may_accept` following a star to a fixpoint), `pg-rules/src/morph.rs` (`segs_of` builds a plain optional segment, so morphological rules match a star once), `pg-parse/src/root_trie.rs` and `overlay.rs` (a star consumed again from each node it reached, in `search`, the prefix walks and `eligible_prefix_ends`). The flag `--remove-redundant-deletion-unapplications=false` turns the star and the pruning off together.

## Regression coverage

- `pg-parse/tests/deletion_unapplication_pruning.rs`: `ti`/`taai` probes at DelReapps 0, 1 and 2 on and off; the `delT` pair with and without `delP` (`ip`, `i`); suite `deletion-reapplications` (all four `tuki` roots at every DelReapps; hc.dll counts off); suite `lexical-lookup-sibling-allomorphs` (`bu`).
- `pg-conformance-fixtures/src/tests.rs`: `kana` (R6, R7), `t` (R313), `deletion-dead-trigger-stack` (RK, RKB, RKBB, RKBBB), each also replayed against hc.dll's rows with the star off.
- `pg-parse/tests/metathesis_match_order.rs` `a_context_node_and_a_middle_node_may_both_match_restored_optional_nodes`: `asa` and `+asa` lose `PRE+R0` (the counterpart of C# `DeletionStar_RootAndAffixDoNotShareStar`; red when morphological rules repeat a star); the other `skipped-*` grammars.
- `pg-parse/tests/csharp_port_rewrite.rs`: the C# `DeletionRules` ports run with the star off (hc.dll's answers); `deletion_star_reaches_the_repeated_deletion_without_reapplications` is the default.
- `pg-parse/src/root_trie/tests.rs`: the prefix walk equals `search` on random queries with stars.
- The conformance gate (`conformance_fixtures_gate`) replays the whole suite; its three rows that differ are the `pangloss_expectations` above.
