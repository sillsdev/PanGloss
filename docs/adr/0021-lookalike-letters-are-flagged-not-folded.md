---
status: accepted
---

# Look-alike letters are flagged with a verified fix, never silently folded

Owner decision, 2026-12-09 (Speller 1.0 R1 Q2). Refs #1051, #1057 and #1056. Research: UTS #39 (security mechanisms), UAX #15 (normalization).

## Context

Text often mixes scripts by accident: a Cyrillic а inside a Latin word looks right and fails every search
and concordance. UTS #39 provides confusable skeletons for detecting this, and says plainly that they are
not a normalization. No surveyed spell checker auto-converts look-alike letters. Normalization to NFC is a
different matter and is always done (it changes no letters).

## Decision

- A look-alike is never silently folded or accepted. A word that holds characters outside the language's
  inventory (exemplar characters plus the grammar's character tables, per the #1051 design comment) is only repaired by a candidate.
- Each such character is mapped to the inventory character with the same UTS #39 skeleton. If the mapped
  word is accepted by the language's Spelling source, the verdict is `wrong-script`, its own status, with a
  `fix` listing the word and each change (position, from, to).
- `suggest` returns the same fix first, with kind `script` and zero cost.
- A character outside the inventory with no look-alike leaves the word misspelled or not recognized.
- Matching uses NFD internally; only NFC and NFD are used for normalization, never NFKC or NFKD.
- The fix is applied by the client, one word at a time or all at once. The fix is only offered when verified.

## Owner decisions, 2026-12-10

- Q1: each change's `at` counts code points in the word as sent (NFC, NFD or mixed); the echoed `word` is NFC.
- Q2: a look-alike in a script the inventory uses (Latin ɑ, ſ, dotless ı) stays `misspelled` in 1.0, with no fix and no hint; `suggest` finds it as an ordinary edit. To be revisited with data.
- Q3: when a mixed word's script fix is not accepted, `suggest` searches edits from the swapped word. Swaps cost nothing and are listed in each suggestion's `changes`.
- Q4: a `misspelled` word holding a foreign letter with no look-alike carries `foreignLetters` (position, letter, script) so a host can name it.
- The mapping applies to words the grammar's language turns down: `misspelled`, and `incomplete` with only `invalid_shape` (a letter outside the grammar's character tables always gives that). The hint covers the same two.
- Only the grammar's language has an inventory; a dictionary source gets no fix, no hint and no script tier, as it gets no case or diacritic tier from `suggest`.

## Alternatives considered

- Fold look-alikes silently before checking: the text stays wrong in the file while the checker says nothing.
- Report as plain misspelled: the spelling is right and the user gets no hint of what is wrong.
- Apply the fix automatically: a person must decide to change their text.

## Consequences

- A wrong-script word is counted and shown separately from misspelled words.
- Checking maps characters only for words that were otherwise rejected, so it costs nothing for accepted words.
- Detection depends on a language inventory; a language with none flags nothing as wrong-script.
- An invalid-character verdict and a project-wide replace are later work.

Related: [text intake, normalization, and prefiltering](0024-text-intake-normalization-and-prefiltering.md) and
[modular warm runtime and pluggable ranking](0025-modular-warm-runtime-and-pluggable-ranking.md).
