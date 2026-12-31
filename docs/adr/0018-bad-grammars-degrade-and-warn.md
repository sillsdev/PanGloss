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

Row e covers every site where an allomorph form fails to segment (stem and variant entries, circumfix halves, affix processes, form-based affixes per environment); the per-site table is in [the research note](../research/bad-grammar-drop-paths.md).

PanGloss #644 earlier set the same rule for a duplicate phoneme or boundary representation: warn, first wins.

### Warnings are structured

Each drop is a structured diagnostic, never bare stderr (#642). It is queryable through MCP and serve and appears in `--diagnostics-out`, and it names its subject. Codes include `grammar.rule.node-dropped`, `grammar.environment.invalid`, `grammar.allomorph.process-build-failed` and `grammar.rule.build-failed`. A drop that cascades (a dropped class empties a rule node) warns once for the drop, not once per dependant.

### Other engines

machine #665 (drop and warn instead of throwing) and FieldWorks LT-22930 (add the missing warnings) bring the other engines in line. Until they land, a divergence from machine is a ledger entry citing this ADR.

### Conformance

A drop changes analyses only for a grammar that has a bad reference, so no standard suite grammar covers it. `edge-cases/duplicate-representation-first-wins` and `edge-cases/bad-data-rule-node-skipped-segment` (which folds the related bad-data cells) have landed in the conformance suite at pin `dea01cd` (reference `f444ec0d`, with `machine#665`) and are replayed by `conformance_fixtures_gate`. Per CLAUDE.md, an analysis change needs a fixture; the unit tests in #684 do not replace it.

## Remaining refusal paths

PanGloss #695 walked each remaining refusal path against FieldWorks `HCLoader.cs`. A rule-build reference that resolves to nothing, an unknown XML chardef or natural class, an unresolved environment and an empty InsertPhones representation were converted to a drop and a warning (detail in [the research note](../research/bad-grammar-drop-paths.md)).

Deliberate refusals, kept under ADR 0001, each a load error and not silent recall loss: an unresolved feature constraint on a rule, a node using a constraint the rule cannot resolve (FieldWorks itself throws there and LCM cannot produce it), a metathesis switch index that names no element or two switches naming one, and an XML `min` or `max` that is not an integer (a malformed value, like unparseable XML). The fwdata importer also refuses any dangling object reference as a fatal issue (a corrupt project); that is outside #695.

## Consequences

- A load never fails on a semantically bad grammar, except through the deliberate refusals listed above.
- Users see what was dropped, per item, instead of a missing parser. Recall loss from a drop is visible, not silent, which is ADR 0001's requirement.
- A new load-time check chooses a drop and a warning by default. A refusal needs its own ADR section.

Related: `docs/adr/0001-honest-capability-boundary.md`, `docs/adr/0014-fieldworks-producible-scope.md`.
