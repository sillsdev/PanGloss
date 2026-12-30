---
semantics: true
---
- `generate`: promote dual-compiled clitic `MoStemMsa` entries in `morphemes[]` (when `ruleId` and `formGuid` are omitted) to their unique clitic affix-process rule unless an authored compounding rule can actually take that entry as a non-head (matching `non_head_required_syn_fs` and `non_head_prod_restrictions_mpr`, or setting `inflect_before_compounding` / `derive_before_compounding`), instead of disabling clitic promotion grammar-wide whenever any authored compounding rule exists (#1985)
