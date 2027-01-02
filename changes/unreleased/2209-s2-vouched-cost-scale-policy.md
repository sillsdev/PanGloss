---
semantics: true
---
- Changed default `wordlist.vouched_cost_scale` from `0.0` to `1.0`, broke exact cost ties in favor of grammar-verified candidates (`from_grammar`), applied attested/open-document surface bonuses to vouched candidates, and included vouched-only candidates in `PGMLM1` cohort-median imputation so vouched decoys no longer hijack mistyped grammar words while preserving edit-1 vouched recall (#2209)
