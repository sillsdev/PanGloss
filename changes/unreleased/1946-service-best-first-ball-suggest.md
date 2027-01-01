---
semantics: false
breaking: false
---
- Wired `Ball::best_first_strings` into `pg-service` costed edit-2 suggestion screening via a `CostTable`-backed `WeightedEditCost` adapter (`ops/suggest_ball_cost.rs`), bypassing the 200k-string `strings_stoppable` truncation cliff on high-fanout Tier-2 edit-2 balls while preserving exact cost ordering, cancellation, and fallback semantics (#1946).
