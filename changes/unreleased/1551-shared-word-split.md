---
breaking: false
semantics: false
---
- Unify word splitting under a text policy across `segment`, `check` text mode, `documentStats`, and `count_texts` (#1551)
  - Policy `segmentation.joiners` and `segmentation.strippable_edge_chars` now apply in all four callers, and enabled `urls`, `emails`, and `paths_and_dates` non-word rules match whitespace-separated chunks (after trimming edge punctuation) before splitting.
  - With the default text policy (no extra joiners, no strippable edge characters, and those rules off), output is unchanged.
