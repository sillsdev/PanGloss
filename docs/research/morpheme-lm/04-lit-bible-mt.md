# 04 — Literature: Bible-parallel low-resource MT and transfer

Collected 2026-12-21 by a research agent from web search snippets and abstracts (full PDFs not
opened): treat numbers as unverified unless a later report confirms them.

## Bottom line (one NT plus a grammar, nothing else)

- Morpheme-ID prediction on one NT is a small-data problem. The best-supported path: the grammar
  does analysis and generation; parallel verses supply the rest.
- MTOB and Aycock et al.: grammar *prose* adds little; the parallel examples carry the gain.
  Grammar-derived *structure* (glosses, feature bundles) is the part most likely to help.
- Annotation projection through NT verse alignment is the best-documented way to get
  morphosyntactic labels without a target-side tagger.

## 1. Bible corpora

- **eBible corpus**, Åkerman et al. 2023: 1,009 translations, 833 languages, verse-aligned,
  CC-licensed; includes NLLB benchmarks. https://arxiv.org/abs/2304.09919 — the licence-clean
  source for NTs, plus baselines (Austronesian 35.1 BLEU, Trans-New Guinea 31.6 BLEU on one task).
- **JHU Bible Corpus**, McCarthy et al. LREC 2020: 1,600+ languages, 4,000+ translations.
  https://aclanthology.org/2020.lrec-1.352 — reportedly not publicly available; check, don't depend.
- **Parallel Bible Corpus**, Mayer & Cysouw LREC 2014. https://aclanthology.org/L14-1215/ — the
  verse-ID (vref-style) join key makes verse alignment nearly free.
- **taggedPBC**, Ring 2025: PBC with word-class tags projected by word alignment across 1,597+
  languages. https://arxiv.org/html/2505.12560v4 — POS only (features unverified).
- **Alignment tooling:** Clear-Bible/Alignments (CC-BY 4.0, some manually corrected)
  https://github.com/Clear-Bible/Alignments ; npedrazzini/parallelbibles (100+ languages, GIZA format)
  https://github.com/npedrazzini/parallelbibles — gold-ish alignments to evaluate projection.

## 2. SIL's own NLP

