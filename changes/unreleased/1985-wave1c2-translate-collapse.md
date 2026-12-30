---
semantics: true
---
- Collapsed the legacy `pg-translate` pipeline (`meaning`, `english`, `sem_op_map`, `node_builder_legacy`, and `can_use_node_pipeline`) onto the single `MeaningNode` pipeline with a direct `label_ops` parser, unified pronoun/`be`/POS helpers, and keyed `WfiGloss` storage in `pg_translate::Lexicon` by `(surface_nfc, Option<analysis_signature>)` with surface-only fallback for legacy catalogs so homographs with different analyses do not collide (#1985).
