# Bad-grammar drop paths

Detail moved out of [ADR 0018](../adr/0018-bad-grammars-degrade-and-warn.md) when it was trimmed.

## Row e, site by site (FieldWorks `HCLoader.cs` line, then the PanGloss drop path):

| HCLoader | Form | PanGloss |
|---|---|---|
| 773, 849 | stem allomorph of a stem or variant entry | `lexicon.rs` `reject(ALLOMORPH_UNSEGMENTABLE)`; the entry drops only when no allomorph is left |
| 1122 | circumfix prefix and suffix pairing | `affixes.rs` circumfix expansion, `reject_with_source(ALLOMORPH_UNSEGMENTABLE)` for the failing half |
| 1149 | affix-process allomorph (an insert text that cannot be segmented fails the process build) | `affixes.rs` process build, `reject(ALLOMORPH_PROCESS_BUILD_FAILED)` (`grammar.allomorph.process-build-failed`) when no pass builds; it is the process path's own code, not `grammar.allomorph.unsegmentable` |
| 1181, 1204 | form-based affix or stem-as-affix allomorph, per environment | `affixes.rs` rule-form build, same reject; an environment whose own literal cannot be segmented is `ENVIRONMENT_INVALID` (d1); the form is built once per environment, so a form that cannot be segmented records one `ALLOMORPH_ENVIRONMENT_BUILD_FAILED` issue for each failing environment (they surface as a single `grammar.allomorph.environment-build-failed` warning), then rejects with one `ALLOMORPH_UNSEGMENTABLE` warning when every environment failed |


## Remaining refusal paths

PanGloss #695 walked each refusal path left after #684 against FieldWorks origin/main `HCLoader.cs`.

Converted to a drop and a warning:

| Path | Now | HCLoader |
|---|---|---|
| rule-build reference that resolves to nothing (`RULE_BUILD_FAILED`) | the node is dropped, `grammar.rule.node-dropped` | `LoadPatternNode` 2367-2437 returns false whatever the cause |
| XML unknown chardef or natural class | dropped as a skipped definition is (a node, an environment, an allomorph) | `m_charDefs` miss returns false, 2367-2437; `TryLoadSimpleContext` 2795-2813 |
| `ENVIRONMENT_UNRESOLVED` (code removed) | the environment is left out and the allomorph keeps a blank environment; one `grammar.environment.invalid` warning (row d1) | a missing environment is skipped like an invalid one, 864-877 and 1227-1245 |
| empty InsertPhones representation | already the allomorph drop: `grammar.allomorph.process-build-failed` | 1437-1452 throws `InvalidAffixProcessException`, caught at 1153; an empty `ContentRS` adds no step (the extractor does the same) |

Deliberate refusals, kept under ADR 0001. Each is a load error, not silent recall loss. The fwdata importer also refuses a dangling object reference of any kind as a fatal issue (a corrupt project, the malformed-input case in Scope); that importer check is outside #695.

- **An unresolved feature constraint on a rule (`FEATURE_CONSTRAINT_UNRESOLVED`, `..._PHON_FEATURE_UNRESOLVED`).** Same reason: a constraint is a live object of its rule naming a real feature. HCLoader names every constraint (2055-2060) and would throw when a context used a broken one (2817-2821).
- **A node that uses a feature constraint the rule cannot resolve** (alpha-variable scope errors, or a constraint whose feature is missing). `GetVariables` (2815-2822) does an unguarded `variables[constraint]` and `GetFeature<SymbolicFeature>`, which throw `KeyNotFoundException` out of `LoadRewriteRule`, which has no catch (323). FieldWorks itself fails here, and LCM cannot produce it: a constraint belongs to its rule and names a real feature. The rule fails with `RULE_BUILD_FAILED`.
- **Metathesis switch index that names no element, or two switches naming one**, and any other `RULE_BUILD_FAILED` structural error. `GetStrucChangeIndices` derives the indices from the rule's own contexts, so they cannot disagree; a missing switch node is the dropped-rule case (row c of the drop table above).
- **XML `min` or `max` that is not an integer.** LCM stores them as integers; this is a malformed attribute value, in the same class as unparseable XML (see Scope), not a reference with something to degrade to.

