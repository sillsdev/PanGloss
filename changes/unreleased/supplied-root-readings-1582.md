---
semantics: false
breaking: true
---

- Serve `parse` with `analyses: true` now gives the reading of a word built on a root supplied by `lexicon`, where it answered `analyses: []`: affixes keep their ids, and the root has `form: null`, `msa: null` and a new member `suppliedEntry` (the `lexiconSearch` id), plus `overridesEntry` for an override of a FieldWorks entry. A client that rejects unknown members or requires GUID `form`/`msa` must accept these before it sends `lexicon`. Trace details gives the same two members on such a morph's `identity`; no version changes (#1582)
