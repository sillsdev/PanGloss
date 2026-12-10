# 141: PanGloss undoes a one-segment deletion as "any number of copies"; hc.dll puts back at most one per place and pass

Kind: behavioural (finds readings hc.dll misses; never loses a correct reading; a prefix and a root never share one star, but each takes the copies it can consume, so `PRE+R0` in the metathesis grammars is found because the grammar generates it).
Status: temporary: remove when the sillsdev/machine change that gives `Annotation.Iterative` to deletion unapplication lands and the oracle pin moves past it. Then delete this entry; the flag stays. Owner decision 2026-12-05 (no setting; the existing `--remove-redundant-deletion-unapplications=false` returns hc.dll's behaviour). Machine change: sillsdev/machine#670 (stacked on #655). The consumer-counted star (below) is the owner's "proper fix" of 2026-12-05 for the multi-copy rows (sillsdev/machine#670 review findings F1 and F2); the machine change stacked on #655 is to carry the same rule so both engines give the same readings.

For a reader who wants the rule and the examples without the code, see [../deletion-unapplication.md](../deletion-unapplication.md).

## Decision

To undo a deletion rule whose target is a single segment, `ana_narrow_deletion` re-inserts the segment as a Kleene-star node (`Iterative` and `Optional`) at every place where the rule could have applied. Phonological rules, root lookup, the overlay, the FST traversal and the acceptance prefilter (`may_accept`) consume a star any number of times, including at the end of the word; the lexicon decides how many copies are real and the existing re-generation check keeps only candidates that give the word back. `DelReapps` is not consulted for these rules.

A morphological rule (affix, infix, realizational affix, compounding analysis) still matches one star node once, as it matches any optional segment, and repeating the star there made Aweti 100x slower in C# (sillsdev/machine#670). So that a stem, an affix, a modified part or a compound member can take deleted copies, a place holds as many star nodes as can be consumed (`pg-rules/src/rewrite/deletion_star.rs`):

- at the start, `StarBound::copies`: the longest run of one root allomorph's segments that the rule's target can match (by features in a featured grammar, by spelling in a featureless one), times the grammar's `MaxRoots` when it has a compounding rule;
- at each morphological rule's un-application (`StarFacts::top_up`, called from `stratum/analyzer.rs`), the star runs of the word grow by what that rule can take: the segments it inserts whole (when every one can become the target), plus its modified parts, plus the longest run at its edges or inside it. The outcomes are trimmed back to the original run length (`trim_runs`): a star minus the copies consumed is still a star;
- a claim with no bound is capped by the number of spelled segments of the word.

There is no constant: a grammar with no stem or morphological rule that can produce the target gets one star per place and behaves as before.

A restored copy can be part of the rule's own environment (the `i` of `i -> 0 / _ t i` restored before `k i` makes the site before `t`), so a rule whose environment can match its target repeats the whole rule until a pass adds nothing. The repetition ends because a place never holds more than `copies` stars. The flag `ITERATIVE` is kept when an affix match rebuilds the shape (`OutNode::iterative`), so a root that follows an affix match still takes any number of copies. A modified part (`ModifyFromInput`) is matched by the context's identity and features, not the input class's identity, because the matched nodes are the modification's output.

The pruning of machine#655 (`redundant_deletion_gap`, divergence 140) runs for every one-segment deletion subrule, and stays exact under the bound: the retained gap gets the same `copies` stars as the skipped one would have, so the skipped place can no longer lose a reading.

hc.dll puts back "zero or one" copy per place and pass. A word that needs two or three copies in one place is found only when another rule happened to leave a placeholder there (the accident of divergence 140), so the answer depended on unrelated rules and on `DelReapps`.

## What PanGloss now gives that hc.dll does not

Every row below is also a row the grammar generates (forward synthesis of the root gives the word), re-checked by the parser's own confirmation. hc.dll's answers are in the suite's `words.yaml`.

| Case | Word | hc.dll | PanGloss |
|---|---|---|---|
| suite `deletion-reapplications` (DelReapps 1 and 0) | `tuki` | TUKI, TUIIKI, TUIIIKI (DelReapps 1); TUKI (DelReapps 0) | all four roots TUKI, TUIIKI, TUIIIKI, TUIIIIKI at every DelReapps |
| suite `lexical-lookup-sibling-allomorphs` | `bu` | no parse | BU (its allomorph `buii` generates `bu`) |
| local probe, `delT` without `delP` | `ip` | no parse | RIPTT |

These are recorded in `rust/tools/oracle-conformance-known-divergences.json` (`pangloss_expectations`) and `rust/tools/known-conformance-divergences.txt`. The readings hc.dll finds only by accident are kept: kana R6, t R313, RIPTT for `i`, and RKBB and RKBBB (all pinned below). A star is never shared between the prefix and the root: a prefix that inserts `pp+` (deleted by `pd`) takes its own two copies, so the metathesis readings `PRE+R0` (`asa`, `+asa`), `PRE+R4` (`sa`, `+sa`) and `PRE+R1` (featureless `asa`) are found. Each is a derivation the grammar generates (hc.dll `GenerateWords` gives `asa` from `PRE+R0`); the earlier shared-star answer dropped them. The C# change (machine#670) still caps the copies at two and must follow the consumer count to agree.

## Not covered

- Deletion rules whose target is two or more segments (for example `ae -> 0`, or a haplology `ta -> 0 / ta _`): they still put back one copy per place per pass, `DelReapps` still decides, and the pruning does not run for them. They need a star over a group, a new matcher feature in both engines. Row `οξρξ` of suite fixture `deletion-cells-infix-compound` at DelReapps 0 (BATATA, BATATATA and BATATA+SUFTA) is the one intended row this leaves unreached; it is found at DelReapps 1 to 3.
- Narrowing rules (for example `ie -> i`): the lost segment is still put back as zero or one per pass and `DelReapps` applies.

## C# site

`NarrowAnalysisRewriteRuleSpec.Unapply` (sets `Annotation.Iterative` on the re-inserted node, as Maxwell's `useKleeneStar` branch does), `AnalysisRewriteRule` constructor (`ReapplyType.Deletion` and `Subrules.Count == 1`), `TraversalMethodBase.Advance` (re-adds an iterative annotation after an arc, including the last annotation, when `MatcherSettings.RepeatIterativeAnnotations` is true; false for affix, realizational-affix and compounding analysis; `!optional` guard).

## Rust site

`pg-rules/src/rewrite/gating.rs` (`star_deletion`, `del_reapps`, `reapply_deletion`), `rewrite/analysis_narrowing.rs` (`same_star`, `star_run`, `ana_narrow_deletion`; `MutNode::iterative`), `rewrite/deletion_star.rs` (`StarFacts`, `StarBound`), `rewrite/analysis.rs` (the repeat of a self-feeding rule), `pg-shape` flags (`ITERATIVE`), `pg-fst/src/traverse.rs` (`Segment::iterative`, the re-add with C#'s `!optional` guard, a trailing star repeating, `may_accept` following a star to a fixpoint), `pg-rules/src/morph/transfer.rs` (`segs_of` builds a plain optional segment, so morphological rules match a star once; `OutNode::iterative` and `star_flags` keep the star through a match), `pg-parse/src/root_trie.rs` and `overlay.rs` (a star consumed again from each node it reached, in `search`, the prefix walks and `eligible_prefix_ends`). The flag `--remove-redundant-deletion-unapplications=false` turns the star and the pruning off together.

## Regression coverage

- `pg-parse/tests/deletion_unapplication_pruning.rs`: `aitiki` read from `atki` (a restored copy makes a new site), `ka` read as `KA+TT` (an affix of two copies), eighteen readings of `pa` over roots `pa`, `pat`, `patt` and two suffix slots, `PADD+DEV` (a modified pair), `papapa` (three roots); `ti`/`taai` probes at DelReapps 0, 1 and 2 on and off; the `delT` pair with and without `delP` (`ip`, `i`); suite `deletion-reapplications` (all four `tuki` roots at every DelReapps; hc.dll counts off); suite `lexical-lookup-sibling-allomorphs` (`bu`).
- `pg-conformance-fixtures/src/tests.rs`: `kana` (R6, R7), `t` (R313), `deletion-dead-trigger-stack` (RK, RKB, RKBB, RKBBB), each also replayed against hc.dll's rows with the star off.
- `pg-parse/tests/metathesis_match_order.rs` `a_context_node_and_a_middle_node_may_both_match_restored_optional_nodes`: `asa` and `+asa` read `PRE+R0` because the prefix's own deleted copies are consumed (the counterpart of C# `DeletionStar_RootAndAffixDoNotShareStar`: it stays green because the root and the prefix never share a star); the other `skipped-*` grammars.
- `pg-parse/tests/csharp_port_rewrite.rs`: the C# `DeletionRules` ports run with the star off (hc.dll's answers); `deletion_star_reaches_the_repeated_deletion_without_reapplications` is the default.
- `pg-parse/src/root_trie/tests.rs`: the prefix walk equals `search` on random queries with stars.
- The conformance gate (`conformance_fixtures_gate`) replays the whole suite; its three rows that differ are the `pangloss_expectations` above.

## Open cost

The rule as built reads the same answers as the fixtures intend (see the report for #1036), but it costs work: Swahili +9%, Amharic +24%, Mbugwe +255%, Tamil +5,500%, Indonesian +21,600% (`docs/deletion-unapplication.md`). The cause is that a featured grammar whose features are the same for every segment lets the deletion target match every segment of a stem, so the stem-run bound is the stem length and each place holds that many nodes. Tried and rejected: a sum of all rules' claims per place (Indonesian and Aweti at the memory cap); the demand-driven top-up alone (Tamil +150%, Northern Sami +520%, same readings); a spelling check in featured grammars (loses `PATT` for `θζ`, because a featured rule matches by features, not by char-def identity). Not yet tried: a lexicon lookup that spends one star node on any number of copies without the nodes, which needs the deletion-pruning accept path to follow it.
