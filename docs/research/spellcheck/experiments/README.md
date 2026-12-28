# Spelling, prediction and small-model experiment ledger

One row per experiment on small morpheme language models, spelling-suggestion ranking and word prediction, including what
failed. Most of this work is throw-away Python in a private repository. Only what works is ported to Rust. This ledger is
the public record, so that nobody repeats a dead end. Parser-speed work is in the
[optimization ledger](../../optimization/README.md). Background research is in [OVERVIEW](../OVERVIEW.md) and [PLAN](../PLAN.md).

## How to read this, and what counts as worked

- **Winning** means beating the counts-only baseline and PanGloss `suggest` on the same test set, with non-overlapping
  confidence intervals, and not getting worse on Tamil. Few rows meet that bar in full. A p-value is quoted where that is what
  the report gives.
- **All results are one seed on New Testament splits** unless an entry says otherwise. The quick spelling test has 200
  synthetic typos, so it resolves only about 6 points.
- Languages: swh (Swahili), tam (Tamil), tur (Turkish), sme (North Sami), isl (Icelandic), ceb (Cebuano).
- `nt_final` is top-1 on the 200-typo test with the whole New Testament as counts. `pNLL` is next-word loss in nats (lower is
  better). `KSR` is keystrokes saved. `ctx` is loss with that many previous words. `HARD`, `MED`, `EASY` are hand-built
  context tests. "Unseen ties" means unseen words of one class stay exactly tied.
- **Sources** are report files in `linguistic-assistant research/morphlm/reports`, commit `c5bd3316a` (private repository).
  Sources marked *working note* are unpublished team notes that are not in any repository.
- Status: `idea` (not measured), `measured` (numbers exist, not shipped), `landed` (shipped in PanGloss), `rejected` (with
  the killing number), `parked` (wanted, blocked or waiting).

## Ideas

