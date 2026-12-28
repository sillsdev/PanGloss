---
status: accepted
---

# A meaning that comes from a combination is its own lexicon entry, linked to its parts

Owner decision, 2026-12-28. Issues #1853, #1854. [0033](0033-word-translation-shows-the-derived-word.md) says when the entry is shown and [0034](0034-word-translation-rules-run-in-four-steps-inside-out.md) how it combines with the other pieces.

## Context

English "constitute" means to make up. Add "-ion" and "constitution" can be a country's founding document, or a person's general health. Both words are built from the same parts, and the parts do not tell you either meaning. Every language has words like this, and they are the largest cause of misleading word translations (#1846).

The meaning has to be stored somewhere. It could sit in wording rules, in a custom field, in a table shipped with PanGloss, or inside a language model. In all of those only the translator benefits.

## Decision

**A meaning the parts do not predict is recorded in FieldWorks as an entry of its own: a complex form, linked to the entries it is built from.** "Constitution" links to "constitute" and "-ion".

- **Its meanings are ordinary senses**, most usual first. "Founding document" and "bodily health" are two senses. If the predictable meaning ("the making up of something") is also in use, it is a sense too.
- **The parts can be anything in the word:** a stem, several stems, derivational affixes, and inflectional ones. If a noun-class prefix or a plural changes the meaning, the entry links to that affix.
- **Its lexeme form is marked abstract** when the grammar already builds the word from those parts. FieldWorks and PanGloss both leave abstract forms out of parsing, so the word keeps one reading. The entry is found through its links, not by its spelling.
- **A predictable word gets no entry.** General rules handle it.
- **Tools suggest and a person decides.** Aligned text can propose words and senses. An entry enters a project only when a person, or the lead of that grammar, approves it.

| The meaning changes with | It is recorded as |
|---|---|
| Any affix, or a second stem | A complex form linked to those parts |
| An irregular form ("was", "me") | An irregular-form type with its tense, person or case |
| A fixed phrase | A complex form linked to its words |
| The surrounding text | Senses of one entry, in the order the lexicon gives them; the others stay one step away |

**PanGloss reads these entries and never invents a meaning.** It imports complex forms with their links and senses, matches them to a parse, and returns every sense as a possible reading. ADR 0033 says which comes first.

**Division of work** ([0027](0027-deployable-tech-lives-in-pangloss.md)): PanGloss reads and shows the entries. Motif finds, drafts, checks and writes them.

## Not chosen

- **Wording rules or a regular expression on a gloss.** They would serve only the translator. No case found so far needs one; the table above covers them. Reopen this if real words turn up whose meaning depends on spelling alone.
- **A shared table of derived meanings shipped with PanGloss.** Tried in #1846: it changed few words and could not know a project's own words.
- **An ordinary stem entry.** The word would then parse twice. In one trial, 20 such entries gave 2,650 word forms a second reading; the same entries marked abstract gave none.

## Consequences

- The work of improving translation improves the dictionary. Dictionaries, interlinear text and parsing tools can all use the same entry.
- Results depend on how complete the lexicon is. Without an entry, a word that cannot be expressed is shown as a literal reading and marked uncertain.
- An affix that comes in singular and plural forms, such as a pair of noun classes, needs an entry for each.
- Import must keep complex-form links, sense order and irregular-form features, and an abstract form must stay out of the parser.
- Not yet checked: how the FieldWorks application displays a complex form with an abstract lexeme form. That check comes before the first public project that contains one.
