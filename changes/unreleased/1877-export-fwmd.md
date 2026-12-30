---
breaking: false
---
- Added interlinear FieldWorks text `.fw.md` export via the native-only `pg-fwmd` crate, the `pangloss export-fwmd` CLI subcommand (`pangloss.export-fwmd` v1), and the `exportFwmd` `pg-service` op (#1877).
  - Streams `.fwdata` and `.fwbackup` projects on demand without keeping the XML DOM on `Session` or adding `pg-fwmd` to `pg-wasm`.
  - Emits deterministic LF `.fw.md` with `{.gloss}` row order `tx mb lc ge ps wg wc ap ft lt nt wa am ms sn`, optional `--parse-missing` / `parseMissing`, and structured `staleTargets` / `missingTargets` diagnostics.
