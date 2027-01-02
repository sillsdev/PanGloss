---
semantics: false
---
- Added optional `frequency.doc_recency_weight` (default `0.0`, range `0.0..=100.0`) to `SuggestWeights` and `weights/default.toml`, exposed IDF-gated bounded document recency (`Documents::recent_word_score` / `max_recent_word_score` with `IdfGateConfig::default()` and `SurfaceWordCounts::total_count()`) on `SignalStore`, and wired it into `WeightedLinearScorer` (including vouched doc-only clamping preserving 0-edit dominance and cached rerank parity) (#2209)
