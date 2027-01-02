---
semantics: false
---
- Added optional `frequency.doc_recency_weight` (default `0.0`, range `0.0..=100.0`) to `SuggestWeights` and `weights/default.toml`, exposed IDF-gated bounded document recency (`Documents::recent_word_score` / `max_recent_word_score` / `recency_snapshot` with `idf_gate_from_counts` and `IdfGateConfig::default()`, failing closed at `0.0` without corpus totals, plus `SurfaceWordCounts::total_count()`) on `SignalStore`, wired it end-to-end into `suggest` (including `SuggestCache` bypass when active) and `WeightedLinearScorer` (with vouched doc-only clamping preserving 0-edit dominance and cached rerank parity) (#2209)
