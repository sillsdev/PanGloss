# Internal prior art: morpheme-level LM in PanGloss
Worktree /home/johnm/work/PanGloss.worktrees/research-morpheme-lm (origin/main). Paths relative to it; "S/" = docs/research/spellcheck/. Read-only.

## 1. Prior decisions
- **D5** (S/PLAN.md:487-542), "Anything neural is a bounded late ablation, not the design". Reasons: (1) no neural morphological disambiguator has a measured result in our data range, and the proven one at 100K tokens is a linear-chain CRF; (2) reranker gains are small even ideal (248M T5, 10.5B tokens: +0.36-0.91 F0.5); (3) no controlled data-need curve for rerankers. If built: CRF-first; a transformer only as a 2-layer, 64-128 dim ablation. D5 itself says feasibility "was never the blocker" (tag vocab under 1% of params, INT8 under 2.5MB). Bar (PLAN.md:511-525): candidate recall@k, a 50-400 sentence gold set, a synthetic-held-out dev split, and **D4 measured first on the same split**.
  - Still holds: all three are about data scale, and a ~150-200k-word NT is at or below the range. Evidence is Filipino n-gram+edit 77% vs ByT5 31% at 300 samples (S/05:226-240, 09) and n-gram beating neural under ~100K sentences (05:236).
  - Different now: D5 judged a reranker of speller candidates. A morpheme-token LM (next slot, fill-in-blank) has a vocabulary bounded by the lexicon, which D5's own arithmetic favours. It is still an owner call whether this leaves "ablation" status.
- **D4** (PLAN.md:375-486): the shipped ranker is a two-scale class n-gram (inter-word class trigram + intra-word morpheme n-gram), marginalizing over the analysis lattice. It is the baseline to beat. Rpt 19 (S/19:125-170) says the intra-word term may be near-content-free, since rung-1 classes are 93-100% singletons.
- **D1** (PLAN.md:52-125): only parse-determined factors count. Sense, gloss and semantic domain are out of scope. A morpheme LM using more than stem identity needs an owner call.
- **D13** (PLAN.md:1349-1362): needs "few thousand words min" parsed "near 100%"; an unparsed token breaks neighbours' context. **D16** (PLAN.md:12-24): four samples are signal only, never calibration. Synthetic sweeps may eliminate, never validate (PLAN.md:2109). **D15**: the corpus-trained layer is an add-on; morpheme counts now ship in `.pgpack` `TRNG` (PLAN.md:1836-1845).
- **D14/D17/rpt 17 + parked-constrained-generation-plan.md**: "predict the analysis, then generate the form" is the owner's pipeline and is already **PARKED**, because it covers only the shelved "1%" bucket and needs measured tag-bundle accuracy (every grammar is 1-3 orders below LEMMING's 100K floor). **D19**: completion is a separate top-k entry point.
- **D2** (PLAN.md:256+): synthesize error pairs by corrupting the grammar's own output, which gives free fill-in-blank data.
- **ADR 0027** (docs/adr/0027-...md): anything an app deploys goes in PanGloss, so a shipping morpheme LM goes there; research stays in research/.
- Rpt 15 (S/15:153-168): small neural has the highest data appetite of any family; MaxEnt (7-11% perplexity gain at low resource) is nearer.

## 2. Parse output and generation input
- `WordAnalysis` (rust/crates/pg-parse/src/lib.rs:56-85): `morpheme_ids` (u32), `morph_occurrences` (:128), `root_morpheme_index`, `pos_id`, `syn_fs`, `mpr`, `guessed`, `guessed_string`, `guessed_pattern`, `provenance`, `supplied_root`, `morpheme_roots`. The ids are grammar-local ordinals.
- Stable wire form `pangloss.parse-analysis` (docs/parse-analysis-format.md:5-21; `batch --analyses`, or `serve parse analyses:true`, serve-protocol.md:151). Per word: `capped`, `timedOut`, `invalidShape`, `analyses[]` (multiplicity kept), `unavailable[]`. Per morph: `form` (MoForm GUID), `msa` GUID, `inflType`, `guessedString`; surface order; null affixes omitted. Opt-ins: `--morph-spans`, `--rules-fired` (rule and template-slot order), `--query-fields` (`entry`, `signature`, `readingCount`).
- **The wire row has no pos and no syn_fs.** `parse --gloss` is one word only (parse_cmd.rs:314). `serve templates` (serve-protocol.md:631) and `inventory` (:210) give slots, affix glosses and features.
- **Generate input** (docs/generation.md:1-45, docs/generate-request.schema.json): root `{entryGuid, msaGuid, MoStemMsa}` + up to 63 affix `{entryGuid, msaGuid, msaClass}`. GUIDs only, never numeric ids. So parse -> GUIDs -> generate -> surface works in principle, and `generate --requests` JSONL batches it (generation.md:62-86).
- **Round-trip limits** (generation.md:34-45): `morphemes[]` is *generation order, not surface order* ("No general rule is promised for other grammars: when a request returns no forms, try another order"); output is multiple seeds and surfaces, or `none`; `formGuid` is refused on affixes; a 50M-unit budget; HC XML grammars give `authored_identity_unavailable` (serve-protocol.md:177); an underspecified-segment pick depends on table order (generation.md:48-53). A predicted stem+feature combination the grammar rejects yields no form.
- **Ambiguity measured** (rpt 13, S/13:16-31, unique wordforms): Sena 3 mean 4.61 / p90 9 / max 78 (coverage 49.2%, 12.4% step-capped so censored); Amharic 1.12 (24.4%, n=673); Indonesian 1.03 (85.1%, n=121); Aweti 1.47 (48.6%, n=208). `syn_fs` beyond POS: 31% / 85% / 0% / 45%. `mpr` is empty in 3 of 4.
- **Round-trip accuracy (parse, regenerate, same surface) is not measured anywhere I found.**

