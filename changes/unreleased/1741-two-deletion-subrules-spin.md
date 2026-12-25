---
semantics: true
---
- Stop `unapply_subrules` from looping at round 0 on non-star deletions when a rule pairs a self-feeding star deletion with a non-star deletion (#1741), while keeping non-empty `Kind::Narrow` subrules and self-feeding star deletions eligible to re-run across later rounds.
- Deduplicate iterative deletion stars per subrule across other restored nodes in the same gap so multi-round star re-runs do not insert duplicate stars or spin.
