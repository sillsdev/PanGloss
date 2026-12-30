# `pangloss.costTable/1`: weighted edit costs for `suggest`

A cost table tells `suggest` which typing slips are likely. A key next to the one meant is a cheaper edit than
one across the keyboard, so the likely correction is tried first and ranks first. The table holds numbers only:
`suggest` reads no keyboard, layout or typing data. The producer builds the table and the caller sends it inline in
a `suggest` request (`costTable`). Producers are the user, and PanGloss's own keyboard builder (the serve op `keyboardCostTable` and `pangloss keyboard-cost-table`) from a CLDR layout or a
Keyman keyboard (a compiled `.kmx`: base, Shift and AltGr plain keys; deadkeys and sequences are not read yet) (ADR 0023, delivered in slices under #1052; vern only finds the keyboard). The format decision is
`docs/adr/0022-cost-table-format-and-no-keyboard-logic.md`; the schema is [`cost-table.schema.json`](cost-table.schema.json).

```json
{
  "schema": "pangloss.costTable", "schemaVersion": 1,
  "id": "us-qwerty", "version": "2026-12-01", "source": "cldr:en-t-k0-windows",
  "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 0.8},
  "sub": {"e": {"w": 0.3, "r": 0.3}, "a": {"s": 0.3}},
  "ins": {"e": 0.6},
  "del": {"e": 0.6},
  "trans": {"t": {"h": 0.2}}
}
```

## Fields

| Field | Meaning |
|---|---|
| `schema`, `schemaVersion` | Always `pangloss.costTable` and `1`. A reader refuses any other. |
| `id`, `version` | The producer's name and version for the table, 1 to 128 characters each. They are not used to rank. |
| `source` | Where the costs came from: `cldr:<layout>`, `keyman:<id>@<version>` or `user`. |
| `defaultCosts` | The cost of an edit no list names: `sub`, `ins`, `del` (each 1.0 when absent) and `trans` (0.8 when absent). |
| `sub`, `ins`, `del`, `trans` | Sparse lists of costs, below. Absent means empty. |

A cost is a number from 0 to 100. Keys are one grapheme (a base character and its combining marks; letters, apostrophes and tone letters included), NFC,
lowercase. A key that is uppercase, not NFC or more than one grapheme is refused (the search runs on lowercased text, so
such a key could never apply); the refusal for an uppercase key names the lowercase form. Turkish İ is written as its
lowercase: `i` for a `tr` or `az` grammar (whose `I` is written `ı`), else `i` followed by U+0307. A table lists at most 20,000 costs. Only keyboard costs belong here:
case, diacritic and wrong-script equivalences are built into PanGloss and cannot be tuned through the table.

The lists describe the typist's slip, read from the text the person meant:

- `sub[intended][typed]`: the person meant `intended` and typed `typed`.
- `ins[typed]`: the person typed `typed` and meant nothing there (an extra letter). Correcting it deletes the letter.
- `del[intended]`: the person meant `intended` and typed nothing (a missing letter). Correcting it inserts the letter.
- `trans[first][second]`: the person meant `first` then `second` and typed them the other way round.

The lists are asymmetric: `sub.e.w` and `sub.w.e` are separate entries.

## What `suggest` does with it

- Every edit candidate is priced at the sum of its edits' costs. A word reachable by several edit sequences of at most
  `maxEdits` edits carries the cheapest total; `edits` still reports the fewest raw edits.
- Strict tiers. Candidates are ordered by (tier, cost, word): tier 0 is case, script and diacritic variants, tier 1
  is edit-1, tier 2 is edit-2. Every edit-1 candidate comes before every edit-2 candidate whatever the table says;
  the table orders candidates only inside a tier. (Phonetic tiers between them are a later change.) The screen's
  survivors are parsed in that order, and a candidate the screen cannot decide (`undecided`) keeps its place, so a
  deadline or `maxSuggestions` cut loses only the last.
- Every suggestion carries `cost`, lower is better, with a table or without: 0 for a case, script or diacritic
  variant; for an edit the total of its edits' costs. Without a table every edit costs 1.0 (so an edit-2 word costs
  2.0), the tiers order the list as they always did, and inside a tier the order is generation order, not the
  word, so the answer is the one it was before the table existed with `cost` added.
- `maxEdits` counts raw edits as before. `maxCost` (0 to 200, only with a table) drops every edit candidate whose
  total cost is over it, before the screen or the parser see it. The pool keeps the 250,000 cheapest
  edit-2 candidates (by cost, then form; edit-1 is always whole); past that the group's `limits` has
  `cost_candidates_capped` and the group is `complete: false` with `stopReason` `work_limit`. Edit-2 parents are expanded lazily cheapest-first after edit-1 is verified, and generation stops when the request deadline or cancel fires (`cost_generation_stopped`; the group is `complete: false` with `stopReason` `deadline`, or `cancelled`), or once it has made `maxCandidates` unique edit candidates (same limit, `stopReason` `work_limit`). `describe`
  lists the numbers as `costCandidates` and `costTablesKept`.
- **Dictionary languages ignore the table.** A group whose spelling source is a Language Pack dictionary keeps
  Spellbook's own order, ignores `maxCost`. Its suggestions still carry `cost` (0 for case and diacritic variants, 1.0 per edit). The table is still validated.
- The compiled table is cached by a hash of its content, so a client that sends the same table on every request
  pays for compiling once (request validation checks fields and costs directly without building the compiled maps).
  The session keeps eight.

## Refusals

A table that does not match the schema is a `bad_request` naming the field, for example
`"costTable.sub.e.w" must be a number from 0 to 100, not -1`. `maxCost` without `costTable` is a `bad_request`: with no table every edit costs 1.0, which `maxEdits` already bounds, so there is one way to bound the search.
