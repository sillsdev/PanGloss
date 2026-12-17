---
breaking: true
---
- `pangloss.morpheme-stats` is now version 2 and replaces version 1: it counts word shapes (stem class, root and affix sequence) over types, and a version 1 document is refused; the root rows let a reader reconstruct most distinct words of the counted text, so counts from a private text are private; the `morphemeStats` serve op answers `classRows`, `rootRows` and `parsedTypes` in place of `morphemes`, `groups` and `parsedTokens` (#1389)
- `suggest` ranks by the word's shape score: the `cost` of a candidate with counts loaded adds `frequency.units_per_nat` times the word's surprise (`-ln` of its readings' summed probability), and the search stops early only when no unseen candidate can beat the worst held score; the weights keys `frequency.max_penalty`, `unseen_floor`, `unseen_group_share` and `stays_inside_cost_step` are removed and refused by name, and `--describe` no longer lists `maxPenalty` under `morphemeStats` limits (#1389).
