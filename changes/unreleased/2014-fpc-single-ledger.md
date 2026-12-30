---
breaking: false
---
- Advance `conformance.commit` to `dea01cd` (`fpc#350`, all 41 `del-reapps-*` variant `reference-defect` rows) and read `conformance/status.yaml` plus `words.yaml` `expect_crash: true` metadata directly in `rust/tools/run-conformance.sh`, shrinking `known-conformance-divergences.txt` from 36 entries to 1 and `pangloss_expectations` in `oracle-conformance-known-divergences.json` from 32 entries to 3 (#2014).
