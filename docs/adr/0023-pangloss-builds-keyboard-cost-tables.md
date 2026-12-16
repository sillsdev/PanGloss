---
status: accepted
---

# PanGloss builds the keyboard cost table; vern only finds the keyboard

Owner decision, 2026-12-15 (scope note on #1052). Refs #1052, #1058 and #1351. Supersedes the "PanGloss holds no keyboard logic" part of ADR 0022. Design: `docs/design/speller-1.0.md`.

## Context

ADR 0022 had vern build the `pangloss.costTable/1` document from keyboard layouts and send it to PanGloss.
The owner has since set a rule: spelling logic, and the data it needs, live in PanGloss; vern is plumbing.
Key geometry, the cost priors (adjacent substitution, layer slip, indel of a keyed letter) and the CLDR
layout data are spelling logic. Keeping them in vern means a second implementation that PanGloss's own
measurement harness cannot test.

## Decision

- PanGloss constructs keyboard cost tables. It embeds the CLDR release-42 layouts (with the Unicode licence
  file), reads compiled Keyman `.kmx` bytes for base, Shift and AltGr layers, and emits a
  `pangloss.costTable/1` document with `source` `cldr:<layout>` or `keyman:<id>@<version>`.
- vern only finds the project's keyboard (writing-system keyboard, user import), unzips a `.kmp` and sends
  the `.kmx` bytes with the id and version, or a layout id or language tag. It shows the keyboard in status
  and holds the override. PanGloss never reads a project folder or the operating system layout, and never
  opens a `.kmp` archive.
- When no keyboard is known, the default is a US QWERTY table, shown in status and overridable (owner,
  2026-12-09).
- The `pangloss.costTable/1` format, the `suggest` `costTable` input, the content-hash cache and the rule that
  a table orders only inside a tier are unchanged from ADR 0022. Diacritic and wrong-script equivalences
  stay built in and are not in the table.
- The builder is a new serve operation with a CLI twin, added slice by slice under #1052. Each slice is
  measured by `speller_measure` against a typist whose key neighbours come from an independently written
  adjacency fixture, never from the builder under test.

## Alternatives considered

- Leave construction in vern, as ADR 0022 had it: a second copy of the logic, untestable from PanGloss.
- Send the keyboard bytes on every `suggest`: needs a keyboard-hash cache and grows the `suggest` refusal
  table. A separate op that returns the table keeps the one cache.

## Consequences

- vern's `keyboard/` geometry, priors and CLDR data are deleted once the op ships (a vern follow-up).
- The CLDR data adds about 140 KB to the binary.
- The `.kmx` reader parses untrusted bytes in the engine: truncated and hostile input is a `bad_request`,
  never a panic.
