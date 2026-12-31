# gh-2091: An ad hoc exclusion is checked at every occurrence of its key; hc.dll checks one

Kind: behavioural (rejects readings hc.dll accepts).
Status: temporary: remove when the Machine change for sillsdev/machine#752 lands and the oracle pin moves past it. Decided in sillsdev/fieldworks-parser-conformance#363; PanGloss #2091.
No `Reference-defect rows:` line yet: the pinned conformance suite predates `edge-cases/adhoc-prohibition-repeated-key`. Name it here when the pin moves.

## What hc.dll does

`MorphCoOccurrenceRule.CoOccurs` stops at the first occurrence of the key met in the scan direction, and `Word.AllomorphsInMorphOrder` keeps one entry per allomorph, so a key that repeats can escape its exclusion.

## Decision

An `exclude` rule fails a word if any occurrence of its key has the others where the rule forbids them, as XAmple does. The scan list holds one entry per rule application or root, so the pieces of a split morph count once (as in C#) and an affix applied twice counts twice. `require` rules, which FieldWorks cannot write, keep the C# answer for a key that occurs once per allomorph.

Only the key is anchored at every occurrence. The others are still matched as `CoOccurs` matches them, the first match in scan order, so an `adjacentTo` exclusion can still miss when another morpheme repeats: with others O and key K, `[O, F, K, O, K]` passes `adjacentToLeft` although O stands next to the second K. hc.dll passes it too.

The printed morpheme sequence is unchanged: it keeps the C# one-entry-per-allomorph list. The suite's `kayaka` word, which expects the repeated affix twice in the signature, is therefore still answered as hc.dll answers it.

## C# site

`MorphCoOccurrenceRule<T>.CoOccurs` (`MorphCoOccurrenceRule.cs:92-169`), `Word.AllomorphsInMorphOrder` (`Word.cs:127`).

## Rust site

- `pg-rules/src/validity/co_occurrence.rs` (`co_occurrence_rule_ok`)
- `pg-rules/src/word.rs` (`Word::applications_in_morph_order`)
