---
semantics: false
---
- Wire live open-document surface-word counts from `documentStats` (including zero-parse `maxChecks: 0`) into `suggest` ranking when `frequency.doc_word_weight > 0`, split `uses_word_shape_document` from `uses_doc_word_counts`, cache lazy `SurfaceWordCounts` snapshots by `word_version` (unchanged across parse steps), and bypass `SuggestCache` read/write when active open-document signals participate so documents cannot contaminate each other or doc-free answers (#1757, #1726). Shipped `weights/default.toml` keeps `doc_word_weight = 0.0`.
