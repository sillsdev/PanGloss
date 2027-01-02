---
semantics: false
---
- Consolidate weighted best-first extraction for `Ball` and `SurfaceNfa` behind an internal `best_first_core::EditAutomaton` engine, precompute `min_len_to_final` on `SurfaceNfa` for dead-state and admissible insert-heuristic pruning, and enable lazy best-first extraction when `maxCost` is unset (#1946).
