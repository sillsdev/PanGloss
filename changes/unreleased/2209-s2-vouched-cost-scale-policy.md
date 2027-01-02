---
semantics: false
---
- Changed default `wordlist.vouched_cost_scale` from `0.0` to `1.0`, broke exact cost ties in favor of grammar-verified candidates and word splits over vouched-only entries, applied open-document-only surface bonuses (clamped to scaled edit cost to preserve 0-edit dominance) to vouched candidates, and included vouched-only candidates in `PGMLM1` cohort-median imputation so vouched decoys no longer hijack mistyped grammar words while preserving edit-1 vouched recall (#2209)
