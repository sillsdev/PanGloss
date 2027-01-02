---
semantics: false
---
- Emit raw unscaled per-signal columns (`edit_cost`, `tier_offset`, `trng_shape_nll`, `trng_attested_bonus`, `lm_nll`, `lm_entropy`, `doc_word_bonus`, `doc_recency`, `is_vouched`) in `pangloss speller-bench --dump-features`, add `--suggest-weights <path>` and `weightsUsed` to `speller-bench`, and widen `--dump-features` candidate capture to `max(top_k, 20)` without affecting reported Top-K metrics (Refs #2209).
