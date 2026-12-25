---
breaking: false
semantics: false
---
- Activate the shared Layer-1 `A4_4wt` counts-only ranking ratio in `rust/crates/pg-service/weights/default.toml` (`frequency.units_per_nat = 0.033`, `attested_word_weight = 0.662`, `doc_word_weight = 0.032`, `document_weight = 0.0`) so packs carrying `TRNG` v2 `wordCounts` and `suggest` calls supplying `documentId` participate automatically with zero host config (custom files omitting the optional surface-word keys still parse them as `0.0`) (ADR 0032, #1757, #1545).
