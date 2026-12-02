# 132: hc.dll pairs a metathesis switch with an optional segment a deletion restored; PanGloss keeps both pairings

Kind: behavioural (hc.dll has a C# defect, sillsdev/machine#649, the mechanism of sillsdev/machine#520; PanGloss analyses every placement of a skipped optional node, so it gives every parse whose synthesis yields the word, and hc.dll's gaps are reference defects; fixed in #392).
Status: temporary-permanent, a recorded C# defect: remove when the Machine fix lands and the oracle pin moves. Then delete this entry, the `forward-synthesis` marker in the staged fixture and its `oracle-conformance-known-divergences.json` row. Upstream: sillsdev/machine#649 and the suite fixture in sillsdev/fieldworks-parser-conformance#50, which records the four words as `expect_fail`; once pinned, the `pangloss_expectations` rows in `oracle-conformance-known-divergences.json` excuse PanGloss's parses. PanGloss closed it in #392. Retired entry 050 (part-of-speech-scoped deletion, sillsdev/machine#520) is the same mechanism.

## Decision

A deletion's analysis runs before a metathesis rule's analysis and restores the deleted segment as an optional node at every gap, including between or beside the two switches. When the metathesis matcher steps over that optional node, hc.dll adds it to the capture of the switch matched just before it and then pairs the two captures node by node. The optional node takes a switch's place, the swap is never undone, and no lexical entry matches.

hc.dll therefore cannot parse words it generates itself. Grammar q3f (prefix `aps+`, `s t -> t s`, `p -> 0`): `Morpher.GenerateWords(R0, [PRE])` at Machine `1ddef2bd` returns `ats`, and `ParseWord("ats")` and `ParseWord("at+s")` return nothing. Over the 2,241 review probes C# loads, PanGloss's pairing gives 432 analyses of 312 words in 51 grammars that hc.dll lacks, and C#'s `GenerateWords` produces the word from every one of them (58 with the affixes in another order).

Owner decision 2026-11-20 (PanGloss #374, round 7): this is a C# bug; PanGloss must not copy it, as for 050 and 127. PanGloss keeps the clean pairing (only the nodes the switches consumed). Until the fix lands PanGloss gives these parses and hc.dll does not.

Both pairings (#392): in one review grammar (a51-226: prefix `pp+`, `s a` metathesis, then `p -> 0`) the skipped optional `p` is the segment that has to travel for `PR1+R2|asa`, while the clean pairing is what finds the noun roots `R1|asa` and `R3|astt`. Both engines generate every one of these, so each pairing alone under-parses. When a match skipped k optional nodes, PanGloss unions every one of the k+1 splits of the skipped nodes between the two switches, the clean pairing and hc.dll's among them, and every candidate still goes through lexical lookup and the synthesis check. Minimal grammar: staged `metathesis-skipped-optional-both-pairings` (`asa`: `R0`, `PRE+R0`, `R1`; `astt`: `R2`, `PRE+R2`, `R3`). hc.dll at `1ddef2bd` lacks `R1|asa` and `R3|astt`. A Machine fix that keeps only the clean pairing would lose `PRE+R0|asa`, so machine#649's acceptance criterion is that analysis keeps both pairings.

Owner decision 2026-12-02 (PanGloss #392, refs #393): on a confirmed hc.dll defect PanGloss gives the answer a fixed Machine would give. Grading is against generation truth (the derivations whose synthesis yields the word, `rust/tools/generation_truth.py`), not against hc.dll. #614's analyses once counted as "9 outside clean ∪ hc.dll" were truth. Accepted cost: +114% parser work on the synthetic 339-entry stress grammar (54,334 to 116,169 work steps) and +0.18% on the 58 real metathesis fixtures, because the fix is exact to truth apart from the shared `pp+` gap below. hc.dll's gaps here (`R1|asa` and `R3|astt` in the staged fixture, and `PRE+X127`-style readings in larger grammars) are reference defects citing machine#649 (comment 7360584554). The pairing-worlds alternative (+22.4%) misses 6 of 179 truth analyses on the stress grammar and was not landed; see the ledger.

Not closed here: deletion analysis restores one optional node per gap, so two adjacent deleted segments (`pp+` then a root starting in `p`) are unrecoverable in both engines, with or without metathesis.

## C# site

`TraversalMethodBase.Advance` (re-runs the consuming arc's commands for each skipped optional annotation, so the skipped node joins the preceding group's capture); `AnalysisMetathesisRuleSpec.ApplyRhs` (zips `GetNodes(leftGroup.Range)` with `GetNodes(rightGroup.Range)` and unions each pair).

## Rust site

`pg-rules/src/metathesis.rs`, `analyze_with_pattern` and `skipped_node_pairings` (a candidate that skipped optional nodes unions the clean pairing and each split of the skipped nodes between the switches, all read from the unwidened shape).

## Verification

`conformance/edge-cases/metathesis-deletion-restores-segment-between-switches` (forward-synthesis rows `ats`, `at+s`, `atsa`, `at+sa`; exact hc.dll mismatch in `rust/tools/oracle-conformance-known-divergences.json`) `conformance-staging/edge-cases/pos-scoped-deletion-blocks-metathesis` (050) and `conformance-staging/edge-cases/metathesis-skipped-optional-both-pairings` (#392; hc.dll mismatch on `asa` and `astt` in `oracle-conformance-known-divergences.json`). Unit pins `pg-parse/tests/metathesis_match_order.rs::the_clean_pairing_is_kept_when_a_skipped_node_is_paired` and `::a_skipped_optional_node_gives_both_pairings`.

Second replay (2026-11-26, PanGloss #411, closed as a duplicate of #381): `conformance/edge-cases/metathesis-swap-then-gap` (`pm0` swaps `p s`, `pd0` deletes `t`; roots `tpsa`, `ptsa`, `pst`) gives no hc.dll parse (Machine `ba6dfa106`) for `+sp`, `+spa`, `sp`, `spa`, `spaa` and `+spaa`. The trace of `+sp` shows `pd0`'s analysis restoring `t?` at every gap and `pm0`'s analysis then pairing the optional `t?` with `s`, which leaves `+?t?[apts][apts]?pt?` and no lexical match. The same grammar without `pd0` agrees on all 783 words swept. PanGloss keeps the clean pairing next to hc.dll's (`NU0+R2` for `+sp`). The suite rows are hc.dll's (`expect_fail`), and the six PanGloss parses are `pangloss_expectations` of `edge-cases/metathesis-swap-then-gap`. The suite carries both fixtures (fieldworks-parser-conformance c406cf9 and 0b7db29), with controls `psaa` and `p+t`.
