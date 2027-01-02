---
semantics: false
breaking: false
---

Expose optional `--lm-affix-weight`, `--lm-bayes-lift-alpha`, `--lm-entropy-gate`, and `--lm-temperature` flags on `pangloss speller-bench`, stream `--dump-features` JSONL via `BufWriter` with `decoy` on hijack rows, and fold in `-0.0` cache-key canonicalization and test polish (#2209).
