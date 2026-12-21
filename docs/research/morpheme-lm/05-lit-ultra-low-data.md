# 05 — Literature: what works with ultra-low data

Collected 2026-12-21 by a research agent from search snippets, abstracts and a few page fetches.
Numbers marked "excerpt" were not checked against full text.

## Summary

1. No study gives a numeric data-size crossover where neural LMs beat Kneser-Ney; the evidence is
   mostly large-data. Shareghi et al. 2019: tuned MKN beats LSTM on 42 of 50 languages.
2. Morpheme-level and FST-generated data help in low resource (Lane & Bird 2020; Wiemerslage & von
   der Wense 2025; Anastasopoulos & Neubig 2019), mostly for inflection/analysis, not LM prediction.
3. Bible continued pretraining helps unseen-language tagging and NER (Ebrahimi & Kann 2021); no
   from-scratch all-Bible-languages LM found.
4. Synthetic LLM text helps when mixed with real text (~1/3 synthetic, Kang et al. 2025); pure
   synthetic does not; no 2024-26 study of frontier-LLM text for one minority language found.
5. Predictive text for agglutinative/endangered languages is FST/morph-aware completion (Lane & Bird
   2020; FUTO 2026); neural context spellers for Sámi not found for 2024-25 (Kaalep et al. 2022
   favours rule-based suggestion, neural for ranking).

## 1. Small data: n-gram vs neural

- **Goodman 2001**: combined smoothing (incl. KN) up to ~50% perplexity reduction over Katz at 100k
  words, 41% at 284M. http://arxiv.org/abs/cs/0108005 (excerpt) — KN is a strong small-data baseline.
- **Shareghi et al. NAACL 2019**, "Show Some Love to Your n-grams": tuned MKN beats LSTM on 42/50
  languages; neural wins on large Europarl for 3 languages at up to 15,000x training cost.
  https://aclanthology.org/N19-1417/ (abstract) — n-gram baselines must be strong and tuned.
- **AWD-LSTM**, Merity et al. 2018: DropConnect, weight tying, NT-ASGD; PTB 57.3, WT2 65.8.
  https://arxiv.org/abs/1708.02182 — regularisation recipe for small neural LMs.
- **MicroBERT**, Gessler & Zeldes 2022: <1% of mBERT's parameters, beats mBERT on NER/parsing for 7
  languages with MLM + POS + parsing multitask; <10M-token "low-resource" threshold.
  https://aclanthology.org/2022.mrl-1.9/ , https://arxiv.org/abs/2212.12510 — auxiliary tags help at
  1-10M tokens.
- **BabyLM**: 2024 Strict-Small (10M words) won by GPT-BERT; 2023 winners ELC-BERT / Boot-BERT
  (LTG-BERT family). 2025 track sizes conflict across sources (UNVERIFIED).
  https://arxiv.org/html/2412.05149v1
- **Bölücü & Can 2025** (BabyLM): morpheme-based tokens vs BPE at 10M/100M words; reportedly +20%
  EWoK, +40% entity tracking; curriculum gains mixed. https://aclanthology.org/2025.babylm-main.21/
  — the closest result to the morpheme-token idea. Also https://arxiv.org/pdf/2305.05480v3.pdf
  (morph-based LM, lower perplexity).
- Not found: a direct small-transformer vs n-gram comparison at 1M vs 10M tokens.

## 2. Augmentation from a grammar / FST

- **Lane & Bird ACL 2020**, "Bootstrapping techniques for polysynthetic morphological analysis"
  (Kunwinjku): FST-generated training data for a neural analyzer.
  https://aclanthology.org/2020.acl-main.594 — closest precedent for PanGloss-generated data.
- **Anastasopoulos & Neubig EMNLP 2019**: hallucination + cross-lingual transfer, ~15 points over
  prior SOTA; typological similarity drives transfer. https://aclanthology.org/D19-1091/
- **Wiemerslage & von der Wense ACL 2025** (arXiv 2506.05227): autoencoding best when unlabeled data
  is very scarce, char-MLM with more; morpheme-boundary masking consistently helps.
  https://aclanthology.org/2025.acl-long.1195
