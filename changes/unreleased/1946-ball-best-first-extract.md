---
semantics: false
breaking: false
---
- Added bounded weighted best-first (A*) survivor extraction (`Ball::best_first_strings`, `WeightedEditCost`, `FlatEditCost`, `BestFirstLimits`, `BestFirstOutcome`, `BestFirstStopReason`) to `pg_cascade::screen` so callers can extract the top-K lowest-cost survivors directly from a `Ball` automaton in exact `(cost, tokens)` order without enumerating up to 200k strings (#1946).
