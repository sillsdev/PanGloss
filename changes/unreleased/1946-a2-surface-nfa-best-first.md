---
semantics: false
breaking: false
---
- Added lazy weighted best-first optimal-string-alignment edit search directly over `SurfaceNfa` (`SurfaceNfa::best_first_edit_strings` and `best_first_edit_strings_with_stop`) in `pg-cascade`, avoiding eager edit-ball construction (#1946).
