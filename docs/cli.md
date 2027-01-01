# Using the pangloss command

This page is the reference for the `pangloss` command line. The README has a quick start. Every
command and flag is listed by `pangloss --describe`; [INTERFACES.md](formats/INTERFACES.md) is the
inventory with versions and callers. Usage lines below were checked against
`pangloss --describe`. They show common options only; `--describe` is the complete list.

## Discovering the CLI's own surface

`pangloss --describe` prints every subcommand and flag that `main.rs`
dispatches on as JSON, including hidden internal subcommands (marked `"hidden": true`). Use it to
pin an external test double to the real CLI surface instead of to prose documentation.

## Parse one word

The only engine `parse` runs is the default HermitCrab one.

```
pangloss parse <grammar> <word> [--gloss] [--without <guid>[,<guid>...]] [--work-cap N|unbounded] [--word-timeout-ms N]
```

`--without` parses as if the named lexical entries, allomorphs, phonological rules, compound rules,
affix templates or ad hoc co-occurrence rules were deleted; it accepts repeated flags or
comma-separated GUIDs. `batch` takes it too (see [`retire-format.md`](retire-format.md)).

Plain parsing and ordinary tracing exit 0 when the HC engine reports `capped`,
`timed_out` or `invalid_shape`. The applicable flags appear in a `parse incomplete: ...` note on
stderr, and any printed `word\tsignature` stdout is diagnostic partial output rather than a confirmed
result. Complete hits and complete rejections keep the `word\tsignature` stdout format and exit 0
without that note. `--word-timeout-ms 0` requests an immediate deadline.

When snapshot or FieldWorks loading auto-creates phonology, stderr records each inferred segment or
boundary and its compiler-owned evidence, plus unresolved or ambiguous source uses. This report is
independent of warnings and leaves parse stdout unchanged.

### Trace one word

For one-word diagnostics as a single JSON document, including the trace, result, work total and
existing timing statistics:

```
pangloss parse <grammar> <word> --trace --json --trace-details
```

This mode is explicit and handles one word per invocation. Its JSON search envelope carries
completion flags, including incomplete results. See [the trace format](formats/trace-format.md) for
the envelope and timing semantics.

## Batch a word list to TSV

The only engine `batch` runs by default is HermitCrab.

```
pangloss batch <grammar> <words.txt> --out <out.tsv> [--work-cap N|unbounded] [--word-timeout-ms N] [--threads N] [--analyses analyses.jsonl]
```

For approved-analysis comparison, add `--analyses analyses.jsonl` to retain ordered source
Form/MSA/InflType GUIDs alongside the TSV. Each word carries its own completion flags and partial
findings. A stopped search stays **INCOMPLETE** even when approved readings were found. See the
[shared morphology contract](parse-analysis-format.md) for the closed schema and the
unavailable-source cases.

### Work cap

`--work-cap` defaults to 5,000,000,000 work steps per word. It is a runaway guard, not a
performance tuning knob, and it makes every batch terminate deterministically. A work step is one
charged unit of search, and a word's work is the total of its work steps. Pass `--work-cap N` to
tighten the limit or `--work-cap unbounded` to lift it. A word that hits the cap writes a typed
`CAP` row, an incomplete outcome kept for inspection and not presented as a result. `--step-cap`,
which counted analysis attempts, was removed and is refused like any unknown option. `parse` uses
the same default.

### Memory and threads

The `pangloss` binary allocates with mimalloc (the library crates and the wasm build keep the system
allocator). mimalloc gives each worker thread its own heap, so peak memory grows with `--threads`:
fewer threads, less memory. If RAM is short, lower `--threads`; the output does not change with it.
Measured peak RSS against the system allocator at the default thread count: a Tamil grammar, 500
words, 38 to 63 MiB (about 9 MiB per worker, a fixed cost that did not grow from 500 to 2,000 words:
40 to 112 MiB at 8 threads); a North Sami grammar, 2,000 words, 308 to 304 MiB. With `--threads 1`
the same Tamil list is 32 to 58 MiB and the North Sami list 298 to 309 MiB. User CPU fell 17% (Tamil,
500 words, `--threads 1`) and 15% (North Sami, 2,000 words).

## Run the FST path

The compiled proposing FST (`compile_analyzer`, `batch --engine=fst`, `batch --prefilter`,
`fst-verify`, `fst-health`, `make-report`, `recipe-optimize`, `grammar-health --fst`) was removed
(ADR 0026): those flags, commands, and Rust APIs do not exist, and `batch --engine` accepts only
`hc`. The live FST path is `pangloss screen` (and the `serve` `screen` op, in every native build
/ `screen`), which compiles and runs the backward cascade screen in-process (see
[screen.md](formats/screen.md)).

## Generate a surface form

Generate a surface form from morpheme ids (default engine):

```
pangloss generate <grammar> <root-morpheme-id> [other-morpheme-id ...]
pangloss generate <snapshot.json|project.fwdata|project.fwbackup> --request <request.json>
```

The positional form addresses HC XML `<MorphemeId>` values. `--request` addresses exact FieldWorks
`entryGuid`/`msaGuid` pairs in an imported snapshot. Request schema version 1 selects MSAs only and
refuses non-null `formGuid` constraints. The request's `morphemes` array is generation order, which
is not surface order. In one Swahili analysis, surface `SM + stem + FV + RELSUF` is requested as
`SM, RELSUF, FV`. `--requests <file.jsonl|->` answers one request per line, in the `serve`
`generate` row shape, and writes an error row for a bad line. See
[`generation.md`](generation.md) for the request schema and limits.

