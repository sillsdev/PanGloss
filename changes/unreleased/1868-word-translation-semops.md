---
kind: feat
issues: [1868]
---
Word translation Slice 3 compiles FieldWorks `CatalogSourceId` and `FsFeatStruc` features (including `FsFeatStrucType`, `GlossAbbreviation`, agreement containers `cSubjAgr`/`cObjAgr`/`cPossessorAgr`/`cErgAgr`/`cAbsAgr`, and portmanteau `FsSymFeatVal` values), an optional flat whole-label override map, and a POS-aware GOLD/UniMorph/Leipzig fallback table (covering verified `EticGlossList.xml` gaps) into versioned numeric `SemOp` bundles (`irSchemaVersion: 1`) on `CatalogLexicon` without changing `grammarId`.

- `parse` accepts `translation: true | "explain" | "ir"` and the CLI accepts `--translate`, `--translate=explain`, and native/CLI-only `--translate=ir`.
- `"explain"` emits full per-piece provenance (`said`, `covered-by-entry`, `transparent-concord`, `dropped`, `not-said`), named ties, and typed `errorReason` codes (`unmapped-tag`, `missing-fw-gloss`, `unsupported-derivation`, `slot-conflict`, `ambiguous-tag`).
- `"ir"` emits `irSchemaVersion: 1`, `translationRevision`, and gloss-independent `irReadings` carrying compiled `Vec<SemOp>` per piece plus `readingId`, `source`, `isUncertain`, `nUnmappedTags`, `nSlotConflicts`, and optional `complexFormId`.
- `pg-wasm` remains free of the compile-time `SemOp` tables and IR output.
