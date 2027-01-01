---
semantics: true
---
- Multi-segment pure deletions that cannot delete a run or feed themselves (`multi_once`, e.g. `AB -> ∅ / _ + C` with `C` disjoint from `A` and `B`) now restore one plain optional sequence per place without repeating for `DelReapps`, and single variable-free pure-deletion multi-segment rules now skip redundant gaps with `redundant_deletion_gap` when pruning is on (#891).
