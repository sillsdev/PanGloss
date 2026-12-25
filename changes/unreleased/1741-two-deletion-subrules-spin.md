---
semantics: false
---
- Advance `later_rounds` in `unapply_subrules` instead of looping at round 0 forever when a rule combines a self-feeding deletion star with a non-star deletion subrule, stopping exponential shape growth and timeouts/stack overflows (#1741).