| Name | Area | Status | Headline number | Where |
|---|---|---|---|---|
| counts-only-ranking | speller ranking | landed | swh top-1 36.5% to 59.5% (research harness) | [entry](#counts-only-ranking) |
| predict-in-pangloss-v055 | prediction | landed | combined rerank plus predict 11.9 to 13.4 ms p50 | [entry](#predict-in-pangloss-v055) |
| masked-bidirectional-lm | speller ranking | measured | +4.0 to +6.5 pp over counts, 3 languages | [entry](#masked-bidirectional-lm) |
| causal-and-other-backbones | transformer | measured | dual UniLM pNLL 5.682; gated DeltaNet ctx1024 7.055 | [entry](#causal-and-other-backbones) |
| hymba-small-state | transformer | measured | W2B ctx1024 6.89 swh, INT8 1.9 to 3.2 MB | [entry](#hymba-small-state) |
| morphisa32-d1 | transformer | measured | swh pNLL 5.528, 868k parameters | [entry](#morphisa32-d1) |
| morphisa32-d2-tied-energy | transformer | rejected | pNLL 5.790 vs 5.528 nats | [entry](#morphisa32-d2-tied-energy) |
| hymba-isa32 | transformer | measured | ctx1024 6.33 / 7.55 / 6.84, INT8 2.8 to 3.6 MB | [entry](#hymba-isa32) |
| window-96-tamil | transformer | measured | tam ctx1024 7.547 to 7.413 (adopted in research) | [entry](#window-96-tamil) |
| window-96-turkish | transformer | rejected | tur HARD 79.5% to 74.0% | [entry](#window-96-turkish) |
| e2-firing-order | transformer | rejected | swh 4b top-1 42.9% to 30.2% | [entry](#e2-firing-order) |
| wider-deeper-model | transformer | rejected | nt_final 64.5% to 63.0% at 2.49M parameters | [entry](#wider-deeper-model) |
| aux-pos-affix-loss | transformer | rejected | nt_final 64.5% to 63.5% | [entry](#aux-pos-affix-loss) |
| int8-and-fp16-weights | transformer | measured | real disk 7.47 MB for three languages, ties exact | [entry](#int8-and-fp16-weights) |
| dynamic-int8 | transformer | rejected | dev_nll +0.0059 to +0.0088 nats, larger files | [entry](#dynamic-int8) |
| open-document-cache | prediction | measured | swh repeated phrase top-1 57.5% to 77.0% | [entry](#open-document-cache) |
| scgc3-fusion | speller ranking | measured | false auto-replace 0.0% on 8 of 8 models | [entry](#scgc3-fusion) |
| h2-max-reading-score | data/eval | rejected | inflated +0.68 to +1.62 nats | [entry](#h2-max-reading-score) |
| pointer-sentinel | prediction | rejected | added unseen words top-1 9.5% to 7.1% | [entry](#pointer-sentinel) |
| count-only-pos-tag-sidecar | speller ranking | rejected | nt_final 59.5% to 57.0% | [entry](#count-only-pos-tag-sidecar) |
| morpheme-layer-count-lm | speller ranking | rejected | tam 1.780 vs 1.487 bits/char | [entry](#morpheme-layer-count-lm) |
| real-word-error-context | speller ranking | parked | best 14.0% vs 6.0% top-1, p=0.219 | [entry](#real-word-error-context) |
| ranking-over-whole-bible-vocabulary | data/eval | rejected | "model" gain was the leaked vocabulary, 65.0% vs 36.5% | [entry](#ranking-over-whole-bible-vocabulary) |
| external-spellers-and-web-models | data/eval | measured | sme divvunspell 74.5% vs PanGloss 25.5% | [entry](#external-spellers-and-web-models) |
| out-of-domain-tests | data/eval | measured | Mukayese overall 37.0% vs 66 to 68% | [entry](#out-of-domain-tests) |
| source-verse-sidecar | prediction | measured | swh pNLL 5.54 to 4.83 (drafting only) | [entry](#source-verse-sidecar) |
| source-gloss-hard-filter | prediction | rejected | shortlist recall 18.8 to 30.6% | [entry](#source-gloss-hard-filter) |
| closed-vocabulary-prediction | prediction | idea | unseen forms never predicted or tested | [entry](#closed-vocabulary-prediction) |
| unbuilt-retrieval-and-semantics | prediction | idea | none | [entry](#unbuilt-retrieval-and-semantics) |
| homograph-choice | data/eval | parked | none, not measured | [entry](#homograph-choice) |

## Entries

## counts-only-ranking

- **What:** order `suggest` candidates by a few counts (corpus and open-document surface words) instead of edit cost
  alone. No neural model. See [PLAN](../PLAN.md) and [report 14](../14-surface-ngram-and-phrases.md).
- **Data:** swh and tam New Testament, 200 typos.
- **Result:** swh `nt_final` top-1 36.5% (`suggest`) to 59.5%. Three weights were as good as seven (59.5%, p=0.027 against the
  "word seen in training" baseline at 54.0%). Word counts alone matched word plus morpheme counts. Tam: 29.5% to 70.5%, but not
  significantly above the repriced "seen in training" baseline (67.5%, p=0.24). Swh weights moved to tam unchanged.
- **Verdict:** landed. Shipped in v0.55.0 (PRs #1791, #1794, #1803). It only helps as much as its counts. A grammar file
  without corpus counts gets counts from the open document only. A pre-release v0.55.0 integration run measured
  swh/tam/tur top-1 of 54.0/47.0/53.0% against 59.5/70.5/60.5% in Python, because 176 to 198 of 200 two-edit searches hit the
  1,500 ms deadline.
- **Side findings:** Tamil `suggest` emitted some cost-0 "diacritic" candidates (45 of 7,722) that outranked the right word
  (#1761, closed). Rolling-window counts and a 10x document boost were rejected for function-word regressions.
- **Source:** *working notes* nocontext-ablation-report-2026-12-24.md and tam-layer1-report-2026-12-24.md;
  `pangloss-v055-live-integration-report-2026-12-25.md`.
- **Issue:** #1757 (closed), #1726.
- **Next:** rerun the live numbers on a current release.

## predict-in-pangloss-v055

- **What:** the released `predict` and `constrain` operations and their latency, measured with a research reranker on top.
  See [report 27](../27-prefix-constrained-fst-prediction.md).
- **Data:** swh, tam, tur.
- **Result:** `constrain` 0.85 to 4.19 ms p50. Reranker plus `predict` 11.9/13.4/11.6 ms. A root constraint through
  `preferredFrames` lifted rare-root recall@20 (tam 36.8 to 43.6%, tur 64.0 to 70.4%). It also pushed seen words out of the
  candidate list (reach@20 down 24 to 69 points in the worst slice).
- **Verdict:** the operations are released. The crowding problem has a later fix (#1810). The rerun after that fix is
  **not verified** here.
- **Source:** `pangloss-v055-live-integration-report-2026-12-25.md`.
- **Issue:** #1545 (closed).
- **Next:** re-measure the crowding slice.

## masked-bidirectional-lm

- **What:** a 0.55 to 1.0M-parameter transformer that sees context on both sides of a gap and scores candidates built from
  PanGloss morpheme analyses (`C_masked_factored_s`: d=64, 4 layers, 2 heads), added to the counts by a Bayes lift.
- **Data:** swh about 94k tokens (99.9% parsed), tam 102.7k (72.6% parsed), tur 128.7k (99.98% parsed).
- **Result:** `nt_final` over counts alone: swh 59.5 to 66.0% (p=0.0044, 23 ms CPU), tam 70.5 to 74.5% (p=0.077, 9 ms), tur
  60.5 to 65.5% (p=0.013, 5 ms). Raw `suggest`: 36.5/29.5/48.5%. Trigram-count lift: 63.0/72.0/61.5%. Composing morpheme
  factors beat stacking features. Unseen ties exact; shuffled context falls to chance.
- **Verdict:** the best measured reranker, not shipped. Tam is not significant and intervals were not all shown to be
  non-overlapping. It needs the right context: with none, swh falls 66.0 to 59.5% and it trails the causal model on next-word
  loss. CPU times are from a single research machine.
- **Source:** `arch-3lang-final-report-2026-12-24.md`, `predict-probe-3lang-report-2026-12-25.md`.
- **Issue:** #1785 (open).
- **Next:** decide whether the gain earns a model in the product.

## causal-and-other-backbones

- **What:** left-to-right and mixed models on the same features: causal transformer (G), biLSTM, wide, interleaved, a dual
  causal/bidirectional model (W1C), a gated DeltaNet (W1S), an ELC-style 128-word model (W1B) and structured u64 inputs (W1A).
- **Data:** mainly swh; tam and tur checks.
- **Result:** next-word Top-1 with the lift stack is 47.2/36.4/35.8% (swh/tam/tur), KSR@1 41.6/31.1/29.2. The count lift
  trails it (poolNLL swh 6.102 vs 5.720). W1C pNLL 5.682, rc=0 64.5%. W1S long context `ctx1024` 7.055 vs W1C 7.285. Long context
  is otherwise flat from 48 to 1,024 words. Ensembles gave at most +0.5 point over the best single model. On tam, the W1
  models stayed below G on `nt_final`.
- **Verdict:** measured. Use one model for both directions only if the dual model's trade-off is acceptable.
- **Source:** `arch-3lang-final-report-2026-12-24.md`, `wave1-part1-swh-report-2026-12-25.md`,
  `wave1-part2-tam-tur-report-2026-12-25.md`.
- **Next:** none; superseded by the ISA32 entries.

## hymba-small-state

- **What:** a hybrid of one attention head and a state-space path, meant for one cheap step per typed word.
- **Data:** swh, then three languages (W2B: a small embedding table with a wider hidden layer, regularised).
- **Result:** W2A (1.19M) pNLL 5.654, `ctx1024` 7.20, rc=6 62.5% (below W1C 65.5), 14 ms per step. W2B (1.79M) `ctx1024`
  6.90, about 15 ms. Three languages: `ctx1024` 6.89/8.06/7.43, pNLL 5.630/6.456/6.344.
- **Verdict:** measured. W2B is the better design; W2A alone does not beat W1C.
- **Source:** `wave2-hymba-swh-report-2026-12-25.md`, `wave2-part2-3lang-quant-report-2026-12-25.md`.
- **Next:** none.

## morphisa32-d1

- **What:** each morpheme is a 32-bit code (16-bit group, 16-bit identity), predicted as a chain: group first, then identity.
- **Data:** swh.
- **Result:** pNLL 5.528, MED 82%, HARD 77.2%, 868k parameters, about 1.7 MB FP16 or 0.8 MB INT8 (computed, not measured),
  11 ms per morpheme. `ctx1024` 6.41. Its `nt_final` trails W1C (65.5%).
- **Verdict:** measured; carried into Hymba-ISA32.
- **Source:** `morphisa32-stage1-swh-report-2026-12-25.md`.
- **Next:** none.

## morphisa32-d2-tied-energy

- **What:** the same codes scored by one tied energy function instead of a chain rule.
- **Data:** swh.
- **Result:** pNLL 5.790 vs 5.528 for D1, MED 74 vs 82, HARD 70.7 vs 77.2, 27 vs 11 ms per morpheme.
- **Verdict:** rejected: pNLL 5.790 vs 5.528 nats and 2.5x slower.
- **Source:** `morphisa32-stage1-swh-report-2026-12-25.md`.

## hymba-isa32

- **What:** the Hymba backbone over the MorphISA-32 codes (1.43 to 1.47M parameters).
- **Data:** swh, tam, tur.
- **Result:** `ctx1024` 6.33/7.55/6.84, pNLL 5.540/6.397/6.270, INT8 on disk 3.62/2.97/2.84 MB, exact ties in FP32 and INT8.
  HARD 69.6/62.0/79.5%. Decoupled frame scoring lifted swh unseen-shell top-1 32.5 to 42.9%.
- **Verdict:** measured; best small-state result so far. Not shipped. CPU latency of the later run is unreliable (see window
  entries).
- **Source:** `morphisa32-stage2-3lang-report-2026-12-25.md`.
- **Next:** temperature calibration before using its probabilities (see out-of-domain tests).

## window-96-tamil

- **What:** train and attend over 96 words instead of the shorter default.
- **Data:** tam (`hl` n=50).
- **Result:** `hl` 50 to 66%, HARD 62 to 73%, pNLL 6.397 to 6.347, `ctx1024` 7.547 to 7.413, MED 78 to 75%, rc=6 72.5 to
  70.5% (decoupled score unchanged at 73.5%), INT8 size unchanged.
- **Verdict:** adopted in the research model for tam only. One seed. CPU latencies were measured under heavy load (33 to 46)
  and are **unreliable**.
- **Source:** `morphisa32-stage3-report-2026-12-28.md`.
- **Next:** none.

## window-96-turkish

- **What:** the same wider window on tur.
- **Result:** `hl` 60.9 to 65.2% (n=23), MED 93.5 to 87.1%, HARD 79.5 to 74.0%, pNLL 6.270 to 6.301, `ctx1024` 6.838 to 6.889.
- **Verdict:** rejected: HARD 79.5% to 74.0% and pNLL +0.031 nats.
- **Source:** `morphisa32-stage3-report-2026-12-28.md`.

## e2-firing-order

- **What:** change the order in which the state layers fire (variant E2).
- **Data:** swh, tried on a DeltaNet-only model and then on Hymba-ISA32.
- **Result:** DeltaNet-only: rc=6 63.0 to 65.5% but pNLL 5.528 to 5.658. Hymba: rc=6 63 to 64%, rc=0 61 to 63%, pNLL 5.540 to
  5.624, `ctx1024` 6.332 to 6.347, unseen-shell top-1 42.9 to 30.2%.
- **Verdict:** rejected: unseen-shell top-1 42.9% to 30.2%.
- **Source:** `morphisa32-stage2-3lang-report-2026-12-25.md`, `morphisa32-stage3-report-2026-12-28.md`.

## wider-deeper-model

- **What:** d=128 and 4 layers (2.49M), and 3 history verses instead of 2.
- **Result:** `nt_final` 63.0 vs 64.5% for the small model and 2.5 to 4.4x slower. The longer history was worse on all three
  languages (swh 64.5 vs 66.0, tam 72.5 vs 74.5, tur 64.5 vs 65.5).
- **Verdict:** rejected: `nt_final` 64.5% to 63.0% at 2.5x the size.
- **Source:** `arch-3lang-final-report-2026-12-24.md`.

## aux-pos-affix-loss

- **What:** an extra training loss that also predicts part of speech and affixes.
- **Result:** `nt_final` 64.5 to 63.5%, dev loss 4.717 to 4.796.
- **Verdict:** rejected: `nt_final` 64.5% to 63.5%.
- **Source:** `arch-3lang-final-report-2026-12-24.md`.

## int8-and-fp16-weights

- **What:** quantise the weights and measure real files, not parameter counts.
- **Data:** W2B and Hymba-ISA32, three languages.
- **Result:** W2B INT8 on disk 3.19/2.39/1.90 MB (7.47 MB total), FP16 4.82/3.78/3.13 MB including index tables. Dev loss
  changed by -0.0001 to -0.0006. Unseen ties stayed exact. A separate unseen-word slot raised swh top-3 for new words 78.6 to
  97.6% (tam 77.5 to 83.7, tur 93.8 to 100) at no cost to top-1 and top-2, gated to two or more typed letters.
- **Verdict:** measured; no quality cost.
- **Source:** `wave2-part2-3lang-quant-report-2026-12-25.md`.

## dynamic-int8

- **What:** the library's ready-made dynamic INT8 quantisation.
- **Result:** dev loss +0.0059 to +0.0088 nats, files 5.55/4.03/3.05 MB (larger than the static-table INT8), tam step 12.6 to
  22.9 ms; swh showed one broken tie.
- **Verdict:** rejected: dev loss +0.0059 to +0.0088 nats with larger files.
- **Source:** `wave2-part2-3lang-quant-report-2026-12-25.md`.

## open-document-cache

- **What:** count what is already in the open document and mix it into the model's scores. No retraining, no disk.
- **Data:** swh, plus tam and tur through the fusion run.
- **Result:** repeated phrase, nothing typed: trigram counts 57.5%, W1C 77.0%, W1S 79.0% top-1. Fused with the open-document
  cache: 79.5/75.5/74.0% vs 57.5/45.8/58.5%. Words that appear in the document but not in training stayed low (top-1 11.9% at
  no typed letters). Plain trigram counts beat the neural models on repeated phrases without a cache (swh 57.5 vs 17.0%).
- **Verdict:** measured; the document cache is what makes a model useful on repeats. PanGloss already counts open-document
  words in `suggest` (#1794), not in this mixture form.
- **Source:** `wave1-part1-swh-report-2026-12-25.md`, `fusion-scgc3-3lang-report-2026-12-25.md`,
  `mobile-bench-baseline-report-2026-12-25.md`.
- **Next:** none.

## scgc3-fusion

- **What:** combine the three engines (grammar, counts, model) by rules F1 to F5, with no retraining. Related:
  [report 17](../17-constrained-generation.md).
- **Data:** swh, tam, tur, 8 models.
- **Result:**
  - F1, auto-replace only when the grammar validates: 0.0% false auto-replace on 8 of 8, recall on non-words 70.5 to 91.3% vs
    33.6 to 54.6% for a margin threshold. The unseen-root selection set had only 2 to 13 items.
  - F2, separate channel for unseen words: top-1 10.1/0.8/1.9% to 41.3/3.6/7.5%.
  - F3, mixture with a three-tier document cache: the repeated-phrase numbers above; some typing slices drop 1.4 to 3.8 points.
  - F4, preferred-frame guidance: reach up +12 to +14 (swh, tur) and +4 (tam); realised top-1 barely changes. With the
    bidirectional model alone, tam dropped 1 to 2 points.
  - F5, sum over all readings of a word, not the best one (see the next entry).
- **Verdict:** measured; keep F1, F2, F3 (with the caveat), F4 and F5. Not shipped.
- **Source:** `fusion-scgc3-3lang-report-2026-12-25.md`, design in `deep-research-3engine-fusion-2026-12-25.md` (no numbers).

## h2-max-reading-score

- **What:** score an ambiguous word by its single best analysis instead of summing all analyses.
- **Result:** probabilities inflated by 0.68 to 1.62 nats.
- **Verdict:** rejected: +0.68 to +1.62 nats inflation. Always sum the readings.
- **Source:** `fusion-scgc3-3lang-report-2026-12-25.md`.

## pointer-sentinel

- **What:** let the model point back at words already in the document, to find new words.
- **Data:** swh.
- **Result:** words added in the document, not in training, top-1 7.1% against 9.5% for the plain mixture (target 60%). General
  typing slices rose 1.8 to 2.0 points. Bantu prefixes collide (about 9.7 candidates match two letters).
- **Verdict:** rejected for new words: top-1 7.1% vs 9.5%.
- **Source:** `wave2-hymba-swh-report-2026-12-25.md`.

## count-only-pos-tag-sidecar

- **What:** a count table over PanGloss part-of-speech and agreement tags, as a cheap context layer before any neural model.
  See [report 28](../28-stems-guessing-and-shared-synthesis.md) for the related tag work.
- **Data:** swh.
- **Result:** selected winners 57.0 and 58.0% against 59.5% for counts alone. Every part-of-speech-only model lost 2.5 to 4.0
  points, because it lifts common function words.
- **Verdict:** rejected: `nt_final` 59.5% to 57.0%.
- **Source:** *working note* tag-context-report-2026-12-24.md.

## morpheme-layer-count-lm

- **What:** a morpheme-level count language model, compared with a character 5-gram, for next-word prediction.
- **Data:** swh, tam.
- **Result:** character 5-gram beat every morpheme and surface model in bits per character at all sizes (tam 1.487 vs 1.780,
  swh 1.782 vs 1.997). Grammar-based parsing did rescue unknown words (tam 49.7%, swh 96.0%, above the 25% bar).
- **Verdict:** rejected: tam 1.780 vs 1.487 bits/char. Parse coverage of new words is a keeper.
- **Source:** *working note* p0-report-2026-12-24.md.

## real-word-error-context

- **What:** use context to fix a correctly spelled but wrong word.
- **Data:** swh, 1,000 items.
- **Result:** small transformer and trigram counts both 14.0% top-1 on the best test set vs 6.0% for frequency (p=0.219). No
  significant win over both no-context baselines anywhere.
- **Verdict:** parked: no signal at this size; the plan stops before a full-corpus run.
- **Source:** *working note* context-probe-report-2026-12-24.md.
- **Next:** a larger error set from real typing.

## ranking-over-whole-bible-vocabulary

- **What:** an early result where models and count methods seemed to beat `suggest` by a wide margin.
- **Result:** the candidate list was built from the whole New Testament, so it contained the answer words. "Word attested" alone
  scored 65.0 to 65.5% vs `suggest` 36.5%. The claimed model gains were the membership filter.
- **Verdict:** rejected: a leaked vocabulary. Build candidate lists from training text only.
- **Source:** *working note* spell-task-report-2026-12-23.md.

## external-spellers-and-web-models

- **What:** compare PanGloss `suggest` (and the research reranker) with existing spellers and web-scale language models.
  Related: [report 13](../13-first-measurements.md).
- **Data and result, New Testament typos, top-1:**
  - tur: research model 65.5% (5 ms) vs Zemberek 40.0 (10 ms) vs Hunspell (spylls) 33.0 (292 ms).
  - tam: research model 74.5 vs Hunspell 23.0 vs open-tamil 3.5. swh: 66.0 vs Hunspell 44.5.
  - Large web models added to the counts: BERTurk 72.0, Turkish GPT-2 72.5, MuRIL 74.5 (912 MB, 556x slower), AfriBERTa 69.0.
- **Data and result, external speller vs PanGloss v0.55.0 `suggest` alone (no counts, no model):**
  - sme (SIKOR errors): divvunspell 4.5.2 74.5% (346 ms) vs PanGloss 25.5%. PanGloss found the right word in 29.5% of items and
    193 of 200 two-edit searches hit the deadline. The sme lexicon derives from `lang-sme`, which is GPL-3.0.
  - isl: reynir-correct 4.5.0 (uses the whole sentence) 72.5% vs PanGloss 49.0 vs spylls 33.0; on UD Icelandic-GC, 61.5 vs 41.5
    vs 34.0. PanGloss found the right word in 74.5% vs reynir 72.5%. 171 and 176 of 200 PanGloss searches timed out. The BÍN
    data was checked privately only.
  - ceb: there is no mature external speller. An early giellalt `lang-ceb` stub scored 1.0% and the Wolff word list 6.0% vs
    PanGloss 50.5% (99.9% parsed, 173 of 200 timeouts).
  - Across these runs, 171 to 193 of 200 two-edit searches hit the v0.55.0 deadline, so these PanGloss numbers measure the
    deadline as much as the ranking.
- **Verdict:** measured. A per-item rerun comparing v0.55.0 and v0.56.0 on sme was running when this was written; its results
  are **not included**.
- **Source:** `competitor-ood-benchmark-report-2026-12-25.md`, `divvun-isl-ceb-speller-report-2026-12-26.md`.
- **Next:** the two-edit deadline, then repeat.

## out-of-domain-tests

- **What:** the New Testament-trained lexicon and models on news, grammar-judgment and other sets.
- **Result:**
  - Words parsed: MasakhaNEWS (swh) 83.6%, TurBLiMP 79.6, BOUN 76.3, Mukayese 51.5, UD Tamil 62.2.
  - Spelling: Mukayese 37.0% overall vs Zemberek 66.0 and Hunspell 68.0; the lexicon reaches only 46% of items (80.4% when it
    does). MasakhaNEWS PanGloss 47.0 vs Hunspell 48.0 (AfriBERTa rerank 58.5). UD Tamil 12.5 vs Hunspell 45.0.
  - A normalised document-cache mixture: swh 46.1 to 54.9, tam 25.6 to 47.0, tur 39.4 to 41.2.
  - ISA32 model (after fixing an input adapter that collapsed suffixes): swh 59.5 raw vs 46.1 trigram, tam 42.3 vs 47.0
    (uncalibrated), tur 46.7 vs 41.2; BLiMP-style judgments 66 to 75%.
- **Verdict:** measured. Lexicon reach limits spelling outside the training domain.
- **Source:** `competitor-ood-benchmark-report-2026-12-25.md`, `isa32-ood-pure-state-report-2026-12-26.md`.
- **Next:** temperature calibration for tam.

## source-verse-sidecar

- **What:** when translating, use the aligned English source verse (word alignment plus sparse gloss match) to boost
  predictions, with no retraining.
- **Data:** swh, tam, tur.
- **Result:** next-word loss swh 5.540 to 4.833, tam 6.347 to 5.548, tur 6.270 to 5.609. Top-1 with nothing typed 10.6 to
  16.0, 7.4 to 9.8, 7.6 to 10.6%. KSR@1 43.3 to 50.9, 29.6 to 31.8, 31.1 to 33.8.
- **Verdict:** measured. Only for translation drafting with an aligned source verse.
- **Source:** `morphisa32-stage3-report-2026-12-28.md`, groundwork in `s0-source-gain-report-2026-12-26.md`.
- **Next:** check with a source text other than the English used here.

## source-gloss-hard-filter

- **What:** shortlist candidate roots only from the source-verse glosses.
- **Result:** the raw shortlist held the right root 18.8 to 30.6% of the time. Dense priors also failed. Sparse boosting of
  hits did help (unseen roots -4.0 bits swh, -1.2 tur) and became the sidecar above.
- **Verdict:** rejected as a filter: recall 18.8 to 30.6%.
- **Source:** `s0-source-gain-report-2026-12-26.md`.

## closed-vocabulary-prediction

- **What:** every prediction number above ranks a closed list of word forms already seen and parsed in training. Nothing is
  generated, and the test skips words that are not in the list. So unseen forms are neither predicted nor counted against
  the model. See [report 27](../27-prefix-constrained-fst-prediction.md) for completion over the grammar itself.
- **Data:** the closed lists were 11,937 (swh), 11,011 (tam) and 15,729 (tur) forms.
- **Verdict:** open. Treat next-word results as "choose among known words".
- **Source:** `predict-probe-3lang-report-2026-12-25.md`; the research harness code, read on 2026-12-28.
- **Next:** measure word recall@N against stem recall@N; expand stem then paradigm through PanGloss `predict` with a root; do
  exact top-k over legal morpheme sequences.

## unbuilt-retrieval-and-semantics

- **What:** ideas from design surveys with no measurement: a nearest-neighbour datastore of about 2 MB, a semantic-domain
  channel (FieldWorks semantic domains are 0% filled in the three grammars), data augmentation, subword backoff, larger
  ensembles.
- **Source:** `deep-research-10mb-context-2026-12-25.md`, `deep-research-state-morphosyntax-2026-12-25.md`,
  `feature-schema-3lang-2026-12-25.md`.
- **Next:** none until the closed-vocabulary question is settled.

## homograph-choice

- **What:** use context to pick the right analysis of an ambiguous word, one of the stated goals. See the ambiguity counts in
  [report 13](../13-first-measurements.md).
- **Verdict:** parked: not measured.
- **Source:** private research epic in linguistic-assistant.
- **Next:** define a test set and measure it.
