# 140: PanGloss skips redundant deletion re-insertions, ahead of the pinned `hc.dll`

Kind: behavioural (a speedup; on its own it removes quirk readings, and with the default deletion star of [141](141-deletion-star.md) it drops none; the C# change is `sillsdev/machine#655`, merged on `sillsdev/machine` `master`).
Status: superseded in effect by [141](141-deletion-star.md): with the star the pruning is exact and drops no reading (the readings listed below are found again). Kept because the pruning stays and `fpc` `reference.commit` / the PanGloss oracle pin have not moved past `sillsdev/machine#655` yet (`sillsdev/fieldworks-parser-conformance#224`). Original status: temporary: remove when `sillsdev/machine#655` reaches the oracle pin. Then delete this entry; the flag stays. Upstream: `sillsdev/machine#655` (merged on `sillsdev/machine` `master`), PanGloss #874. Owner decision 2026-12-04: on by default, with a setting to turn it off.

## Decision

`EngineConfig::redundant_deletions` and the CLI flag `--remove-redundant-deletion-unapplications[=true|false]` (default true) implement Machine's `RemoveRedundantDeletionUnapplications`. With it on, PanGloss gives the answer a Machine that has merged #655 gives, ahead of that merge. With it off, PanGloss gives the answer of Machine before #655 (`hc.dll` at the current pin). The paragraphs below describe the pruning on its own, without the star.

HermitCrab unapplies a deletion rule once per position (`AnalysisRewriteRule`: a `Simultaneous` pass, repeated `1 + DeletionReapplications` times). The number of positions depends on the optional nodes other rules' unapplications created, so an unrelated rule can add the position that lets one root come back with a deleted segment doubled: `ti` also reads as `taai` (`a -> 0 / t _ V`) only when a rule such as `p -> 0 / _ i` is in the grammar. The HermitCrab maintainer calls that "just an accident" (machine#655, comment of 2026-11-30). FieldWorks' intent is the one-per-position bound plus `DeletionReapplications` for repeats (fpc ADR 0011 grades on the intended answer, not on the accident). #655 drops the accident readings; PanGloss finds them again through the star, which the grammar licenses without the unrelated rule.

Not a reference-defect row: nobody has confirmed a Machine defect, and the pinned suite has no `status.yaml` row for it. The two local fixtures that carry the quirk rows replay with the flag off (below).

## What is dropped

A re-insertion of the deleted segment at one gap, when the match holds only by skipping an optional neighbour (the environment fails once that neighbour is mandatory) and the gap on the other side of the neighbour builds the same candidate. Machine's exact condition, ported as `redundant_deletion_gap`:

- only a rule with one subrule and a one-node left-hand side (Machine: `subrule.Rhs.IsEmpty && lhs.Children.Count == 1`, and `_rule.Subrules.Count == 1`);
- never when the match carries variable bindings;
- left test: the left neighbour is optional and the left environment fails once it is mandatory (the gap is dropped);
- right test: the right neighbour is optional, the right environment fails once it is mandatory, the left bindings are empty, and the gap after that neighbour is not itself left-redundant (so one of two mutually redundant gaps survives).

The readings lost are the quirk's: root `taai` for `ti`, `kaniia` for `kana` (R6) and `ttti` for `t` (R313) in the probe and local fixtures below. No lane grammar and no fpc main fixture loses a reading.

## C# site

`RewriteRuleSpec.MatchSubrule` and `RedundantMatch` (`RewriteRuleSpec.cs`), `NarrowAnalysisRewriteRuleSpec` constructor, `AnalysisRewriteRule` constructor (`removeRedundantDeletionUnapplications && Subrules.Count == 1`), merged in `sillsdev/machine#655`; the option is `Morpher.RemoveRedundantDeletionUnapplications` (3- and 4-argument constructors pass `true`).

## Rust site

`pg-rules/src/rewrite/deletion/deletion_unapply.rs`: `redundant_deletion_gap`, called from `unapply_deletion`; `AnalyzerConfig::remove_redundant_deletion_unapplications` (default on); `pg-parse` `EngineConfig::redundant_deletions`; CLI `batch`, `parse`, `serve`.

## Boundary nodes

C# takes the neighbours as raw shape nodes, and a boundary node in a word shape is optional (`CharacterDefinitionTable`: `Optional = Type == Boundary`). For the analysis, which runs right to left, the left neighbour of the gap is the raw previous node. PanGloss's insertion lands just before the next segment, past any boundary, so a boundary between the last segment and the gap is exactly that raw neighbour. PanGloss matches environments over segments only and cannot give a boundary neighbour the C# test, so `redundant_deletion_gap` takes a `boundary_before_gap` flag from the interval between the site node and the next segment (`boundary_between(node, next)`) and skips the left test there. That can only keep a gap C# might drop: PanGloss prunes less, never more, next to a boundary.

The second-gap check (`!fails_mandatory(segs, gap, true)`) is the C# `!RedundantMatch(Left, rightNode, ...)` on the matched right node itself, which is a segment or the right anchor in both, so it needs no boundary case. The right test needs none either. Pinned by `pg-rules/tests/rewrite_gate.rs`: `pruning_drops_the_gap_after_an_optional_neighbour_that_breaks_the_left_environment` (no boundary: 1 re-inserted `a`) and `pruning_keeps_the_gap_when_a_boundary_sits_between_the_optional_segment_and_the_gap` (boundary: 2; with the exemption removed it gives 1 and fails). Not replayed on `hc.dll` built at a7ee83fd: no probe grammar there has a boundary beside an optional re-inserted segment, and the replay was not built. An optional boundary (a deletion whose target is a boundary) is treated as a boundary.

## Why the pruning stays exact under the any-number star

[141](141-deletion-star.md) gives a place one star. The pruning skips a gap only when the gap on the other side of an optional neighbour builds the same candidate; that retained gap receives the same star, and the neighbour between them is optional, so every shape the skipped gap could build (any number of copies) the retained gap builds as well. A reading lost to the pruning would need a shape only the skipped gap makes, and there is none. The four fpc deletion-cell grammars at DelReapps 0 to 3 and the pruning tests in `pg-parse/tests/deletion_unapplication_pruning.rs` pin it, with the flag on and off.

## Evidence

Measured on the PR build against f158cbd3f (`batch --threads=1 --work-columns --word-timeout-ms 120000`, `parse_compare.py --multiset --work`, Linux, provisional; the Windows counter comparison was not done):

| grammar | words | work steps off | on | analysis differences |
|---|---|---|---|---|
| Mbugwe | 1644 | 5.121G | 3.339G (-34.8%) | 0 on the 1617 that finished in both; 27 were memory-capped off and answer on |
| Aweti | 206 | 33,377,640 | same | 0 |
| Indonesian | 70 | 563,778 | 564,074 (+0.05%) | 0 |
| Amharic | 673 | 8,979,903 | 8,987,478 (+0.08%) | 0 |
| Swahili | 6346 | 23,990,677 | same | 0 |
| Tamil | 6959 | 14,442,357 | same | 0 |

Memory-capped Mbugwe words fall from 32 to 5. A review re-ran 6 of the 27 with the flag off at a 16 GB cap: 5 gave the same analyses and `mindeshi` timed out at 300 s, so the other 22 are unverified. Machine #655 on `hc.dll` built at a7ee83fd agrees on both quirk rows (`kana`, `t`). The `edge-cases/truncate-morphotactic` fixture ("a": 2 parses, "ga": 5) gives the same signatures with the flag on, off and on the pre-change build.

## Regression coverage

- `pg-parse/tests/deletion_unapplication_pruning.rs`: the "ti"/"taai" probe grammars with and without the unrelated rule at DelReapps 0, 1 and 2, flag on and off.
- `pg-conformance-fixtures/tests/data/edge-cases/deletion-prune-optional-sites` and `deletion-later-insert-between`: their oracle rows are pre-#655 `hc.dll`, so they replay with the flag off; with it on the tests pin exactly the lost rows (R6 for `kana`, R313 for `t`).
