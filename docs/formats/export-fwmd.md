# `export-fwmd` and `exportFwmd`

Exports FieldWorks interlinear texts, Grammar Guide sections, open Motif issues, and bidirectional link lists from `.fwdata` or `.fwbackup` projects as deterministic UTF-8 LF `.fw.md` documents (see [ADR 0037](../adr/0037-export-fwmd.md) and [ADR 0039](../adr/0039-pangloss-single-fwmd-exporter.md)).

## CLI

```text
pangloss export-fwmd <project.fwdata|.fwbackup> [--kind texts|guide|issues|links|project] [--text <guid>]... [--parse-missing] [--out <dir|file>] [--json]
```

- `--kind texts|guide|issues|links|project`: export kind (default `texts`).
  - `texts`: exports interlinear texts (`<out>/<guid>.fw.md`, or a single file when exporting one text).
  - `guide`: exports Grammar Guide sections (`<out>/<guid>.fw.md`, or a single file when exporting one section).
  - `issues`: exports open Motif issues (`<out>/<guid>.fw.md`, or a single file when exporting one issue).
  - `links`: exports the deduplicated bidirectional link list (`<out>/links.json`, or `<out>` when given a file path; stdout when `--out` is omitted).
  - `project`: exports Guide sections (`<out>/guide/<guid>.fw.md`), open issues (`<out>/issues/<guid>.fw.md`), interlinear texts (`<out>/texts/<guid>.fw.md`), and the link list (`<out>/links.json`). Requires a directory for `--out`.
- `--text <guid>`: repeatable canonical or raw FieldWorks `Text` GUID filter (`--kind texts` only; refused with other kinds).
- `--parse-missing`: parse unanalyzed words with the loaded grammar and mark them `\ap parser` (`--kind texts` only; refused with other kinds).
- `--out <dir|file>`: writes `<guid>.fw.md` per document when given a directory, or a single file when exporting one document. Refuses a single file path when exporting multiple documents (or zero documents), and refuses a file path for `--kind project`.
- `--json`: prints one `pangloss.export-fwmd` v1 document on stdout:

```json
{
  "schema": "pangloss.export-fwmd",
  "schemaVersion": 1,
  "kind": "texts",
  "texts": [
    {
      "guid": "...",
      "title": "...",
      "markdown": "...",
      "sha256": "...",
      "paragraphs": 1,
      "segments": 1,
      "words": 1,
      "staleTargets": [],
      "path": "..."
    }
  ],
  "missingTargets": []
}
```

For `--kind guide`, `issues`, `links`, and `project`, the `pangloss.export-fwmd` v1 document carries `kind`, the matching document array(s) (`guide`, `issues`, and for `project` also `texts` and `missingTargets`), `links`, `danglingLinks`, and `findings`. Every link entry records `from`, `to`, `kind`, `origin` (`"authored"` for embedded `silfw://` links, `"derived"` for structural and inferred relationships such as `guide-parent`, `guide-child`, `issue-parent`, `text-analysis`, `text-entry`, `text-*` dangling references, and `shared-morpheme` links from analyses to Grammar Guide sections referencing the same entry/allomorph/MSA/sense), `resolved`, and optional `text`, `tool`, `targetClass`, and `rawUrl`. Dangling links are never dropped or turned into hard errors; they stay in `links` and `danglingLinks` and emit warnings on stderr in non-JSON mode.

`links.json` written by `--kind links` and `--kind project` uses the same `pangloss.export-fwmd` v1 shape (`kind: "links"`, `links`, `danglingLinks`, `findings`) without filesystem paths so repeated exports are byte-identical across output directories.

## Serve op

`exportFwmd` (native-only) reads the session's `.fwdata`/`.fwbackup` path on demand and supports `kind: "texts" | "guide" | "issues" | "links" | "project"` (default `"texts"`). For `kind: "texts"`, it returns `{ texts, missingTargets }`. For `guide`, `issues`, `links`, and `project`, it returns the matching document arrays (`guide`, `issues`, and for `project` also `texts` and `missingTargets`), plus `links`, `danglingLinks`, and `findings` (`texts` and `missingTargets` remain empty arrays for `guide`, `issues`, and `links`). `textGuids` and `parseMissing: true` apply only to `kind: "texts"` and are refused with `bad_request` on other kinds. Sessions loaded from `.pgpack`, snapshot JSON, or HC XML return `bad_request`.

## Row order

Each `{.gloss}` block emits tiers in Fieldworks-Linguistic-Markdown ADR 0004 order:

`tx mb lc ge ps wg wc ap ft lt nt wa am ms sn`

Optional prose rows `ft`, `lt`, and `nt` are omitted when absent. Punctuation is its own `\tx` token with `*` in non-`tx` rows. Unanalyzed words use `?` for unknown values, `\ap none`, and `*` for IDs.
