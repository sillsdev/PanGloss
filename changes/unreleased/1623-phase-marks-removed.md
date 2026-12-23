---
breaking: true
---
- `batch --phase-marks` is removed, and `--describe` no longer lists it; a client that passes it must
  drop it, since `batch` now refuses it as an unknown option (#1623)
