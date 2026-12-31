---
breaking: false
---
- Emit a non-fatal `fwdata.missing-writing-system-ldml` warning when a `.fwdata` project or `.fwbackup` archive lacks an LDML file for its default vernacular writing system, without changing `writing_systems_read` completeness semantics (#2082).
- Make `sigterm_mid_run` tests in `pg-cli` synchronize deterministically via a `--out` FIFO on Linux (#1559).
