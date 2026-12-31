---
semantics: false
breaking: false
---
- `export-hc-xml` now writes irregular inflection types, variants, clitics, circumfixes, metathesis rules, ad hoc prohibitions and entries with several MSAs, so it exports the FieldWorks fixture projects it used to refuse. (#995)
  - The `entry_refs_unsupported`, `infl_types_unsupported` and `msa_equality_unsupported` refusals are no longer emitted.
