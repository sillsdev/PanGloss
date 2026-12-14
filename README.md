<p align="center">
  <img src="docs/media/pangloss.jpg" alt="Joseph Jefferson as Dr. Pangloss" width="280">
</p>

# PanGloss

PanGloss parses words with a FieldWorks (FLEx) grammar. Give it a project file and a word list and
it returns each word's morphemes and glosses. PanGloss is a Rust port of FieldWorks' HermitCrab parser. It is checked against the C# parser with a shared conformance suite, and the known differences are
listed in [docs/divergences/](docs/divergences/README.md). Motif uses it as its parser.

## Quick start

Download a release binary from the GitHub releases page (`pangloss-linux-x64`, `pangloss-linux-arm64`,
`pangloss-linux-armhf`, `pangloss-alpine-x64`, `pangloss-alpine-arm64`, `pangloss-osx-arm64`, `pangloss-osx-x64`, `pangloss-win-x64.exe`, `pangloss-win-arm64.exe`; see [releasing](docs/development/releasing.md)). The commands below show
common options only; `pangloss --describe` is the complete list.

```
pangloss parse project.fwdata kufuna --gloss          # one word
pangloss batch project.fwdata words.txt --out out.tsv       # a word list to TSV
pangloss serve --project project.fwdata               # resident parser, JSONL on stdin/stdout
```

## What you can do

- Parse, batch and generate words: [`docs/cli.md`](docs/cli.md).
- Run a resident parser for other programs: [serve protocol](docs/formats/serve-protocol.md).
- Trace a parse, or ask why a word does not parse as given morphs: [trace format](docs/formats/trace-format.md), [`why-not`](docs/formats/why-not.md).
- Find slow or dead grammar rules from word-list statistics: [optimize with stats](docs/optimize-grammar-with-stats.md).
- Check a grammar for authoring problems, and keep the results in a facts database: [grammar diagnostics](docs/grammar-diagnostics.md), [facts format](docs/grammar-facts-format.md).
- Compare the FST path with HermitCrab on every word (`fst-verify`): [FST verification](docs/formats/fst-verify.md).
- Parse as if entries or rules were deleted (`--without`, `--retire`): [retire format](docs/retire-format.md).
- List every command, flag and serve operation as JSON (`pangloss --describe`): [INTERFACES.md](docs/formats/INTERFACES.md).

## How it works

```
grammar ──emit lexc──► foma compile ──► proposing FST          (once, at grammar load)

word ──FST propose──► candidate morpheme sequences ──HC confirm──► analyses
```

HermitCrab is the default engine. It is a port of the C# parser, line for line, and it is the
reference the rest is checked against. `parse`, `batch`, `serve` and `generate` use it, and
`--trace` works only here.

