---
breaking: true
---
- `pangloss.morpheme-stats` is now version 2 and replaces version 1: it counts word shapes (stem class, root and affix sequence) over types, and a version 1 document is refused; the root rows let a reader reconstruct most distinct words of the counted text, so counts from a private text are private; the `morphemeStats` serve op answers `classRows`, `rootRows` and `parsedTypes` in place of `morphemes`, `groups` and `parsedTokens` (#1389)
