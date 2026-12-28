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
PanGloss v0.56.1 against the C# HermitCrab, the parser it is a port of. Both read the same words with the same grammars. **C# used 8 processor cores and PanGloss used one.**

**Against HermitCrab 3.9.8** (the newest release)

| Grammar | Words tried | C# finished | C#, 8 cores | PanGloss, 1 core | PanGloss is faster by at least |
|---|---:|---:|---:|---:|---:|
| North Sámi | 173 of 2,000 | 164 | 597 s | 1.8 s | 330× |
| Mbugwe | 578 of 1,645 | 560 | 599 s | 15 s | 38× |
| Indonesian | 70 (all) | 70 | 2.0 s | 0.08 s | 26× |
| Amharic | 673 (all) | 669 | 23 s | 1.1 s | 20× |
| Sena | 6,146 (all) | 5,134 | 66 s | 5.9 s | 11× |
| Swahili | 6,346 (all) | 4,421 | 56 s | 5.8 s | 9.8× |
| Awetí | 206 (all) | 194 | 13 s | 1.5 s | 8.4× |
| Tamil | 6,959 (all) | 6,959 | 6.1 s | 1.2 s | 5.1× |

**Against HermitCrab 3.8.1** (early 2026)

| Grammar | Words tried | C# finished | C#, 8 cores | PanGloss, 1 core | PanGloss is faster by at least |
|---|---:|---:|---:|---:|---:|
| North Sámi | 8 of 2,000 | 0 | 599 s | 0.08 s | 7,500× |
| Awetí | 27 of 206 | 13 | 598 s | 0.27 s | 2,200× |
| Amharic | 179 of 673 | 136 | 600 s | 0.31 s | 1,900× |
| Swahili | 178 of 6,346 | 143 | 201 s | 0.13 s | 1,500× |
| Mbugwe | 140 of 1,645 | 126 | 599 s | 1.5 s | 400× |
| Sena | 3,695 of 6,146 | 3,142 | 296 s | 3.7 s | 81× |
| Indonesian | 70 (all) | 70 | 3.4 s | 0.08 s | 43× |
| Tamil | 6,959 (all) | 6,959 | 9.7 s | 1.1 s | 8.8× |

**How to read the numbers**

- **The times cover parsing only.** Loading the grammar is left out on both sides; PanGloss loads each of these grammars in under half a second.
- **C#** is the time that passed while it parsed on 8 cores. **PanGloss** is the processor time that it needed on one core. With 8 cores PanGloss is faster still, so every factor is **at least**.
- **C# had 10 minutes and 4 GB of memory for each grammar.** "173 of 2,000" means that it had started 173 words when its time or memory ran out. PanGloss is timed on those same 173 words. C# had not finished all of them, so there the true difference is larger again. **"(all)"** means that C# reached the end of the list.
- **Much of C#'s time is memory clean-up**, during which its cores wait: 410 of the 597 seconds for North Sámi with 3.9.8.
- **Small PanGloss times are measured by repeating the words** until they take about 3 seconds, and dividing.
- **PanGloss reached no limit.** The only words it did not parse have letters that the grammar does not define (1,925 in Swahili and 1,012 in Sena). C# does not parse those either.
- **Same answers:** the known differences between the two parsers are listed in [docs/divergences](docs/divergences/README.md).
- Factors are rounded down.

**What to keep in mind:** the PanGloss times are from 28 December 2026 on a busy machine, which makes PanGloss look slower than it is. The C# times are from 14 December 2026, on the same kind of processor (Intel i7-12700) under Windows, and other programs were also running during some of them. A run on a quiet machine, with 8 cores for both, will replace these figures. Data: [`tools/bench/results/2026-12-28`](tools/bench/results/2026-12-28/README.md).

**Correction:** for about an hour on 28 December this section gave larger factors (up to 60,000×). They counted C#'s 8 cores as busy the whole time, which they were not.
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
