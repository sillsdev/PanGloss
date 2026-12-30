# `export-fwmd` and `exportFwmd`

Exports FieldWorks interlinear texts from `.fwdata` or `.fwbackup` projects as deterministic UTF-8 LF `.fw.md` documents using `{.gloss}` blocks (see [ADR 0037](../adr/0037-export-fwmd.md)).

## CLI

```text
pangloss export-fwmd <project.fwdata|.fwbackup> [--kind texts] [--text <guid>]... [--parse-missing] [--out <dir|file>] [--json]
```

- `--kind texts`: export kind (`texts` is the only kind in Slice 1).
- `--text <guid>`: repeatable canonical or raw FieldWorks `Text` GUID filter.
- `--parse-missing`: parse unanalyzed words with the loaded grammar and mark them `\ap parser`.
- `--out <dir|file>`: writes `<guid>.fw.md` per text when given a directory, or a single file when exporting one text. Refuses a single file path when exporting multiple texts (or zero texts).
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

## Serve op

`exportFwmd` (native-only) reads the session's `.fwdata`/`.fwbackup` path on demand and returns `{ texts, missingTargets }`. Sessions loaded from `.pgpack`, snapshot JSON, or HC XML return `bad_request`.

## Row order

Each `{.gloss}` block emits tiers in Fieldworks-Linguistic-Markdown ADR 0004 order:

`tx mb lc ge ps wg wc ap ft lt nt wa am ms sn`

Optional prose rows `ft`, `lt`, and `nt` are omitted when absent. Punctuation is its own `\tx` token with `*` in non-`tx` rows. Unanalyzed words use `?` for unknown values, `\ap none`, and `*` for IDs.
