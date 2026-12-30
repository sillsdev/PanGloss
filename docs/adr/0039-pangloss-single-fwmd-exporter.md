---
status: accepted
---

# 0039. PanGloss is the single `.fw.md` exporter for Guide, issues, texts, and links

Owner decision, 2026-12-28. Builds on
[ADR 0037](0037-export-fwmd.md) (which landed the native-only `pg-fwmd` crate and interlinear
text export on 2026-12-30). Refs `#1877`.

## Context

Grammar publishing, review, and downstream tooling need FieldWorks Markdown (`.fw.md`) exports
covering the full documented project:

1. Grammar Guide sections (`CmPossibilityList` named `"Grammar Guide"`, or legacy `"Grammar Design Records"`).
2. Open Motif issues (`RnGenericRec` records carrying `MotifIssueNumber`).
3. Interlinear texts (`Text` / `StText` / `StTxtPara` / `Segment`, already exported by `pg-fwmd` under [ADR 0037](0037-export-fwmd.md)).
4. A bidirectional link list connecting records, issues, and referenced FieldWorks objects, including dangling links to missing objects.

Previously, Guide and issue export lived in separate scripts outside PanGloss while normal
parsing import (`pg_fwdata::import_file`, `import_file_lean`, `import_file_measured`) streamed
only grammar-compilation classes. Adding Guide and issue records into the normal parsing import
would slow down every grammar load and enlarge peak memory for callers that only compile or
parse.

## Decision

1. **Single exporter boundary.** PanGloss is the single exporter from FieldWorks `.fwdata`
   projects to FieldWorks Markdown (`.fw.md`) for Grammar Guide sections, open issues, interlinear
   texts, and bidirectional link lists.

2. **Dedicated opt-in reader in `pg-fwdata`.** Reading Grammar Guide records, open issues, and
   `silfw://` links lives in a separate opt-in streaming module `pg_fwdata::guide`. Normal parsing
   import paths (`import_file`, `import_file_lean`, `import_file_measured`, `pg-fwdata/src/xml.rs`,
   and `extract`) remain untouched, with zero runtime or memory overhead on grammar loading and
   parsing.

3. **Pure deterministic export in `pg-fwmd`.** Rendering Guide sections, open issues, and the
   bidirectional link list into `.fw.md` lives in a pure module `pg_fwmd::export`, keeping `pg-fwmd`
   decoupled from `pg-fwdata`, `pg-load`, `pg-parse`, and `pg-grammar` as established by
   [ADR 0037](0037-export-fwmd.md).

4. **Link semantics and dangling targets.** Every link list entry records `from`, `to`, `kind`,
   and `origin` (`authored` for links embedded in rich-text runs such as `silfw://` links, vs
   `derived` for structural relationships such as Guide or issue parent links). Links to missing
   objects are never dropped or turned into hard errors; they are preserved in the exported
   markdown and link list and explicitly reported as dangling.

5. **Determinism and validation.** Exported `.fw.md` documents are UTF-8, LF-terminated (`\n`),
   NFC-normalized, and sorted deterministically so identical project inputs produce byte-identical
   outputs. `pg_fwmd::export::validate_fwmd_document` validates Guide and issue record `.fw.md`
   documents (front matter `fwmd: 1`, `record`, and canonical `guid`, fenced field blocks,
   object/`silfw://` link syntax, line endings, and control-character hygiene); this validator is
   distinct from interlinear text `.fw.md` documents covered by [ADR 0037](0037-export-fwmd.md).

## Scope

- **Already landed ([ADR 0037](0037-export-fwmd.md)):** Interlinear text export (`pg_fwmd::export_texts_from_path`, `exportFwmd`, `pangloss export-fwmd`).
- **This slice:** Opt-in `pg_fwdata::guide` reader for Guide sections, open issues, and `silfw://` links with dangling-link reporting; pure `pg_fwmd::export` renderer, bidirectional link list, and `.fw.md` validator.
- **Follow-on:** Wiring `pg_fwdata::guide` + `pg_fwmd::export` into the `exportFwmd` service op and `pangloss export-fwmd` CLI modes alongside interlinear texts.

## Consequences

- Grammar loading, parsing, and `pg-wasm` bundle size are completely unaffected.
- Downstream sites and tools consume one canonical `.fw.md` export format and link model rather
  than maintaining separate `.fwdata` readers.
- Dangling `silfw://` and parent links stay visible as structured diagnostics across exports.
