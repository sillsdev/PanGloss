# 139: hc.dll excludes from a group of inflection classes only a word carrying every excluded class; PanGloss excludes a word carrying any one

Kind: behavioural (C# defect, sillsdev/machine#668, confirmed reference defect).
Status: temporary: remove when machine#668 / PR machine#669 reaches the oracle pin. Then delete this entry. Upstream: sillsdev/machine#668 (fixed by PR `sillsdev/machine#669`, merged on `sillsdev/machine` `master`; awaits `fpc` `reference.commit` / PanGloss oracle pin refresh, `sillsdev/fieldworks-parser-conformance#224`) and the suite case named below in sillsdev/fieldworks-parser-conformance (fpc#126 at 3c3f3873), whose `status.yaml` `reference-defect` rows give the intended answers. Owner decision 2026-12-02: PanGloss gives the answer a fixed Machine will give.

Reference-defect rows: `edge-cases/excluded-classes-any-of` (`bok`, `dok`, `bak`, `dak`, `myk`, `nyk`, `muk`, `nuk`) (sillsdev/machine#668).

## Decision

FieldWorks defines a rule's Excluded Properties as "none of these" (LibLCM `ExclRuleFeats`). `HCLoader.LoadLanguage` puts every inflection class in one `MprFeatureGroup` with `MatchType.Any`, and a stem carries one class. `MprFeatureSet.IsMatchExcluded` tests an Any group with `group.All(have.Contains)`, so a rule that excludes classes A and B excludes only a word carrying both, which no stem does, and the rule rewrites `bak` and `dak` as if nothing were excluded. A parent class is written with its subclasses, so excluding it excludes nothing either. The fix is `group.All` to `group.Any` (`MprFeatureSet.cs:86`).

PanGloss excludes a word from an Any group when it carries any excluded member of the group, the same test it uses for ungrouped features and `All` groups (`mpr_match`, `(Any, excluded)` is `!bucket.overlaps(have)`). The required side is unchanged: an Any group is satisfied by one member. The gate observer reports the carried members as the blocked ones.

| word | hc.dll today | PanGloss (intended) |
|---|---|---|
| `bok`, `dok` (`prAO` excludes classes A and B) | `BAK\|bok`, `DAK\|dok` | no parse |
| `bak`, `dak` | no parse | `BAK\|bak`, `DAK\|dak` |
| `myk`, `nyk` (`prUY` excludes P and P1) | `MUK\|myk`, `NUK\|nyk` | no parse |
| `muk`, `nuk` | no parse | `MUK\|muk`, `NUK\|nuk` |
| controls `gok`, `bek`, `dik`, `bik`, `dek` | same | unchanged |

## C# site

`MprFeatureSet.IsMatchExcluded` (`MprFeatureSet.cs:72-96`), line 86.

## Rust site

`pg-grammar-model/src/model.rs`, `mpr_match`; every caller (`Grammar::mpr_group_ok`, `pg-rules` `gates::mpr_check`, `dead.rs`, the lookup replay) goes through it.
