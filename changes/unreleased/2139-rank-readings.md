---
semantics: false
breaking: false
---

- `parse` and `batch --analyses` take opt-in `--rank-readings` and `--training-counts <morpheme-stats.json>`: readings are listed by word-shape probability, best first, each scored reading gains `shapeScore` (and `parse` prints a `reading:` line per reading), `.pgpack` grammars are read with their `TRNG` counts, and ranking without counts is refused; default output is unchanged (#2139)
