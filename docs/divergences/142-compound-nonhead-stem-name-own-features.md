# 142: hc.dll checks a compound non-head root's stem name against the whole word's features; PanGloss checks it against the non-head's own

Kind: behavioural (C# defect, sillsdev/machine#663, confirmed reference defect).
Status: temporary: remove when machine#663 lands and the oracle pin moves. Then delete this entry. Upstream: sillsdev/machine#663 (open) and the suite case `edge-cases/compound-nonhead-stem-name` in sillsdev/fieldworks-parser-conformance (fpc#98), whose `words.yaml` records today's C# rows. Owner decision 2026-12-05: machine#663 is a defect; PanGloss gives the answer a fixed Machine will give (#884).

Reference-defect rows: none yet.

The suite has no `reference-defect` rows for this fixture. Until the conformance lead adds them, the cargo gate excuses `dangilii` and `dagilii` through `pangloss_expectations` in `rust/tools/oracle-conformance-known-divergences.json`, and `rust/tools/known-conformance-divergences.txt` keeps the fixture ID.

## Decision

A non-head compound member is a root that no affix of the word has touched, so its stem name answers to the features it carried into the compound, not to the head's case. `RootAllomorph.CheckAllomorphConstraints` tests `StemName.IsRequiredMatch` and `IsExcludedMatch` against `word.SyntacticFeatureStruct`, the finished word's, for head and non-head roots alike. A lexeme with stem-named allomorphs then loses its default allomorph under any head cell inside its own stem-name region (157 word types in one North Sami project: `sajusdola`, `ávnnasgillii` and the like).

PanGloss decides by the features of the consumed non-head word (`Word::syn_fs` of the entry in `non_heads()`), which is the member's root as it enters the compound. These are the lexical entry's features plus anything the member's own stratum rules added before compounding; the head's inflection is never in them. Head roots keep the whole word's features. The same features serve the required match, the excluded match against the entry's other allomorphs, and the disjunctive re-check of competing allomorphs.

A stem-named non-head allomorph is therefore required-matched against the member's own features: `da` (stem name `snIll`, region case=ill) fits only a non-head that is itself case=ill.

| word | hc.dll today | PanGloss (intended) |
|---|---|---|
| `dangilii` (default allomorph, illative head) | no parse | `LST+GIL+ILL` |
| `dagilii` (stem-named allomorph, illative head) | parses | no parse |
| `dagilma`, `dangilma`, `korgilii` | no parse, parses, parses | no parse, parses, parses |

## C# site

`RootAllomorph.CheckAllomorphConstraints` (`RootAllomorph.cs`), called for every allomorph of the final word from `Morpher.IsWordValid`.

## Rust site

`pg-rules/src/validity.rs`, `stem_name_features` (picks the features by morph record: application 0 is the head root, every folded non-head record sits above it) and `allomorphs_valid_impl`. A non-head not found in `non_heads()` falls back to the whole word's features.

Pinning test: `pg-parse/tests/compound_nonhead_stem_name.rs` (the fixture plus a head entry that stays excluded).
