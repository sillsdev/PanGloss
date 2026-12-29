# gh-1556: the deletion filter finds generated readings that hc.dll misses

Kind: behavioural (finds readings hc.dll misses).
Status: temporary. Part 1 ends when the Machine change for sillsdev/machine#679 lands and the oracle pin moves past it. Part 2 is a `Won't fix:` row (sillsdev/machine#739) and stays as long as the filter does.
Reference-defect rows: `edge-cases/iterative-epenthesis-cascade` (sillsdev/machine#739, `Won't fix:`). The suite has no row for part 1 yet (sillsdev/fieldworks-parser-conformance#324).

Where the deletion filter acts (`grammar.rule.deletion-tail-filter`), a deleted segment is put back only where the rest of the word can follow it, and one node per gap holds the set of segments that any deletion can put there. A confirmed candidate is always one the grammar generates, so the filter adds no wrong reading, but it can find a right one that both hc.dll and PanGloss without the filter miss.

## 1. Segments deleted by several rules in one gap

| | |
|---|---|
| Rules, in order | `a -> 0 / _ y`, then `y -> 0` |
| Root, suffix | `k`, `-yay` |
| Word | `k` |

`k+yay` loses `a` before `y`, then both `y`, and surfaces as `k`. hc.dll undoes `y -> 0` once and restores one optional `y`, then restores one optional `a` before it: `k (a) (y)`, which has no room for `yay`. With `DeletionReapplications` 1 a second `y` is restored first, and hc.dll reads the word (run on machine f444ec0d; sillsdev/fieldworks-parser-conformance#324 asks for the suite row). PanGloss without the filter restores a run of `y` and a run of `a` before it, never an `a` inside the run. A set node reads its segments in any order and number.

The owner's ruling on sillsdev/machine#679 (2026-12-08) covers this: for deletions of one segment, analyses are exactly what the grammar generates, at every `DeletionReapplications`.

## 2. Two sounds inserted by one rule

`0 -> ss / k _` beside `x -> 0 / s _`: undoing the deletion everywhere puts an optional `x` between the two inserted `s`, and undoing the insertion then marks the first `s` and that `x` as inserted. The second `s` stays and `kss` is not read. No suffix can put an `x` there, so the filter does not restore it and `kss` is read as `TWO`, the row's `intended` answer. A rule that inserts two sounds is declined (`insert-many`) and gets a load warning.

## C# site

`AnalysisRewriteRule.Apply` (`AnalysisRewriteRule.cs`, the `ReapplyType.Deletion` loop and its `DeletionReapplications` limit), `NarrowAnalysisRewriteRuleSpec.Unapply` (one optional node per place and pass), `EpenthesisAnalysisRewriteRuleSpec.Unapply` (part 2).

## Rust site

`pg-rules/src/rewrite/deletion_tail.rs`, `deletion_shapes.rs`, `StarSets`; the switch is `EngineSwitches::deletion_tails`.

## Regression coverage

- `pg-parse/tests/deletion_tails.rs`: `a_suffix_deleted_by_two_rules_in_turn_is_read`, `a_gap_of_three_deleted_segments_is_read`, and the extra readings pinned in `triggers_that_meet`.
- `pg-conformance-fixtures/tests/deletion_tails_gate.rs`: `kss`; every other suite word has equal readings with the filter on and off.
