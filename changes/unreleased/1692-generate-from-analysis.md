---
semantics: true
---
- Generating from a word's analysis now gives the word back in cases where it did not (#1692).
  - Affixes go on outermost first on each side of the root, so two prefixes or two suffixes are no longer swapped. Words whose morphemes come out in the analysis's order are kept, including any the earlier order gives that fit too.
  - When no word fits (an infix inside a prefix, or an analysis listed in another order than the surface has), the answer is the same as before.
  - A realizational affix that an analysis or a `generate` request names now applies.
  - Generated words are written with the surface character table.
