# PanGloss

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

Dated figures, not a current benchmark. On 2026-07-17, with all landed optimizations on one desktop
machine, the FST path gave these numbers: Indonesian compiles in about 85 ms and averages about
0.7 ms per word. Sena compiles in about 225 ms and averages about 29 ms per word. Amharic compiles
in about 5.7 s and averages about 41 ms per word (median about 1 µs, because the proposer rejects
most words outright, with a heavy tail). A newer benchmark will replace these.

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
