# 03 — Literature: morpheme- and feature-factored LMs; seed citations checked

Collected 2026-12-21 by a research agent from search results, abstracts and a few page fetches.

## Summary

1. **Verified, real:** Wiemerslage & von der Wense (ACL 2025); "Probing Subphonemes" (Findings ACL
   2025); Apple IMPACT; Bilmes & Kirchhoff 2003; Koehn & Hoang 2007; Sennrich & Haddow 2016;
   Tamchyna et al. 2017; GlossLM; SIGMORPHON 2023 glossing task.
2. **Failed verification:** **KRongBERT was not found** (nearest: KR-BERT 2020, sub-character
   tokens, no lemma/feature factoring). The 2026 "factored representations" paper is real but studies
   synthetic processes, not morphosyntax: the seed overstates it. Schwartz et al. 2020 covers Guarani,
   St. Lawrence Island Yupik, Central Alaskan Yupik and Inuktitut, not Cree.
3. **Unverified:** the seed's "non-concatenative" claim for Wiemerslage; the claim that the 2024
   survey pairs taggers with transformer inflectors (the survey exists, the claim is not confirmed).
4. **Strongest low-data evidence:** Park et al. 2021 (Bibles, 92 languages: morpheme-aware
   segmentation reduces morphology's effect on LM surprisal); Lane, Harrigan & Arppe 2022 (FST-only
   word completion, Plains Cree); Anastasopoulos & Neubig 2019 (hallucination for tiny inflection data).
5. **Gap:** no published morpheme-token LM trained on under 1M words. "The max with next to nothing"
   is not in the literature: it would be a new result.

## Seed citations, checked

| Seed claim | Verdict | Source |
|---|---|---|
| Wiemerslage & von der Wense ACL 2025 | Real. "Improving Low-Resource Morphological Inflection via Self-Supervised Objectives", 19 languages; autoencoding wins when unlabeled data is tiny; morpheme-boundary masking most consistent gain. "Non-concatenative" not in abstract | https://aclanthology.org/2025.acl-long.1195 (arXiv 2506.05227) |
| Probing subphonemes 2025 | Real. Astrach & Pinter, Findings ACL 2025: local features (Turkish devoicing) in phoneme embeddings; vowel harmony in encoder. Low relevance | https://aclanthology.org/2025.findings-acl.672 |
| Factored representations 2026 | Real but mischaracterized. Shai et al., "Transformers learn factored representations", ICML 2026, synthetic processes only. Background theory | arXiv 2602.02385 |
| KRongBERT 2025 | **Not found.** Nearest KR-BERT (2020) | arXiv 2008.03979 |
| Apple IMPACT Dec 2025 | Real. Saeed et al., "IMPACT: Inflectional Morphology Probes Across Complex Typologies"; arXiv id suggests June 2025, Dec is the page date. Evaluation only | https://machinelearning.apple.com/research/inflectional-morphology-probes (arXiv 2506.23929) |
| 2024 computational-morphology survey | Exists (Baxi & Bhatt); the pairing claim unverified | arXiv 2406.05424 |
| Bilmes & Kirchhoff 2003 | Real. "Factored Language Models and Generalized Parallel Backoff" — an n-gram method: a baseline | https://aclanthology.org/N03-2002/ |
| Koehn & Hoang 2007 | Real. "Factored Translation Models": lemma, then morphology/POS, then surface | https://aclanthology.org/D07-1091/ |
| Sennrich & Haddow 2016 | Real. "Linguistic Input Features Improve NMT": +0.6 to +1.5 BLEU; gain expected largest at low resource / rich inflection | https://aclanthology.org/W16-2209/ |

## 1. Morphology-informed tokenization vs BPE

- **Park et al. TACL 2021**, "Morphology Matters": 145 Bibles, 92 languages; BPE surprisal tracks
  morphological complexity; Morfessor and FST segmentation reduce that effect.
  https://aclanthology.org/2021.tacl-1.16 — closest to a Bible-only corpus; supports morpheme units.
