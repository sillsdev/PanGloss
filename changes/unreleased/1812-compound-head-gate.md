---
semantics: true
---
- A compounding rule with a head exception feature now drops a split when no root that has the feature can start the head it leaves, so words that reached the per-word memory cap on such a rule can finish; readings are unchanged (#1812)
  - the engine switch `compound_head_gate` turns it off for comparisons
  - `batch --partials` reports splits turned down this way as `compound-head`, up to the limit and only in the slots other summaries leave
  - a tree trace of such a word turns the gate off, so it can reach a cap that the plain parse does not
