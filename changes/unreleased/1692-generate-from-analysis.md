---
semantics: true
---
- Generating from a word's analysis now gives the word back in cases where it did not (#1692).
  - Affixes also go on outermost first on each side of the root, so two prefixes or two suffixes are no longer swapped. When that adds a word, each word is parsed and those with the analysis are kept, so some requests take longer.
  - When no word parses back, or nothing is added, the answer is the same as before.
  - A realizational affix that an analysis or a `generate` request names now applies.
  - Generated words are written with the surface character table.
  - Stem classification and stem detail use the same generation, so their words change the same way.
