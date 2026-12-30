# PanGloss documentation

Index of PanGloss documentation, organized by reader. For machine-readable CLI and service discovery, run `pangloss --describe`.

## Integrators & hosts

- [**Integrator guide**](integrator-guide.md) — end-to-end guide to embedding PanGloss over `pangloss serve`, the C ABI (`pg-ffi`), and WebAssembly (`pg-wasm`), plus caching, `documentStats`, `suggest`, and cost/weight configuration.
- [**Serve protocol**](formats/serve-protocol.md) — full `pangloss.serve` (`schemaVersion` 4) JSONL contract: startup `ready`, ops, bounds, partials, and `cancel`.
- **Generated schemas & types** — [`pangloss-service.schema.json`](formats/pangloss-service.schema.json) (JSON Schema) and [`packages/service-types/index.d.ts`](../packages/service-types/index.d.ts) (TypeScript definitions for `Request`, `Response`, `Ready`, and every op payload).
- **C ABI header** — [`pangloss.h`](../rust/crates/pg-ffi/include/pangloss.h) (`hc_abi_version`, `hc_grammar_load`, `hc_service_open`, `hc_service_call`, `hc_service_free`, `hc_buf_free`).
- **WebAssembly bindings** — [`pg-wasm/src/lib.rs`](../rust/crates/pg-wasm/src/lib.rs) (`PanGlossGrammar`, `PgPack`, `PanGlossSession`).
- [**Deployment profiles**](deployment.md) — inference, native build/diagnostics, and reference oracle capabilities, plus the `.pgpack` model.
- [**Speller 1.0 design**](design/speller-1.0.md) — host spell-checking integration design.

## CLI & operations

- [**CLI reference**](cli.md) — `parse`, `batch`, `generate`, `why-not`, `grammar-health`, `screen`, and `--describe`.
- [**Word-level free translation**](word-translation.md) — offline English word translation from FieldWorks lexicons and feature catalogs (`--translate`, `MeaningNode`, `CatalogSourceId` checklist).
- [**Grammar inputs**](grammar-inputs.md) — `.fwdata` and `.fwbackup` direct import, `pg-snapshot` `.json`, and legacy HermitCrab `.xml` inputs.
- [**Grammar diagnostics**](grammar-diagnostics.md) and [**reference**](grammar-diagnostics-reference.md) — `grammar-health`, stored-analysis comparison, and per-code notes in [`diagnostics/`](diagnostics/).
- [**Grammar facts format**](grammar-facts-format.md) — `facts` SQLite database (`pangloss-grammar-facts` v10).
- [**Optimize a grammar with stats**](optimize-grammar-with-stats.md) — identifying slow or dead rules from batch stats.
- [**Generation requests**](generation.md) — `generate` request schema (`schemaVersion` 1) and batch generation.
- [**Retire format**](retire-format.md) — `--without` / `--retire` what-if deletion reports (`pangloss.retire` v2).

## Formats & contracts

- [**Formats index**](formats/README.md) — external reader guide to PanGloss file and stream formats.
- [**Interfaces inventory**](formats/INTERFACES.md) — table of CLI commands, flags, serve ops, formats, env vars, and WASM items (pinned against `pangloss --describe`).
- [**Grammar & snapshot**](formats/grammar-format.md) and [`snapshot-format.md`](snapshot-format.md) — compiled grammar JSON and `pangloss.snapshot`.
- [**HermitCrab mechanics**](formats/hc-mechanics.md) — how the engine parses a word against a compiled grammar.
- [**Traces & diagnostics**](formats/trace-format.md), [`trace-details.md`](formats/trace-details.md), [`rejection-trace-v1.md`](formats/rejection-trace-v1.md), and [`why-not.md`](formats/why-not.md) — derivation trees, diagnostic envelopes, rejection observations, and `why-not`.
- [**Batch, screen & text**](formats/batch-tsv.md), [`parse-analysis-format.md`](parse-analysis-format.md), [`screen.md`](formats/screen.md), and [`text-analysis-format.md`](text-analysis-format.md) — batch TSV, ordered parse morphology, FST screen, and text analysis.
- [**Speller & lexicon data**](formats/cost-table.md), [`suggest-weights.md`](formats/suggest-weights.md), [`spelling-marks.md`](formats/spelling-marks.md), [`word-lists.md`](formats/word-lists.md), and [`morpheme-stats.md`](formats/morpheme-stats.md) — keyboard cost tables, suggest ranking weights, spelling marks, word lists, and morpheme stats.
- [**Errors, compile errors & stats**](formats/diagnostics.md), [`error.md`](formats/error.md), [`compile-errors.md`](compile-errors.md), [`stats-cache.md`](formats/stats-cache.md), and [`export-hc-xml.md`](formats/export-hc-xml.md).

## Architecture & ADRs

