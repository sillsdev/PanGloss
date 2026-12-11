# 120: A named `<Strata>` move keeps the item in its new stratum; C# leaves it with `Stratum == null`

Kind: behavioural.
Status: accepted-divergence. The director decided on 2026-11-03 not to reproduce the C# result. Reported upstream as [sillsdev/machine#618](https://github.com/sillsdev/machine/issues/618).

## C# behavior

FieldWorks `HCLoader.MoveMatchingItems` (`Src/LexText/ParserCore/HCLoader.cs:509-521`, FieldWorks `adaaa51dc`; the same text at tag `FieldWorks9.3.11`, lines 496-508) runs `target.Add(item); source.Remove(item);` for each item a `<Strata>` name selects (entries, morphological rules, phonological rules, affix templates). Machine `Stratum.cs:47-84` (v3.8.2, and master `25582ca3`) sets `Stratum = this` when an entry, morphological rule or template is added to a stratum and `Stratum = null` when it is removed from one. The Remove runs second, so the item is in the target collection with `Stratum == null`. Phonological rules have no `Stratum` field and move correctly.

Run-verified 2026-12-11 (FieldWorks 9.3.11 `HCLoader` with Machine 3.8.2 and 3.9.6, by the conformance lead), on a project with stem `ka` and suffix `-s`:

- A moved lexical entry (`ka, Morphology`): `Morpher.Synthesize` throws a `NullReferenceException` (`SynthesisStratumRule`, `Morpheme.Stratum.Depth`) for every word that uses it, and `XmlLanguageWriter.Save` throws too.
- A moved morphological rule alone (`-s, Morphology`): no parse difference. `ka` gives 1 analysis and `kas` gives 0, the same as the fixed loader (the suffix stratum runs before the stem's, so `kas` is rightly empty). `XmlLanguageWriter.Save` throws, because the rule has no `Stratum`.
- A moved affix template shares the code path and the `Stratum` handler; it was not run.
- The loader reports no diagnostic in any case.

The fix is to swap the two calls: `source.Remove(item); target.Add(item);` (checked on 9.3.11: `ka` 1, `kas` 1 with both moved and the entry's `Stratum` set, `Save` succeeds). Reported upstream as [sillsdev/machine#618](https://github.com/sillsdev/machine/issues/618).

## PanGloss behavior

`pg-grammar/src/compile/strata.rs` (`create`) moves a named item into the target stratum and rewrites the morpheme's stratum to that stratum's final position. The word parses, with the item applied in the stratum the `Strata` string put it in. Pinned by `custom_strata_move_a_named_entry_and_fold_the_predefined_names` (entry) and `tests/named_strata_move_rule.rs` (a moved rule alone gives the fixed loader's counts, `ka` 1 and `kas` 0).

## Why

Reproducing the C# result would mean reproducing a crash for named lexical entries (and a writer crash for rules and templates), all from the order of two calls in a loader. The string's evident meaning is the placement. The predefined names (`Phonology`, `CompoundRules`, `Templates`, `Clitics`, `Morphology`) use `MoveRules` and are not affected, and PanGloss matches C# there.
