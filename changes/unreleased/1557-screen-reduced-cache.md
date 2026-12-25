---
semantics: false
---
- `pangloss screen --cache-dir` now stores the finished reduced screen tables and co-reachability bitset (`.pgsr`) beside the uncomposed cascade layers (`.pgcl`), keyed with `ReduceCaps` and `screen_max_bytes`, so warm starts skip layer composition and table construction for both plain and template-stage screens while keeping `.pgcl` for `--query` (#1557)
