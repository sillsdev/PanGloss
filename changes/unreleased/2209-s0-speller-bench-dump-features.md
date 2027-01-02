---
semantics: false
breaking: false
---
- Add `--dump-features <path.jsonl>` to `pangloss speller-bench`, atomically writing versioned (`pangloss.speller_bench.features/v1`) per-candidate ranking features and optional analyses across isolated, contextual, and `--added-word-stress` runs with zero overhead when omitted (#2209).
