<p align="center">
  <img src="docs/media/pangloss.jpg" alt="Joseph Jefferson as Dr. Pangloss" width="280">
</p>

# PanGloss

## What is it?

PanGloss runs a FieldWorks (FLEx) morphological grammar wherever you work with your language: in a web browser, in VS Code, in a grammar-building app, or from the command line. Point it at a FieldWorks project (`.fwdata`) or backup (`.fwbackup`) and it parses words into morphemes and glosses, checks spelling, searches texts by morpheme, builds inflected forms, and translates words into short English phrases. It reads your project without modifying it and does not require FieldWorks to be installed.

Wondering whether the parser handles your language's sound rules, tone, stress, reduplication, infixes, templates, compounds, or clitics? Browse [What the parser can do, by example](https://github.com/sillsdev/fieldworks-parser-conformance/blob/main/docs/features.md) in the [FieldWorks parser conformance suite](https://github.com/sillsdev/fieldworks-parser-conformance), which answers 46 of 53 questions from field linguists with worked words, rules, and rejected forms (and see [`behaviours.md`](https://github.com/sillsdev/fieldworks-parser-conformance/blob/main/docs/behaviours.md) for the full suite inventory).

For a short slide overview, see [PanGloss in Brief](docs/pitch/dist/PanGloss-in-Brief.pdf) (13-page PDF) and its [script](docs/pitch/pitch-short.md).

## How it compares with HermitCrab and XAmple

