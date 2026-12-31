---
semantics: false
breaking: false
---
- `batch --analyses` rows now carry `depthCapped: true`, without `--engine`, when a compound's affixed non-head search reached its fixed depth; raising `--work-cap` does not help such a word. The member is absent otherwise. A host that refuses unknown row members must accept it before taking this build (#2137).
