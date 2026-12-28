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

<!-- bench:begin -->
PanGloss v0.56.1 against the C# HermitCrab, the parser it is a port of. Both read the same words with the same grammars.

**Against HermitCrab 3.9.8** (the newest release)

| Grammar | Words tried | C# finished | C# processor time | PanGloss processor time | PanGloss is faster by |
|---|---:|---:|---:|---:|---:|
| North Sámi | 173 of 2,000 | 164 | 4,778 s | 1.8 s | at least 2,600× |
| Mbugwe | 578 of 1,645 | 560 | 4,790 s | 15 s | at least 310× |
| Indonesian | 70 (all) | 70 | 14 s | 0.08 s | 180× |
| Amharic | 673 (all) | 669 | 178 s | 1.1 s | 160× |
| Sena | 6,146 (all) | 5,134 | 525 s | 5.9 s | 89× |
| Swahili | 6,346 (all) | 4,421 | 449 s | 5.8 s | 77× |
| Awetí | 206 (all) | 194 | 86 s | 1.5 s | 57× |
| Tamil | 6,959 (all) | 6,959 | 43 s | 1.2 s | 35× |

**Against HermitCrab 3.8.1** (early 2026)

| Grammar | Words tried | C# finished | C# processor time | PanGloss processor time | PanGloss is faster by |
|---|---:|---:|---:|---:|---:|
| North Sámi | 8 of 2,000 | 0 | 4,792 s | 0.08 s | at least 60,000× |
| Awetí | 27 of 206 | 13 | 4,786 s | 0.27 s | at least 18,000× |
| Amharic | 179 of 673 | 136 | 4,800 s | 0.31 s | at least 15,000× |
| Swahili | 178 of 6,346 | 143 | 1,608 s | 0.13 s | at least 12,000× |
| Mbugwe | 140 of 1,645 | 126 | 4,791 s | 1.5 s | at least 3,200× |
| Sena | 3,695 of 6,146 | 3,142 | 2,372 s | 3.7 s | at least 640× |
| Indonesian | 70 (all) | 70 | 23 s | 0.08 s | 300× |
| Tamil | 6,959 (all) | 6,959 | 73 s | 1.1 s | 66× |

**How to read the numbers**

- **Processor time** is the work of all processor cores added up: 8 cores busy for 10 minutes are 4,800 seconds. It covers parsing only; loading the grammar is left out on both sides. PanGloss loads each of these grammars in under half a second.
- **C# had 10 minutes, 8 cores and 4 GB of memory for each grammar.** "173 of 2,000" means that it had started 173 words when its time or memory ran out. PanGloss is timed on those same 173 words. C# had not finished all of them, so the true difference is larger: **at least**.
- **"(all)"** means that C# reached the end of the list. Its time is then the sum of its times for the single words.
- **Small PanGloss times are measured by repeating the words** until they take about 3 seconds, and dividing. As a check, we also took the words' share of the counted work of the whole list: on the seven lists where we tried it, the two agreed within 18%.
- **Words that C# did not finish** had run out of time or memory, have letters that the grammar does not define (Swahili, Sena), or stopped with an error whose cause we have not confirmed (a few in Awetí, Amharic and Mbugwe). PanGloss finishes at least as many words in every row.
- **Same answers:** the known differences between the two parsers are listed in [docs/divergences](docs/divergences/README.md).
- Factors are rounded down to two figures.

**What to keep in mind:** the PanGloss times are from 28 December 2026 on a busy machine, which makes PanGloss look slower than it is. The C# times are from 14 December 2026, on the same kind of processor (Intel i7-12700) under Windows, and other programs were also running during some of them. A run on a quiet machine will replace these figures. Data: [`tools/bench/results/2026-12-28`](tools/bench/results/2026-12-28/README.md).
<!-- bench:end -->

Older measurements: [`docs/benchmarks/`](docs/benchmarks) and [`docs/benchmark-matrix.md`](docs/benchmark-matrix.md).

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