## Serve

`pangloss serve --project <project.fwdata|snapshot.json>` is a resident parser speaking JSONL on
stdin and stdout (`pangloss.serve` 4, see [serve-protocol.md](formats/serve-protocol.md)). Its operations
are `parse` (with `traceDetails`, `ruleTrace`, `ruleCosts`, `analyses` and `morphSpans`), `generate` (with `morphSpans`),
`inventory`, `match`, `effects`, `segment`, `check`, `suggest`, `stems`, `lexicon`, `wordLists`,
`morphemeStats`, `documentStats`, `cancel`, `keyboardCostTable`, `screen` (native builds),
and `shutdown`. `pangloss --describe` lists the service ops under `interfaces.serveOps` (everything except the `cancel` and `shutdown` controls).

Serve flags: `--resource-profile low-memory|balanced|throughput`, `--work-cap N|unbounded`, `--word-mem-cap-mib N`, `--word-timeout-ms N`, `--guess[=true|false]`, `--remove-redundant-deletion-unapplications[=true|false]`, `--timing`, `--spelling-marks <language>=<path>`, `--dictionary <language>=<prefix>`, `--document-stats-max-bytes N` and `--document-stats-max-docs N`.

## Redundant deletion unapplications

`batch`, `parse` and `serve` take `--remove-redundant-deletion-unapplications[=true|false]`, Machine's `RemoveRedundantDeletionUnapplications`. It is **on by default**; `=false` turns it off. It is a parser setting, not an output option: an absent flag gives the pruned search, and the flag has no effect on the TSV columns.

What it does, in one paragraph: HermitCrab undoes a deletion rule one copy per position per pass, so a word like `ti` could read as the root `taai` only when an unrelated rule's optional node happened to add a position. With the flag on, PanGloss undoes a rule that deletes one segment as "any number of copies" at each gap, so `taai` is found whatever other rules exist and at every `DeletionReapplications`, and a gap whose candidate a neighbouring star already builds is skipped (machine#655). The rule, in a linguist's words, is in [deletion-unapplication.md](deletion-unapplication.md); the mechanism is in [formats/hc-mechanics.md](formats/hc-mechanics.md#deletion-rules-one-unapplication-per-position-and-the-taai-quirk). Deletions of two or more segments and narrowing rules still use `DeletionReapplications`.

Use `=false` to turn the star and the pruning off together, which restores `hc.dll`'s answers, to compare with a Machine build that has not merged them. It is refused with `--stats` (the stats cache does not record it), while `batch --engine=hc` (the only accepted `--engine` value) honours it. `batch --retire` and `--result-cache` honour it (the cache keys on the flag). `pangloss --describe` lists it under `batch`, `parse` and `serve`.

## Import a grammar

```
pangloss import <project.fwdata> --out <out.json>
```

This writes the intermediate pg-snapshot JSON for inspection or faster reloads. See
[Grammar inputs](grammar-inputs.md) for how the three grammar forms are loaded.

## Find occurrences with context

```
pangloss find <grammar> (--text <text> | --file <path>) [--query [name=]kind:id]... [--wordform [name=]word]... [--queries-file <path>] [--context-unit words|sentence] [--before N] [--after N] [--no-confirm] [--max-per-wordform N] [--limit N] [--case-policy written-then-lower|exact] [--hyphens end|join] [--no-screen] [--out <path>] [--json]
```

Searches text for grammar queries (the `screen` query object kinds) or literal wordforms using
`segment` sentence boundaries, optional FST `screen` prefiltering (falling back cleanly to parse
when disabled or refused), and parse confirmation. Object-wrapped `--queries-file` inputs are
validated strictly as `pangloss.screen-queries` v1 (`schema`, `schemaVersion`, and no unknown
fields). Pass `--json` to emit `pangloss.find-row` v1 JSON Lines followed by a trailing
`{"type":"find-summary","counts":...,"truncated":...,"screenStatus":...,"stopReason"?:...}`
line; without `--json`, emits tab-separated KWIC concordance lines and prints the summary on
stderr.

## Optimize a grammar with stats

The default HermitCrab engine can collect opt-in statistics over a representative word list. The
reports identify expensive object kinds, rules that repeatedly produce nothing, and rules that
manufacture forms with no lexical root.

```powershell
pangloss batch <grammar> <words.txt> --out out.tsv --stats --threads 1 --word-timeout-ms 1000 --cache <cache.sqlite3>
pangloss stats <grammar> --cache <cache.sqlite3> --group group
pangloss stats <grammar> --cache <cache.sqlite3> --group never-fires
pangloss stats <grammar> --cache <cache.sqlite3> --group object --sort no-root
```

See [Optimize a grammar with PanGloss stats](optimize-grammar-with-stats.md) for the workflow,
report semantics, drill-down filters, machine-readable output and interpretation cautions. The
immutable SQLite contract is in [Grammar facts format](grammar-facts-format.md); schema v10
(`FACT_SCHEMA_VERSION`) can attach one validated frozen batch run.

## Rust API

For embedding from Rust, use `pg_parse::Morpher` (`rust/crates/pg-parse`) for direct word or batch parsing, or `pg_service::Session` and `pg_service::handle` (`rust/crates/pg-service`) for the `pangloss.serve` JSON request contract.
