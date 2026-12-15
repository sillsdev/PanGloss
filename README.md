<p align="center">
  <img src="docs/media/pangloss.jpg" alt="Joseph Jefferson as Dr. Pangloss" width="280">
</p>

# PanGloss

PanGloss parses words with a FieldWorks (FLEx) grammar. Give it a project file and a word list and
it returns each word's morphemes and glosses. PanGloss is a Rust port of FieldWorks' HermitCrab parser. It is checked against the C# parser with a shared conformance suite, and the known differences are
listed in [docs/divergences/](docs/divergences/README.md). Motif uses it as its parser.

**New here?** Read [PanGloss in Brief](docs/pitch/dist/PanGloss-in-Brief.pdf) (PDF, 13 pages) and its [script](docs/pitch/pitch-short.md).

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

The compiled FST path (`batch --engine=fst`) was removed (ADR 0019). The lazy cascade behind `pangloss screen` is the FST work that ships.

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
pwsh tools/bench/compare-hermitcrab.ps1 -Grammars grammars.json -PanGlossVersion v0.39.32 -TimeLimit 20m -MemoryCapGB 4 -OutDir bench-out
```

To refresh only the PanGloss side against the stored Machine result (no Machine run), add `-PanGlossOnly`; it refuses if the grammar, word list or `-MachineVersion` differs from the stored baseline.

Grammar list format, inputs, row fields and what is untested on which OS: [`tools/bench/README.md`](tools/bench/README.md). A published table names its machine (CPU, cores, RAM, OS).

Results, from the first overnight run (regenerated by `pwsh tools/bench/update-numbers.ps1 -Results tools/bench/results/2026-12-14`; see [`tools/bench/README.md`](tools/bench/README.md#update-the-published-numbers)):

<!-- bench:begin -->
Harness `bench-baseline-2026-12-14 (e1fdae014)`, 2026-12-14. Windows 10, Intel i7-12700 (12 cores, 20 threads), 63.7 GB RAM. 10-minute limit per engine, 4 GB memory cap, 8 CPUs. HermitCrab for every grammar. PanGloss v0.40.0.

Total wall time, grammar loading included. PanGloss is timed on exactly the words the Machine run attempted and finished at least as many. "Faster" is rounded down.

**Machine as of early 2026** (HermitCrab 3.8.1)

| grammar | Machine | PanGloss, same words | PanGloss faster by at least |
|---|---|---|---:|
| indonesian | 70 words in 3.5 s | 70 words in 0.30 s | 11x |
| aweti | 13 words in 600 s (out of memory) ‡ † | 24 words in 0.28 s | 2,100x |
| amharic | 136 words in 600 s (time limit) ‡ † | 175 words in 0.28 s | 2,100x |
| mbugwe | 126 words in 600 s (time limit) ‡ † | 140 words in 0.27 s | 2,200x |
| sena | 3,142 words in 297 s (out of memory) ‡ † | 3,143 words in 0.81 s | 360x |
| tam | 6,959 words in 10.1 s | 6,959 words in 0.28 s | 36x |
| swh | 143 words in 203 s (out of memory) ‡ | 151 words in 0.28 s | 720x |
| sme | 0 words in 602 s (time limit) † | 8 words in 0.27 s | 2,200x § |

**Machine today** (HermitCrab 3.9.8)

| grammar | Machine | PanGloss, same words | PanGloss faster by at least |
|---|---|---|---:|
| indonesian | 70 words in 2.2 s | 70 words in 0.28 s | 7x |
| aweti | 194 words in 14 s ‡ † | 194 words in 0.81 s | 17x |
| amharic | 669 words in 23 s ‡ † | 669 words in 0.27 s | 84x |
| mbugwe | 560 words in 600 s (time limit) ‡ | 577 words in 2.4 s | 240x |
| sena | 5,134 words in 67 s ‡ † | 5,134 words in 1.1 s | 61x |
| tam | 6,959 words in 6.7 s | 6,959 words in 0.28 s | 24x |
| swh | 4,421 words in 58 s ‡ | 4,421 words in 0.80 s | 73x |
| sme | 164 words in 600 s (time limit) ‡ † | 172 words in 0.82 s | 730x |

Read with these:

- Loading is included in every time (total wall time).
- tam, swh and sme have phonological rules, so they are compared in HermitCrab. Their FieldWorks projects have no ActiveParser set (XAmple by default); FieldWorks' own loader converted them and that conversion is in no time.
- swh uses the 2026-12-10 grammar: the 2026-11-03 copy has two "+" boundary markers and FieldWorks refuses it. Same 6,346 words.
- Words with characters a grammar does not define are not counted (swh 1,925, sena 1,012 of the full lists). sme uses 2,000 word types from the screen set.
- One measurement per cell, and the quiet wait was off (other load on the machine was allowed), so treat a ratio as the least it can be, not a precise figure.
- PanGloss is equivalent* to Machine: the asterisk is the documented divergences ([list](https://github.com/sillsdev/PanGloss/blob/main/docs/divergences/README.md)), mostly HermitCrab bugs PanGloss does not copy and work limits. PanGloss is timed on exactly the words Machine attempted and finishes at least as many.
- ‡ Machine errored on some words in this row. Errored words are not counted as finished; for swh and sena they are the words with characters the grammar does not define, for aweti, amharic and mbugwe the cause is unconfirmed.
- † Other load on the machine rose while this Machine row ran (a contested row).
- § Machine finished 0 words, so this is a ratio of times, not of work done.
- Run data and the manifest that picks each row: [tools/bench/results/2026-12-14](https://github.com/sillsdev/PanGloss/tree/main/tools/bench/results/2026-12-14).
<!-- bench:end -->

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
