---
semantics: false
breaking: false
---
- Add `--added-word-stress` to `pangloss speller-bench`, emitting an optional aggregate-only `addedWordStress` block (`vouchedHijack`, `vouchedTypoRecall`, `addedStemHijack`, `addedStemTypoRecall`) on isolated sessions without changing default output or legacy RNG streams (#2209).
