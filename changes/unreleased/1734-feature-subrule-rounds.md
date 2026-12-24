---
semantics: true
---
- Un-applying a rewrite rule with two or more subrules no longer stops mutually-feeding `Kind::Feature` chains at `rule.subrules.len()` later rounds; `pg_fst::work::consume()` remains the backstop (#1734)
