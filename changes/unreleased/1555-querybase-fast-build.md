---
semantics: false
breaking: false
---
- `QueryBase` multi-query screen building now indexes tags and lazy per-layer mark graphs, removes redundant clones and allocations from tag-only marking, and shares base `Arc<Table>` copy-1 tables across tag-only `Quotient`/`Raw` carriers with identical query answers (#1555).
