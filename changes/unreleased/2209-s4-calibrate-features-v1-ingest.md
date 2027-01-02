---
semantics: false
---
- `pg-train calibrate-weights` now directly ingests `pangloss.speller_bench.features/v1` JSONL alongside direct `CalibrationQuery` rows, skips `gold_rank: null` rows transparently in `IngestSummary.skipped_no_gold_rows`, adds repeatable `--group-features <group> <path.jsonl>` for explicit multi-language LOLO labeling, and records an `"ingest"` signal-coverage summary in calibration reports (`#2209`).