- "Kann & Cotterell hallucination": NOT FOUND as cited; nearest is Kann & Schütze EMNLP 2018,
  minimal-resource morphological generation, https://aclanthology.org/D18-1363/ .

## 3. Cross-lingual and Bible pretraining

- **Ebrahimi & Kann 2021** (arXiv 2106.02124): Bible continued pretraining of XLM-R on 30 unseen
  languages; up to +17.69% POS accuracy, +6.29 NER F1; Bible beats Wikipedia for these languages.
- **Glot500** (ACL 2023): 511 languages; quality depends on corpus size, script, related languages,
  capacity. https://aclanthology.org/2023.acl-long.61
- **Aars et al.** (arXiv 2405.13350): ByT5 on JHU Bible, 1600+ languages, BLEU 0.27 — proof of concept.

## 4. Synthetic text from LLMs

- **Kang et al. EMNLP 2025** (arXiv 2510.01631): synthetic alone no faster than natural; ~1/3
  synthetic mix speeds training; textbook-only synthetic hurts at small budgets.
- **Anikina et al. EMNLP 2025** (arXiv 2506.12158): 11 languages incl. extremely low-resource;
  target-language demonstrations + LLM revision best; gap to real data down to ~5% in some settings
  (for fine-tuning XLM-R, not pretraining). https://aclanthology.org/2025.emnlp-main.418
- Gap: no study of frontier-LLM text used to pretrain a tiny LM for one minority language.

## 5. Predictive text and keystroke savings

- **Lane & Bird COLING 2020**: morph-prefix completion via FST for Kunwinjku, ported to Turkish;
  completion space orders of magnitude smaller than word-level.
  https://aclanthology.org/2020.coling-main.405 — the main working precedent; no neural comparison.
- **Kosyak & Tyers 2022** (FieldMatters): morph segmentation vs BPE for predictive text on K'iche'
  and Chukchi, by keystroke savings; journal version reports K'iche' BPE 16.08 vs morph 15.30
  (verify before citing). https://aclanthology.org/2022.fieldmatters-1.9
- **FUTO keyboard** for Erzya, Moksha, Komi-Zyrian, Livonian, Skolt Sámi (Hämäläinen, Rueter,
  Alnajjar, IWCLUL 2026): frequencies from Finnish lemma frequencies plus small FST-analysed corpora.
  https://aclanthology.org/2026.iwclul-1.16/ — a no-big-corpus recipe.
- **Keyman** lexical models need only a word list and a ranking; no published keystroke savings for
  minority keyboards found.

## 6. Context-sensitive spelling, low resource

- **Kaalep et al. 2022** (Nordlyd; Estonian, North and South Sámi): rule-based suggestion still more
  reliable; neural LM context helps ranking.
- **LMSpell** (arXiv 2512.05414, Dec 2025): neural spell checking for low-resource languages (Sinhala).
- Amharic error corpus (arXiv 2106.13521): 287 non-word, 85 real-word errors.

## 7. Evaluation at tiny scale

- Mielke 2019: compare open-vocabulary models by per-character perplexity (normalise per character
  plus end-of-sequence), not per token. Morpheme-token perplexity is only comparable across identical
  segmentations; normalise to characters. Keystroke savings, clicks per character, cloze accuracy are
  the usual task metrics.

## What can ~150k words + a grammar give? (speculation marked)

- Evidence: at 100k-300k words a tuned KN is a hard baseline; a tiny neural model is unlikely to beat
  it on perplexity without auxiliary signals (MicroBERT, Wiemerslage 2025 suggest tags and boundary
  masking help).
- Evidence: FST completion gives large completion-space reduction with no corpus at all
  (Lane & Bird 2020): grammar-driven completion is the proven keystroke-savings route.
- Speculation: a morpheme-token model with grammar-generated augmentation may match KN on cloze and
  cut per-character perplexity modestly. No measured number exists for this setup.
- Speculation: Bible pretraining across related languages would lift unseen languages (Ebrahimi &
  Kann); size of the lift at 150k words unmeasured.
- Speculation: frontier-LLM synthetic text is unlikely to help without a real-text mix.
