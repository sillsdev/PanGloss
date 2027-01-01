---
semantics: false
---
- Unordered strata in the cascade builder now partition interior rules by POS-connected component (including non-interior bridging rules, `Realizational` `real_fs`, and absent-POS `Set(0)` transitions via reserved bit 63) and build per-step `H_c` layers holding only components with `c < A_i`, reusing cached layers when the active component set is unchanged and reducing layer count and screen work without changing parse results (#685).
