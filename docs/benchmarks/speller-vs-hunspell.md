# PanGloss speller vs. Hunspell and `PGMLM1` enhancer

Unified 6-grammar comparison between PanGloss (`0.67.0`, commit `2865302f3`, fat-LTO release binary) and Hunspell (`spellbook` 0.4.2), plus contextual `PGMLM1` enhancer reranking across the same 6 grammars ([ADR 0038](../adr/0038-enhancer-morphlm-pgpack-and-service-seam.md)). For how the speller works (verdicts, sources, keyboards, wrong-script detection, and added stems), see [Speller 1.0 design](../design/speller-1.0.md). Historical context and issue tracking live in [issue #1947](https://github.com/sillsdev/PanGloss/issues/1947).

## Run configuration

- **Binary:** `pangloss 0.67.0`, commit `2865302f3` (fat-LTO `release` build; includes `#2170`, `#2172`, `#2173`, `#2174`, `#2177`, `#2178`, `#2180`, `#2183`, `#2184`, `#2190`, `#2191`).
- **Incumbent:** Hunspell via `spellbook` 0.4.2 (`sw_TZ`, `ta_IN`, `is`, `tr_TR`). Cebuano (`ceb`) and North Sámi (`sme`) have no Hunspell dictionary in this harness; they are reported standalone here, with non-Hunspell incumbent comparisons tracked separately.
- **Common settings:** `screenStates: ["used"]` on all 6 grammars, `warmupScreen: true`, `maxEdits: 2`, `maxCandidates: 20000`, `suggestBudgetMs: 2000`, `topK: 5`, `seed: 42`.
- **Keyboard cost tables:** `cldr:en-t-k0-windows@42` (`swh`, `ceb`), `cldr:ta-t-k0-windows@42` (`tam`), `cldr:is-t-k0-windows@42` (`isl`), `cldr:tr-t-k0-windows@42` (`tur`), `cldr:se-t-k0-windows@42` (`sme`).
- **Contextual `PGMLM1` settings:** 200 contextual cases per language, `lmUnitsPerNat: 30` for `base` and `large` packs vs. `0` baseline (`base` pack with reranking disabled); `morphlm.status` was `"loaded"` across all 18 contextual runs.
- **Schema:** `pangloss.spellerBench` v1 (24 JSON files: 6 isolated runs + 18 contextual runs).

## 1. Corpus coverage (PanGloss vs. Hunspell)

Measured on each grammar's working corpus (`incompleteCount`: `swh` 0, `tam` 7, `isl` 1, `tur` 1, `ceb` 0, `sme` 55).

| Language | Corpus types / tokens | PanGloss type% | PanGloss token% | Hunspell dict | Hunspell type% | Hunspell token% |
|---|---:|---:|---:|---|---:|---:|
| Swahili (`swh`) | 19,343 / 142,050 | 96.41% | 99.46% | `sw_TZ` | 60.94% | 93.49% |
| Tamil (`tam`) | 28,910 / 102,736 | 75.26% | 89.17% | `ta_IN` | 21.24% | 49.83% |
| Icelandic (`isl`) | 15,779 / 180,919 | 99.72% | 99.97% | `is` | 89.76% | 98.37% |
| Turkish (`tur`) | 21,388 / 128,438 | 99.90% | 99.98% | `tr_TR` | 93.78% | 93.46% |
| Cebuano (`ceb`) | 10,317 / 194,027 | 97.94% | 99.88% | — (no dict) | — | — |
| North Sámi (`sme`) | 8,344 / 20,168 | 63.04% | 78.38% | — (no dict) | — | — |

Grammar-based checking parses every candidate against the language's morphology rather than relying on a static word list. The grammars' "never-forms" gate each grammar during development rather than serving as an independent false-accept benchmark, so false-accept rate is omitted here. The fixed 16-case Unicode edge-case fuzz suite recorded 0 crashes, 0 timeouts, and 0 unexpected accepts on all 6 grammars.

## 2. Isolated speller accuracy and latency (PanGloss vs. Hunspell)

`Comp%` is the share of cases that finished within budget without hitting a stop limit. Isolated runs use `lmUnitsPerNat: 0`.

### `rare_inflected_d1` (morphological generalization — single edit on rare inflected forms)

Forms are sampled from valid inflected words absent from the Hunspell dictionary, so `ceb` and `sme` (which have no Hunspell dictionary) have no rows in this suite.

| Language | n | PanGloss T1 | PanGloss T5 | PanGloss Comp% | PanGloss p50 / p95 (ms) | Hunspell T1 | Hunspell T5 | Hunspell p50 (ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Swahili (`swh`) | 200 | **88.5%** | **94.0%** | 61.5% | 370.4 / 2000.2 | 0.0% | 0.0% | 35.3 |
| Tamil (`tam`) | 200 | **90.5%** | **98.0%** | 81.0% | 138.4 / 2000.2 | 0.0% | 0.0% | 39.9 |
| Icelandic (`isl`) | 200 | **89.0%** | **93.5%** | 91.5% | 62.3 / 870.2 | 0.0% | 0.0% | 83.2 |
| Turkish (`tur`) | 200 | **90.0%** | **93.0%** | 84.5% | 6.9 / 70.5 | 0.0% | 0.0% | 42.9 |

### `d1_kbd` (single keyboard-adjacent typo)

| Language | n | PanGloss T1 | PanGloss T5 | PanGloss Comp% | PanGloss p50 / p95 (ms) | Hunspell T1 | Hunspell T5 | Hunspell p50 (ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Swahili (`swh`) | 200 | 71.0% | 83.5% | 60.0% | 58.6 / 415.7 | 34.0% | 76.0% | 15.5 |
| Tamil (`tam`) | 200 | 81.5% | 92.5% | 76.0% | 134.1 / 1558.6 | 38.5% | 62.0% | 30.4 |
| Icelandic (`isl`) | 200 | 78.0% | 90.5% | 69.5% | 26.0 / 255.7 | 46.5% | 86.5% | 51.8 |
| Turkish (`tur`) | 200 | 74.0% | 86.5% | 57.0% | 3.2 / 24.6 | 24.5% | 57.0% | 38.0 |
| Cebuano (`ceb`) | 200 | 68.0% | 82.0% | 45.0% | 24.1 / 492.3 | — | — | — |
| North Sámi (`sme`) | 200 | 89.0% | 95.0% | 77.5% | 257.3 / 2000.2 | — | — | — |

### `d1_rand` (single random edit)

| Language | n | PanGloss T1 | PanGloss T5 | PanGloss Comp% | PanGloss p50 / p95 (ms) | Hunspell T1 | Hunspell T5 | Hunspell p50 (ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Swahili (`swh`) | 200 | 27.0% | 54.5% | 52.5% | 120.8 / 621.5 | 55.5% | 83.0% | 19.6 |
| Tamil (`tam`) | 200 | 72.0% | 93.0% | 80.5% | 189.7 / 1554.8 | 49.5% | 67.5% | 34.5 |
| Icelandic (`isl`) | 200 | 33.5% | 68.5% | 58.5% | 32.1 / 220.1 | 54.0% | 79.0% | 47.1 |
| Turkish (`tur`) | 200 | 26.5% | 54.0% | 52.0% | 3.9 / 34.9 | 40.5% | 67.0% | 39.8 |
| Cebuano (`ceb`) | 200 | 16.5% | 39.0% | 41.5% | 44.3 / 663.4 | — | — | — |
| North Sámi (`sme`) | 200 | 55.0% | 86.5% | 71.0% | 411.9 / 2000.3 | — | — | — |

### `d2` (two edits)

| Language | n | PanGloss T1 | PanGloss T5 | PanGloss Comp% | PanGloss p50 / p95 (ms) | Hunspell T1 | Hunspell T5 | Hunspell p50 (ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Swahili (`swh`) | 200 | 7.0% | 21.0% | 29.5% | 189.2 / 2000.5 | 13.0% | 20.0% | 17.6 |
| Tamil (`tam`) | 200 | 22.0% | 31.0% | 23.0% | 2000.3 / 2002.1 | 17.0% | 23.5% | 30.3 |
| Icelandic (`isl`) | 200 | 9.0% | 21.5% | 40.5% | 77.2 / 2000.4 | 13.0% | 18.5% | 38.9 |
| Turkish (`tur`) | 200 | 10.5% | 22.5% | 36.5% | 10.7 / 1159.6 | 7.5% | 13.5% | 38.3 |
| Cebuano (`ceb`) | 200 | 8.5% | 15.5% | 30.5% | 99.2 / 2000.7 | — | — | — |
| North Sámi (`sme`) | 200 | 17.0% | 27.0% | 30.0% | 2000.2 / 2000.8 | — | — | — |

### `tier0` (tier-0 diacritic / case folding)

Tamil (`tam`) has 0 generated `tier0` cases in this harness and is omitted from the table. Most `tier0` mutations stay accepted by the grammar or lack a distinct diacritic-only target on Latin orthographies without diacritics (`swh`, `ceb`), yielding 0.0% recovery despite 100% completion.

| Language | n | PanGloss T1 | PanGloss T5 | PanGloss Comp% | PanGloss p50 / p95 (ms) | Hunspell T1 | Hunspell T5 | Hunspell p50 (ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Swahili (`swh`) | 200 | 0.0% | 0.0% | 100.0% | 1.4 / 3.2 | 4.5% | 4.5% | 16.7 |
| Icelandic (`isl`) | 200 | 8.5% | 8.5% | 92.5% | 1.1 / 18.5 | 6.0% | 7.5% | 74.2 |
| Turkish (`tur`) | 200 | 9.0% | 9.0% | 77.0% | 0.3 / 12.2 | 1.5% | 5.5% | 40.0 |
| Cebuano (`ceb`) | 200 | 0.0% | 0.0% | 100.0% | 0.7 / 2.6 | — | — | — |
| North Sámi (`sme`) | 200 | 7.5% | 8.0% | 93.5% | 3.7 / 722.6 | — | — | — |

## 3. Contextual `PGMLM1` enhancer scoreboard (`w=0` vs. `base` vs. `large`)

Evaluated on 200 frozen contextual cases per language with `lmUnitsPerNat=30` (`base` and `large` packs) against `lmUnitsPerNat=0` (`w=0` on the `base` pack). `applied` is the count of cases (out of 200) where `PGMLM1` reranking fired.

| Language | n | `w=0` T1 / T5 | `base` T1 / T5 | `base` ΔT1 / ΔT5 | `large` T1 / T5 | `large` ΔT1 / ΔT5 | p50 ms (`w=0` / `base` / `large`) | `base` / `large` applied |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Swahili (`swh`) | 200 | 46.0% / 83.5% | **71.5%** / 86.0% | **+25.5pp** / +2.5pp | **71.5%** / 85.0% | **+25.5pp** / +1.5pp | 288.0 / 370.1 / 401.4 | 196 / 196 |
| Tamil (`tam`) | 200 | 74.0% / 95.0% | **85.0%** / 97.0% | **+11.0pp** / +2.0pp | **84.0%** / 96.0% | **+10.0pp** / +1.0pp | 208.1 / 239.6 / 284.2 | 188 / 186 |
| Icelandic (`isl`) | 200 | 53.0% / 91.5% | **80.0%** / 95.0% | **+27.0pp** / +3.5pp | **78.5%** / 94.5% | **+25.5pp** / +3.0pp | 65.1 / 128.9 / 123.8 | 199 / 200 |
| Turkish (`tur`) | 200 | 53.0% / 86.0% | **69.5%** / 92.0% | **+16.5pp** / +6.0pp | **70.0%** / 92.0% | **+17.0pp** / +6.0pp | 7.3 / 17.4 / 18.1 | 200 / 200 |
| Cebuano (`ceb`) | 200 | 26.0% / 56.5% | **49.5%** / 76.0% | **+23.5pp** / +19.5pp | **50.0%** / 76.0% | **+24.0pp** / +19.5pp | 93.3 / 108.5 / 111.4 | 199 / 199 |
| North Sámi (`sme`) | 200 | 71.5% / 95.0% | **86.0%** / 97.0% | **+14.5pp** / +2.0pp | **86.0%** / 97.5% | **+14.5pp** / +2.5pp | 704.0 / 582.9 / 574.0 | 172 / 179 |

## Summary and honest caveats

- **Rare inflected generalization (`rare_inflected_d1`):** PanGloss scores **88.5%–90.5% Top-1** (**93.0%–98.0% Top-5**) across all 4 languages with Hunspell dictionaries (`swh`, `tam`, `isl`, `tur`), where Hunspell scores **0.0% / 0.0%** by construction (the test forms are absent from Hunspell's word list).
- **Keyboard typos (`d1_kbd`):** PanGloss leads Hunspell by **+31.5 to +49.5pp Top-1** on every compared language (`tur` 74.0% vs. 24.5% at 3.2 ms p50, 11.9× faster than Hunspell; `isl` 78.0% vs. 46.5% at 26.0 ms p50, 2.0× faster; `tam` 81.5% vs. 38.5%; `swh` 71.0% vs. 34.0%) and reaches 89.0% T1 / 95.0% T5 on `sme` and 68.0% T1 / 82.0% T5 on `ceb`. On `swh` and `tam`, Hunspell still has lower p50 latency (15.5 ms vs. 58.6 ms; 30.4 ms vs. 134.1 ms).
- **Random single edits (`d1_rand`):** Without keyboard weighting, Hunspell leads on both Top-1 and Top-5 for `swh`, `isl`, and `tur` (e.g., `swh` 55.5% / 83.0% vs. 27.0% / 54.5%), while PanGloss leads on `tam` (72.0% / 93.0% vs. 49.5% / 67.5%).
- **Two-edit recovery (`d2`):** PanGloss beats Hunspell on **Top-5 across all 4 compared languages** (`swh` 21.0% vs. 20.0%, `tam` 31.0% vs. 23.5%, `isl` 21.5% vs. 18.5%, `tur` 22.5% vs. 13.5%). Hunspell remains faster on `swh`, `tam`, and `isl` (p50 17.6–38.9 ms vs. 77.2–2000.3 ms) and higher on Top-1 for `swh` (13.0% vs. 7.0%) and `isl` (13.0% vs. 9.0%). On `tam` and `sme`, PanGloss p50 sits at the 2,000 ms budget cap (`Comp%` 23.0% and 30.0%).
- **Contextual `PGMLM1` reranking:** Positive lift on all 6 languages: **+11.0 to +27.0pp Top-1** (**+2.0 to +19.5pp Top-5**) with `base`, and **+10.0 to +25.5pp Top-1** (**+1.0 to +19.5pp Top-5**) with `large`, with sub-second p50 latency across all 6 grammars (`tur` 17.4 ms to `sme` 582.9 ms for `base`; p95 reaches the 2,000 ms budget cap on `tam` and `sme` at 2000.1–2000.2 ms). `base` and `large` stay within 1.5pp of each other across all 6 languages.
- **No Hunspell dict for `ceb` and `sme`:** Those two languages are measured standalone above; non-Hunspell incumbent comparisons are tracked separately.
- **Corpus scope:** Coverage percentages are measured on each grammar's own working corpus (marked `relation: "consulted"` in the JSON outputs), not on held-out text.

### Diagnostic notes (`2865302f3` audit)

- **`tier0` composition and split buckets:** In the `2865302f3` outputs, `tier0` mixes diacritic stripping with case folding, making 83–100% of rows `case_only` (`swh` 200/200, `ceb` 200/200, `isl` 178/200, `tur` 167/200, `sme` 184/200). Because PanGloss accepts case variants as valid (returning 0 suggestions), raw `tier0` reads 0–9% Top-1 even though on actual `diac_only` rows PanGloss scores `isl` **17/22 (77.3% vs. Hunspell 54.5%)**, `tur` **18/21 (85.7% vs. Hunspell 14.3%)**, and `sme` **15/16 (93.8%)**. `speller-bench` now adds `tier0_diacritic` (diacritic-only, returning 0 cases when no non-Indic diacritics exist) and `tier0_case` (case-only) alongside legacy `tier0`.
- **`d1_kbd` non-alphabetic share:** In the `2865302f3` keyboard-adjacent typos, 30.5–38.5% of rows substitute non-alphabetic neighbors (digits or punctuation, e.g., `3a`→`wa`, `ti;`→`til`, `İs<`→`İsa`). `speller-bench` now adds `d1_kbd_alpha` (restricted strictly to alphabetic characters and alphabetic keyboard neighbors) alongside full `d1_kbd` for alphabetic-only comparisons.
- **`d1_rand` isolated tie-breaking:** The `d1_rand` gap relative to Hunspell on `swh`, `isl`, and `tur` had zero deadline timeouts; it reflects the `max_suggestions` cap combined with unranked isolated tie-breaking, which contextual `PGMLM1` reranking largely recovers (+11.0 to +27.0pp Top-1 across all 6 languages).

## Methodology and reproducibility

The `2865302f3` scoreboard is produced with `pangloss speller-bench` (`pangloss.spellerBench` schema v1), using frozen TSV corpora, deterministic `--dump-cases` JSONL dumps for isolated cases, and frozen 200-case JSONL files for `--contextual` evaluation:

```sh
# Phase 1: Isolated grammar vs. Hunspell benchmark + frozen case dump
# (omit --dictionary for ceb and sme, which have no Hunspell dictionary)
pangloss speller-bench \
  --grammar packs/<lang>_base.pgpack \
  --corpus frozen_inputs/<lang>.tsv \
  --sample-size 200 \
  --suggest-budget-ms 2000 \
  --max-edits 2 \
  --seed 42 \
  --lang <bcp47> \
  --lm-units-per-nat 0 \
  --dump-cases frozen_inputs/<lang>_isolated_cases.jsonl \
  --dictionary <hunspell_dict_prefix> \
  --output clean_2865302f3/std_<lang>.json

# Phase 2: Contextual PGMLM1 reranking (repeat with w=0 on base, w=30 on base, w=30 on large)
pangloss speller-bench \
  --grammar packs/<lang>_<base|large>.pgpack \
  --corpus frozen_inputs/tiny_<lang>.tsv \
  --contextual frozen_inputs/<lang>_ctx_200.jsonl \
  --sample-size 1 \
  --suggest-budget-ms 2000 \
  --max-edits 2 \
  --seed 42 \
  --lang <bcp47> \
  --lm-units-per-nat <0|30> \
  --output clean_2865302f3/ctx_<lang>_<w0|base|large>.json
```

BCP-47 `--lang` flags used: `sw` (`swh`), `ta` (`tam`), `is` (`isl`), `tr` (`tur`), `ceb` (`ceb`), `se` (`sme`). Inputs are pinned by `frozen_inputs/SHA256SUMS.txt` alongside the raw JSON outputs in the benchmark archive.

## See also

- [Parser speed benchmarks](README.md)
- [Speller 1.0 design](../design/speller-1.0.md)
- [ADR 0038 — Enhancer Morph-LM packaging (`MLM1`), `pg-morphlm`, and service seam](../adr/0038-enhancer-morphlm-pgpack-and-service-seam.md)
- [Issue #1947 — 6-grammar scoreboard and roadmap](https://github.com/sillsdev/PanGloss/issues/1947)
