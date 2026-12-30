<p align="center">
  <img src="docs/media/pangloss.jpg" alt="Joseph Jefferson as Dr. Pangloss" width="280">
</p>

# PanGloss

PanGloss parses words with a FieldWorks (FLEx) grammar. Give it a project file and a word list and
it returns each word's morphemes and glosses—plus optional offline [word-level free translation](docs/word-translation.md) into English, a feature not in HermitCrab. PanGloss is a Rust port of FieldWorks' HermitCrab parser. It is checked against the C# parser with a shared conformance suite, and the known differences are
listed in [docs/divergences/](docs/divergences/README.md). Motif uses it as its parser.

**New here?** Read [PanGloss in Brief](https://github.com/sillsdev/PanGloss-Publications/blob/main/pitch/dist/PanGloss-in-Brief.pdf) (PDF, 13 pages) and its [script](https://github.com/sillsdev/PanGloss-Publications/blob/main/pitch/pitch-short.md). The monograph, papers, talks, and pitch deck live in [PanGloss Publications](https://github.com/sillsdev/PanGloss-Publications).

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
pangloss parse project.fwdata katupilash --translate  # with English free translation (preview)
pangloss batch project.fwdata words.txt --out out.tsv       # a word list to TSV
pangloss serve --project project.fwdata               # resident parser, JSONL on stdin/stdout
```

## What you can do

- Parse, batch and generate words: [`docs/cli.md`](docs/cli.md).
- Translate parsed words into English offline (not in HermitCrab; preview): [word-level free translation](docs/word-translation.md).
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
word  ──► HermitCrab analysis ──► analyses ──► English free translation (optional, --translate)

words ──► pangloss screen     ──► yes / no / undecided     (a separate fast check)
```

HermitCrab analyses the word. PanGloss's engine is a port of the C# parser, which is the
reference it is checked against. `--trace` shows its steps. Beyond HermitCrab, `--translate`
compiles FieldWorks lexicon and feature metadata into a `MeaningNode` tree and realizes it in
English ([how it works](docs/word-translation.md)).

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
PanGloss v0.57.0 against the C# HermitCrab, the parser it is a port of. Both read the same words with the same grammars. **Each had 8 processor cores.**

**Against HermitCrab 3.9.8** (the newest release)

| Grammar | Words tried | C# finished | C#, 8 cores | PanGloss, 8 cores | PanGloss is faster by |
|---|---:|---:|---:|---:|---:|
| North Sámi | 173 of 2,000 | 164 | 597 s | 0.12 s | at least 5,100× † |
| Mbugwe | 578 of 1,645 | 560 | 599 s | 1.2 s | at least 480× |
| Amharic | 673 (all) | 669 | 19 s | 0.078 s | 240× |
| Indonesian | 70 (all) | 70 | 1.9 s | 0.0098 s | 190× |
| Sena | 6,146 (all) | 5,134 | 57 s | 0.36 s | 150× |
| Swahili | 6,346 (all) | 4,421 | 48 s | 0.33 s | 140× |
| Awetí | 206 (all) | 194 | 12 s | 0.12 s | 99× |
| Tamil | 6,959 (all) | 6,959 | 5.3 s | 0.065 s | 81× |

**Against HermitCrab 3.8.1** (early 2026)

| Grammar | Words tried | C# finished | C#, 8 cores | PanGloss, 8 cores | PanGloss is faster by |
|---|---:|---:|---:|---:|---:|
| North Sámi | 8 of 2,000 | 0 | 599 s | 0.017 s | at least 36,000× † |
| Amharic | 179 of 673 | 136 | 600 s | 0.026 s | at least 23,000× † |
| Swahili | 178 of 6,346 | 143 | 201 s | 0.012 s | at least 16,000× |
| Awetí | 27 of 206 | 13 | 598 s | 0.039 s | at least 15,000× † |
| Mbugwe | 140 of 1,645 | 126 | 599 s | 0.088 s | at least 6,700× † |
| Sena | 3,695 of 6,146 | 3,142 | 296 s | 0.24 s | at least 1,200× † |
| Indonesian | 70 (all) | 70 | 2.9 s | 0.0099 s | 290× |
| Tamil | 6,959 (all) | 6,959 | 9.5 s | 0.070 s | 130× |

**Against HermitCrab 3.9.8** (the newest release, grammars and word lists that are public)

| Grammar | Words tried | C# finished | C#, 8 cores | PanGloss, 8 cores | PanGloss is faster by |
|---|---:|---:|---:|---:|---:|
| Icelandic | 269 of 9,588 | 261 | 598 s | 0.077 s | at least 7,700× † |
| Tamil | 14,334 (all) | 14,250 | 501 s | 2.2 s | 220× |
| Swahili | 6,705 (all) | 6,683 | 191 s | 1.0 s | 180× |
| Cebuano | 7,044 (all) | 7,039 | 84 s | 0.89 s | 94× |
| Turkish | 11,089 (all) | 11,066 | 50 s | 0.73 s | 68× |

**How to read the numbers**

- **The times cover parsing only.** Loading the grammar is left out on both sides. PanGloss loads each of these grammars in under half a second.
- **Both had 8 processor cores.** Each time is the time that passed while the parser worked through the words.
- **C# had 10 minutes and 4 GB of memory for each grammar.** "N of M" means that it had started N words when its time or memory ran out. PanGloss is timed on those same N words. Where C# stopped with words left, the true difference is larger: **at least**. "(all)" means that C# started every word of the list.
- **PanGloss times** are one pass over those words, the median of five runs (one run when it takes over a minute). There is no figure where the five differ by more than 30%.
- **Words that C# did not finish** had run out of time or memory, have letters that the grammar does not define (above all in Swahili and Sena), or stopped with an error whose cause we have not confirmed (a few in Mbugwe, and with 3.8.1 also in Amharic and Awetí).
- **PanGloss reached no limit** in any row with a figure. The only words it did not parse have letters that the grammar does not define (12 in Awetí, 4 in Amharic, 1 in Mbugwe, 1,012 in Sena, 1,925 in Swahili, 1 in North Sámi, 84 in Tamil, 23 in Turkish, 5 in Cebuano). C# does not parse those either.
- **Same answers:** the known differences between the two parsers are listed in [docs/divergences](https://github.com/sillsdev/PanGloss/blob/main/docs/divergences/README.md).
- Factors are rounded down to two figures.
- † Other programs made the machine busier during this run.

**What to keep in mind:** Where C# stopped before the end of a list in the first two tables, its time is a stored one from 14 December 2026: the same kind of processor (Intel i7-12700), under Windows, with other programs running during some of the runs. All other C# times, and all PanGloss times, are from the night of 28 December 2026 on one Linux machine that was kept quiet. † stands only on C# runs. A busier machine can slow C# down, so those factors may be somewhat too high. Much of C#'s time is memory clean-up, during which its cores wait: 410 of the 597 seconds for North Sámi with 3.9.8. 2026-12-28, harness `bench-parse-only a7f31ce8e`, Intel i7-12700 (12 cores, 20 threads); PanGloss and the C# runs of 28 December on Ubuntu 26.04 LTS under WSL2, the stored C# results on Windows 10. Data: [`tools/bench/results/2026-12-28`](https://github.com/sillsdev/PanGloss/tree/main/tools/bench/results/2026-12-28).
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
bash rust/tools/setup.sh   # enables .githooks, installs service-types deps, checks tools
cd rust && cargo build --release
```

`setup.sh` enables the tracked pre-commit hook (`.githooks/pre-commit`), which formats staged Rust files and regenerates the service JSON schemas and `packages/service-types/index.d.ts` when `pg-service` or a schema file is staged. Layout, Windows and worktree notes are in [`docs/development/README.md`](docs/development/README.md).

## License

MIT, see [`LICENSE`](LICENSE).

Picture: Joseph Jefferson as Dr. Pangloss in "The Heir at Law". University of Illinois Urbana-Champaign Library, via [DPLA](https://dp.la/item/aa944742b5b9f5f4687e088e43a36f9a) and [Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Joseph_Jefferson_as_Dr._Pangloss_in_%22The_Heir_at_Law%22_-_DPLA_-_aa944742b5b9f5f4687e088e43a36f9a.jpg). Public domain in the US. Retouched.
