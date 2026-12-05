# 140: PanGloss drops the readings that need an accidental second deletion unapplication; Machine has not merged the same pruning yet

Kind: behavioural (a speedup that removes quirk readings; the C# change is sillsdev/machine#655, a draft).
Status: temporary: remove when sillsdev/machine#655 merges and the oracle pin moves past it. Then delete this entry; the flag stays. Upstream: sillsdev/machine#655 (head a7ee83fd, draft), PanGloss #874. Owner decision 2026-12-04: on by default, with a setting to turn it off.

## Decision

`Morpher::with_remove_redundant_deletion_unapplications` and the CLI flag `--remove-redundant-deletion-unapplications[=true|false]` (default true) implement Machine's `RemoveRedundantDeletionUnapplications`. With it on, PanGloss gives the answer a Machine that has merged #655 gives, ahead of that merge. With it off, PanGloss gives the answer of Machine before #655 (`hc.dll` at the current pin).

HermitCrab unapplies a deletion rule once per position (`AnalysisRewriteRule`: a `Simultaneous` pass, repeated `1 + DeletionReapplications` times). The number of positions depends on the optional nodes other rules' unapplications created, so an unrelated rule can add the position that lets one root come back with a deleted segment doubled: `ti` also reads as `taai` (`a -> 0 / t _ V`) only when a rule such as `p -> 0 / _ i` is in the grammar. The HermitCrab maintainer calls that "just an accident" (machine#655, comment of 2026-11-30). FieldWorks' intent is the one-per-position bound plus `DeletionReapplications` for repeats (fpc ADR 0011 grades on the intended answer, not on the accident). PanGloss drops the accident readings, as #655 does.

Not a reference-defect row: nobody has confirmed a Machine defect, and the pinned suite has no `status.yaml` row for it. The two local fixtures that carry the quirk rows replay with the flag off (below).

## What is dropped

A re-insertion of the deleted segment at one gap, when the match holds only by skipping an optional neighbour (the environment fails once that neighbour is mandatory) and the gap on the other side of the neighbour builds the same candidate. Machine's exact condition, ported as `redundant_deletion_gap`:

- only a rule with one subrule and a one-node left-hand side (Machine: `subrule.Rhs.IsEmpty && lhs.Children.Count == 1`, and `_rule.Subrules.Count == 1`);
- never when the match carries variable bindings;
- left test: the left neighbour is optional and the left environment fails once it is mandatory (the gap is dropped);
- right test: the right neighbour is optional, the right environment fails once it is mandatory, the left bindings are empty, and the gap after that neighbour is not itself left-redundant (so one of two mutually redundant gaps survives).

The readings lost are the quirk's: root `taai` for `ti`, `kaniia` for `kana` (R6) and `ttti` for `t` (R313) in the probe and local fixtures below. No lane grammar and no fpc main fixture loses a reading.

## C# site

`RewriteRuleSpec.MatchSubrule` and `RedundantMatch` (`RewriteRuleSpec.cs`), `NarrowAnalysisRewriteRuleSpec` constructor, `AnalysisRewriteRule` constructor (`removeRedundantDeletionUnapplications && Subrules.Count == 1`), all at machine#655 head a7ee83fd; the option is `Morpher.RemoveRedundantDeletionUnapplications` (3- and 4-argument constructors pass `true`).

## Rust site

`pg-rules/src/rewrite.rs`: `redundant_deletion_gap`, called from `ana_narrow_deletion`; `AnalyzerConfig::remove_redundant_deletion_unapplications` (default on); `pg-parse` `Morpher::with_remove_redundant_deletion_unapplications`; CLI `batch`, `parse`, `serve`.

## Boundary nodes

C# takes the neighbours as raw shape nodes. For the analysis, which runs right to left, the left neighbour is the raw previous node, so a boundary node between the optional segment and the gap is the neighbour, and a boundary is not optional: the left test cannot fire. PanGloss matches environments over segments only. `redundant_deletion_gap` takes a `boundary_before_gap` flag from the shape and skips the left test when one lies between the two segments, which is the C# result. The right neighbour is the matched node, always a segment or the right anchor, so the right test needs no such case. Not replayed on `hc.dll` (no probe grammar has a boundary beside an optional re-inserted segment), and an optional boundary (a deletion whose target is a boundary) is treated as a boundary, not as optional.

## Evidence

Measured on the throwaway prototype (sillsdev/PanGloss `r655-port` report, `batch --threads=1`, `parse_compare.py --multiset --work`), repeated on the PR build (PR body):

| grammar | words | work steps off | on | analysis differences |
|---|---|---|---|---|
| Mbugwe | 1644 | 3.788G (1610 finished in both) | 1.618G (-57.3%) | 0 |
| Aweti | 206 | 33,377,515 | same | 0 |
| Indonesian | 70 | 563,778 | 564,074 (+0.05%) | 0 |
| Amharic | 673 | 8,979,888 | 8,987,463 (+0.08%) | 0 |
| Swahili | 6346 | 23,978,588 | same | 0 |
| Tamil | 6959 | 14,442,357 | same | 0 |

Machine #655 on `hc.dll` built at a7ee83fd agrees on both quirk rows (`kana`, `t`).

## Regression coverage

- `pg-parse/tests/deletion_unapplication_pruning.rs`: the "ti"/"taai" probe grammars with and without the unrelated rule at DelReapps 0, 1 and 2, flag on and off.
- `pg-conformance-fixtures/tests/data/edge-cases/deletion-prune-optional-sites` and `deletion-later-insert-between`: their oracle rows are pre-#655 `hc.dll`, so they replay with the flag off; with it on the tests pin exactly the lost rows (R6 for `kana`, R313 for `t`).
