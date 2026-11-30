# PanGloss

<p align="center">
  <img src="docs/media/pangloss.jpg" alt="Joseph Jefferson as Dr. Pangloss" width="280">
</p>

<p align="center">Joseph Jefferson as Dr. Pangloss</p>

Picture credit.[^picture]

PanGloss parses words with a FieldWorks (FLEx) grammar. Give it a project file and a word list and
it returns each word's morphemes and glosses. PanGloss is a Rust port of FieldWorks' HermitCrab parser. It is checked against the C# parser with a shared conformance suite, and the known differences are
listed in [docs/divergences/](docs/divergences/README.md). Motif uses it as its parser.

## Quick start

Download a release binary from the GitHub releases page (`pangloss-linux-x64`,
`pangloss-win-x64.exe`; see [releasing](docs/development/releasing.md)). The commands below show
common options only; `pangloss --describe` is the complete list.

```
pangloss parse project.fwdata kufuna --gloss          # one word
pangloss batch project.fwdata words.txt out.tsv       # a word list to TSV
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

The FST path is opt-in (`batch --engine=fst` in a `foma-tools` build; release builds have it). A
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

Measured on 2026-11-30 with v0.35.7 against v0.12.2 and HermitCrab, on the same words and grammars.
Every figure is single-threaded (`--threads 1` for PanGloss; HermitCrab is single-threaded).
Multi-thread scaling (`batch --threads N`) was not measured. v0.35.7 parses 2.2x to 2.5x as many words per second as v0.12.2:

| Grammar | v0.35.7 / v0.12.2, parse | v0.35.7 / HermitCrab, parse | Load time vs v0.12.2 |
|---|---|---|---|
| Tamil, 3,000 words | 2.5x | 27x | 2.5x faster |
| Swahili, 3,000 words | 2.4x | not measured | 3.4x faster |
| Cebuano, 1,000 words, 171 MB project | 2.2x | no ratio | 4.3x faster |

HermitCrab ran on Tamil only. It did not finish a 30-word Cebuano sample, and FieldWorks cannot
export the Swahili project. The machine was under load (load average 48-72 on 20 cores), so ratios are
reliable and absolute rates are not given. Method and caveats are in
[`docs/benchmarks/2026-11-30.md`](docs/benchmarks/2026-11-30.md).

Later changes are recorded in the [changelog](CHANGELOG.md) in their own units, such as work steps
and instruction counts. The per-corpus matrix is in [`docs/benchmark-matrix.md`](docs/benchmark-matrix.md).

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

[^picture]: Joseph Jefferson as Dr. Pangloss in "The Heir at Law". University of Illinois Urbana-Champaign Library, via [DPLA](https://dp.la/item/aa944742b5b9f5f4687e088e43a36f9a) and [Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Joseph_Jefferson_as_Dr._Pangloss_in_%22The_Heir_at_Law%22_-_DPLA_-_aa944742b5b9f5f4687e088e43a36f9a.jpg). Public domain in the US. Retouched.
