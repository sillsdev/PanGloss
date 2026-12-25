---
breaking: false
semantics: false
---

- `templates` takes optional `includeDerivation: true` and then also lists `strata` (order and rule order), affix rules outside inflectional template slots (plus any `MoDerivAffMsa` rule placed inside a template slot) with `msaClass`, stratum, kind, and the POS and features they require and produce, every compounding rule (including any referenced in a template slot), and `msaClass` on each template affix (#1545). Without `includeDerivation: true` the answer is unchanged.
