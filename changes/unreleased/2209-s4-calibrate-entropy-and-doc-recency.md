---
semantics: false
---
- `pg-train calibrate-weights` aligns its entropy gate with `pg-service`'s linear `H_norm.clamp(0.0, 1.0)` formula (replacing `.tanh()`) and emits `doc_recency_weight` as an active `[frequency]` key in generated `pangloss-suggest-weights/v1` TOML (`#2209`).
