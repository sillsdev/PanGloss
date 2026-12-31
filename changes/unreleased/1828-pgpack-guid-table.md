---
breaking: true
---
- `.pgpack` files are much smaller: `pangloss pack` writes `RUNT` payload format 2, which stores each FieldWorks GUID once in a table that `RUNT` and `META` share (#1828). This build still reads format 1 packs; an older engine refuses a format 2 pack, so update the engine before publishing rebuilt packs.
