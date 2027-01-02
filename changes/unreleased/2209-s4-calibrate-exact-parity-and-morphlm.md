---
semantics: false
---
- `pg-train calibrate-weights` aligns vouched and grammar scoring formulas 1:1 with `pg-service` (`tier_offset` unscaled by `vouched_cost_scale`, clamped doc-only vouched bonus, and Morph-LM cohort-median imputation), emits active `[morphlm]` TOML (merging optional `--morphlm-report` extras from `select-morphlm`), and validates `SWGT` TOML headers/sections before embedding into `.pgpack` v2 (`#2209`).
