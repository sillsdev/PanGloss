---
semantics: false
breaking: false
---
- Wire optional `lmAffixWeight`, `lmBayesLiftAlpha`, `lmEntropyGateStrength`, and `lmTemperature` fields from `SuggestRequest` through `ops/suggest.rs`, `ops/suggest_pool.rs`, and `SuggestCache` into `MorphLmScoringConfig` (preserving exact S0 defaults when omitted) (#2209).