The compiled FST path (`batch --engine=fst`) is quarantined behind the off-by-default `old-fst` cargo feature (ADR 0019); no release build has it. A
[foma](https://fomafst.github.io/) network compiled from the grammar proposes candidate analyses,
and HermitCrab confirms each one. The proposer can cost speed and not correctness: an over-proposed
candidate is rejected by the confirmer, and every analysis the full engine finds is proposed. The
compiler refuses a grammar it cannot admit, and the run exits without falling back.

## Grammar inputs

| Extension | What it is |
|---|---|
| `.fwdata` | A FieldWorks project file, imported directly, with no FieldWorks-side export step |
| `.json` | A `pg-snapshot` project snapshot (PanGloss's own versioned JSON format) |
| `.xml` | Legacy HermitCrab XML export (being sunset; kept for the existing test corpus) |

See [grammar inputs](docs/grammar-inputs.md) for the import pipeline.

## Performance

- On one core, PanGloss parses about 50x as many words per second as HermitCrab 2025 (SIL.Machine v3.7.11), measured on Tamil with startup excluded. HermitCrab 2025 returns 96 analyses where PanGloss returns 134 on the same 6,000 words, so it does less work per word.
- With 16 of the machine's 20 logical cores, it is about 85x HermitCrab 2025's best measured multi-core setting (8 threads with server GC, the highest tried; range 393-860 words/s over 3 rounds).
- On Cebuano, the FieldWorks 9 and Nov 2026 HermitCrab builds could not finish a 50-word sample that PanGloss parsed in a third of a second. HermitCrab 2025 cannot load that grammar.

HermitCrab improved 4.2x during 2026, so the gap to current HermitCrab is smaller. Tamil, 6,000 word types, one thread, startup excluded
(words per second; PanGloss v0.35.7 `--threads 1`):

| Engine | Words/s | PanGloss speedup |
|---|---|---|
| PanGloss v0.35.7 | 7,678 | n/a |
| HermitCrab 2025 (v3.7.11, 2025-12-18) | 158 | 49x |
| HermitCrab in FieldWorks 9 (v3.8.2, 2026-04-16) | 270 | 28x |
| HermitCrab Nov 2026 (`277435b6`) | 660 | 12x |

PanGloss at 16 threads reaches 67,386 words/s, against 793 for HermitCrab 2025's best measured run, 85x.
PanGloss scales to about 4x at 4 threads (3.6x to 4.1x) and 9x to 10x at 16 (8.7x to 10.3x) on Tamil and Swahili. FieldWorks
cannot export the Swahili project. PanGloss is also 2.2x to 2.5x faster than v0.12.2 (Tamil 2.5x, Swahili 2.4x,
Cebuano 2.2x) and loads 2.5x to 4.3x faster.

The machine was shared. Load average was 12-38 on 20 logical cores for the one-thread table and 13-27 for PanGloss scaling, but
33-69 for the HermitCrab scaling runs, which makes the multi-core ratio somewhat favourable to PanGloss. Scaling figures are good to
about +-25%. The word lists are corpus types, most without an analysis, so absolute rates are specific to them. Method, versions and caveats: [`docs/benchmarks/2026-11-30-hc2025-multicore.md`](docs/benchmarks/2026-11-30-hc2025-multicore.md) and
[`docs/benchmarks/2026-11-30.md`](docs/benchmarks/2026-11-30.md).

Later changes are recorded in the [changelog](CHANGELOG.md) in their own units, such as work steps
and instruction counts. The per-corpus matrix is in [`docs/benchmark-matrix.md`](docs/benchmark-matrix.md).

### Benchmark it yourself

`tools/bench/compare-hermitcrab.ps1` (PowerShell 7, Windows and Linux) times a published SIL.Machine HermitCrab NuGet, or XAmple, against a published PanGloss release on your grammars, in wall-clock time under one memory cap and one CPU set. Only a row where PanGloss parses exactly the words the comparator attempted supports an "at least N times" claim.

```
pwsh tools/bench/compare-hermitcrab.ps1 -Grammars grammars.json -PanGlossVersion v0.39.32 -MachineVersion latest -TimeLimit 20m -MemoryCapGB 4 -OutDir bench-out
```

Grammar list format, inputs, row fields and what is untested on which OS: [`tools/bench/README.md`](tools/bench/README.md). A published table names its machine (CPU, cores, RAM, OS).

Results: coming after the first overnight run.

## Where it runs

- Inference: browser/WASM, word processors and native C hosts load a precompiled analysis package.
- Native build and diagnostics: FieldWorks and AI frameworks use the C ABI or the CLI.
- Reference tooling: source builds can compare words with the pinned C# Machine oracle.

Details, the diagnostic policy and the build and release model are in [`docs/deployment.md`](docs/deployment.md).

## Correctness and parity

`rust/` began as a from-scratch Rust reimplementation of `SIL.Machine.Morphology.HermitCrab`,
extracted from [`sillsdev/machine`](https://github.com/sillsdev/machine) as one squashed commit. The
parity contract is the shared conformance suite (`sillsdev/fieldworks-parser-conformance`, replayed
on the C# parser), and not this repo's history. PanGloss's internals can differ as long as the
suite stays green. Known differences are listed in [`docs/divergences/`](docs/divergences/README.md).
[`docs/hermitcrab-rust-port-audit.md`](docs/hermitcrab-rust-port-audit.md) records what was ported
and what is known to differ.

## Building from source

```
cd rust && cargo build --release
```

Layout, Windows and worktree notes are in [`docs/development/README.md`](docs/development/README.md).

## License

MIT, see [`LICENSE`](LICENSE).

Picture: Joseph Jefferson as Dr. Pangloss in "The Heir at Law". University of Illinois Urbana-Champaign Library, via [DPLA](https://dp.la/item/aa944742b5b9f5f4687e088e43a36f9a) and [Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Joseph_Jefferson_as_Dr._Pangloss_in_%22The_Heir_at_Law%22_-_DPLA_-_aa944742b5b9f5f4687e088e43a36f9a.jpg). Public domain in the US. Retouched.
