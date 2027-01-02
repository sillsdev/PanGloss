---
semantics: true
---
- Added `MorphLmScoringConfig` (defaulting to exact S0 behavior) with candidate affix-head BCE scoring (`excl_logits` + `rep_logits`), Bayes context lift against blended `TRNG` + document word-shape NLL (`bayes_lift_alpha`), zero-extra-pass predictive entropy gating (`entropy_gate_strength`), and logit temperature scaling (`temperature`) in `pg-service/src/ranking/` (#2209)
