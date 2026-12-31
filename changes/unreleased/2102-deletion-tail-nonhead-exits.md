---
semantics: false
breaking: false
---
- Restricted deletion-tail `anywhere` states and `SuffixOrder` loosening on head-final compounds with `inflectBeforeCompounding` or `deriveBeforeCompounding` to each rule's own allowed non-head affix sites and outermost suffixes, keeping `order.inside` capped to those sites instead of disabling suffix ordering grammar-wide (#2102).