- **SIL.Machine** (C#, plus Python `sil-machine` and TypeScript): SMT (Thot fork),
  IBM 1-4/HMM/FastAlign alignment, and a rule-based transfer engine built on HermitCrab.
  https://github.com/sillsdev/machine — the closest existing code; it already runs HermitCrab in an
  MT loop. Check first.
- **Serval**: REST API for MT engines (NMT, SMT-transfer), GPU jobs via ClearML — the serving shape.
- Not found in this pass: SILNLP papers, Paratext translation-suggestion papers, any 2024-2026 SIL
  paper on NT-based MT, AQuA.

## 3. Massively multilingual models

- **MMS**, Pratap et al. 2023: ASR trained on NT readings in 1,100+ languages (~32 h each).
  https://arxiv.org/abs/2305.13516 — Bible-only data suffices for a usable model (speech).
- **Goldfish** 2024: 350 languages from Glot500, MADLAD-400 etc.; drops Bible-only languages.
  https://arxiv.org/html/2408.10441v2 — Bible-only languages are excluded from web-crawled models;
  NT-only work is a real gap.
- **Dhao (LoResMT 2026)**, "Context Volume Drives Performance", arXiv 2601.09982:
  NLLB-200-distilled-600M fine-tuned on the NT: 36.17 chrF++ in-domain, 27.11 on Genesis
  (out-of-domain). A RAG Gemini 2.5 Flash post-editor using the Dhao grammar book and NT as
  retrieval context: 35.21 chrF++. Number of retrieved examples matters more than the retriever.
  https://arxiv.org/abs/2601.09982 — the closest published setup to "one NT plus grammar".
- NLLB-200 / MADLAD-400 / Glot500 coverage figures not re-verified.

## 4. LLM in-context translation with grammars

- **MTOB**, Tanzer et al. ICLR 2024: Kalamang, 573-page grammar, wordlist, tiny parallel set.
  44.7 chrF (kgv→en), 45.8 (en→kgv); human learner 51.6 / 57.0. https://arxiv.org/abs/2309.16575
- **Aycock et al.** ICLR 2025, "Can LLMs Really Learn to Translate a Low-Resource Language from One
  Grammar Book?": nearly all gain comes from the parallel examples, not grammar explanations; a small
  encoder-decoder fine-tuned on the parallel data came within 0.2 chrF++ of Gemini with the whole
  book. https://arxiv.org/html/2409.19151v2 — spend effort on examples, not prose grammar.
- **Zhang et al.** Findings ACL 2024, "Teaching LLMs an Unseen Language on the Fly" (Zhuang):
  DiPMT++ with dictionary + ~5k parallel sentences took GPT-4 from 0 to 16 BLEU (zh→za) and 32
  (za→zh). https://aclanthology.org/2024.findings-acl.519 — dictionary-driven prompting is a strong
  cheap baseline.
- **GrammaMT**, Ramos et al. ACL 2025: training-free prompting with IGT examples; gains in low
  resource. https://arxiv.org/abs/2410.18702 — glosses as in-context examples help.

## 5. Morphology-aware MT

- **Pan et al. 2020**: source-side morphological segmentation, Turkish-English and Uyghur-Chinese:
  up to +1.2 / +2.5 BLEU over BPE. https://arxiv.org/abs/2001.01589
- **Meyer & Buys 2023**, Subword Segmental MT: segmentation learned jointly with generation; chrF
  gains for agglutinative languages, largest in very low resource. https://arxiv.org/abs/2305.07005
  — closest published idea to predicting morpheme units and generating surface forms.
- **Belth 2024** (SCiL): supervised segmentation from hundreds to a few thousand words, 72-100% on
  Finnish, Hungarian, Mongolian, Turkish. https://aclanthology.org/2024.scil-1.10.pdf
- Not found: Inuktitut/Quechua/Swahili morphology-aware MT from Bibles.

## 6. Annotation projection

- **Yarowsky, Ngai & Wicentowski 2001**: projecting English POS/NP/lemma through alignment; direct
  projection ~76% POS on French. https://aclanthology.org/H01-1035/ — baseline noise figure.
- **Agić et al. TACL 2016**, multilingual projection for parsing truly low-resource languages, 100+
  languages. https://aclanthology.org/Q16-1022/ (Bible as the parallel text: unconfirmed).
- **Nicolai & Yarowsky ACL 2019**, "Learning Morphosyntactic Analyzers from the Bible via Iterative
  Annotation Projection across 26 Languages": English taggers projected onto Bible translations;
  double-digit relative error reductions in lemmatization and morphology.
  https://aclanthology.org/P19-1172/ — most direct precedent; uses English as the majority side.
- **Majority-side question:** these works use an off-the-shelf English tagger/parser (spaCy, Stanza,
  Trankit class). A full English morphological grammar is not needed.

## 7. Gloss / interlingua pivot

- **Zhou, Levin, Mortensen & Waibel**, arXiv 1911.02709: source → Leipzig-style gloss → target.
  Gloss-to-English 35.07 BLEU with full ODIN; Turkish-English with 865 lines; +44% noun-verb
  agreement. https://arxiv.org/abs/1911.02709 — direct precedent; PanGloss can supply the glosses.
- **Ozer, Okabe & Fraser**, SIGUL 2026, "Interlinear Glosses as a Multilingual Pivot for MT": gloss
  pivot beats direct translation when parallel data is scarce (abstract only).
  https://aclanthology.org/2026.sigul-1.19/
- **Elsner & Liu**, SIGMORPHON 2025, "Prompt and circumstance": word-by-word LLM glossing; top-3
  oracle beats the 2023 shared-task winner in 5 of 7 languages.
  https://aclanthology.org/2025.sigmorphon-main.1

## 8. Low-resource inflection (synthesis side)

- **Wiemerslage & von der Wense**, ACL 2025, "Improving Low-Resource Morphological Inflection via
  Self-Supervised Objectives": 19 languages, 13 auxiliary objectives; masking at known morpheme
  boundaries gives the most consistent gains; plain autoencoding wins when unlabeled data is tiny.
  https://aclanthology.org/2025.acl-long.1195 — real; but HermitCrab stays the generator.

## Open / unverified

JHU corpus availability; SILNLP/Paratext/AQuA papers; Hus & Anastasopoulos and post-MTOB 2025
follow-ups; Bible-based morphology-aware MT for polysynthetic languages; a clean "NLLB fine-tuned on
one NT" chrF result beyond Dhao; feature-level (UniMorph) projection beyond Nicolai & Yarowsky.
