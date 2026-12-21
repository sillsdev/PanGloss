---
status: accepted
---

# Deployable technology lives in PanGloss; grammar building lives in Motif

Owner decision, 2026-12-21. This is a new ADR, not an addendum: it sets a rule across
[ADR 0024](0024-text-intake-normalization-and-prefiltering.md),
[ADR 0020](0020-one-spelling-source-per-language.md) and
[ADR 0022](0022-cost-table-format-and-no-keyboard-logic.md) rather than amending one of them.
Motif records its side as
[Motif ADR 0049](https://github.com/sillsdev/motif/blob/main/docs/adr/0049-deployable-tech-lives-in-pangloss-and-grammar-building-lives-in-motif.md);
the two ADRs state the same rule.

## Context

PanGloss now does full spelling correction. The owner wants the deployable technology
embedded in PanGloss and the grammar-building technology in Motif. An earlier rule
(2026-12-15) already said the same for apps: caches, staging, warm-up and the added-words
format live in PanGloss, and apps such as Vern are plumbing and UI only.

## Decision

- **PanGloss owns everything a deployed app needs:** text intake and normalization policy,
  tokenizing, script/language/non-word classification, parsing, spelling and suggestions,
  caches, the user-word format, and run-time statistical or phonetic text tools.
- **Motif owns building grammars:** Proposals, Trials, the Guide, the FieldWorks project and
  store, and corpus reports for authors.
- Motif calls PanGloss for deployable behaviour and never re-implements it. It keeps only
  Unicode NFD for its own store keys.
- **The test:** would Vern, Paratext or a web app need it? Then it belongs in PanGloss.

## Consequences

- New deployable behaviour is built in PanGloss crates and exposed through the service and
  CLI contract; a Motif need for it is an issue here, not a Motif copy.
- Motif code that duplicates intake, normalization, classification or spelling logic is
  removed in favour of a PanGloss call.
- Apps stay thin: no cache, staging, warm-up or user-word format logic in them.
- Caches split by what they are keyed on. A **deployable cache** (keyed by word form and the
  grammar, pack or parser, with no project behind it) is always PanGloss's. **Corpus analysis**
  (one linguist's occurrences bound to a project and document) is Motif's, kept in the Motif
  store (Motif ADR 0024 D10). See `CONTEXT.md`.
