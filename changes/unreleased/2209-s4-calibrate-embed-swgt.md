---
semantics: false
---
- `pg-train calibrate-weights` gains `--embed-swgt <pack.pgpack>` and optional `--embed-out <out.pgpack>` to atomically embed gate-passing `pangloss-suggest-weights/v1` TOML into unsigned `.pgpack` v2 `TAG_SWGT` while preserving Ed25519 signatures and sibling unsigned sections (`TRNG`, `MLM1`, `MLV1`); gate-failing runs leave packs untouched (`#2209`).
