---
status: proposed
---

# Word translation rules run in four fixed steps, from the stem outward

Date: 2026-12-28. Issues #1853, #1854. Extends [0033](0033-word-translation-shows-the-derived-word.md).

## Context
In a long word several rules can fit the same pieces, and the result can depend on which runs first. "Cry" + reciprocal + causative is "make them cry together"; "cry" + causative + reciprocal is "make each other cry". The first spike matched entries by counting affixes and ignored their order.

In the rig's Swahili word list, 26,957 of 181,342 parsed word types carry two or more derivational affixes, and the most is five. Of 3,107 stem-and-affix sets with two or more, 43 occur in more than one order.

The people who control this are linguists adding dictionary entries. They need to predict the result without knowing every other rule.

## Decision
**The source word's order never becomes the English order.** Steps 1 to 3 build a meaning, not a string: a core verb or noun, what was done to it and in which nesting, and slots for who, whom, when, how many and negation. Only step 4 turns that into words, and it uses English order alone. So "cry-cause-past-they-him" and "they-past-him-cry-cause" give the same meaning and the same phrase, "they made him cry".

**Every rule belongs to one of four steps, and the steps always run in this order.**

| Step | What it does | Who changes it | Order inside the step |
|---|---|---|---|
| 1. Whole word | Uses a person's gloss for this analysis of the word, and stops for that analysis | The project | None: one analysis, one gloss |
| 2. Building the meaning | Dictionary entries for derived words, then general rules for the remaining derivational affixes | The project, by adding entries, or one line for a pair of affixes | From the stem outward, unless the pair says otherwise |
| 3. Inflection | Who, when, how many, negation | The project's label mapping | None: each fills its own slot |
| 4. English | Lays the meaning out as a phrase: word order, helping verbs, prepositions | PanGloss | Fixed by English, never by the source word |

**Step 2 works like peeling an onion in reverse.** Start at the stem. Take the longest entry that covers the stem and the next affixes with none skipped. The result is the new stem. Apply the next affix to it, by an entry or else by the general rule, until none is left. The order is the order of application, not left to right: on one side of the stem, the nearer affix first. Prefixes and suffixes are ordered together as described below. This order says only what applies to what.

**From affix order to meaning to English is one fixed function.** The same pieces in the same order always give the same phrase. It has two halves:

1. *Affix order to nesting* belongs to the language. The default is that each affix applies to everything nearer the stem. Where a language fixes the order of two affixes whatever the meaning (Bantu verb suffixes are a known case), the project says so once for that pair, in its label mapping: "reciprocal before causative: the causative is inside". A pair can also be stated as "either".
2. *Nesting to English* belongs to English and is the same for every project.

A pair is two neighbouring kinds of derivational affix, not two words, so the list stays short: the Swahili word list has 30 pairs, 8 of them seen in both orders, and 15 ordered pairs cover 94% of their 31,696 occurrences. A longer chain needs no rule of its own, because each neighbouring pair settles one step of the nesting.

**The same affix twice in a row counts once.** A doubled applicative or causative usually strengthens the meaning; it does not mean "make make". The translator says the plain meaning and reports the repeat as dropped on purpose. If the doubled form has its own meaning, it gets an entry.

The word is marked uncertain in two cases: when a pair is stated as "either", with both readings offered, or when derivational affixes stand on both sides of the stem. The parser numbers its rule applications, but it merges two derivations that differ only in order, so its number is one possible order and not the only one. A dictionary entry that covers both sides, or a stated pair, settles it.

**An entry that skips a derivational affix does not match.** An entry for stem + causative says nothing about stem + applicative + causative. The same holds for a row of the shared condensing table and for every general rule: a piece that is passed over is never silent. An entry lists its affixes in the order they apply, from the stem outward. What an entry lists is covered and is not said again, inflectional affixes included: an entry for stem + plural already means the plural.

**An inflectional affix that an entry names** (reflexive and middle are treated this way in every grammar; a stative is derivational) must be present, but has no place in the order.

**Two rules that tie are an error, not a race.** If two entries of equal standing cover the same pieces, or two affixes fill one slot with different values, the word is marked uncertain and both are named. File order never decides. The author fixes the entry.

**Every result can explain itself.** On request the translator lists each step, the pieces used and the meaning so far, and then the English phrase built from it. That is how an author sees why a long word came out as it did.

## Not chosen
- **Priority numbers.** A number means something only next to all the other numbers, so each new rule risks changing words its author never looked at. "Longest first, from the stem" gives the same control through the entry itself: to win, cover more of the word.
- **Project-defined steps.** Four cover every rule we have. A project that could reorder them would make the same dictionary mean different things in two places.
- **"Run this before that" between single rules.** The order is stated for pairs of affix kinds instead, so it holds for every word at once.

## Consequences
- A wrong long word is fixed by adding one longer entry. Shorter words keep their results.
- Adding an entry can change only words that contain its stem and affixes in that order, so its effect can be listed before it is approved.
- On one side of the stem the written order is the order of application, so it is safe. The parser needs no change.