FieldWorks includes two morphological parsers: HermitCrab and XAmple. PanGloss is a standalone engine checked against HermitCrab through the [FieldWorks parser conformance suite](https://github.com/sillsdev/fieldworks-parser-conformance), with every intentional difference recorded in [docs/divergences](docs/divergences/README.md) (most are HermitCrab bugs that PanGloss avoids).

Unlike FieldWorks' built-in parsers, PanGloss runs both HermitCrab and XAmple projects on one engine, so a team never has to switch parsers or run an export step. It also works on grammars that are still in progress: a project with no phonological features or only partial features still parses ([ADR 0009](docs/adr/0009-partial-feature-grammars.md)), and phonological rules you wrote still apply even in projects set to XAmple ([ADR 0008](docs/adr/0008-provisional-definitions.md)). See [how XAmple, HermitCrab, and PanGloss compare](https://github.com/sillsdev/fieldworks-parser-conformance/blob/main/docs/how-it-works.md#how-xample-hermitcrab-and-pangloss-compare) for the full breakdown.

PanGloss is also often over 1,000 times faster than FieldWorks' HermitCrab on complex grammars,[^bench] which makes live spell checking and interactive corpus tools practical on full-sized projects. It also adds capabilities that neither HermitCrab nor XAmple provides.

[^bench]: Measured on PanGloss v0.57.0 against SIL.Machine HermitCrab 3.8.1 and 3.9.8 (8 cores, 4 GB cap): 130x to at least 36,000x faster than 3.8.1 (over 1,000x on 6 of 8 grammars) and 68x to at least 7,700x faster than 3.9.8. Full tables and methodology: [parser benchmarks](docs/benchmarks/README.md) and [benchmark harness](tools/bench/README.md).

### Runs in your browser, in VS Code, and on the web

HermitCrab runs inside FieldWorks on .NET. PanGloss compiles to WebAssembly and native binaries, so the same grammar runs across browsers, editors, and web or native apps without FieldWorks:

- **In your browser, nothing to install:** [PanGloss Public Grammars](https://johnml1135.github.io/pangloss-public-grammars/) lets you pick a sample language, type words or paste a text, and see analyses and glosses live in a web page.
- **In VS Code, on your own project:** [Vern](https://github.com/johnml1135/vern) (preview) connects to your `.fwdata` or `.fwbackup` file for live spell checking, hover analyses, inline interlinear glosses, morpheme search, root proposals, and word reports across `.txt`, `.md`, `.usfm`, and [FieldWorks Linguistic Markdown](https://github.com/sillsdev/Fieldworks-Linguistic-Markdown) (`.fw.md`) files.
- **As portable language packs:** `pangloss pack` bundles a grammar into a single `.pgpack` file that browsers and editors can load offline.

### Grammar-aware spell checking and correction

A word-list speller like Hunspell rejects any valid inflected form it has not seen before. PanGloss checks words directly against your language's morphology and verifies every suggested fix through the grammar before showing it.

In a 6-grammar comparison between PanGloss `0.67.0` (`2865302f3`) and Hunspell (`spellbook` 0.4.2; [scoreboard and caveats](docs/benchmarks/speller-vs-hunspell.md))[^speller]:

- **Morphological coverage:** 96.41% type / 99.46% token on Swahili (vs. Hunspell 60.94% / 93.49%), 75.26% / 89.17% on Tamil (vs. 21.24% / 49.83%), 99.72% / 99.97% on Icelandic (vs. 89.76% / 98.37%), and 99.90% / 99.98% on Turkish (vs. 93.78% / 93.46%), each measured on that grammar's own working corpus.
- **Rare inflected words (`rare_inflected_d1`):** 88.5%–90.5% Top-1 (93.0%–98.0% Top-5) across all 4 languages with Hunspell dictionaries (`swh`, `tam`, `isl`, `tur`), where Hunspell scores 0.0% / 0.0% by construction (forms absent from Hunspell's word list).
- **Keyboard typos (`d1_kbd`):** +31.5 to +49.5pp Top-1 ahead of Hunspell on every compared language (71.0%–81.5% vs. 24.5%–46.5%; Turkish at 3.2 ms p50, 11.9× faster than Hunspell; Icelandic at 26.0 ms p50, 2.0× faster).
- **Two-edit recovery (`d2`) and contextual `PGMLM1` reranking:** Beats Hunspell on `d2` Top-5 across all 4 compared languages (21.0%–31.0% vs. 13.5%–23.5%), and optional `PGMLM1` reranking lifts contextual Top-1 by +11.0 to +27.0pp across all 6 grammars (`base`, 200 cases/language, sub-second p50).

PanGloss also flags and fixes lookalike letters from the wrong script (such as a Cyrillic `а` inside a Latin word), treats composed and decomposed Unicode identically, honours words marked correct or incorrect in FieldWorks, weighs typing slips by your CLDR or Keyman keyboard layout, handles mixed-language documents alongside Hunspell dictionaries for contact languages, and proposes candidate roots and word classes so you can add unrecognized stems without editing FieldWorks. See [Speller 1.0 design](docs/design/speller-1.0.md).

[^speller]: Cebuano (`ceb`) and North Sámi (`sme`) have no Hunspell dictionary in this harness (measured standalone in [docs/benchmarks/speller-vs-hunspell.md](docs/benchmarks/speller-vs-hunspell.md); non-Hunspell incumbent comparisons tracked separately). On single random edits without keyboard weighting (`d1_rand`), Hunspell leads on `swh`, `isl`, and `tur` while PanGloss leads on `tam`. On `d2`, Hunspell remains faster on `swh`/`tam`/`isl` and higher on Top-1 for `swh` and `isl`, while `tam` and `sme` hit the 2,000 ms p50 budget cap. Full tables, latency, methodology, and caveats are in [docs/benchmarks/speller-vs-hunspell.md](docs/benchmarks/speller-vs-hunspell.md).

### Word-level translation (preview)

Morpheme-by-morpheme glossing (`--gloss`) outputs labels like `3PL-PST-hit-RECP`. **Word-level translation** (`--translate`) combines your lexicon senses, complex-form links, and grammatical features into a short, readable English phrase (such as `"they fought"` or `"they sang"`), offline and with the same answer every time.

With `--translate=explain`, PanGloss accounts for every morpheme in the word and explicitly marks anything left out, ambiguous, or uncertain, so you can see where each part of the meaning came from. You can also opt in to your team's human-approved FieldWorks word glosses (`--include-wfi-glosses`) or treat unparsed capitalized words as proper names (`--name`). See the [word-level translation guide](docs/word-translation.md) and [design note](docs/design/word-translation.md).

### Find-a-morpheme

Searching a language with complex morphology with regular expressions misses forms altered by sound rules or allomorphy. With PanGloss you pick a root, affix, gloss, word class, or rule and find every word in your texts that uses it (`pangloss screen --query`, Morpheme Search in Vern, and corpus queries in Motif). Its fast screen rules out words that can never use that morpheme without dropping any valid parse, and the parser confirms the rest. See [screen documentation](docs/formats/screen.md).

### Build-a-word

Pick a root and the affixes you want, and PanGloss generates the properly inflected surface form or forms according to your grammar's rules (`pangloss generate`, plus Build a Word in Vern). Teams use it to check paradigms, build morphology exercises, and verify how rules interact on a word. See [generation requests](docs/generation.md).

### Diagnostics for grammar authors

When a grammar behaves unexpectedly, PanGloss explains what happened in plain terms:

- **Why didn't my word parse?** Give `pangloss why-not` a word and the morphemes you expected, and it names the first rule, environment, required slot, feature clash, or ad hoc prohibition that blocked it ([why-not](docs/formats/why-not.md)). Use `parse --trace` to inspect every analysis step ([trace format](docs/formats/trace-format.md)).
- **Grammar health checks:** `pangloss grammar-health` audits a FieldWorks project for broken restrictions, duplicate feature bundles, shadowed allomorphs, loose deletion rules, and stored analyses that no longer parse, with clickable links that open the exact item in FieldWorks ([grammar diagnostics](docs/grammar-diagnostics.md)).
- **Rule profiling and what-if tests:** Find slow or dead rules over a real word list ([optimize with stats](docs/optimize-grammar-with-stats.md)), or parse as if an entry or rule were deleted (`--without`, `--retire`) before touching your project ([retire format](docs/retire-format.md)).

## How to get it working in your project

Pick the path that fits how you work:

1. **Try a sample in your browser first.** Open [PanGloss Public Grammars](https://johnml1135.github.io/pangloss-public-grammars/), choose a language, and test a few words or a short text.
2. **Use it on your FieldWorks project in VS Code (recommended for writing, checking, and searching).** Install [Vern](https://github.com/johnml1135/vern) from the Visual Studio Marketplace (`johnml1135.vern`) or from a `.vsix` release. Save your project in FieldWorks, run **Vern: Pick FieldWorks Project** (or **Open a FieldWorks backup...** for a `.fwbackup` file), and Vern starts checking spelling, showing hover analyses and inline interlinear glosses, and searching your files by morpheme. See [Vern: Getting started](https://github.com/johnml1135/vern/blob/main/docs/getting-started.md).
3. **Build and refine your grammar interactively.** Use [Motif](https://github.com/sillsdev/motif), a grammar-building companion for FieldWorks that runs PanGloss underneath for corpus queries, why-not explanations, grammar guides, and trial runs before any change is applied to your project.
4. **Run it from the command line.** Download the binary for Windows, macOS, or Linux from [GitHub Releases](https://github.com/sillsdev/PanGloss/releases) and point it directly at your `.fwdata` or `.fwbackup` file (no export step in FieldWorks):

```sh
pangloss parse project.fwdata katupilash --gloss --translate   # gloss and translate one word
pangloss parse project.fwdata kufuna --trace                   # step-by-step derivation
pangloss batch project.fwdata words.txt --out out.tsv          # parse a word list to TSV
pangloss grammar-health project.fwdata --out health.json       # audit a project for broken rules
pangloss generate project.fwdata --request request.json        # build inflected forms
```

PanGloss reads `.fwdata` projects, `.fwbackup` archives, `.json` snapshots (`pangloss import`), and legacy HermitCrab `.xml` files ([grammar inputs](docs/grammar-inputs.md)). See [`docs/cli.md`](docs/cli.md) for the full command reference.

## For developers and integrators

- **Embed PanGloss:** Run `pangloss serve --project project.fwdata` for a resident JSONL process, link the C ABI (`pg-ffi`), or load the WebAssembly package (`pangloss-wasm-web.tar.gz`). See the [integrator guide](docs/integrator-guide.md), [serve protocol](docs/formats/serve-protocol.md), [deployment profiles](docs/deployment.md), and [interfaces inventory](docs/formats/INTERFACES.md). Run `pangloss --describe` for the machine-readable list of commands, flags, and serve operations.
- **Conformance and benchmarks:** PanGloss is verified against C# `SIL.Machine.Morphology.HermitCrab` ([sillsdev/machine](https://github.com/sillsdev/machine)) using [sillsdev/fieldworks-parser-conformance](https://github.com/sillsdev/fieldworks-parser-conformance). Speed measurements live in [docs/benchmarks/README.md](docs/benchmarks/README.md), and [tools/bench/README.md](tools/bench/README.md) explains how to benchmark PanGloss against HermitCrab or XAmple on your own grammars.
- **All documentation:** Browse by topic in [`docs/README.md`](docs/README.md).

### Building from source

```sh
bash rust/tools/setup.sh   # enables .githooks, installs service-types deps, checks tools
cd rust && cargo build --release
```

Workspace layout, Windows notes, and worktree setup are in [`docs/development/README.md`](docs/development/README.md).

## License

MIT, see [`LICENSE`](LICENSE).

Picture: Joseph Jefferson as Dr. Pangloss in "The Heir at Law". University of Illinois Urbana-Champaign Library, via [DPLA](https://dp.la/item/aa944742b5b9f5f4687e088e43a36f9a) and [Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Joseph_Jefferson_as_Dr._Pangloss_in_%22The_Heir_at_Law%22_-_DPLA_-_aa944742b5b9f5f4687e088e43a36f9a.jpg). Public domain in the US. Retouched.
