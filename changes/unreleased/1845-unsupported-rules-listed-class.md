---
breaking: false
---
- Unsupported-rule overlap checks now delegate class membership to `segment::nat_class_cd_set_with_constraints` (omitting alpha-targeted features so variables override class constraints and defaulted lanes match `SharedFeatures` like C# HermitCrab), bind alpha variables jointly across input and output, and reject empty slots when no variables are present; `pangloss rule-diagnostics` reports every distinct declined shape for a rule with several subrules (#1845)
