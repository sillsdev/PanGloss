---
breaking: false
semantics: false
---
- `batch` caps its parallel reorder buffer at 64 MiB of pending rows; workers ahead of a slow word wait until earlier rows are written, while the next row in order never waits (#1571).
