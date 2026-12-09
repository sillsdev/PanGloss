---
status: accepted
---

# One spelling source per language: a grammar or a dictionary, never both

Owner decision, 2026-12-09 (Speller 1.0 R2 Q10 and R3 Q18). Refs #1056 and #914. Design: `docs/design/speller-1.0.md`.

## Context

A language can have a grammar (the project's own morphology) and a published Hunspell dictionary. Asking
both and accepting a word if either accepts gives an answer nobody can explain: the user cannot tell which
source to fix, wording ("not recognized" against "misspelled") has no single source to follow, and the two
disagree on words a grammar deliberately leaves out.

## Decision

Each language has exactly one Spelling source: a grammar or a dictionary.

- The default is the grammar if the project has one, else a Hunspell dictionary, else unchecked (quiet).
- vern can override it per language.
- A session refuses a second source for a language it already holds, with an error that names both.
- Every check and suggest answer names its source.
- Across different languages the existing order and any-accept rule are unchanged.

## Alternatives considered

- Both sources, accept if either accepts: hides grammar gaps behind the dictionary and makes provenance
  unclear.
- Both sources, accept only if both accept: a dictionary rejects most vernacular words, so nothing passes.
- Merge the dictionary into the grammar: out of scope and breaks the rule that a grammar is the project's own account.

## Consequences

- Wording and suggestions follow one source, so they can be explained.
- A project with a grammar never gets dictionary coverage for that language; to use the dictionary the user
  overrides the source.
- Multi-pack sessions (#914) need a per-language source table.
