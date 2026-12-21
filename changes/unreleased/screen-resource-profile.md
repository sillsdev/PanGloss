---
semantics: false
breaking: false
---

- `pangloss screen --resource-profile low-memory|balanced|throughput` sets the table byte budget of each `--query` batch (128, 256 or 1024 MiB), as `serve --resource-profile` selects it; memory only, rows and verdicts are unchanged and no flag equals `balanced`.
