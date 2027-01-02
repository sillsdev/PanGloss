---
semantics: false
---
- Added optional `[morphlm]` section (`lm_units_per_nat`, `affix_weight`, `bayes_lift_alpha`, `entropy_gate_strength`, `temperature`) to `SuggestWeights` / `SWGT` TOML with strict validation, `-0.0` normalization, `SuggestWeights::id()` hashing, and end-to-end wiring into `suggest` (cache miss, cache hit, context prep, cache keys, and Bayes-lift word-shape loading even when `frequency.units_per_nat == 0.0`, reusing cached verdicts across `rerank_suggest_group` and MorphLM reranking); aligned `lmUnitsPerNat` validation to `0.0..=1000.0`, added `Suggestion::cost()`, dropped dead live-doc params from `rerank_cached_answer`, kept `weights/default.toml` unchanged, and updated `doc_recency_weight` docs in `serve-protocol.md` and `suggest_types.rs` (#2209)