## 3. Existing measurements
- Rpt 13 above (four small samples; D16 caveat).
- Rpt 27 prefix completion (S/27:96-143): Indonesian prefix 4, 100% containment (17/17), median rank 1; Sena prefix 6, 45% containment, median rank 98, 142-788ms; scoring by max path beat sum (rank 1 vs 114); confirm 0.3-1.2ms.
- Rpt 28: `stems` guessing costs ~2.4x on tam. Rpt 18 (S/18:20-50): Sena 3 has 31,682 running word tokens, only 0.46% gold; Aweti 555 tokens at 87.9% gold; `pg-fwdata` skips Text/Segment (xml.rs:1-6). A whole Bible has ~56,000 distinct words (docs/formats/morpheme-stats.md:56).
- **No perplexity, keystroke-savings or next-word figure exists on any real grammar.** The harness has run only on synthetic profiles. Goodman's 0.6 bits (S/16:40) and MaxEnt 7-11% are external citations.

## 4. Harness (research/)
- Interchange (research/src/spellcheck_research/interchange.py:1-120): JSONL per token with sentence/doc ids and the **full analysis list**; `Analysis` = pos, features (flat map), morphemes (string labels), stem, score, guessed. **No Rust exporter exists**, and the Rust wire row differs (no pos or features), so a converter is needed.
- Model interface (models/base.py): `fit(Corpus)`, `score(Token, context)`, `predict_next(context,k) -> [(surface, score)]`, `update`. It is surface-keyed, so a morpheme model must emit surfaces.
- Metrics (eval/metrics.py): recall@k, MRR, `keystroke_savings_rate` (:50), `perplexity` (:109). Perplexity is per surface word, normalised by brute force over a vocabulary, skipping OOV; it cannot score morpheme tokens as is. `harness.py`: `split_corpus`, a disjointness guard, char-noise correction (:83), `evaluate` (:147). Baseline: a surface Stupid-Backoff trigram only; D4's class n-gram is not implemented.
- Synthetic (generator.py, profiles.py): ambiguity x richness x Zipf, with Poisson ambiguity and independent affixes, so it can eliminate but never validate. numpy+pytest only, no torch.

## 5. Gaps to a first experiment
1. **Sentence-ordered lattice export.** `batch` is a word-list tool; `morpheme-stats` is types-only and order-free (morpheme-stats.md:15-17). Needed: NT text -> `serve segment` -> per-token parse rows keyed by verse/sentence -> harness JSONL.
2. **Stable morpheme and feature vocabularies**: GUIDs from `--query-fields`, features from `templates`/`inventory`; add pos/syn_fs to the wire or a new export.
3. **Ambiguity policy**: multi-hot lattice input, 1/n fractional counts as in morpheme-stats, or EM (rpt 19 says EM is "asserted, not designed").
4. **Coverage**: 24-85% on the samples means UNK or surface fallback; `guessed` is not evidence (D1).
5. **Synthesis**: a stem+features -> MSA GUID resolver and an affix surface-to-generation order map (`--rules-fired` slots are a candidate source); then measure round-trip exact/multi/none rates on attested words.
6. **Baselines and metrics**: implement D4 class n-gram and a morph n-gram first (D5 bar); add per-word perplexity from morpheme log-probs.
7. **Parallel NT/translation**: nothing in the repo for verse alignment; gloss-level alignment would need sense/gloss, which D1 excludes.
8. **Gold**: fill-in-blank and next-morpheme need no gold, only clean parses. Gold exists only for Aweti (555 tokens).

## Corrections (from the PLAN.md review, 2026-12-21)

- **"Round-trip accuracy is not measured anywhere" is misleading.** The parser confirms every reading
  by synthesis and a surface match (`rust/crates/pg-parse/src/morpher.rs:1-3`, `surface.rs:22-23`),
  and `grammars-rig/status/tam.md` records native generation 2,178/2,178. What is unmeasured is the
  wire-level trip (`batch --analyses` → `generate --requests`) and spellings per analysis.
- **Verse alignment and sentence-ordered parses exist outside this repo.**
  `grammars-rig/linguistics/parallel-bible` produces an `aligned-text/1` format with a verse-ordered
  Tamil parse, a Stanza-tagged WEB, and an eflomal aligner via SIL.Machine (outputs under
  `/home/johnm/work/benchmarks/parallel-bible/`, `ALIGN-REPORT.md`, `ALIGNED-TEXT-REPORT.md`).
  `pangloss analyze-text` gives occurrences in text order, without morphs.
- **The generate-request builder is mostly a join:** `batch --analyses --query-fields` adds entry
  GUIDs and `--rules-fired` gives synthesis order; the MSA class still needs a lookup.