- **Hofmann et al. ACL 2021**, "Superbizarre Is Not Superb": derivational segmentation (DelBERT)
  beats WordPiece on semantic probing. https://aclanthology.org/2021.acl-long.279
- **Bostrom & Durrett 2020**: Unigram LM tokenization matches or beats BPE.
  https://aclanthology.org/2020.findings-emnlp.414
- **MorphPiece** (Jabbar 2023, arXiv 2307.07262): morpheme lookup with BPE fallback; claims unvetted.
- **Contested:** Arnett & Bergen COLING 2025 (arXiv 2411.14198): agglutinative languages show higher
  perplexity but the morphological-alignment hypothesis did not hold; Poelman et al. EMNLP 2025
  (arXiv 2511.01380): confounds need controlling. 2025 Telugu/Turkish studies (arXiv 2508.08424,
  2508.14292, 2602.06942) are mixed.

## 2. Tiny / BabyLM-scale models

- BabyLM 2023 findings (Warstadt et al., CoNLL 2023): 10M/100M tracks; LTG-BERT and ELC-BERT best.
- BabyLM 2024 findings (Hu et al., arXiv 2412.05149): winners built their own data, architectures or
  objectives — supports PanGloss-specific data construction.
- BabyLM 2025 (arXiv 2504.08165): no tokenizer dominates; morphology-aware tokenizers win on
  segmentation (unverified).
- **Edman & Fraser 2025**, "Mask and You Shall Receive" (adaptive MLM, sub-token embeddings).
  https://aclanthology.org/2025.babylm-main.31 — the most usable small-data MLM recipe found.
- Nothing found below 1M words.

## 3. Lemma + tags, then inflect

- **Tamchyna, Weller-Di Marco & Fraser WMT 2017** (arXiv 1707.06012): NMT predicts lemma+tag, then
  MorphoDiTa generates the surface form (en→cs). The closest published version of the two-stage design.
- **Kann & Schütze 2016** MED (arXiv 1606.00589): SIGMORPHON 2016 reinflection.
- **Anastasopoulos & Neubig EMNLP 2019**: hallucination + cross-lingual transfer, ~15 points.
  https://aclanthology.org/D19-1091
- Kinyarwanda morphology-modelling NMT: arXiv 2404.02392.

## 4. FST analyzers with neural models

- **Schwartz et al. 2020**, "Neural Polysynthetic Language Modelling" (arXiv 2005.05477): FST
  knowledge + tensor-product representations; proposes morpheme-level predictive keyboards. Closest
  precedent; a workshop report, not a benchmark.
- **Lane & Bird COLING 2020**: FST word completion, Kunwinjku. https://aclanthology.org/2020.coling-main.405
- **Lane, Harrigan & Arppe ACL 2022**, "Interactive Word Completion for Plains Cree": target in top-10
  for 64.9% of queries, analyzer only. https://aclanthology.org/2022.acl-long.232 — the baseline a
  PanGloss prediction experiment must beat.
- **Kaalep et al. LREC 2022**: Sámi/Estonian rule-based FST spellers still more reliable than neural.
- **Stenlund et al. NoDaLiDa 2025**: Inuktitut segmentation by LLMs trained on rule-based silver
  annotation. https://aclanthology.org/2025.nodalida-1.69

## 5. Interlinear glossed text

- **SIGMORPHON 2023 glossing shared task** (Ginn et al.): Arapaho, Gitksan, Lezgi, Natugu, Tsez,
  Uspanteko. https://aclanthology.org/2023.sigmorphon-1.20
- **GlossLM** (Ginn et al. EMNLP 2024, arXiv 2403.06399): 450k+ IGT instances; ByT5 continued
  pretraining; up to +6.6% over SOTA. https://aclanthology.org/2024.emnlp-main.683

## Open

IMPACT date; BabyLM 2025 tokenizer paper; a 2023 Morfessor-vs-BPE paper (ID unconfirmed).
