---
breaking: false
---
- Emit a non-fatal `fwdata.missing-writing-system-ldml` warning when a `.fwdata` project or `.fwbackup` archive lacks an LDML file for its default vernacular writing system, without changing `writing_systems_read` completeness semantics (#2082). In `grammar-health`, project-settings warnings like `fwdata.missing-writing-system-ldml` emit `fieldworks.guid: null`, widening the Motif contract pin shape from `"string"` to `"null|string"`.
- Make `sigterm_mid_run` tests in `pg-cli` synchronize deterministically via a `--out` FIFO on Linux (#1559).
