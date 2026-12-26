# Morpheme-level language models: phased research plan (v1, superseded)

> Superseded 2026-12-21 by v2 at linguistic-assistant `research/morphlm/survey/PLAN.md`.

2026-12-21. Research only: nothing here is a decision, and no phase authorises product work.

Marks: `[M]` read or counted on disk today; `[U]` a literature claim taken from reports 03-05, which
worked from abstracts and snippets (not read in full); `[S]` my own estimate or proposed threshold,
for the owner to adjust.

## Lede

**Today's answer: PanGloss can probably be both layers, and the tiny transformer is probably not
the model that wins on one New Testament.**

- The synthesis side is in better shape than report 01 says. HermitCrab confirms every reading by
  synthesising it, so analysis → surface holds inside the engine by construction `[M]`. What is
  unmeasured is the same trip through the wire format (`batch --analyses` → `generate --requests`).
- The analysis side is the weak point. The Tamil grammar reads 70-76% of Bible tokens `[M]`. The
  unread quarter is probably the rare, complex words, which is where morpheme tokens are supposed to
  beat surface words.
- One NT is smaller than assumed: about 100k words in Tamil (102,742 and 121,558 in the two
  translations; WEB English is 174,649) `[M]`. At that size the evidence favours tuned count models
  `[U]`; a neural model stays a D5 ablation that must beat them.

**The most important experiment** is P1: one learning curve from 0 to 400k words on Tamil and
Swahili, comparing surface, unsupervised-subword, morpheme, class and stem+bundle n-grams in bits
per character and cloze accuracy. It would also be D4's first measurement on real text (report 01
found none).

**What kills the idea early** is P0's OOV rescue rate: of held-out words never seen in training,
how many does the grammar parse onto a known stem? Below 25% on both languages, coverage is the
constraint and model work should wait for better grammars.

## What was checked on disk

| Fact | Value | Source |
|---|---|---|
| A parse ends in synthesis and a surface match | segment → unapply → lookup → synthesise | `rust/crates/pg-parse/src/morpher.rs:1-3`, `surface.rs:22-23` |
| Tamil native generation on the core set | 2,178 of 2,178 | `grammars-rig/status/tam.md` (2026-11-17) |
| Tamil whole-Bible parse (tamtcv, 2026-12-16) | 480,207 tokens: 318,129 one reading, 17,060 ambiguous, 145,018 unparsed (69.8% read) | `benchmarks/parallel-bible/ALIGNED-TEXT-REPORT.md:36` |
| Tamil ambiguity | 5.1% of read tokens; 93% of those have two readings | same |
| Tamil current reach | Bible 75.64% of tokens, news 60.97% | `grammars-rig/status/tam.md` (2026-12-19) |
| Generate request | entry and MSA GUIDs, generation order (not surface order), `cell.features` not supported | `docs/generation.md` |
| Verse-ordered analysed text already exists for Tamil | `aligned-text/1`: words, state, morph/gloss parts, all readings | `benchmarks/parallel-bible/expanded/tamtcv.motif.aligned.jsonl` |
| English WEB tagged by Stanza, and a Tamil-English alignment tool | eflomal through SIL.Machine 3.9.7; 31,091 verse pairs | `benchmarks/parallel-bible/expanded/engwebp.stanza.aligned.jsonl`, `ALIGN-REPORT.md` |

Two consequences `[S]`. At 76% token coverage and about 15 words a verse, a fully parsed verse is
rare (1-2% if misses were independent) and about 43% of trigram windows are fully read. A model
that needs clean parsed sentences has no training data: **every arm must be a hybrid that carries
unparsed words as characters.** And Swahili looks far more ambiguous than Tamil: its status file
counts 73,317 "doubled" word types (2026-11-30) against Tamil's 1,471 `[M]`. The ambiguity policy
has to be tested there.

## Design space

**Tokenisations.** (a) surface words; (b) unsupervised subwords (BPE or Morfessor) trained on the
same sample; (c) a morpheme stream: stem MSA, affix MSAs, word boundary; (d) stem + feature bundle,
one slot per word, the seed's design. (c) maps directly onto a generate request. (d) needs a
bundle → affix-MSA resolver, because generation takes MSAs and feature cells are unsupported.

**Model families.**

