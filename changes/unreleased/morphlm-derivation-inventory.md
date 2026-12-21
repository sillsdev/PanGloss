---
breaking: false
semantics: false
---

- `templates` takes `includeDerivation: true` and then also lists `strata` (order and rule order), every affix rule outside the inflectional templates with `msaClass`, stratum, kind and the POS and features it requires and produces, every compounding rule, and `msaClass` on each template affix (#1545). Without the field the answer is unchanged.
