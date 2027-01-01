---
semantics: false
breaking: false
---
- `screen --query` now runs the plain screen first when four or more queries are present, settling plain-`no` words once before running marked chains (those rows report `outcome: no` instead of `screen.not-asked`, while preserving every query's answers and counts); `PreparedQuerySlot` (`queryWords`) now shares content-identical `Arc<Table>` allocations with the session `Screen` and charges only non-shared tables against its 1 MiB retention cap (#2116).
