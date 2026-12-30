# 0037. Interlinear `.fw.md` export in a native-only `pg-fwmd` crate

Status: accepted (2026-12-30)

## Context

PanGloss needs to export FieldWorks interlinear texts as deterministic `.fw.md` files for editing, review, and downstream tooling (tracking issue `sillsdev/PanGloss#1877`), matching the `{.gloss}` block format specified in Fieldworks-Linguistic-Markdown ADR 0004 (`#266`).

Keeping the full `.fwdata` XML DOM resident on `pg_service::Session` would bloat memory for every serve session (real projects reach tens of megabytes). Linking XML text-export code into `pg-wasm` would inflate the browser bundle budget, and coupling it into `pg-load`, `pg-parse`, or `pg-grammar` would slow or complicate every grammar load and parse.

## Decision

### 1. Crate boundary and zero overhead

Add a standalone workspace crate `rust/crates/pg-fwmd/`:

- Depends only on `quick-xml`, `zip`, `sha2`, `serde`, `thiserror`, and `unicode-normalization` (no `pg-load`, `pg-parse`, `pg-grammar`, or `pg-fwdata`).
- Wired into `pg-service` exclusively under `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]`, so `pg-wasm` and its size budget are untouched.
- Zero runtime or compile-time overhead on `pg-load`, `pg-parse`, and `pg-grammar`.
- Accepts an optional `WordParser` trait callback so `parseMissing` stays decoupled from `pg-parse`.

### 2. On-demand `.fwdata` / `.fwbackup` reading in `exportFwmd`

`pg_service::GrammarRuntime` stores only `project_path: Option<PathBuf>` on non-wasm32 targets (populated via `Session::with_project_path` when `pangloss serve` loads a `.fwdata` or `.fwbackup`). The full `.fwdata` XML DOM is never retained on `Session`.

When `exportFwmd` is called, it streams the required FieldWorks classes (`LangProject`, `Text`, `StText`, `StTxtPara`, `Segment`, `Note`, `WfiWordform`, `WfiAnalysis`, `WfiGloss`, `WfiMorphBundle`, `PunctuationForm`, `CmAgent`, `CmAgentEvaluation`, `LexEntry`, `MoStemAllomorph`, `MoAffixAllomorph`, `MoAffixProcess`, `MoMorphType`, `MoStemMsa`, `MoInflAffMsa`, `MoDerivAffMsa`, `MoUnclassifiedAffixMsa`, `LexSense`, `CmPossibility`, `PartOfSpeech`) on demand from the project file. Sessions loaded from `.pgpack`, snapshot `.json`, or HC XML return `bad_request`.

### 3. CLI and service op surface

- Service op `exportFwmd` (experimental, native-only):
  - Request: `{ kind?: "texts", textGuids?: string[], parseMissing?: boolean, language?: string, grammarId?: string }`
  - Response: `{ texts: [{ guid, title, markdown, sha256, paragraphs, segments, words, staleTargets }], missingTargets }`
- CLI subcommand `pangloss export-fwmd <project.fwdata|.fwbackup> [--kind texts] [--text <guid>]... [--parse-missing] [--out <dir|file>] [--json]` (experimental, schema `pangloss.export-fwmd` v1).
  - Refuses `--out <file>` when exporting multiple texts (error names what failed).
  - Both entry points call `pg_fwmd::export_texts_from_path`.

### 4. Output format and determinism

Each text emits UTF-8, LF-terminated (`\n`) `.fw.md` with YAML front matter (`title`, `vernacular`, `analysis`, `fwGuid`), heading, `silfw://` deep link (`tool=interlinearEdit`), and `{.gloss}` blocks in the exact row order of Fieldworks-Linguistic-Markdown ADR 0004 (`#266`):

`tx mb lc ge ps wg wc ap ft lt nt wa am ms sn`

- ID rows (`wa`, `am`, `ms`, `sn`) sit last.
- Optional segment prose rows (`ft`, `lt`, `nt`) are omitted when absent or empty.
- Unanalyzed words emit `?` in morph/word gloss rows, `\ap none`, and `*` in ID rows.
- Punctuation is its own `\tx` token with `*` in every other row.
- `\ap` takes values in `{approved, unapproved, parser, none, *}`.
- When `parseMissing` is enabled and a word lacks a stored analysis (and is not punctuation), the optional `WordParser` callback supplies a reading marked `\ap parser` with `\wa *` and IDs resolved from the project tables where available.
- Texts follow `LangProject.Texts` order (with any unreferenced `Text` records appended sorted by canonical lowercase GUID). All diagnostic arrays are sorted and deduplicated.

### 5. Stale and missing target reporting

Dangling or wrong-class GUID references never fail the export. They are emitted as structured diagnostics (`staleTargets` per text and `missingTargets` at top level, including any requested `textGuids` not found in the project) while the markdown substitutes `?` or `*` for the affected cell.

## Scope: Slice 1 vs Slice 2

- **Slice 1 (this ADR):** Interlinear Texts exporter (`kind: "texts"`), `pg-fwmd`, `exportFwmd` op, `pangloss export-fwmd` CLI.
- **Slice 2 (deferred):** Guide / issues export and optional link-list deduplication mode.

## Consequences

- `pg-wasm` size budget, `pg-load`, `pg-parse`, and `pg-grammar` are unaffected.
- `exportFwmd` pays disk I/O and streaming XML parse cost only when invoked.
- Callers get byte-identical `.fw.md` output across runs for the same project bytes.
