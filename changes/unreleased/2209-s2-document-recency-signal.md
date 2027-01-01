---
semantics: false
breaking: false
---
- Add bounded per-document token recency window (`RecentWindow`) and IDF/OOV gate (`idf_gate`, `idf_gate_from_counts`, `idf_gated_recency`) in `pg_service::morpheme_stats::recency`, wired into `DocumentCounts` byte accounting and exposed via `Documents::recent_word_score` / `Documents::max_recent_word_score` (#2209).
