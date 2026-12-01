# `pangloss.diagnostics` (schemaVersion 1)

`--diagnostics-out <path>` writes what a grammar's load reported as one JSON document, so a script or a model reads the findings from a file instead of scraping stderr. The same records are in `pangloss grammar-health` (`pangloss.grammar-health` 6, origin `import`) and in the `ready.diagnostics` array of `pangloss serve` ([serve-protocol.md](serve-protocol.md)); each item has the same fields in all three places.

Commands that take the flag: `batch`, `parse`, `generate`, `why-not`, `import`, `analyze-text`, `phonology-examples`, `readings-histogram`, and the foma-tools commands `fst-health`, `fst-verify`, `coverage`, `plan-diagram`, `make-report` and `recipe-optimize`. `serve` reports through `ready`, and `grammar-health` is itself the report, so neither takes it.

## Document

```json
{
  "schema": "pangloss.diagnostics",
  "schemaVersion": 1,
  "command": "batch",
  "outcome": "ok",
  "count": 1,
  "byLevel": {"error": 1, "warning": 0, "info": 0},
  "items": [ { "level": "error", "code": "grammar.boundary.nfd-collision", "description": "...", "subjects": [ ... ] } ]
}
```

- `command` is the command that wrote the file.
- `outcome` is `ok` when the command succeeded and `failed` when it did not. A failed command still writes the file with what it had loaded; when the grammar did not compile, `items` are the compile failure's diagnostics.
- `items` holds every diagnostic the command's grammar loads produced, in load order; there is no size bound and no truncation, unlike serve's `ready.diagnostics`, which truncates a long list. A command that loads more than one grammar lists each load's items one after the other.
- `count` is `items.length`; `byLevel` counts `items` by `level` (`error`, `warning`, `info`).
- Each item is a `GrammarHealthDiagnostic`: `level`, `code`, `group_name`, `origin`, `description`, `guidance`, `title`, `explanation`, `help_path`, `help_body`, `fieldworks_places`, `scope`, `subjects` and the FST fields, as described in [grammar-diagnostics.md](../grammar-diagnostics.md). Every `code` has a page under [docs/diagnostics](../diagnostics/).

A clean grammar gives `"count": 0` and `"items": []`.

## When it is written

- The file is written when the command ends, whether it succeeded or failed, after its own output. At the start of the command any earlier file at the path is removed, so a crash leaves no stale file and a file that exists belongs to this run; read `outcome` before trusting `count`.
- `recipe-optimize` runs the work in a child process; only the child writes the file.
- The directory of `<path>` must exist; otherwise the command refuses with a usage error (exit 2) before doing any work. An existing file is replaced.
- The stderr echo of the same findings (`warning: ...` lines and the `import warnings` blocks) is unchanged and stays on. It is a copy for a person at a terminal, not a second source of truth.
