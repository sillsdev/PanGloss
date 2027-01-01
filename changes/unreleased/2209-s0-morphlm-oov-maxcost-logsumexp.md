---
semantics: true
---
- Fixed three `PGMLM1` speller ranking bugs in `pg-service`: OOV/added roots (`u32::MAX`) and unscoreable no-POS candidates no longer receive a zero-penalty free-ride (scoring `P(pos | ctx)` plus median `root_logits` NLL, or the batch median NLL when POS is absent), LM penalties are decoupled from `maxCost` clamping and shifted by the cohort minimum with a finite `MAX_LM_NATS` cap and finite `MorphLmScorer::max_frequency_swing()`, and ambiguous candidate readings combine via `-logsumexp_r(-nll_r)` instead of arithmetic mean (#2209)
