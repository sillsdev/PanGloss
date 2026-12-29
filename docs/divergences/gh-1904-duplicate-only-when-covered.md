# gh-1904: a candidate stem is dropped as a duplicate only when one that stays covers it

Kind: behavioural (finds readings hc.dll misses).
Status: temporary: remove when the Machine change for sillsdev/machine#749 lands and the oracle pin moves past it.
No `Reference-defect rows:` line yet: the suite's row for `ddeddd` (`edge-cases/class-deletion-reinsertion-strrep`, sillsdev/machine#749) is newer than the pinned suite commit. Name it here when the pin moves, with `edge-cases/nullable-copy-partition-ltr` and `edge-cases/nullable-copy-partition-rtl`, whose rows for `kkb` then name sillsdev/machine#749 too.

Undoing one affix leaves a candidate stem per way it can come off. hc.dll takes two for duplicates when the segments that must be there are equal, and keeps the longer. Optional segments, which a phonological rule may have deleted or inserted, can stand in different places, so a candidate that is no duplicate goes too.

| | |
|---|---|
| Circumfix, root | `p- -p`, `qpp` |
| Word | `ppqppp` (three rules insert a sound each) |
| Rules undone | `(p) p (q) p p (p)`, optional segments in brackets |
| Candidates | `p (q) p`, which can be `pqp`, and `(q) p p`, which can be `qpp` |

Both need `p p`. hc.dll keeps the first and gives `ppqppp` no parse.

## Decision

PanGloss drops a candidate only when one that stays covers it: both need the same segments, and between two of these the optional segments of the dropped one stand in order among those of the other. A deletion star covers any number of equal segments and is covered only by an equal star. Whatever a dropped candidate accepts, the other accepts, so no reading is lost. Segments that are not equal count as different even where one accepts more; the extra candidate costs work and nothing else, since synthesis confirms every reading.

Two segments are equal here when their features and their spelling set are. hc.dll compares the whole feature structure, which also holds its bookkeeping value `Modified`: a sound that undoing a deletion puts back (`NarrowAnalysisRewriteRuleSpec.Unapply`) has none until an iterative rule resets the marks (`Word.ResetDirty`), so it is unequal to the same sound written in the word. PanGloss shapes do not keep that mark, and the two are equal. That can only drop a candidate that another covers, since the mark says nothing about which sounds a segment stands for.

Apart from that mark, this drops only candidates that hc.dll drops too. A prefix or a suffix alone keeps exactly the candidates it kept before, because its candidates all reach one edge of the word and the longer ones cover the shorter. The compounding rules use the same test for the head, and the lexicon-free path for both members.

The first change tried in sillsdev/machine#749 also compares optional segments, but lets a required segment of the longer candidate stand for an optional one of the shorter. That loses the stem `p` from `(p) p p (p)` with the prefix `p-` (the word `pqpppp` in the tests), so neither the corrected change nor PanGloss allows it.

## C# site

`HermitCrabExtensions.Duplicates` and `RemoveDuplicates` (`HermitCrabExtensions.cs`), called by `AnalysisAffixProcessRule`, `AnalysisRealizationalAffixProcessRule` and `AnalysisCompoundingRule`.

## Rust site

`pg-rules/src/morph/duplicates.rs` (`covers`, `push_unless_covered`), called from `morph/analysis_affix.rs` and `morph/analysis_compound.rs`.

## Regression coverage

- `pg-rules/src/morph/duplicates.rs`: every shape of up to six segments, with a prefix, a suffix and a circumfix taken off, in both orders.
- `pg-parse/tests/duplicate_candidates.rs`: the circumfix above and the prefix.
