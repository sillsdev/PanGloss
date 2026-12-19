# 145: generate keeps compounding rules apart that join the same shapes with different output parts of speech or member forms; hc.dll merges them

Kind: behavioural (generate only; parse matches hc.dll).
Status: temporary: remove when sillsdev/machine#700 lands and the oracle pin moves past it. Then delete this entry. Upstream: sillsdev/machine#700 (open); PanGloss #1142, PR #1336; suite parse-only guard `edge-cases/fieldworks-compound-rules`.

No `Reference-defect rows:` line: `fieldworks-parser-conformance` checks `ParseWord` only and does not run `GenerateWords`, so `status.yaml` carries no row for this defect (`edge-cases/fieldworks-compound-rules` `README.md` records `sillsdev/machine#700` on cells `crE5`/`crE6` and `crE7`/`crE8`).

## Decision

When two endocentric compounding rules in the same stratum join the same head and non-head shapes into the same surface shape, but differ in the output part of speech (`OverridingMsa`, e.g., `sameShapeU` vs `sameShapeT` in `edge-cases/fieldworks-compound-rules`, or `posN` vs `posM` in `compound_member_features.rs`) or in the non-head member form they state, a later stratum's affix that requires the second rule's output part of speech must still be able to apply during generation.

In C# HermitCrab, `Morpher.GenerateWords` seeds the compounding slot with a null rule, `Word.MorphologicalRuleApplied` never records the compounding rule in `_mruleApps`, and `Word.ValueEquals` omits the syntactic feature structure. As a result, when two compounding rules yield the same surface shape after the compounding stratum, C# merges them into one word carrying only the first rule's output part of speech, so `GenerateWords` loses a word that its own `ParseWord` accepts (`sillsdev/machine#700`, confirmed by running C# at the pinned Machine).

PanGloss records the compounding rule on the consumed compound member (`member.trail.push(Some(id), None)` in `guided_synth`), keeping the `mrule_app_index` exempt, so `WordKey` keeps compounds built by different rules apart across strata and `generate` produces every word that `parse` accepts regardless of rule order in the stratum.

## C# site

`Morpher.GenerateWords` (seeds a null rule for a compounding non-head), `Word.MorphologicalRuleApplied` (does not append compounding rules to `_mruleApps`), `Word.ValueEquals` (does not distinguish syntactic feature structures when merging stratum outputs); tracked in `sillsdev/machine#700`.

## Rust site

`rust/crates/pg-rules/src/stratum/synthesis_slots.rs` (`guided_synth`, line 388, pushing `Some(id)` onto the consumed member's `trail`); `rust/crates/pg-rules/src/word.rs` (`Word`, `WordKey`, `non_heads_mut`).

## Verification

- `rust/crates/pg-parse/tests/compound_member_features.rs`: `generation_keeps_rules_that_differ_only_in_output`, `generation_keeps_nested_rules_that_differ_only_in_output`, `generation_applies_one_rule_twice`, `analysed_members_carry_only_the_compounding_rule`.
- `conformance/edge-cases/fieldworks-compound-rules`: `ParseWord` guard for `crE5`/`crE6` (`zumiveponi`, `zumivepo`) and `crE7`/`crE8` (`wisuhadoni`, `wisuhado`) across both stratum orders; `README.md` documents `sillsdev/machine#700` for `GenerateWords`.
