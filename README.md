<p align="center">
  <img src="docs/media/pangloss.jpg" alt="Joseph Jefferson as Dr. Pangloss" width="280">
</p>

# PanGloss

PanGloss parses words with a FieldWorks (FLEx) grammar. Give it a project file and a word list and
it returns each word's morphemes and glosses. PanGloss is a Rust port of FieldWorks' HermitCrab parser. It is checked against the C# parser with a shared conformance suite, and the known differences are
listed in [docs/divergences/](docs/divergences/README.md). Motif uses it as its parser.

**New here?** Read [PanGloss in Brief](docs/pitch/dist/PanGloss-in-Brief.pdf) (PDF, 13 pages) and its [script](docs/pitch/pitch-short.md).

## Try it

- **In your browser, nothing to install:** [PanGloss Public Grammars](https://johnml1135.github.io/pangloss-public-grammars/). Pick a language, type words or a text, and see how PanGloss reads them. It is a tech demo and changes quickly.
- **With your own grammar:** [Vern](https://github.com/johnml1135/vern), an extension for VS Code (preview). Point it at your FieldWorks project, and it checks spelling, shows how each word is built and searches your files by morpheme. It reads the project and never changes it. See [Getting started](https://github.com/johnml1135/vern/blob/main/docs/getting-started.md).

## Quick start

Download a release binary from the GitHub releases page (`pangloss-linux-x64`, `pangloss-linux-arm64`,
`pangloss-osx-arm64`, `pangloss-osx-x64`, `pangloss-win-x64.exe`, `pangloss-win-arm64.exe`; see [releasing](docs/development/releasing.md)). A browser host
can take `pangloss-wasm-web.tar.gz` instead: the `web` ES module package of `pg-wasm`, built with `pack-gzip`. The commands below show
common options only; `pangloss --describe` is the complete list.

```
pangloss parse project.fwdata kufuna --gloss          # one word
pangloss batch project.fwdata words.txt --out out.tsv       # a word list to TSV
pangloss serve --project project.fwdata               # resident parser, JSONL on stdin/stdout
```

## What you can do

- Parse, batch and generate words: [`docs/cli.md`](docs/cli.md).
- Run a resident parser for other programs: [serve protocol](docs/formats/serve-protocol.md).
- Embed PanGloss via subprocess, C ABI (`pg-ffi`), or WebAssembly (`pg-wasm`): [integrator guide](docs/integrator-guide.md).
- Trace a parse, or ask why a word does not parse as given morphs: [trace format](docs/formats/trace-format.md), [`why-not`](docs/formats/why-not.md).
- Find slow or dead grammar rules from word-list statistics: [optimize with stats](docs/optimize-grammar-with-stats.md).
- Check a grammar for authoring problems, and keep the results in a facts database: [grammar diagnostics](docs/grammar-diagnostics.md), [facts format](docs/grammar-facts-format.md).
- Parse as if entries or rules were deleted (`--without`, `--retire`): [retire format](docs/retire-format.md).
- List every command, flag and serve operation as JSON (`pangloss --describe`): [INTERFACES.md](docs/formats/INTERFACES.md).
- Browse all documentation by topic: [`docs/README.md`](docs/README.md).

## How it works

```
word  ──► HermitCrab analysis ──► analyses                 (parse, batch, serve)

words ──► pangloss screen     ──► yes / no / undecided     (a separate fast check)
```

HermitCrab analyses the word. PanGloss's engine is a port of the C# parser, which is the
reference it is checked against. `--trace` shows its steps.

`pangloss screen` is for sorting long word lists. It runs a finite-state approximation of the grammar
and returns no analyses: a `no` is never a word HermitCrab parses, and a case it cannot settle is
`undecided`. See [the screen format](docs/formats/screen.md).

## Grammar inputs

| Extension | What it is |
|---|---|
| `.fwdata` | A FieldWorks project file, imported directly, with no FieldWorks-side export step |
| `.json` | A `pg-snapshot` project snapshot (PanGloss's own versioned JSON format) |
| `.xml` | Legacy HermitCrab XML export (being sunset; kept for the existing test corpus) |

See [grammar inputs](docs/grammar-inputs.md) for the import pipeline.

## Performance

PanGloss against HermitCrab (SIL.Machine), timed on the same words under the same memory cap and CPU set. The tables below are generated from the committed run in `tools/bench/results/2026-12-19` by `pwsh tools/bench/update-numbers.ps1 -Results tools/bench/results/2026-12-19` (see [`tools/bench/README.md`](tools/bench/README.md#update-the-published-numbers)). Earlier measurements are kept as history in [`docs/benchmarks/2026-11-30.md`](docs/benchmarks/2026-11-30.md) and [`docs/benchmarks/2026-11-30-hc2025-multicore.md`](docs/benchmarks/2026-11-30-hc2025-multicore.md); later changes are in the [changelog](CHANGELOG.md), and the per-corpus matrix is in [`docs/benchmark-matrix.md`](docs/benchmark-matrix.md).

<!-- bench:begin -->
Harness `bench-baseline-2026-12-14 (e1fdae014) + -PanGlossOnly (25 ms poll, outer 4 GB cgroup)`, 2026-12-19. Intel i7-12700 (12 cores, 20 threads); PanGloss v0.47.0 on Ubuntu 26.04 LTS (WSL2, 31.3 GB RAM) vs stored Machine baseline on Windows 10 (63.7 GB RAM). 10-minute limit per engine, 4 GB memory cap, 8 CPUs. HermitCrab for every grammar. PanGloss v0.47.0.

Total wall time, grammar loading included. PanGloss is timed on exactly the words the Machine run attempted and finished at least as many. "Faster" is rounded down.

**Machine as of early 2026** (HermitCrab 3.8.1)

| grammar | Machine | PanGloss, same words | PanGloss faster by at least |
|---|---|---|---:|
| indonesian | no claim: PanGloss wall time under 100 ms: use more words | | |
| aweti | 13 words in 600 s (out of memory) ‡ † | 24 words in 0.15 s | 3,900x |
| amharic | no claim: PanGloss wall time under 100 ms: use more words | | |
| mbugwe | 126 words in 600 s (time limit) ‡ † | 140 words in 0.15 s | 3,800x |
| sena | 3,142 words in 297 s (out of memory) ‡ † | 3,143 words in 0.33 s | 900x |
| tam | 6,959 words in 10.1 s | 6,959 words in 0.12 s | 82x |
| swh | 143 words in 203 s (out of memory) ‡ | 151 words in 0.10 s | 1,900x |
| sme | 0 words in 602 s (time limit) † | 8 words in 0.16 s | 3,700x § |

**Machine today** (HermitCrab 3.9.8)

| grammar | Machine | PanGloss, same words | PanGloss faster by at least |
|---|---|---|---:|
| indonesian | no claim: PanGloss wall time under 100 ms: use more words | | |
| aweti | 194 words in 14 s ‡ † | 194 words in 0.60 s | 23x |
| amharic | 669 words in 23 s ‡ † | 669 words in 0.17 s | 130x |
| mbugwe | 560 words in 600 s (time limit) ‡ | 577 words in 1.5 s | 390x |
| sena | 5,134 words in 67 s ‡ † | 5,134 words in 0.54 s | 120x |
| tam | 6,959 words in 6.7 s | 6,959 words in 0.12 s | 56x |
| swh | 4,421 words in 58 s ‡ | 4,421 words in 0.42 s | 130x |
| sme | 164 words in 600 s (time limit) ‡ † | 172 words in 0.41 s | 1,400x |

Read with these:

- Loading is included in every time (total wall time).
- Machine rows come from the stored 2026-12-14 Windows 10 baseline (tools/bench/baseline); PanGloss v0.47.0 ran via -PanGlossOnly on the same Intel i7-12700 under Ubuntu 26.04 LTS (WSL2) inside a 4 GB outer cgroup (MemoryMax + MemorySwapMax=0) with quiet-load gating (-MaxLoad 4.0 -MaxForeignCores 3.0; all PanGloss rows uncontested).
- Same-host v0.40.0 -> v0.47.0 Linux 3-trial medians (8 CPUs) improved 6 of 8 grammars: sena -34.1%, mbugwe -11.4%, tam -9.7%, indonesian -8.8%, swh -7.5%, amharic -6.5% (aweti +2.1%, sme +5.2% load-dominated). Short-run wall times also reflect fixing the 250 ms polling floor in compare-hermitcrab.ps1 / measure.ps1.
- tam, swh and sme have phonological rules, so they are compared in HermitCrab. Their FieldWorks projects have no ActiveParser set (XAmple by default); FieldWorks' own loader converted them and that conversion is in no time.
- swh uses the 2026-12-10 grammar: the 2026-11-03 copy has two "+" boundary markers and FieldWorks refuses it. Same 6,346 words.
- Words with characters a grammar does not define are not counted (swh 1,925, sena 1,012 of the full lists). sme uses 2,000 word types from the screen set.
- PanGloss is equivalent* to Machine: the asterisk is the documented divergences ([list](https://github.com/sillsdev/PanGloss/blob/main/docs/divergences/README.md)), mostly HermitCrab bugs PanGloss does not copy and work limits. PanGloss is timed on exactly the words Machine attempted and finishes at least as many.
- ‡ Machine errored on some words in this row. Errored words are not counted as finished; for swh and sena they are the words with characters the grammar does not define, for aweti, amharic and mbugwe the cause is unconfirmed.
- † Other load on the machine rose while this Machine row ran (a contested row).
- § Machine finished 0 words, so this is a ratio of times, not of work done.
- Run data and the manifest that picks each row: [tools/bench/results/2026-12-19](https://github.com/sillsdev/PanGloss/tree/main/tools/bench/results/2026-12-19).
<!-- bench:end -->

### Benchmark it yourself

`tools/bench/compare-hermitcrab.ps1` (PowerShell 7, Windows and Linux) times a published SIL.Machine HermitCrab NuGet, or XAmple, against a published PanGloss release on your grammars, in wall-clock time under one memory cap and one CPU set. Only a row where PanGloss parses exactly the words the comparator attempted supports an "at least N times" claim.

```
pwsh tools/bench/compare-hermitcrab.ps1 -Grammars grammars.json -PanGlossVersion v0.39.32 -TimeLimit 20m -MemoryCapGB 4 -OutDir bench-out
```

To refresh only the PanGloss side against the stored Machine result (no Machine run), add `-PanGlossOnly`; it refuses if the grammar, word list or `-MachineVersion` differs from the stored baseline.

Grammar list format, inputs, row fields and what is untested on which OS: [`tools/bench/README.md`](tools/bench/README.md). A published table names its machine (CPU, cores, RAM, OS).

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
