---
semantics: true
---
- Generating from a word's analysis now gives the word back in cases where it did not (#1692).
  - Affixes go on outermost first on each side of the root, so two prefixes or two suffixes are no longer swapped. Only words whose morphemes come out in the analysis's order are kept.
  - When no word fits that order (an infix inside a prefix, or an analysis listed in another order than the surface has), the answer is the same as before.
  - A realizational affix that an analysis or a `generate` request names now applies.
  - Generated words are written with the surface character table.
