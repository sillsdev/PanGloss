# gh-748: equal and overlapping allomorph environments blocked by environment order

Kind: behavioural (pending C# reference defect, `sillsdev/machine#748`, parts 2 and 3).
Status: temporary (pending): PanGloss currently reproduces HermitCrab's order-sensitive disjunctive check on these seven rows, which are listed in `PENDING_REFERENCE_DEFECT_ROWS`. Remove this entry when `sillsdev/machine#748` lands and the oracle pin moves past it (or update it once PanGloss implements the intended behavior).
Reference-defect rows: `edge-cases/disjunctive-recheck` (sillsdev/machine#748; words `ôóòõ`, `úøúα`, `ûøþýøc`, `θøγη`, `κøδη`, `гуфп`, `гуфа`, all pending in `PENDING_REFERENCE_DEFECT_ROWS`).

## What differs

Under `sillsdev/machine#748` parts 2 and 3 (fpc#332, fpc#342; owner ruling `https://github.com/sillsdev/machine/issues/748#issuecomment-8205876282`), allomorphs whose environment sets are equal or overlap should both be allowed in a shared environment instead of an earlier allomorph blocking a later one based on environment list order. HermitCrab at the pinned commit returns no parse for these seven words, and PanGloss currently does the same (`[]`).

## C# site

`Allomorph.IsWordValid` (`Allomorph.cs`) and `SynthesisAffixProcessRule` (`SynthesisAffixProcessRule.cs:234-242`).

## Rust site

`pg-rules/src/validity.rs` (disjunctive-recheck loops) and synthesis affix allomorph selection.
