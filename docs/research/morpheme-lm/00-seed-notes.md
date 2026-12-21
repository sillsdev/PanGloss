# 00 — Seed notes (owner, 2026-12-21)

**Status: UNVERIFIED.** This is the preliminary, AI-assisted summary the owner brought to open this
area, kept as the starting point. Its citations were checked in `03-lit-morpheme-lms.md`; trust that
report over this one where they disagree.

## The idea

Build a tiny transformer whose elements are PanGloss morphemes (stem IDs, affix IDs, features)
rather than letters or BPE pieces, sandwiched between PanGloss analysis and PanGloss synthesis:

1. **Analysis** (`pangloss batch` / `pangloss serve`): text in, morpheme IDs, stems and glosses
   out. Ambiguous words give a candidate set: disambiguate in context, or feed a pooled distribution
   of candidate embeddings.
2. **Factored tiny encoder** (4M-10M params): each word slot gets
   `Embed(stem) + Σ Embed(affix) + Embed(POS/features)`. Allomorphy and phonology never reach the
   network; the vocabulary is the lexicon plus the affix inventory.
3. **Multi-head masked prediction:** mask whole word slots; one head predicts the stem, another
   (multi-label) the affixes/features.
4. **Synthesis** (`pangloss generate`): predicted stem + features back through HermitCrab
   generation, which applies the grammar's phonology, infixation, reduplication and stem changes to
   spell the word.

Claimed advantages: data efficiency (the network learns only syntax and co-occurrence over clean
IDs), self-supervised bootstrapping from raw text (silver morpheme streams from `pangloss batch`),
and small local inference (a ~5 MB INT8 model beside `pg-wasm` or `pg-ffi`).

Applications the owner named: spelling correction (fill in the blank), spelling prediction (next
word), and translation using parallel Bibles.

## Literature the seed cited (to verify)

- Two-stage lemma + feature prediction, then neural reinflection (2024 computational-morphology survey)
- Wiemerslage & von der Wense (ACL 2025): small character inflectors with morpheme-boundary masking, 19 low-resource languages
- Probing subphonemes in morphology models (2025)
- Factored representations in transformers (2026); KRongBERT (2025) factored lemma + feature embeddings
- Apple ML Research IMPACT benchmark (Dec 2025): multilingual LLMs fail on rare inflection
- Factored language models (Bilmes & Kirchhoff 2003) as the origin of the factored-embedding trick

## The owner's questions for this area

- Can PanGloss serve as the analysis and synthesis layers for this at all?
- Majority languages: for translation, do we need an English (or other majority-language) grammar,
  or will something else do (UD/UniMorph taggers, glosses as pivot)?
- Is "prediction" with the grammars we are building plus the New Testaments enough on its own?
- **Focus: really low data.** What is the most we can do with next to nothing?
