# gh-1556: the deletion filter finds generated readings that hc.dll misses

Kind: behavioural (finds readings hc.dll misses).
Status: temporary. It ends when the Machine change for sillsdev/machine#679 lands and the oracle pin moves past it.
Reference-defect rows: `edge-cases/deletion-cells-required-slots` (sillsdev/machine#679; fpc#335, cell `two-rules-bracket`, word `k`, pending in `PENDING_REFERENCE_DEFECT_ROWS`).

Where the deletion filter acts (`grammar.rule.deletion-tail-filter`), a deleted segment is put back only where the rest of the word can follow it, and one node per gap holds the set of segments that any deletion can put there. A confirmed candidate is always one the grammar generates, so the filter adds no wrong reading, but it can find a right one that both hc.dll and PanGloss without the filter miss.

| | |
|---|---|
| Rules, in order | `a -> 0 / _ y`, then `y -> 0` |
| Root, suffix | `k`, `-yay` |
| Word | `k` |

`k+yay` loses `a` before `y`, then both `y`, and surfaces as `k`. hc.dll undoes `y -> 0` once and restores one optional `y`, then restores one optional `a` before it: `k (a) (y)`, which has no room for `yay`. With `DeletionReapplications` 1 a second `y` is restored first, and hc.dll reads the word (run on machine f444ec0d; sillsdev/fieldworks-parser-conformance#324 asks for the suite row). PanGloss without the filter restores a run of `y` and a run of `a` before it, never an `a` inside the run. A set node reads its segments in any order and number.

The owner's ruling on sillsdev/machine#679 (2026-12-08) covers this: for deletions of one segment, analyses are exactly what the grammar generates, at every `DeletionReapplications`.

## C# site

`AnalysisRewriteRule.Apply` (`AnalysisRewriteRule.cs`, the `ReapplyType.Deletion` loop and its `DeletionReapplications` limit), `NarrowAnalysisRewriteRuleSpec.Unapply` (one optional node per place and pass).

## Rust site

`pg-rules/src/rewrite/deletion/deletion_tail.rs`, `deletion/deletion_condition.rs`, `deletion/deletion_shapes.rs`, `StarSets`; the switch is `EngineSwitches.search.deletion_tails`.

## Regression coverage

- `pg-parse/tests/deletion_tails.rs`: `a_suffix_deleted_by_two_rules_in_turn_is_read`, `a_gap_of_three_deleted_segments_is_read`, and the extra readings pinned in `triggers_that_meet`.
- `pg-conformance-fixtures/tests/deletion_tails_gate.rs`: every suite word has equal readings with the filter on and off.
