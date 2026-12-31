---
breaking: true
---
- Default `pangloss batch --max-words` to `1000` when omitted, keeping `all` when combined with `--screen-first check`, `--trace-rejections`, `--stats`, `--stats-profile`, `--stats-compact`, `--stats-manifest`, `--cache`, `--cache-pack`, `--retire`, `--retire-out`, `--result-cache`, `--cost-column`, or `--work-columns`; pass `--max-words all` to parse every word in other runs (#1655).
