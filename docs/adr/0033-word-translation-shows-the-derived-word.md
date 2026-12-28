---
status: proposed
---

# A word translation shows the derived word, and a small general layer does the rest

Date: 2026-12-28. Issues #1853, #1846, #1854. Where the meanings live: [0035](0035-a-combined-meaning-is-its-own-lexicon-entry.md).

## Context
Many derived words mean something their pieces do not say. The meaning belongs in the project's lexicon as a derived-word entry. The translator still has to choose between that entry and the pieces, and put person, tense and number around it.

## Decision
The translator reads top to bottom and stops at the first rule that fits.

| | When | It shows |
|---|---|---|
| 1 | A person glossed this analysis of the word, and approved the analysis | That gloss |
| 2 | An approved entry covers the stem and some or all of its derivational affixes | The derived word, always. The entry covering most pieces wins |
| 3 | No entry, and general grammar can express every piece | The composed phrase |
| 4 | No entry, and some piece cannot be expressed | A grouped, hyphenated literal reading, marked uncertain |

**A person's gloss belongs to one analysis.** FieldWorks keeps it there, not under the word. It goes first, and the word's other analyses keep their own readings.

**The derived word replaces the pieces it covers.** With "hit" + reciprocal = "fight", a past plural prints "they fought", never "they hit each other". The interlinear line already shows the pieces, so the translation does not repeat them.

**Pieces outside the entry still count.** Inflection goes on the derived word ("they were fighting"). A further derivation applies to it ("make them fight").

**A live literal meaning is a sense.** If the word is also used literally, the entry lists that sense too. The translator never guesses it.

**Best reading first, the rest one step away** (owner, 2026-12-28). A word can have several analyses, and an analysis can have several senses. Each combination gets its own text. The translator returns all of them in order: the best one prints, and a "…" after it opens the others, each with its analysis, so a reader sees why the text differs.
- Readings with the same English text are one line, listing the analyses that give it. "…" appears only when another reading says something different in English.
- Between different entries, the reading with the fewest pieces comes first, then entry order in the lexicon. Among forms of one entry, such as "to write" and "they write", the form that is most common in the language comes first, then sense order (owner, 2026-12-28). The counts come from aligned text and are kept per meaning of the affixes, so they hold no words and also serve words never seen in text.
- Counting how common each sense or word is, across entries, was measured and not chosen. Of 1,200 judgements on 600 words, the first reading was right in 957 with no counts, 948 with counts per sense, 981 with counts per word and 980 with this order. Counts per word do not help with unseen words, and they store word forms.
- The order does not depend on the sentence, and no language model is used.
- "…" means there are other readings. "Uncertain" means the text itself is in doubt. They are separate marks, and a word can carry both.
- Two things are measured: how often the first reading is right, and how often the right one is in the list. Ordering can fix only the gap between them.

**Suggestions stay in the editor.** An unapproved candidate is shown only to someone building the grammar, and marked. Published output uses rules 1 to 4 with approved entries.

**The entry is found by its parts.** If the parser returns the pieces, the translator matches them to the entry's component links. If it returns the derived stem itself, that stem's gloss is used. Both give the same text.

**The layer on top is general.** It holds word order, inflection, relatives, passives, prepositions and possession for English. It holds no rule for one project and no rule for one word.

**English only** (owner, 2026-12-28). Several analysis languages mattered only while a ready-made package was being chosen, because it would have had to cover them. We build this ourselves, so nothing is designed, built or tested for other languages now. Another language would be new work with its own decision.

## Consequences
- A wrong gloss is fixed once, in the lexicon, and every inflected form follows.
- Before entries exist, more words fall to rule 4: less fluent, but not misleading.
- Matching by component links needs them filled in, so the tool that adds an entry must write them.
