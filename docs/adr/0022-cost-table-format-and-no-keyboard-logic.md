---
status: accepted (the "PanGloss holds no keyboard logic" part is superseded by ADR 0023; the table format stands)
---

# The `pangloss.costTable/1` format, and PanGloss holds no keyboard logic

Owner decision, 2026-12-09 (Speller 1.0 R4 Q20 and R5 Q23, Q24). Refs #1058, #1052 and #1056. Design: `docs/design/speller-1.0.md`.

## Context

Suggestion order improves when a likely keyboard slip beats an unlikely edit. Keyboards are varied: CLDR
layouts, Keyman keyboards with deadkeys and sequences, phones. Putting that in PanGloss would couple a
parser to keyboard formats. The owner asked for a standard cost-table format instead. The same shape suits
typing data and the #919 cascade error model later.

## Decision

(Superseded by ADR 0023: PanGloss builds keyboard cost tables.) PanGloss holds no keyboard logic. It consumes a cost table, `pangloss.costTable/1`, which is:

- a sparse weighted-edit table: operations `sub`, `ins`, `del`, `trans`, asymmetric, keyed by grapheme
  (NFC string of a base plus its marks);
- `defaultCosts` for unlisted pairs (sub, ins and del 1.0; trans 0.8);
- `version`, `id` and `source` (`cldr:<layout>`, `keyman:<id>@<version>` or `user`);
- keyboard costs only: diacritic and wrong-script equivalences stay built into PanGloss.

`suggest` takes the table inline and caches it by content hash. It orders candidates by (tier, cost, word), so
edit-1 always precedes edit-2 and the table orders only inside a tier (owner 2026-12-11), returns a `cost` on every
suggestion (required, with a table or without), and takes an optional `maxCost` while `maxEdits`
still counts raw edits. With no table every edit costs 1.0. A table that does not match the schema is a
`bad_request` naming the field. The schema is published under `docs/formats` with a JSON Schema file.
vern builds the table; PanGloss never reads a layout or keyboard file. (Superseded by ADR 0023.)

## Alternatives considered

- Keyboard layouts parsed inside PanGloss: couples the engine to keyboard formats and duplicates vern's work.
- A fixed neighbour list per language: not extensible to Keyman or typing data.
- A dense confusion matrix: large, and most of it is the default.

## Consequences

- Keyboard support grows in vern with no PanGloss release.
- Typing data later converts counts into the same table without a format change.
- The format is versioned, so it can change by a new schema name.
- Diacritic and wrong-script equivalences cannot be tuned through the table.