| Family | Needs | Role |
|---|---|---|
| G0 grammar only | no corpus | the zero-data point: uniform over licensed stems and affix sequences; prefix completion |
| S0 character n-gram | text | floor, and the fallback inside every other arm |
| S1 surface word n-gram, modified Kneser-Ney, tuned | text | the baseline to beat |
| S2 subword n-gram | text | control: does a grammar beat free segmentation? |
| M1 morpheme-stream n-gram | text + grammar | simplest morpheme model |
| M2 two-scale class n-gram (D4) | text + grammar | the decided design; no real-text measurement on record |
| M3 stem+bundle factored n-gram with generalised backoff | text + grammar | the count version of the seed |
| L1 log-linear listwise scorer | text + grammar | D5's "CRF first" |
| L2 tiny factored transformer | text + grammar | the seed, at D5's size bound |
| X1 LLM in context with interlinear examples | text + grammar + network | likely ceiling at tiny sizes; not deployable offline |

**Expected leader by size `[S]`**, to be replaced by the curve: no text, G0; 1k-10k words, M2 or
M3, with X1 as ceiling; one NT, M2 or M3; a neural gain, if any, above 400k words.

**The comparison rule.** Every arm is scored as a complete model over surface strings:
P(surface) sums, or takes the best of, P(analysis) × P(surface | analysis), and anything an arm
cannot read costs an escape plus the shared S0 model. Only then are bits per character comparable
across tokenisations (Mielke 2019 `[U]`). The harness's current `perplexity` skips OOV tokens
(`research/src/spellcheck_research/eval/metrics.py`) and cannot be used as is.

## Phases

Languages: **Tamil** (low ambiguity, 76% coverage, news and Wikipedia for out-of-domain tests) and
**Swahili** (high ambiguity, 1.15M Bible tokens; coverage needs a fresh run). Train and test on one
translation, testing on the rig's held-out books (MRK, JAS, 1JN, PHP, RUT, JON, HAB); a second
translation of the same verses is never test data. Report MRK separately: it overlaps Matthew and
Luke.

### P0: does the sandwich hold? (2-3 worker-days)

- **Question:** owner question 1: round trip, ambiguity, coverage.
- **Inputs:** tam2017 and one Swahili Bible; the two grammars; a released `pangloss` binary.
- **Experiment:** join verse text to `batch --analyses` rows by word type, then measure:
  1. token, type, trigram-window and whole-verse coverage, on train and held-out books;
  2. readings per token;
  3. **OOV rescue:** at each training size, of held-out tokens unseen in training, the share parsed,
     and the share parsed onto a stem seen in training or present in the lexicon;
  4. vocabulary growth and singleton share for surface words, stems, affix MSAs and affix sequences;
  5. **wire round trip:** build a generate request from each parsed type's row (`--query-fields`
     for entry GUIDs, `--rules-fired` for synthesis order; the MSA class needs a lookup), run
     `generate --requests --attested`, and record whether the original spelling comes back, in
     which morpheme order, and how many spellings one request yields;
  6. seconds per 1,000 types for parse and generate.
- **Rules `[S]`:**
  - Round trip under 95% of parsed types after trying orders: stop every synthesis-dependent arm
    and file engine issues. The parser already synthesised these words, so a miss is a wire defect.
    Target 99%.
  - More than 10% of requests give several spellings: add the root's form (allomorph) to the token.
  - Rescue at one-NT size: 50% or more on either language, run everything. 25-50%, run count models
    only (P1, P2). Under 25% on both, run P1 alone and report coverage as the binding constraint.
  - A language under 60% token coverage leaves the curve.
- **Code:** Python in `research/` (join, request builder, counters). No Rust. The existing Tamil
  aligned-text file lets items 1-4 start before any exporter exists.

### P1: the count-model learning curve (1-1.5 worker-weeks)

- **Question:** owner question 4, and the first half of 3. Which unit wins at each size, and does a
  grammar beat free segmentation?
- **Experiment:** G0, S0, S1, S2, M1, M2, M3 at every size in the curve design below. Ambiguity:
  1/n fractional counts by default; best-single and EM as variants on Swahili (spellcheck ledger C1).
  Optional arm: unparsed words tokenised by a guessed stem plus real affixes.
- **Metrics:** bits per character on held-out books; cloze top-1 and top-5 by exact spelling, plus
  stem-correct and bundle-correct (the bundle figure is what the parked constrained-generation plan
  asks for in its Phase 0.1).
