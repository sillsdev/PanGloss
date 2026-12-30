# Grammar inputs

PanGloss accepts a grammar in four forms, dispatched by file extension everywhere a grammar path
is taken.

| Extension | What it is |
|---|---|
| `.fwdata` | A FieldWorks project file, imported directly, with no FieldWorks-side export step |
| `.fwbackup` | A FieldWorks backup archive (zip) containing the `.fwdata` project and its `WritingSystemStore/*.ldml` files, imported directly with no FieldWorks-side export step |
| `.json` | A `pg-snapshot` project snapshot (PanGloss's own versioned JSON format) |
| `.xml` | Legacy HermitCrab XML export (being sunset; kept for the existing test corpus) |

## Direct FieldWorks import (`.fwdata`, `.fwbackup`)

```
.fwbackup ──(unzip .fwdata + *.ldml)──┐
                                      ├─► pg-fwdata ──► Snapshot (pg-snapshot JSON) ──pg_grammar::compile_project──► Grammar
.fwdata ──────────────────────────────┘
```

- For a `.fwbackup` archive, PanGloss reads the `.fwdata` entry and bundled `WritingSystemStore/*.ldml` files (including exemplar characters) in memory. For a bare `.fwdata`, it reads `WritingSystemStore/*.ldml` beside the project file when present.

- `pg-fwdata` streams the `.fwdata` XML into an engine-agnostic `Snapshot`. Real projects run tens
  of MB, so there is no whole-file DOM. The importer is tolerant by design: dangling references,
  unrecognized morph types and stale ad-hoc rules become `ImportReport` warnings and not panics.
  FieldWorks' own C# HC exporter crashes on a stale `MoMorphAdhocProhib` that this importer logs
  and skips.
- `pg_grammar::compile_project` compiles a snapshot into the same `Grammar` the legacy XML loader
  produces. It is a Rust port of FieldWorks' `HCLoader.cs` compilation semantics.
- Import and compile warnings go to stderr, labeled, and not to stdout. Batch TSV output is
  parity-sensitive.

To write the intermediate snapshot for inspection or faster reloads:

```
pangloss import <project.fwdata> --out <out.json>
```

`pangloss grammar-health <project.fwdata> --out <report.json> --snapshot-out <out.json>` (optionally with
`--facts-out`/`--facts-context`) writes that same snapshot, and the `facts` database, from the one
import that also yields the health report.

See [`fwdata-import-plan.md`](fwdata-import-plan.md) for the architecture and the conformance gate
that checks the fwdata pipeline's parses against the legacy XML oracle, and
[`snapshot-format.md`](snapshot-format.md) for the snapshot format.
