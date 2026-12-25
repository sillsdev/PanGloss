---
semantics: false
---
- Honor `CARGO_TARGET_DIR` (absolute or relative to `rust/`) in `release.ps1`, `publish-release.ps1`, and `run-conformance.sh` via shared `Get-CargoTargetDir`, and export `pg.ps1 -Mode release` artifacts on Linux even when `Resolve-TargetDir` returns null (#1653)
