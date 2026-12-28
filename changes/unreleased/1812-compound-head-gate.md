---
semantics: true
---
- A compounding rule with a head exception feature now drops a split when no root that has the feature can start the head it leaves, so words that reached the per-word memory cap on such a rule can finish; readings are unchanged (#1812)
  - the engine switch `compound_head_gate` turns it off for comparisons
  - `batch --partials` reports each split turned down this way as `compound-head`
