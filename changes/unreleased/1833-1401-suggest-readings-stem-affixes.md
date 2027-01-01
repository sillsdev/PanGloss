---
semantics: false
breaking: false
---
- `suggest` takes `includeAnalyses` and then gives each suggestion the grammar judged as one word its readings, morpheme by morpheme, without parsing anything more; with word counts loaded a suggestion also carries `logProb`, and every group says `countsLoaded` and `scoringBasis` (#1833).
- `stems` now weighs how likely each stem's affixes are under the loaded word counts, and ranks a bare whole word above a shorter stem with an affix more often; where two readings give one stem and class, it keeps the better-scoring one (#1401).
