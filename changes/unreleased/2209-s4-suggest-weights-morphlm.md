---
semantics: false
---
- Added optional `[morphlm]` section (`lm_units_per_nat`, `affix_weight`, `bayes_lift_alpha`, `entropy_gate_strength`, `temperature`) to `SuggestWeights` / `SWGT` TOML with strict validation, `-0.0` normalization, `SuggestWeights::id()` hashing, and `lm_units_per_nat()` / `morphlm_scoring_config()` accessors; kept `weights/default.toml` unchanged and updated `doc_recency_weight` docs in `serve-protocol.md` and `suggest_types.rs` (#2209)
