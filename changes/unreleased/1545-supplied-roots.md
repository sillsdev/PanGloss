---
breaking: false
semantics: false
---
- Add `--lexicon <LexiconDocument.json>` to `pangloss batch` and `pangloss generate --requests`, and allow `generate { request }` to accept canonical `pgl_...` ids for active supplied roots in `request.root.entryGuid` (root-only; `morphemes[]` stays grammar-only; unknown/inactive/removed ids fail with `bad_request` and `reason: "unknown_supplied_root"`). `batch --query-fields` now reports `suppliedEntry` as `entry` and in `signature` (`pgl_...:-`). Output without `--lexicon` and for grammar UUID requests is unchanged (#1545).