- **Rule `[S]`:** a morpheme arm "pays" at a size if it beats the better of S1 and S2 by 1% in bits
  per character (about 10% in per-word perplexity at Tamil word lengths) or 2 points of cloze top-1,
  with a paired bootstrap interval over verses that excludes zero. If no morpheme arm pays at any
  size up to one NT on either language, the morpheme-token idea is parked at current grammar
  maturity and P3 does not start. If S2 matches the morpheme arms, the grammar adds nothing to the
  language model itself, and its value is validity and synthesis only.
- **Code:** `research/`, numpy only: new models behind `SpellcheckModel`, a bits-per-character
  metric, and GUID tokens in the interchange format.

### P2: is plain prediction enough? (1 worker-week)

- **Question:** owner question 3. What does one NT add to the grammar for real tasks?
- **Answer as it stands `[S]`:** prediction is the right first use. It needs no error model and no
  gold, and a coverage hole costs a suggestion, not a false accusation (the spellcheck plan's stage
  one). The NT adds stem frequencies and affix and class statistics; how much that is worth is
  unmeasured.
- **Experiment**, using P1's best count model at each size:
  1. next-word and completion keystroke savings with a three-item list, against S1 and G0;
  2. correction in context: corrupt held-out words (D2), take candidates from `pangloss suggest`,
     rerank with the context model; compare top-1 with the shipped order, and report the recall of
     `suggest` itself (D5's first bar);
  3. domain transfer: train on the NT, test on Tamil news; report how much of the gain survives,
     separately for the stem term and the class and affix terms. Hypothesis `[S]`: structure
     transfers, Bible vocabulary does not.
- **Rule `[S]`:** worth a write-up into the spellcheck ledger, and a PanGloss issue for a count
  table, if keystroke savings beat S1 by 2 points or reranking beats the shipped order by 3 points
  of top-1 at one-NT size. If neither, one NT adds nothing measurable beyond the type counts
  `.pgpack` already carries: record that, and prediction waits for more text.
- **Code:** `research/` plus `pangloss serve` (`suggest`). A deployable outcome would be count
  tables in Rust under ADR 0027 and D15; no runtime model.

### P3: the learned models, as D5's ablation (1-2 worker-weeks; only if P1 pays)

- **Question:** at what size, if any, does a neural model beat the best count model?
- **Experiment:** L1 first. Then L2: two layers, width 64-128, word-slot masking, inputs summed
  over stem, affix and POS embeddings; unparsed words through a character-hash embedding; ambiguous
  words as the mean of their readings. Decode only over affix sequences the grammar licenses for the
  POS. Score alone and interpolated with the best count model, at every size.
- **Arithmetic `[S]`:** 10,000 stems at width 64 is 0.64M parameters, most seen under five times in
  100k words, while a few hundred affix types share 100k observations. Expect any gain on the
  bundle, not the stem. The seed's 4-10M parameters is 40-100 times the training tokens.
- **Rule `[S]`:** L2, alone or interpolated, must pay (P1's rule) at one NT or less on both
  languages. Otherwise D5 stands as written, the crossover size (if one appears by 400k-1M words)
  is recorded, and no runtime work follows.
- **Code:** needs torch, which `research/README.md` rules out. Proposal: an optional extra in
  `research/`, default install unchanged. That is an owner call.

### P4: LLM in context, as a ceiling (3-5 worker-days; needs P0's round trip)

- **Question:** the most that can be done at 1k-10k words, and whether synthesis helps an LLM.
- **Experiment:** cloze and next word. The prompt holds retrieved training verses as interlinear
  lines (spelling, morpheme glosses). The LLM answers (a) with a spelling, or (b) with a gloss line
  that PanGloss generates from. Tamil and Swahili are in every LLM's training data, so the
  vernacular spelling is passed through a fixed character cipher and verse references are hidden;
  English glosses stay, as in real fieldwork. Public-licence text only.
- **Rule `[S]`:** if (b) does not beat (a) by 3 points of cloze top-1, synthesis adds nothing for
  LLMs here; keep only check-and-repair with `suggest`.
- **Code:** a script in `research/`, outside the default tests. It needs a network, so it is an
  authoring-time tool at most and not a PanGloss deployable (ADR 0027).

### P5: translation and the majority-language side (2 worker-weeks; after P0)

See the two sections below. Code lives outside PanGloss: `grammars-rig/linguistics/parallel-bible`
already has alignment and Stanza; SIL.Machine has SMT. PanGloss supplies `batch --analyses` and
`generate --requests`.

## The learning curve

- **Sizes** (running words): 0; 1k (a few chapters); 3k; 10k (one Gospel: Mark is 9,908 words in
  tamtcv `[M]`); 30k; 100k (one Tamil NT); 400k (whole Bible). Swahili's 1.15M tokens and Tamil
  Wikipedia serve as an asymptote only.
- **Samples** are whole chapters in canonical order from a start book, nested. Five start books at
  10k and below; report mean and range.
- **Grammar axis,** three states: no grammar (S arms); the full grammar; and the grammar with its
  lexicon limited to stems attested in the training sample, which is closer to a real young project.
  The third is a filter on analyses (`batch --retire` gives the exact version).
- **Output:** one table per language per metric, size by arm, plus the smallest size at which each
  technique pays. That table is the answer to "the max with next to nothing".

## Majority languages

**Recommendation: do not build an English grammar.** Use plain words or Stanza lemmas for
alignment and attach tags afterwards. Evidence on disk `[M]`: on 63 Tamil-English test items,
English words scored 60 (top-1 by Dice), lemma only 58, lemma plus six meaning tags 58, and all
tags in the aligner's stream 55. That is a small test, so it shows no gain from tags and proves
little more. English inflection is too thin for a HermitCrab grammar to add what a UD tagger
lacks, and generation into English is an LLM's or MT system's job. Nicolai and Yarowsky 2019 `[U]`
projected from off-the-shelf English taggers across 26 Bible languages.

A grammar on the majority side matters only when that language is morphologically rich and is the
translators' working language, such as Swahili, Tamil or Indonesian. Two of those grammars exist.

**Experiment (P5a):** treat Tamil as the majority language. Compare three Tamil-side analyses
(the PanGloss grammar, Stanza's Tamil model, which has not been run here, and plain words) on the
63-item alignment score and on P5's translation score. Rule `[S]`: if Stanza is within 2 items and
1 chrF of the grammar, a majority language with a UD model needs no grammar. Deferred candidate:
Hebrew and Greek lemma IDs as the pivot in place of English words
(`benchmarks/parallel-bible/research/english-resources-and-terms.md`, its author's inference).

## Translation

**What one NT supports** (about 7,950 verse pairs `[M]`):

- NLLB-200-600M fine-tuned on one NT reached 36.2 chrF++ in domain and 27.1 on Genesis; an LLM
  post-editor with retrieved NT examples reached 35.2, and the number of examples mattered more
  than the retriever (Dhao, LoResMT 2026 `[U]`).
- Parallel examples carry nearly all the gain from a grammar book, not the prose (Aycock et al.
  2025 `[U]`). So PanGloss should contribute structure (glosses, valid forms), not description.
- A gloss pivot helps when parallel text is scarce (Zhou et al. 2019; Ozer et al. 2026, abstract
  only `[U]`).

**Where morphemes plausibly help `[S]`:** generating into the minority language (predict stems and
affixes, let PanGloss spell them, so every output word is valid); checking and repairing LLM drafts
with `check` and `suggest`; retrieving examples by shared morphemes; and gloss lines as the input
for translation out of the language.

**P5 experiment** on held-out NT books, both directions, chrF++ plus the share of output words the
grammar accepts:

| Arm | System | Target |
|---|---|---|
| T1 | SMT from scratch (Thot) | surface words |
| T2 | SMT from scratch | morpheme tokens, then PanGloss generation |
| T3 | LLM with retrieved verse pairs (ciphered) | surface |
| T4 | same | gloss line, then generation; and surface, then check and repair |
| T5 | NLLB fine-tune | surface; reference only, since NLLB has seen both languages |

Rule `[S]`: morpheme targets are worth pursuing if T2 beats T1 or T4 beats T3 by 2 chrF++. If
neither, PanGloss's part in translation is checking, which the speller already does. A morpheme
seq2seq transformer trained from scratch on 8k verse pairs is not scheduled: low prior at this
size, deferred and not eliminated. A drafting engine would belong with SIL.Machine and Serval.

## Spell-check decisions this area touches

| Decision | Stance | What would revise it |
|---|---|---|
| **D1** parse-determined factors only | Accepted for model tokens (MSA identity, POS, features). Glosses appear only in LLM prompts and translation, which D1 did not consider | an owner call that D1 scopes the speller only |
| **D4** two-scale class n-gram | Accepted as baseline and leading candidate. P1 is its first real-text measurement (ledger C1, C2, C3, C7) | M1 or M3 beating M2 across sizes on both languages |
| **D5** neural is a bounded late ablation | **Accepted.** L2 keeps D5's size bound, comes after L1, and D4 is measured first on the same split. Challenged only in scope: D5's evidence is about rerankers and disambiguators, and masked prediction over morpheme tokens is untested either way | L2 paying at one NT or less on both languages, surviving interpolation, repeated on a third grammar, with D5's WASM latency measured |
| **D13** near-100% coverage | Not met by any grammar here; P0 measures the cost and the hybrid stream is the workaround | hybrid arms losing little against fully read windows |
| **D14 and the parked plan** | **Stay parked.** P1's bundle-correct figure answers the parked plan's Phase 0.1 with silver labels, toward trigger condition 3 only; conditions 1 and 2 need field telemetry. What is new since report 17: GUID generation requests and batches exist, and this use is offline evaluation with no keystroke path | the parked plan's own trigger |
| **D16** samples are not representative | **Accepted.** Tamil and Swahili are larger than the four samples but agent-built and incomplete: results are signal on two grammars. A kill parks a research line and retires no capability; a win calibrates nothing. Synthetic sweeps eliminate only | a grammar meeting D13 on held-out text |
| **D19** completion is a separate top-k entry point | Accepted for any prototype | nothing here |

## Risks and unknowns

- **Coverage bias.** Unparsed words are not random; the morpheme arms may train on the easy 76%.
  P0 item 3 measures this.
- **Proxy languages.** Tamil and Swahili are large languages standing in for small ones.
  From-scratch arms are valid on subsamples; LLM and NLLB arms are contaminated, and the cipher
  removes only part of that.
- **Domain.** Bible text is narrow, and held-out books share names and formulas with training.
- **Wire gaps.** Generation order differs from surface order with no general rule; parse rows carry
  no POS or features (join through `templates` and `inventory`).
- **Grammar drift.** The grammars change weekly; pin a fwdata hash per run.
- **Private data.** etu and the private samples are never copied or sent to an LLM.
- **Licences.** The Tamil and Swahili Bibles are CC BY-SA and eflomal is GPL-3.0: no text or
  aligner code enters the repo, only aggregate numbers.
- **Unknown:** Swahili coverage today; whether one analysis yields one spelling; whether guessed
  stems help or mislead; whether anything transfers to a 5,000-word corpus with a young grammar.

## Ledger (D17 style)

**Eliminated by analysis** (each argument is open to attack):

1. Training only on fully parsed sentences: about 1-2% of verses qualify at 76% coverage.
2. Starting at the seed's 4-10M parameters on one NT: 40-100 times more parameters than tokens.
3. An unconstrained multi-label affix head: it can emit bundles the grammar cannot spell.
4. Comparing per-token perplexity across tokenisations.
5. An English HermitCrab grammar for the majority side.
6. Un-ciphered LLM or NLLB results on Tamil or Swahili as evidence about unseen languages.
7. Validating any arm on the synthetic harness (D16 point 5).
8. KRongBERT, and the 2026 "factored representations" paper, as support: the first was not found,
   the second studies synthetic processes (report 03).

**Deferred to measurement:**

| Question | Live candidates | Decided by |
|---|---|---|
| Unit of the context model | surface; subword; morpheme stream; class; stem+bundle | P1 |
| Does a grammar beat free segmentation in the model itself? | S2 against M1-M3 | P1 |
| Ambiguity in training | 1/n; best single; EM | P1 on Swahili |
| Unparsed words | characters; guessed stem plus affixes | P0, P1 |
| Neural crossover size | never; above one NT; at or below one NT | P3 |
| Does synthesis help an LLM? | spelling out; gloss out plus generation; repair only | P4 |
| Morpheme targets in translation | surface; morpheme plus generation | P5 |
| Majority-side analysis | words; UD tagger; grammar; source-lemma IDs | P5a |
| Pooling several languages through shared gloss labels | not yet framed | waits for three or more grammars |

## Corrections to reports 01-05

- Report 01 says round-trip accuracy is unmeasured. Inside the engine it holds by construction;
  only the wire-level trip and spellings per analysis are unmeasured.
- Report 01 says nothing exists for verse alignment or a sentence-ordered export. True of this
  repo; `grammars-rig` has both for Tamil, and `pangloss analyze-text` gives occurrences in text
  order (without morphs).
- Report 02 cites the 35.5% reach figure to `ALIGN-REPORT.md:36`; it is in
  `ALIGNED-TEXT-REPORT.md:36`.
- The brief's "150k-400k words" for one NT is high for these languages: about 100k in Tamil.
