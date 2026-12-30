---
breaking: false
---
- `.pgpack` `META` `lexiconCatalog` now stores interned stem inflection-class and morphosyntactic-feature tables (referenced labels and deduplicated `featureSets`), `lexiconEntry` exposes optional `msas[].inflectionClass` and `msas[].features` with names/abbreviations on `.fwdata`/`.fwbackup`/`.pgpack`, and `parse` with `traceDetails: true` populates morpheme display fields and stem `inflectionClass`/`features` from `META` `lexiconCatalog` while keeping older packs loading cleanly (#1838).
