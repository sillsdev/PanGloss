# PanGloss speller vs. Hunspell, strongman incumbents, and `PGMLM1` enhancer (interim `#2216` checkpoint)

> **Status — interim `#2216` (`#2209` S0) checkpoint:** These numbers are a mid-flight checkpoint taken after adding leak-free `TRNG` v2 (`--weighting em` + word counts) and `#2216` (`#2209` S0: OOV root imputation, `maxCost` decoupling from `PGMLM1`, and `-logsumexp`), **not** final release numbers. Final numbers are pending completion of the remaining `#2209` and `#1946` fixes (`#2220` affix-head scoring, Bayes lift, entropy gating; S2 `vouched_cost_scale` and recency wiring; S4 calibrated `SWGT` weights; and quiet-load re-measurement).

Unified 6-grammar comparison between PanGloss (`0.67.0`), Hunspell (`spellbook` 0.4.2), four language-specific strongman incumbents (`divvunspell`, `Zemberek`, `GreynirCorrect`, `Open-Tamil`), and contextual `PGMLM1` enhancer reranking ([ADR 0038](../adr/0038-enhancer-morphlm-pgpack-and-service-seam.md)). For how the speller works, see [Speller 1.0 design](../design/speller-1.0.md); tracking lives in [issue #1947](https://github.com/sillsdev/PanGloss/issues/1947) and [issue #2209](https://github.com/sillsdev/PanGloss/issues/2209).

## Run configuration and provenance

- **Interim `#2216` S0 + `TRNG` v2 binary:** `pangloss 0.67.0`, commit `0efec5bc5` (`#2216` merge-queue commit on top of `1a7df265d` `#2212` and `def1bf4eb` `origin/main`; fat-LTO `release` build).
- **Pre-`#2216` `TRNG` v2 comparison binary:** `pangloss 0.67.0`, commit `7b0286482` (fat-LTO `release` build, includes `#2206` audit buckets and `--incumbent-licence`).
- **Zero-`TRNG` baseline binary:** `pangloss 0.67.0`, commit `2865302f3` (fat-LTO `release` build; packs had `hasTrainingCounts: false, trainingBytes: 0`).
- **Leak-free `TRNG` v2 training corpora** (built with `pangloss morpheme-stats --weighting em --threads 8` on each grammar's `.fwdata`, plus lowercase NFC `--word-counts` TSV with Turkish `İ→i`/`I→ı` folding; verified `hasTrainingCounts=True`, `trainingInventoryMatch=True`, `hasMorphLm=True`, `hasMorphLmVocab=True` on all 12 repacked `.pgpack` files):
  - `swh`, `tam`, `ceb`: `msr-v1/<lang>_nt.msr.jsonl`, excluding test books `{1TH, EPH, GAL, JAS, JHN}` (kept 6,576 / 6,576 / 6,573 verses; 119,405 / 85,341 / 166,287 tokens).
  - `isl`: `ebible/builder-nt-aligned.tsv`, excluding test books `{1TH, EPH, GAL, JAS, JHN}` (kept 5,465 verses; 132,208 tokens).
  - `tur`: `msr-v1/tur_nt.msr.jsonl`, excluding all 39 held-out chapters appearing in `tur_contextual_heldout.jsonl` (kept 6,622 verses; 108,162 tokens).
  - `sme`: `sikor-list.tsv`, excluding all 45 held-out `doc_id`s appearing in `sme_contextual_heldout.jsonl`, deterministically sampled (`seed=42`) to 25,000 sentences (252,001 tokens).
  - **Sentence-overlap check:** **0/400** exact normalized sentence overlaps against both `speller-packs-v1` and `speller-packs-v1b` `*_contextual_heldout.jsonl`, and **0/200** against `frozen_inputs/*_ctx_200.jsonl`, on all 6 languages.
  - **Dev-book disclosure:** On `swh`, `tam`, `ceb`, and `isl`, `TRNG` v2 excluded the 5 test books (`1TH, EPH, GAL, JAS, JHN`), not the dev books (`MRK, PHP, COL, 1PE`, plus `RUT, JON, HAB` on `swh`/`tam`) that `speller-packs-v1` also excluded during `PGMLM1` training.
  - **Isolated word-overlap disclosure:** Because `frozen_inputs/<lang>.tsv` is each grammar's working corpus, 196–200/200 isolated `d1_kbd`/`d1_rand`/`d2`/`tier0` gold target words also appear in `<lang>_wc.tsv` (`rare_inflected_d1`: `swh` 92/200, `isl` 196/200, `tur` 199/200, `tam` 200/200). Both the zero-`TRNG` `2865302f3` baseline (pure morphology, zero word counts) and `TRNG` v2 `0efec5bc5` (word-count-assisted) are shown side-by-side below.
- **Hunspell incumbent (`spellbook` 0.4.2):** `sw_TZ` (`LGPL-2.1-or-later`, from `sw_TZ.aff`), `ta_IN` (`MPL-1.1`, from `ta_IN.COPYING`), `is` (`unknown`, no local licence file; `is.aff` cites `nifgraup/hunspell-is`), `tr_TR` (`MPL-2.0`, from `tr_TR.LICENSE`). Cebuano (`ceb`) and North Sámi (`sme`) have no Hunspell dictionary in this harness. Small Hunspell `d2` score fluctuations across runs reflect `spellbook` `0.4.2`'s `foldhash::fast::RandomState` nondeterminism when truncating the top-100 stems.
- **Common settings:** `screenStates: ["used"]` on all 6 grammars, `warmupScreen: true`, `maxEdits: 2`, `maxCandidates: 20000`, `suggestBudgetMs: 2000`, `topK: 5`, `seed: 42`. All 5 legacy isolated buckets (`tier0`, `d1_kbd`, `d1_rand`, `d2`, `rare_inflected_d1`) matched `frozen_inputs/<lang>_isolated_cases.jsonl` 100% identically on all 6 languages.
- **Keyboard cost tables:** `cldr:en-t-k0-windows@42` (`swh`, `ceb`), `cldr:ta-t-k0-windows@42` (`tam`), `cldr:is-t-k0-windows@42` (`isl`), `cldr:tr-t-k0-windows@42` (`tur`), `cldr:se-t-k0-windows@42` (`sme`).
- **Host load caveat:** Benchmarks ran under `stile run --class normal --memory-max 8G` while other workspace lanes were active. Host load average ranged from `~3.0` (`tur ctx_200`, 0 deadlines) to `~8.4–42.0` (remaining `ctx_200` and isolated runs). Deadline timeout counts (`dl`, out of 200) are shown on every row; wall-clock p50/p95 latencies should be re-measured on a quiet host after `#2220`/S2/S4 land.

## 1. Corpus coverage (PanGloss vs. Hunspell)

Measured on each grammar's working corpus (`incompleteCount`: `swh` 0, `tam` 7, `isl` 1, `tur` 1, `ceb` 0, `sme` 55). The fixed 16-case Unicode edge-case fuzz suite recorded 0 crashes, 0 timeouts, and 0 unexpected accepts on all 6 grammars.

| Language | Corpus types / tokens | PanGloss type% | PanGloss token% | Hunspell dict (licence) | Hunspell type% | Hunspell token% |
|---|---:|---:|---:|---|---:|---:|
| Swahili (`swh`) | 19,343 / 142,050 | 96.41% | 99.46% | `sw_TZ` (`LGPL-2.1-or-later`) | 60.94% | 93.49% |
| Tamil (`tam`) | 28,910 / 102,736 | 75.26% | 89.17% | `ta_IN` (`MPL-1.1`) | 21.24% | 49.83% |
| Icelandic (`isl`) | 15,779 / 180,919 | 99.72% | 99.97% | `is` (`unknown`) | 89.76% | 98.37% |
| Turkish (`tur`) | 21,388 / 128,438 | 99.90% | 99.98% | `tr_TR` (`MPL-2.0`) | 93.78% | 93.46% |
| Cebuano (`ceb`) | 10,317 / 194,027 | 97.94% | 99.88% | — (no dict) | — | — |
| North Sámi (`sme`) | 8,344 / 20,168 | 63.04% | 78.38% | — (no dict) | — | — |

Coverage percentages are measured on each grammar's own working corpus (`relation: "consulted"`), not held-out text. False-accept rate is omitted because the grammars' never-forms gate development rather than serving as an independent benchmark.

## 2. Contextual `PGMLM1` scoreboard (`ctx_200`, zero-leakage)

All 200 contextual cases per language have **0 exact sentence overlap** with `TRNG` v2 training data. `morphlm.status` was `"loaded"` across every run.

### Effect of `TRNG` v2 and `#2216` (`#2209` S0)

| Lang | `2865302f3` no-TRNG `w=0` | `2865302f3` no-TRNG `base w=30` | `7b0286482` pre-`#2216` `base w=15` | `0efec5bc5` S0 `w=0` (`dl`) | `0efec5bc5` S0 `base w=0.25` (`dl`) | `0efec5bc5` S0 `base w=0.5` (`dl`) | `0efec5bc5` S0 `large w=0.25` (`dl`) |
|---|---:|---:|---:|---:|---:|---:|---:|
| `swh` | 46.0 / 83.5% | 71.5 / 86.0% | 68.0 / 74.5% | 79.5 / 93.5% (30) | **89.0 / 97.5%** (15) | 87.5 / 95.0% (28) | 88.0 / 96.5% (19) |
| `tam` | 74.0 / 95.0% | 85.0 / 97.0% | 85.5 / 93.0% | **92.0 / 97.5%** (14) | 87.0 / 92.0% (41) | 89.0 / 93.5% (29) | 84.5 / 89.5% (42) |
| `isl` | 53.0 / 91.5% | 80.0 / 95.0% | 81.5 / 94.5% | 85.5 / 98.5% (4) | 87.5 / 98.5% (2) | **88.5 / 98.5%** (2) | **88.5 / 99.0%** (3) |
| `tur` | 53.0 / 86.0% | 69.5 / 92.0% | 71.5 / 92.5% | 88.0 / 98.5% (0) | **90.5 / 98.0%** (0) | **90.5 / 98.0%** (0) | **90.5 / 98.5%** (0) |
| `ceb` | 26.0 / 56.5% | 49.5 / 76.0% | 56.5 / 78.0% | 85.5 / 97.0% (24) | 88.5 / 96.5% (20) | **90.0 / 96.5%** (7) | **90.0 / 96.5%** (16) |
| `sme` | 71.5 / 95.0% | 86.0 / 97.0% | 83.0 / 89.5% | 87.0 / 92.0% (61) | **92.0 / 96.5%** (30) | 90.0 / 94.5% (52) | 86.5 / 91.0% (62) |

Before `#2216`, attaching `TRNG` v2 made `w=15`/`30` regress 5/6 languages against `w=0` (e.g., `tur` `88.0% → 71.5%`, `ceb` `84.0% → 56.5%`, `isl` `85.5% → 81.5%`, `sme` `87.5% → 83.0%` at `7b0286482`). Decoupling `maxCost` from `PGMLM1`, imputing OOV roots, and using `-logsumexp` (`#2216`) eliminated that cliff and lifted `TRNG` v2 + `PGMLM1` at `w=0.25–0.5` across `swh`, `isl`, `tur`, `ceb`, and `sme`. On `tam`, `w=0.25`/`large` coincided with a 3× jump in host-load deadline timeouts (14 → 41/42), so `tam` needs a quiet-host rerun before comparing `w=0` vs. `w=0.25`.

### Calibrated `lmUnitsPerNat` sweep (`0efec5bc5` S0, `tur` and `isl`)

| Lang | Pack | `w=0.0` | `w=0.25` | `w=0.5` | `w=1.0` | `w=2.0` | `w=5.0` | `w=15.0` |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| `tur` | `base` | 88.0 / 98.5% | **90.5 / 98.0%** | **90.5 / 98.0%** | **90.5 / 97.5%** | 90.0 / 97.5% | **90.5 / 97.0%** | **90.5 / 97.0%** |
| `tur` | `large` | — | **90.5 / 98.5%** | 90.5 / 97.5% | **91.0 / 97.0%** | 90.5 / 97.0% | 90.0 / 97.0% | 90.5 / 97.0% |
| `isl` | `base` | 85.5 / 98.5% | 87.5 / 98.5% | **88.5 / 98.5%** | 88.0 / 98.5% | 87.5 / 98.5% | 87.0 / 98.5% | 87.0 / 98.5% |
| `isl` | `large` | — | **88.5 / 99.0%** | 88.0 / 98.0% | 87.0 / 98.0% | 87.5 / 98.5% | 87.0 / 98.5% | 87.0 / 98.5% |

`tur` stayed flat at `90.0–91.0%` Top-1 across a 60× range (`w=0.25` to `15.0`, 0 deadlines except 1 at `large w=15.0`, p50 `41.9–78.1 ms`). `isl` peaked at `w=0.25–0.5` (`88.5% / 98.5–99.0%`, 2–3 deadlines, p50 `201.0–262.0 ms`).

### `ctx_200` latencies (`0efec5bc5` S0, p50 / p95 ms under shared load)

| Lang | `w=0.0` | `base w=0.25` | `base w=0.5` | `large w=0.25` |
|---|---:|---:|---:|---:|
| `swh` | 627.0 / 2000.3 | 530.8 / 2000.2 | 565.3 / 2000.2 | 562.2 / 2000.2 |
| `tam` | 267.0 / 2000.2 | 528.6 / 2000.4 | 446.8 / 2000.3 | 637.3 / 2000.4 |
| `isl` | 238.2 / 1413.0 | 201.0 / 914.5 | 262.0 / 1198.2 | 255.6 / 1204.1 |
| `tur` | 52.0 / 498.6 | 54.6 / 362.4 | 44.0 / 294.8 | 47.6 / 259.0 |
| `ceb` | 309.7 / 2000.4 | 300.9 / 2000.3 | 196.0 / 1683.4 | 282.2 / 2000.2 |
| `sme` | 993.4 / 2000.4 | 697.4 / 2000.2 | 974.1 / 2000.3 | 1111.7 / 2000.8 |

## 3. Strongman incumbents (`divvunspell`, `Zemberek`, `GreynirCorrect`, `Open-Tamil`)

Evaluated on the exact SHA-256 verified `frozen_inputs/<lang>_isolated_cases.jsonl` and `<lang>_ctx_200.jsonl` from `2865302f3`. Note that `run_strongmen.py` sliced `d1_kbd_alpha` (`n=132–173`), `tier0_diacritic` (`n=16–22`), and `tier0_case` (`n=167–184`) from the frozen 200-row legacy buckets, whereas PanGloss `0efec5bc5` (`#2206`) reports freshly sampled `n=200` tiers for those three audit buckets.

### Strongman `ctx_200` (200 cases/lang)

Three of the four strongman `ctx_200` baselines (`divvunspell`, `Zemberek`, `Open-Tamil`) run in **`isolated_target_only`** mode without surrounding sentence context, whereas PanGloss `ctx_200` (when `w > 0`) and `GreynirCorrect` use the full sentence context. Treat these comparisons accordingly.

| Lang | PanGloss `0efec5bc5` best `ctx_200` (setting, p50) | Strongman incumbent | Version / licence | Strongman mode | Strongman T1 / T5 (p50) |
|---|---|---|---:|---|---|
| `sme` | **92.0% / 96.5%** (`base w=0.25`, 697.4 ms, 30 dl) | **divvunspell** | `1.0.0-beta.13` + `se.zhfst` (`Apache-2.0/MIT; GPL-3.0`) | `isolated_target_only` | 87.5% / 95.5% (190.22 ms avg) |
| `tur` | **90.5% / 98.5%** (`large w=0.25`, 47.6 ms, 0 dl); `large w=1.0` **91.0% / 97.0%** (48.4 ms, 0 dl) | **Zemberek** | `0.22.0` (`Apache-2.0`) | `isolated_target_only` | 78.0% / 91.5% (0.92 ms) |
| `isl` | **88.5% / 99.0%** (`large w=0.25`, 255.6 ms, 3 dl) | **GreynirCorrect** | `reynir-correct 4.5.0` (`MIT`) | `full_sentence_contextual` | 61.0% / — (35.14 ms) |
| `tam` | **92.0% / 97.5%** (`w=0.0`, 267.0 ms, 14 dl); `base w=0.5` **89.0% / 93.5%** (446.8 ms, 29 dl) | **Open-Tamil** | `1.1` (`MIT`) | `isolated_target_only` | 1.5% / 2.0% (1.98 ms) |

### Strongman isolated buckets (Top-1 / Top-5 %, p50 ms)

Remember the isolated word-overlap caveat above for `0efec5bc5` `TRNG` v2; the zero-`TRNG` `2865302f3` baseline is in Section 4. Values in `d1_kbd_alpha` and `tier0_diacritic` are **not bolded** because sample sizes differ between `run_strongmen.py` (`d1_kbd_alpha` `n=132–173`, `tier0_diacritic` `n=16–22`) and PanGloss `0efec5bc5` (`n=200`).

| Lang | Engine | `rare_inflected_d1` | `d1_kbd` | `d1_kbd_alpha` | `d1_rand` | `d2` | `tier0_diacritic` | `tier0_case` |
|---|---|---|---|---|---|---|---|---|
| `sme` | **PanGloss `0efec5bc5`** | — | **92.0/96.0%** (210.5 ms) | 90.0/92.5% (1337.5 ms) | 74.5/86.0% (865.5 ms) | 33.5/41.0% (2000.2 ms) | 86.5/89.0% (884.7 ms) | 0.0/0.0% (0.1 ms) |
| `sme` | **divvunspell** | — | 66.0/83.5% (90.47 ms) | 65.8/82.9% (84.69 ms) | **75.5/87.0%** (90.23 ms) | **53.0/72.0%** (99.28 ms) | 87.5/87.5% (57.22 ms) | 4.9% (64.1% acc) |
| `tur` | **PanGloss `0efec5bc5`** | **93.5/95.0%** (34.8 ms) | **91.5/92.5%** (48.4 ms) | 90.0/92.5% (23.5 ms) | **62.5/70.0%** (27.0 ms) | **31.0/37.5%** (109.3 ms) | 80.5/80.5% (26.0 ms) | 3.0/3.0% (0.1 ms) |
| `tur` | **Zemberek** | 8.0/10.0% (0.35 ms) | 70.0/83.0% (1.02 ms) | 65.9/79.5% (1.08 ms) | 58.5/67.0% (0.9 ms) | 7.0/10.5% (0.7 ms) | 71.4/76.2% (3.28 ms) | 3.0% (73.1% acc) |
| `isl` | **PanGloss `0efec5bc5`** | **90.0/94.0%** (125.0 ms) | **84.5/91.0%** (29.7 ms) | 88.5/95.0% (36.1 ms) | **65.0/75.5%** (53.6 ms) | **28.5/37.0%** (187.6 ms) | 87.5/87.5% (88.5 ms) | 0.0/0.0% (0.1 ms) |
| `isl` | **GreynirCorrect** | 51.5/62.0% (12.63 ms) | 70.0/87.0% (5.52 ms) | 66.7/85.0% (5.52 ms) | 63.0/74.0% (5.91 ms) | 10.0/12.0% (6.5 ms) | 18.2/50.0% (1.62 ms) | 0.0% (17.4% acc) |
| `tam` | **PanGloss `0efec5bc5`** | **97.5/98.0%** (156.8 ms) | **91.0/92.5%** (100.1 ms) | 92.0/92.5% (137.5 ms) | **89.0/95.5%** (209.5 ms) | **68.5/76.5%** (2000.3 ms) | — | — |
| `tam` | **Open-Tamil** | 0.0/0.5% (2.14 ms) | 0.5/0.5% (1.77 ms) | 0.6/0.6% (1.78 ms) | 0.0/0.0% (1.76 ms) | 0.0/0.0% (1.73 ms) | — | — |

**Strongman harness caveats (`run_strongmen.py`):**
- **`divvunspell` latency amortization:** Invoked in 100-word CLI batches (`--json -n 5`), amortizing its ~230 MiB (~240 MB) `se.zhfst` archive load across each batch (per-word amortized steady-state latency, not cold load).
- **`Open-Tamil` edit cap:** Calls `norvig_suggestor(w, nedits=1)` with hardcoded `nedits=1`, filtered by `TamilVU.isWord` (so `d2` cannot recover 2-edit forms by construction).
- **`GreynirCorrect` contextual scoring:** Calls `reynir_correct.check_single(sent)` and scores top-1 via token or substring replacement match (`gold in fixed_toks or (gold in fixed_text and typo not in fixed_toks)`), with no top-5 list.
- **Mode asymmetry:** On `ctx_200`, `divvunspell`, `Zemberek`, and `Open-Tamil` run in `isolated_target_only` mode (no surrounding sentence context), whereas PanGloss (`w > 0`) and `GreynirCorrect` use surrounding sentence context.

**Where incumbents still win:**
- **Latency:** Java (`Zemberek` 0.35–1.02 ms), Python (`GreynirCorrect` 5.5–12.6 ms, `Open-Tamil` 1.7–2.1 ms), and Rust FST (`divvunspell` 84.7–99.3 ms isolated amortized, 190.2 ms avg `ctx_200`) are substantially faster than PanGloss on isolated/budgeted lookups (especially `sme`/`tam` `d2`, which hit the 2,000 ms cap).
- **`sme` `d2` and `d1_rand`:** `divvunspell` leads `sme d2` (**53.0/72.0%** vs. 33.5/41.0%, 113 dl) and edges `sme d1_rand` (**75.5/87.0%** vs. 74.5/86.0%, 52 dl). On `sme tier0_diacritic` (mismatched `n=16` vs. `n=200`), `divvunspell` reads 87.5/87.5% vs. PanGloss 86.5/89.0% (53 dl).

## 4. Isolated speller accuracy: zero-`TRNG` `2865302f3` vs. `TRNG` v2 `0efec5bc5` vs. Hunspell

Isolated runs use `lmUnitsPerNat: 0`. `dl` is deadline timeouts out of 200 on `0efec5bc5`.

### `rare_inflected_d1`

| Language | n | `2865302f3` no-TRNG T1 / T5 | `0efec5bc5` `TRNG` v2 T1 / T5 (p50, dl) | Hunspell T1 / T5 (p50) |
|---|---:|---:|---:|---:|
| Swahili (`swh`) | 200 | **88.5%** / 94.0% | 84.0% / **95.5%** (535.9 ms, 31) | 0.0% / 0.0% (24.4 ms) |
| Tamil (`tam`) | 200 | 90.5% / **98.0%** | **97.5%** / **98.0%** (156.8 ms, 14) | 0.0% / 0.0% (43.4 ms) |
| Icelandic (`isl`) | 200 | 89.0% / 93.5% | **90.0%** / **94.0%** (125.0 ms, 11) | 0.0% / 0.0% (134.2 ms) |
| Turkish (`tur`) | 200 | 90.0% / 93.0% | **93.5%** / **95.0%** (34.8 ms, 0) | 0.0% / 0.0% (74.9 ms) |

### `d1_kbd` and `d1_kbd_alpha`

| Language | `2865302f3` `d1_kbd` T1 / T5 | `0efec5bc5` `d1_kbd` T1 / T5 (p50, dl) | Hunspell `d1_kbd` T1 / T5 | `0efec5bc5` `d1_kbd_alpha` T1 / T5 (p50, dl) | Hunspell `d1_kbd_alpha` T1 / T5 |
|---|---:|---:|---:|---:|---:|
| Swahili (`swh`) | 71.0% / 83.5% | **82.0% / 88.0%** (79.3 ms, 1) | 34.0% / 76.0% | **79.0% / 85.0%** (377.8 ms, 2) | 31.5% / 70.5% |
| Tamil (`tam`) | 81.5% / 92.5% | **91.0% / 92.5%** (100.1 ms, 3) | 38.5% / 62.0% | **92.0% / 92.5%** (137.5 ms, 7) | 30.5% / 63.0% |
| Icelandic (`isl`) | 78.0% / 90.5% | **84.5% / 91.0%** (29.7 ms, 0) | 46.5% / 86.5% | **88.5% / 95.0%** (36.1 ms, 0) | 45.0% / 81.5% |
| Turkish (`tur`) | 74.0% / 86.5% | **91.5% / 92.5%** (48.4 ms, 0) | 24.5% / 57.0% | **90.0% / 92.5%** (23.5 ms, 0) | 21.5% / 52.5% |
| Cebuano (`ceb`) | 68.0% / 82.0% | **87.5% / 89.5%** (31.4 ms, 0) | — | **81.5% / 82.5%** (53.5 ms, 1) | — |
| North Sámi (`sme`) | 89.0% / 95.0% | **92.0% / 96.0%** (210.5 ms, 17) | — | **90.0% / 92.5%** (1337.5 ms, 73) | — |

### `d1_rand` and `d2`

| Language | `2865302f3` `d1_rand` T1 / T5 | `0efec5bc5` `d1_rand` T1 / T5 (p50, dl) | Hunspell `d1_rand` T1 / T5 | `2865302f3` `d2` T1 / T5 | `0efec5bc5` `d2` T1 / T5 (p50, dl) | Hunspell `d2` T1 / T5 |
|---|---:|---:|---:|---:|---:|---:|
| Swahili (`swh`) | 27.0% / 54.5% | **67.5%** / 77.0% (577.9 ms, 12) | 55.5% / **83.0%** | 7.0% / 21.0% | **20.0% / 24.5%** (762.4 ms, 63) | 11.0% / 18.5% |
| Tamil (`tam`) | 72.0% / 93.0% | **89.0% / 95.5%** (209.5 ms, 13) | 49.5% / 67.5% | 22.0% / 31.0% | **68.5% / 76.5%** (2000.3 ms, 129) | 15.5% / 22.5% |
| Icelandic (`isl`) | 33.5% / 68.5% | **65.0%** / 75.5% (53.6 ms, 0) | 54.0% / **79.0%** | 9.0% / 21.5% | **28.5% / 37.0%** (187.6 ms, 50) | 12.5% / 18.0% |
| Turkish (`tur`) | 26.5% / 54.0% | **62.5% / 70.0%** (27.0 ms, 0) | 40.5% / 67.0% | 10.5% / 22.5% | **31.0% / 37.5%** (109.3 ms, 42) | 7.0% / 13.0% |
| Cebuano (`ceb`) | 16.5% / 39.0% | **67.0% / 70.0%** (90.5 ms, 0) | — | 8.5% / 15.5% | **21.0% / 22.5%** (130.9 ms, 36) | — |
| North Sámi (`sme`) | 55.0% / 86.5% | **74.5% / 86.0%** (865.5 ms, 52) | — | 17.0% / 27.0% | **33.5% / 41.0%** (2000.2 ms, 113) | — |

### Audit buckets: `tier0_diacritic`, `tier0_case`, and legacy `tier0`

`swh`, `ceb`, and `tam` generate 0 `tier0_diacritic` cases (no non-Indic diacritics in this generator), and `tam` generates 0 `tier0_case` / `tier0` cases. On `swh`, `isl`, `ceb`, and `sme`, `tier0_case` reads 0.0% at 0.1 ms p50 with 100.0% completion because case variants are accepted as valid (returning 0 suggestions). On `tur`, `tier0_case` completed 162/200 (81.0%, 0.1 ms p50) while `38/200` were searched and stopped early (`max_suggestions: 4`, `work_limit: 34`; `top1: 6/200 = 3.0%`). Meanwhile, `tier0_diacritic` shows **80.5–87.5% Top-1** on the three diacritic-bearing languages.

**Audit-bucket overlap with legacy buckets** (exact `(typo, gold)` pairs shared between freshly sampled `n=200` `#2206` audit buckets and legacy `n=200` buckets in `dump_<lang>.jsonl`): `d1_kbd ∩ d1_kbd_alpha` (`swh` 6, `tam` 5, `isl` 9, `tur` 7, `ceb` 13, `sme` 3); `tier0 ∩ tier0_case` (`swh` 105, `isl` 106, `tur` 123, `ceb` 116, `sme` 103); `tier0 ∩ tier0_diacritic` (`isl` 22, `tur` 21, `sme` 16). Because audit buckets are sampled separately alongside the legacy buckets, bucket counts overlap rather than partitioning a single 200-case set.

| Language | `0efec5bc5` `tier0_diacritic` T1 / T5 (p50, dl) | Hunspell `tier0_diacritic` T1 / T5 | `0efec5bc5` `tier0_case` T1 / T5 (comp%) | Hunspell `tier0_case` T1 / T5 | `0efec5bc5` legacy `tier0` T1 / T5 | Hunspell legacy `tier0` T1 / T5 |
|---|---:|---:|---:|---:|---:|---:|
| Swahili (`swh`) | — | — | 0.0% / 0.0% (100.0%) | 4.5% / 4.5% | 0.0% / 0.0% | 4.5% / 4.5% |
| Icelandic (`isl`) | **87.5% / 87.5%** (88.5 ms, 0) | 14.0% / 38.0% | 0.0% / 0.0% (100.0%) | 6.5% / 6.5% | 8.5% / 8.5% | 6.0% / 7.5% |
| Turkish (`tur`) | **80.5% / 80.5%** (26.0 ms, 1) | 21.5% / 50.5% | 3.0% / 3.0% (81.0%) | 0.0% / 0.0% | 9.0% / 9.0% | 1.5% / 5.5% |
| Cebuano (`ceb`) | — | — | 0.0% / 0.0% (100.0%) | — | 0.0% / 0.0% | — |
| North Sámi (`sme`) | **86.5% / 89.0%** (884.7 ms, 53) | — | 0.0% / 0.0% (100.0%) | — | 8.0% / 8.0% | — |

## Methodology and reproducibility

```sh
# 1. Build leak-free morpheme stats (--weighting em) from each grammar's .fwdata
pangloss morpheme-stats <lang>.fwdata trng_inputs/<lang>_train.txt \
  --weighting em --threads 8 --out trng_inputs/<lang>_stats.json

# 2. Repack .pgpack with TRNG v2 (morpheme stats + word counts) + PGMLM1 + MLV1
pangloss pack packs/<lang>_<base|large>.pgpack \
  --out rerun_packs/<lang>_<base|large>.pgpack \
  --training-counts trng_inputs/<lang>_stats.json \
  --word-counts trng_inputs/<lang>_wc.tsv \
  --attach-mlm <lang>_<base|large>.i8.pgmlm1 \
  --attach-mlv <lang>_<base|large>.mlv1.json \
  --json

# 3. Isolated grammar vs. Hunspell (omit --dictionary/--incumbent-licence for ceb and sme)
pangloss speller-bench \
  --grammar rerun_packs/<lang>_base.pgpack \
  --corpus frozen_inputs/<lang>.tsv \
  --sample-size 200 --suggest-budget-ms 2000 --max-edits 2 --seed 42 --lang <bcp47> \
  --lm-units-per-nat 0 \
  --dump-cases results/dump_<lang>.jsonl \
  --dictionary <hunspell_dict_prefix> --incumbent-licence <spdx_or_unknown> \
  --output results/std_<lang>.json

# 4. Contextual ctx_200 (repeat with w=0.0, 0.25, 0.5; tur/isl sweep also ran 1.0, 2.0, 5.0, 15.0)
pangloss speller-bench \
  --grammar rerun_packs/<lang>_<base|large>.pgpack \
  --corpus frozen_inputs/tiny_<lang>.tsv \
  --contextual frozen_inputs/<lang>_ctx_200.jsonl \
  --sample-size 1 --suggest-budget-ms 2000 --max-edits 2 --seed 42 --lang <bcp47> \
  --lm-units-per-nat <weight> \
  --output results/ctx_<lang>_<var>_w<weight>.json
```

BCP-47 `--lang` flags: `sw` (`swh`), `ta` (`tam`), `is` (`isl`), `tr` (`tur`), `ceb` (`ceb`), `se` (`sme`). Inputs are pinned by `frozen_inputs/SHA256SUMS.txt`.

## See also

- [Parser speed benchmarks](README.md)
- [Speller 1.0 design](../design/speller-1.0.md)
- [ADR 0038 — Enhancer Morph-LM packaging (`MLM1`), `pg-morphlm`, and service seam](../adr/0038-enhancer-morphlm-pgpack-and-service-seam.md)
- [Issue #1947 — 6-grammar scoreboard and roadmap](https://github.com/sillsdev/PanGloss/issues/1947)
- [Issue #2209 — Morph-LM ranking calibration and added-word stress](https://github.com/sillsdev/PanGloss/issues/2209)
