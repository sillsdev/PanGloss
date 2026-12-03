---
status: accepted
---

# Semantically bad grammars degrade to the smallest unit FieldWorks drops, and warn once per drop

Owner decision, 2026-12-01, relayed by the conformance lead and restated 2026-12-02: "bad grammars" that are syntactically correct but semantically wrong gracefully degrade and warn. Do what FieldWorks does and warn; a load never fails on bad data. Refs #640 and #684.

## Context

FieldWorks' `HCLoader.cs` does not throw on a dangling reference. It skips the item, and anything that refers to a skipped item is skipped with it. `sillsdev/machine` and PanGloss loaded the same grammar by failing the whole load (#640 began with a duplicate phoneme representation). A user with one bad natural class got no parser.

## Decision

### Scope

The rule covers grammars that parse (valid XML, or a readable fwdata project) but hold semantically broken references or values. It narrows nothing in ADR 0014: only constructs a FieldWorks project can create are in scope.

Malformed input is out of scope. Unparseable XML or a corrupt fwdata file still fails the load with a typed load error today, and keeps doing so: there is nothing to degrade to.

### The rule

When PanGloss meets a semantic defect it:

1. degrades the smallest unit FieldWorks HCLoader would degrade;
2. keeps loading;
3. emits one structured warning per drop.

Anything that refers to a skipped item is dropped exactly as HCLoader drops it. Where FieldWorks and machine disagree, follow the documented resolution (row c below).

### Drop table (PanGloss #684; line numbers are FieldWorks origin/main `HCLoader.cs`)

| Row | Defect | Dropped | Kept |
|---|---|---|---|
| a | natural class names a missing phoneme (2838-2877) | the whole class | the rest of the grammar |
| b | rewrite rule node names a missing class, phoneme or boundary (2363-2437, 2086-2142) | that node | the rule; a sequence survives while one member does; an iteration whose member drops is dropped |
| c | metathesis rule loses a switch node | the whole rule (machine #665; FieldWorks LT-22930 to follow) | |
| d1 | allomorph environment names a missing item (1234-1320) | that environment | the allomorph, with a blank environment when any required one is invalid |
| d2/d3 | affix-process input or output names a missing item (1397-1465, 1153) | the allomorph | the entry |
| e | allomorph form cannot be segmented against the phoneme inventory (`InvalidShapeException`; PanGloss #709) | the allomorph, `grammar.allomorph.unsegmentable`; an unsegmentable environment form drops only that environment as row d1 does, under `grammar.environment.invalid` | the entry, and the load |

Row e, site by site (FieldWorks `HCLoader.cs` line, then the PanGloss drop path):

| HCLoader | Form | PanGloss |
|---|---|---|
| 773, 849 | stem allomorph of a stem or variant entry | `lexicon.rs` `reject(ALLOMORPH_UNSEGMENTABLE)`; the entry drops only when no allomorph is left |
| 1122 | circumfix prefix and suffix pairing | `affixes.rs` circumfix expansion, `reject_with_source(ALLOMORPH_UNSEGMENTABLE)` for the failing half |
| 1149 | affix-process allomorph (an insert text that cannot be segmented fails the process build) | `affixes.rs` process build, `reject(ALLOMORPH_PROCESS_BUILD_FAILED)` (`grammar.allomorph.process-build-failed`) when no pass builds; it is the process path's own code, not `grammar.allomorph.unsegmentable` |
| 1181, 1204 | form-based affix or stem-as-affix allomorph, per environment | `affixes.rs` rule-form build, same reject; an environment whose own literal cannot be segmented is `ENVIRONMENT_INVALID` (d1); the form is built once per environment, so a form that cannot be segmented records one `ALLOMORPH_ENVIRONMENT_BUILD_FAILED` issue for each failing environment (they surface as a single `grammar.allomorph.environment-build-failed` warning), then rejects with one `ALLOMORPH_UNSEGMENTABLE` warning when every environment failed |

PanGloss #644 earlier set the same rule for a duplicate phoneme or boundary representation: warn, first wins.

### Warnings are structured

Each drop is a structured diagnostic, never bare stderr (#642). It is queryable through MCP and serve and appears in `--diagnostics-out`, and it names its subject. Codes include `grammar.rule.node-dropped`, `grammar.environment.invalid`, `grammar.allomorph.process-build-failed` and `grammar.rule.build-failed`. A drop that cascades (a dropped class empties a rule node) warns once for the drop, not once per dependant.

### Other engines

machine #665 (drop and warn instead of throwing) and FieldWorks LT-22930 (add the missing warnings) bring the other engines in line. Until they land, a divergence from machine is a ledger entry citing this ADR.

### Conformance

A drop changes analyses only for a grammar that has a bad reference, so no suite grammar covers it today. Fixtures follow under #686, once fpc `dup-representation-warn` is re-derived. Per CLAUDE.md, an analysis change needs a fixture; the unit tests in #684 do not replace it.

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

## Consequences

- A load never fails on a semantically bad grammar, except through the deliberate refusals listed above.
- Users see what was dropped, per item, instead of a missing parser. Recall loss from a drop is visible, not silent, which is ADR 0001's requirement.
- A new load-time check chooses a drop and a warning by default. A refusal needs its own ADR section.

Related: `docs/adr/0001-honest-capability-boundary.md`, `docs/adr/0014-fieldworks-producible-scope.md`.
