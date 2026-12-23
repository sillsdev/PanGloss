# 141: PanGloss undoes a one-segment deletion as "any number of copies"; hc.dll puts back at most one per place and pass

Kind: behavioural (finds readings hc.dll misses; never loses a correct reading; a morphological rule and the stem it meets each take the copies they can consume from one star, so `PRE+R0` in the metathesis grammars is found because the grammar generates it).
Status: temporary: remove when the sillsdev/machine change that gives `Annotation.Iterative` to deletion unapplication lands and the oracle pin moves past it. Then delete this entry; the flag stays. Owner decision 2026-12-05 (no setting; the existing `--remove-redundant-deletion-unapplications=false` returns hc.dll's behaviour). Machine change: sillsdev/machine#670 (stacked on #655). The single star per place (below) is the owner's "proper fix" of 2026-12-05 for the multi-copy rows (sillsdev/machine#670 review findings F1 and F2); the machine change stacked on #655 is to carry the same rule so both engines give the same readings.
Reference-defect rows: `edge-cases/convergent-deletion-optional-reduplication`, `edge-cases/deletion-cells-affix`, `edge-cases/deletion-cells-cascade`, `edge-cases/deletion-cells-compound-three-roots`, `edge-cases/deletion-cells-infix-compound`, `edge-cases/lexical-lookup-sibling-allomorphs`, `edge-cases/metathesis-context-and-middle-restored-optional`, `edge-cases/nullable-copy-partition-ltr`, `edge-cases/nullable-copy-partition-rtl` (sillsdev/machine#670, #679, #701). Each row is a temporary divergence from hc.dll; delete a case from this line when its row closes.

For a reader who wants the rule and the examples without the code, see [../deletion-unapplication.md](../deletion-unapplication.md).

## Decision

To undo a deletion rule whose target is a single segment, `ana_narrow_deletion` re-inserts the segment as a Kleene-star node (`Iterative` and `Optional`) at every place where the rule could have applied. Phonological rules, root lookup, the overlay, the FST traversal and the acceptance prefilter (`may_accept`) consume a star any number of times, including at the end of the word; the lexicon decides how many copies are real and the existing re-generation check keeps only candidates that give the word back. `DelReapps` is not consulted for these rules.

A morphological rule (affix, infix, realizational affix, compounding analysis) still matches a star node once, as it matches any optional segment, and repeating every star there made Aweti 100x slower in C# (sillsdev/machine#670). The design keeps one star per place and lets the morphology repeat it only where it must (`pg-rules/src/rewrite/deletion_star.rs`, `morph/analysis_affix.rs`, `morph/transfer.rs`):

- **One star per place.** A deletion that can delete two adjacent copies in one application (`run_capable`: the nearest environment segment on the application side is empty or meets the target, both sides for a simultaneous rule) restores one `ITERATIVE` `OPTIONAL` node; one that cannot restores one plain optional node per subrule per place (`StarBound::run`). A two-or-more-segment deletion that can run restores one star over the group's segments (`group`).
- **Bleeding bound** (`StarFacts::bled_run`): when the rule just before the deletion in its stratum rewrites every adjacent pair of targets that agree on its variables into a non-target, no adjacent pair survives to the deletion and the place gets one plain copy.
- **Pre-image pinning** (`StarFacts::preimage_ids`, `NodeFlags::PINNED`): a restored copy's spellings are limited to the char defs in the backward closure of the deletion's target through the stratum's earlier rewrites. The pin holds until the next inner stratum starts (`Shape::unpinned`). On a featured grammar the root trie applies the pin too: a concrete root edge outside it is skipped before it is charged (PanGloss only; C# has no pin), while a natural-class root edge is never refused, since its class can unify with the copy by features (#1250).
- **Morphology re-reads a star only where its pattern needs to** (`star_repeats`, `star_segs`): where two one-segment constraints in a row both unify with it. A copied part keeps the stars next to it (`absorb_stars`), so every split of the copies between an affix and the stem is admitted; a star is emitted once (`star_already_out`).
- **A first member's lookup covers its stars**: a compound's prefix walk answers for the span `generate_shape` copies (`absorb_stars`), not the captured one, and a capture that ends before a star may end a member wherever the run can (`morph/analysis_non_head.rs`).
- **A part that re-reads a star is still a capture** (`AnalysisLhs::read_span`, `morph/analysis_affix.rs`): a capture group that must consume a segment and closed with no width read the star before it again. `get_offsets` reports that as an empty span, or as no capture at the end of the input, where a compound then saw no head.
- **Stars read twice** needed two fixes: the min-hops pruning of `pg-fst/src/traverse.rs` no longer prunes the arcs from the last star back, and a zero-width re-read capture names its segment by its end (`read_position`, `rewrite/env.rs`).

There is no constant and no top-up: a grammar with no rule that can produce the target gets one place, one star, and behaves as before.

A restored copy can be part of the rule's own environment (the `i` of `i -> 0 / _ t i` restored before `k i` makes the site before `t`), so a rule whose environment can match its target repeats the whole rule until a pass adds nothing. The repetition ends because each round adds at most one copy per subrule per place and kind. The flag `ITERATIVE` is kept when an affix match rebuilds the shape (`OutNode::iterative`), so a root that follows an affix match still takes any number of copies. A modified part (`ModifyFromInput`) is matched by the context's identity and features, not the input class's identity, because the matched nodes are the modification's output.

The pruning of machine#655 (`redundant_deletion_gap`, divergence 140) runs for every one-segment deletion subrule, and stays exact: the retained gap gets the same star as the skipped one would have, so the skipped place can no longer lose a reading.

hc.dll puts back "zero or one" copy per place and pass. A word that needs two or three copies in one place is found only when another rule happened to leave a placeholder there (the accident of divergence 140), so the answer depended on unrelated rules and on `DelReapps`.

## What PanGloss now gives that hc.dll does not

Every row below is also a row the grammar generates (forward synthesis of the root gives the word), re-checked by the parser's own confirmation. hc.dll's answers are in the suite's `words.yaml`.

| Case | Word | hc.dll | PanGloss |
|---|---|---|---|
| suite `deletion-cells-affix` (DelReapps 1 and 0) | `tuki` | TUKI, TUIIKI, TUIIIKI (DelReapps 1); TUKI (DelReapps 0) | all four roots TUKI, TUIIKI, TUIIIKI, TUIIIIKI at every DelReapps |
| suite `lexical-lookup-sibling-allomorphs` | `bu` | no parse | BU (its allomorph `buii` generates `bu`) |
| local probe, `delT` without `delP` | `ip` | no parse | RIPTT |

These are recorded in `rust/tools/oracle-conformance-known-divergences.json` (`pangloss_expectations`) and `rust/tools/known-conformance-divergences.txt`. The readings hc.dll finds only by accident are kept: kana R6, t R313, RIPTT for `i`, and RKBB and RKBBB (all pinned below). A prefix that inserts `pp+` (deleted by `pd`) takes its own two copies from the star and leaves the root the rest, so the metathesis readings `PRE+R0` (`asa`, `+asa`), `PRE+R4` (`sa`, `+sa`) and `PRE+R1` (featureless `asa`) are found. Each is a derivation the grammar generates (hc.dll `GenerateWords` gives `asa` from `PRE+R0`); the earlier answer dropped them. The C# change (machine#670) still caps the copies at two and must follow the single star to agree.

## Not covered

- Deletion rules whose target is two or more segments and cannot delete a run (for example a haplology `ta -> 0 / ta _`): they still put back one copy per place per pass, and `DelReapps` decides. A two-or-more-segment deletion that can run gets a star over the group (`group_star`), and row `οξρξ` of suite fixture `deletion-cells-infix-compound` is found at DelReapps 0.
- A nullable part that only reads a restored segment again (after another part read it) is read as empty. No grammar or fixture reaches it (PanGloss#1247).
- Reduplication (`CopyFromInput` of a stem segment) in an outer stratum when an inner stratum's phonology changed that segment: `StarFacts::modifies` counts only `Modify` and `InsertContext`, so the pre-image pin may be too narrow there. No grammar or fixture reaches it (PanGloss#1248).
- Narrowing rules (for example `ie -> i`): the lost segment is still put back as zero or one per pass and `DelReapps` applies.

## C# site

`NarrowAnalysisRewriteRuleSpec.Unapply` (sets `Annotation.Iterative` on the re-inserted node, as Maxwell's `useKleeneStar` branch does), `AnalysisRewriteRule` constructor (`ReapplyType.Deletion` and `Subrules.Count == 1`), `TraversalMethodBase.Advance` (re-adds an iterative annotation after an arc, including the last annotation, when `MatcherSettings.RepeatIterativeAnnotations` is true; false for affix, realizational-affix and compounding analysis; `!optional` guard).

At the pinned `machine` commit (f7103601) none of that exists: `NarrowAnalysisRewriteRuleSpec.cs:90,100` restores a plain optional node and `TraversalMethodBase.cs:285` re-reads only an `Iterative` one, so hc.dll reads each restored segment once and no compound member or copied part reads it a second time (the `պա` row, sillsdev/machine#679).

## Rust site

`pg-rules/src/rewrite/gating.rs` (`star_deletion`, `del_reapps`, `reapply_deletion`), `rewrite/analysis_narrowing.rs` (`same_star`, `star_run`, `ana_narrow_deletion`; `MutNode::iterative`), `rewrite/deletion_star.rs` (`StarFacts`, `StarBound`), `rewrite/joint_deletion.rs` (`joint_pairs`, `ana_joint_deletion`, `joint_uncached`, `joint_cached`), `rewrite/analysis.rs` (the repeat of a self-feeding rule), `pg-shape` flags (`ITERATIVE`), `pg-fst/src/traverse.rs` (`Segment::iterative`, the re-add with C#'s `!optional` guard, a trailing star repeating, `may_accept` following a star to a fixpoint), `pg-rules/src/morph/transfer.rs` (`segs_of` builds a plain optional segment, so morphological rules match a star once; `OutNode::iterative` and `star_flags` keep the star through a match), `pg-parse/src/root_trie.rs` and `overlay.rs` (a star consumed again from each node it reached, in `search`, the prefix walks and `eligible_prefix_ends`). The flag `--remove-redundant-deletion-unapplications=false` turns the star and the pruning off together.

## Regression coverage

- `pg-parse/tests/deletion_unapplication_pruning.rs`: `aitiki` read from `atki` (a restored copy makes a new site), `ka` read as `KA+TT` (an affix of two copies), eighteen readings of `pa` over roots `pa`, `pat`, `patt` and two suffix slots, `PADD+DEV` (a modified pair), `papapa` (three roots); `ti`/`taai` probes at DelReapps 0, 1 and 2 on and off; the `delT` pair with and without `delP` (`ip`, `i`); suite `deletion-cells-affix` (all four `tuki` roots at every DelReapps; hc.dll counts off); suite `lexical-lookup-sibling-allomorphs` (`bu`).
- `pg-parse/tests/deletion_star_reread.rs`: a compound whose first member takes a restored `t` beside its captured span, with and without a root spelled like that span; members that read a word-final restored `t` again; suite `convergent-deletion-optional-reduplication` `պա`.
- `pg-conformance-fixtures/src/tests.rs`: `kana` (R6, R7), `t` (R313), `deletion-dead-trigger-stack` (RK, RKB, RKBB, RKBBB), each also replayed against hc.dll's rows with the star off.
- `pg-parse/tests/metathesis_match_order.rs` `a_context_node_and_a_middle_node_may_both_match_restored_optional_nodes`: `asa` and `+asa` read `PRE+R0` because the prefix's own deleted copies are consumed (the counterpart of C# `DeletionStar_RootAndAffixDoNotShareStar`); the other `skipped-*` grammars.
- `pg-rules/tests/rewrite_gate.rs` `a_deletion_that_cannot_delete_a_run_restores_a_plain_optional_copy`: run gating (a plain optional copy where no run is possible, a star where one is).
- `pg-parse/tests/csharp_port_rewrite.rs`: the C# `DeletionRules` ports run with the star off (hc.dll's answers); `deletion_star_reaches_the_repeated_deletion_without_reapplications` is the default.
- `pg-parse/src/root_trie/tests.rs`: the prefix walk equals `search` on random queries with stars.
- The conformance gate (`conformance_fixtures_gate`) replays the whole suite; the words it differs on are the `pangloss_expectations` above.

## Rule edits and the deletion cells

The nightly phon-rule edit differential (`pg-cascade-gates` `cascade_phon_edit_differential`) grades an edit to one rewrite rule by equal hc.dll parses of every word the rule's query does not mark. Before the star it found six misses on the pinned `edge-cases/deletion-cells-affix`, all for the cell-`sta13` word `θζ`: the grammar gave {PAD, PA} while hc.dll after a `delD_sta12` reorder or a `prHiatusI_rea14` edit gave {PAD, PATT, PA}. The star reads `PATT` from the unedited grammar too, so the sets agree and the sweep lists no known miss. It fails on any miss.

## Cost

Work against main on the same words, readings and statuses identical (`docs/research/optimization/deletion-star-bounds.md`): Mbugwe 1.22x (870.0M to 1,060.4M steps on 1,500 words), Indonesian 1.28x, Cebuano 1.04x, Northern Sami 1.03x, the other grammars within 2%. Mbugwe's worst word doubles (49.8M to 98.9M steps), which crosses the 50M native-ABI cap for three words (PR #1108 body).

## Joint un-application of a simultaneous rule's subrules (#1135, PR #1378)

hc.dll undoes a simultaneous deletion rule one subrule at a time, each on the shape the previous one left (`AnalysisRewriteRule.cs:44-118`), and a subrule puts a copy back only where its own environment already holds on the real shape. When two subrules each need the copy the other puts back (`a -> 0 / p _ a` with `a -> 0 / a _ k`, root `paak` read from `pk`), neither fires and no repetition can start. Synthesis tests every target of a simultaneous rule against the unchanged input, where both copies stand, so the grammar generates the word and analysis misses it. PanGloss adds one joint pass per gap after the per-subrule passes (`rust/crates/pg-rules/src/rewrite/joint_deletion.rs`, landed in `PanGloss PR #1378`): for each ordered selection of two or more of the rule's one-segment deleting subrules it inserts the copies as mandatory nodes, tests each copy's own subrule environment on that shape, and splices the copies in as optional nodes when all hold. One round, no fixpoint, charged to the work cap. A rule takes part only when it is simultaneous, deletes one variable-free segment, and has two deleting subrules with different environments whose neighbouring nodes certainly take a copy of the target (`joint_pairs`, derived once per rule at load); a node that only unifies with the target, as an underspecified class does, does not count, so the underspecified syncope rule of `syncope-redup-optional-vowel-lattice` stays out; every other rule takes the path it took before. The suite cell `xsub` (`êé`, `edge-cases/convergent-deletion-optional-reduplication`) is the row; tracked upstream in `sillsdev/machine#701`.
