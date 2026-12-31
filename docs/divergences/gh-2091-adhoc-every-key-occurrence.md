# gh-2091: An ad hoc exclusion is checked at every occurrence of its key; hc.dll checks one

Kind: behavioural (rejects readings hc.dll accepts: an exclusion that applies at a repeated key or a repeated other).
Status: temporary: remove when the Machine change for sillsdev/machine#752 lands and the oracle pin moves past it. Decided in sillsdev/fieldworks-parser-conformance#363; PanGloss #2091.
No `Reference-defect rows:` line yet: the pinned conformance suite predates `edge-cases/adhoc-prohibition-repeated-key`. Name it here when the pin moves.

## What hc.dll does

`MorphCoOccurrenceRule.CoOccurs` stops at the first occurrence of the key met in the scan direction, and `Word.AllomorphsInMorphOrder` keeps one entry per allomorph, so a key that repeats can escape its exclusion.

## Decision

An `exclude` rule fails a word if any occurrence of its key has the others where the rule forbids them, as XAmple does. The scan list holds one entry per rule application or root, so the pieces of a split morph count once (as in C#) and an affix applied twice counts twice. `require` rules, which FieldWorks cannot write, keep the C# answer for a key that occurs once per allomorph.

For `somewhereTo...` and `anywhere` the others are still matched as `CoOccurs` matches them. For `adjacentTo...` they must stand, in order and with nothing between, directly beside that occurrence of the key: `CoOccurs` takes the first matching morpheme in scan order, so with other O and key K, hc.dll passes `[K, O, F, O]` under `adjacentToRight` and `[O, F, O, K]` under `adjacentToLeft`. PanGloss rejects both.

The printed morpheme sequence is unchanged: it keeps the C# one-entry-per-allomorph list. The suite's `kayaka` word, which expects the repeated compounded root twice in the signature, is therefore still answered as hc.dll answers it.

## C# site

`MorphCoOccurrenceRule<T>.CoOccurs` (`MorphCoOccurrenceRule.cs:92-169`), `Word.AllomorphsInMorphOrder` (`Word.cs:127`).

## Rust site

- `pg-rules/src/validity/co_occurrence.rs` (`co_occurrence_rule_ok`)
- `pg-rules/src/word.rs` (`Word::applications_in_morph_order`)