- [**Architecture Decision Records (`adr/`)**](adr/) — numbered decisions (`0001`–`0036`), including [`0001-honest-capability-boundary.md`](adr/0001-honest-capability-boundary.md), [`0004-runtime-feature-compatibility.md`](adr/0004-runtime-feature-compatibility.md), [`0014-fieldworks-producible-scope.md`](adr/0014-fieldworks-producible-scope.md), [`0017-screen-never-loses-an-hc-reading.md`](adr/0017-screen-never-loses-an-hc-reading.md), [`0018-bad-grammars-degrade-and-warn.md`](adr/0018-bad-grammars-degrade-and-warn.md), [`0020-one-spelling-source-per-language.md`](adr/0020-one-spelling-source-per-language.md), [`0021-lookalike-letters-are-flagged-not-folded.md`](adr/0021-lookalike-letters-are-flagged-not-folded.md), [`0022-cost-table-format-and-no-keyboard-logic.md`](adr/0022-cost-table-format-and-no-keyboard-logic.md), [`0023-pangloss-builds-keyboard-cost-tables.md`](adr/0023-pangloss-builds-keyboard-cost-tables.md), [`0024-text-intake-normalization-and-prefiltering.md`](adr/0024-text-intake-normalization-and-prefiltering.md), [`0025-modular-warm-runtime-and-pluggable-ranking.md`](adr/0025-modular-warm-runtime-and-pluggable-ranking.md), [`0026-cascade-runtime-compiler-seam.md`](adr/0026-cascade-runtime-compiler-seam.md), [`0033-word-translation-shows-the-derived-word.md`](adr/0033-word-translation-shows-the-derived-word.md), [`0034-word-translation-rules-run-in-four-steps-inside-out.md`](adr/0034-word-translation-rules-run-in-four-steps-inside-out.md), and [`0035-a-combined-meaning-is-its-own-lexicon-entry.md`](adr/0035-a-combined-meaning-is-its-own-lexicon-entry.md).
- [**Design notes (`design/`)**](design/) — [`controls-that-cannot-act.md`](design/controls-that-cannot-act.md), [`parse-cost.md`](design/parse-cost.md), [`screen-template-stage.md`](design/screen-template-stage.md), and [`build-resource-governance.md`](design/build-resource-governance.md).
- [**Rust workspace crate map**](../rust/README.md) — crate boundaries and dependency profiles.

## Development & testing

- [**Developing PanGloss**](development/README.md) — workspace layout, platform notes, and developer guides.
- [**Agent build loop**](development/agent-build-loop.md) — managed `pg.ps1` build/test workflow, `sccache`, and CI checks.
- [**Development workflow**](development-workflow.md) and [**Code review standards**](code-review-standards.md) — PR preparation, Jira, and review checklist.
- [**Policies & packaging**](development/memoization-exceptions.md), [`rust-toolchain.md`](development/rust-toolchain.md), [`wasm-size-budget.md`](development/wasm-size-budget.md), and [`releasing.md`](development/releasing.md).
- [**Doc & fixture gates**](design/agent-doc-gates.md) and [`fixture-pins.md`](design/fixture-pins.md).

## Conformance & divergences

- [**Divergences (`divergences/`)**](divergences/README.md) — intentional and temporary differences from C# `SIL.Machine.Morphology.HermitCrab` (`hc.dll`).
- [**HermitCrab Rust port audit**](hermitcrab-rust-port-audit.md) — what was ported and known differences.
- [**Conformance suite**](design/conformance-suite.md), [**staging plan**](conformance-staging-plan.md), and [**conformance notes (`conformance/`)**](conformance/) — oracle replay, synthetic fixtures, and typology/representation notes.
- [**Suspected upstream issues**](suspected-upstream-issues.md) — upstream HermitCrab/Machine findings.

## Research & benchmarks

- [**Parser benchmarks**](benchmarks/README.md) — auto-updated headline wall-clock timings vs. C# HermitCrab (`SIL.Machine`), plus earlier reports in [`benchmarks/`](benchmarks/).
- [**Speller vs. Hunspell**](benchmarks/speller-vs-hunspell.md) — v0.58.0 6-grammar coverage, suggestion Top-1, false-accept rate, and caveats.
- [**FST research index**](research/README.md) and [**technique index**](research/technique-index.md) — FST construction research and gotchas.
- [**FST plans (`fst-plan/`)**](fst-plan/) and [**history (`history/`)**](history/) — FST strategy notes and port history.
- [**PanGloss Publications**](https://github.com/sillsdev/PanGloss-Publications) — monograph, optimization paper and talk, and [**PanGloss in Brief**](https://github.com/sillsdev/PanGloss-Publications/tree/main/pitch) ([13-page overview PDF](https://github.com/sillsdev/PanGloss-Publications/blob/main/pitch/dist/PanGloss-in-Brief.pdf), [short script](https://github.com/sillsdev/PanGloss-Publications/blob/main/pitch/pitch-short.md)).
