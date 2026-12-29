# Word translation: design

Epic #1853, implementation #1854. Decisions: [0035](../adr/0035-a-combined-meaning-is-its-own-lexicon-entry.md) (accepted), [0033](../adr/0033-word-translation-shows-the-derived-word.md) and [0034](../adr/0034-word-translation-rules-run-in-four-steps-inside-out.md) (proposed; section 9 changes two points).

Given a word and its parses, PanGloss returns short English readings, best first, each with the analyses behind it. It works offline, and the same input gives the same output.

**It costs nothing when it is not asked for:** no parse step, no retained memory, no change to `grammarId` or to any output without the new option. It never parses a word again; it reads the parse that was made.

## 1. Where the code lives

| Part | Home | Knows about |
|---|---|---|
| Matching, meaning, English, ordering | new crate `pg-translate` | the lexicon catalog (`pg-grammar-model`) and its own input types; not the parser, not a session |
| Turning an analysis into pieces | one function in `pg-service` | `WordAnalysis`, `Grammar`, the catalog |
| CLI, serve, C ABI, wasm | the `parse` operation | the `pg-service` function only |
| Links, features, word glosses | `pg-fwdata`, `pg-snapshot`, compile, catalog | FieldWorks |

`pg-translate` takes pieces, not a parse, so every rule has a test without a grammar. A piece is: entry, MSA, irregular-form type, kind (stem, derivational, inflectional), place in the word, and the features of its MSA. Pieces are built from the morph **occurrences**: `morphs` and the morpheme list of an analysis name each form only once, as C# HermitCrab does, and would lose a doubled affix.

`pg-translate` is the only place that decides what a word means in English. Motif, Vern and the website show its result and do not rebuild it from `analyses`.

## 2. Matching entries (ADR 0034, step 2)

- **By id.** A component link names an entry or a sense. A sense means its entry plus its MSA. A variant counts as its main entry, found through the MSA. Forms and glosses are never compared.
- **Which links.** Select on the link's `ref_type()`, not on the enum arm: a complex form without a type is stored as a variant.
- **Index.** One map from a stem's entry to the complex forms that contain it, built on first use and kept with the loaded grammar. It is derived from the grammar and holds nothing about words, so it is not a memo in the sense of AGENTS.md. Its size is reported.
- **Longest match from the stem outward, no derivational affix skipped,** then again with the result as the new stem.
- **What an entry links is covered, and is not said again.** This holds for inflectional affixes too: an entry for stem + plural prefix already means the plural.
- **A tie is reported,** never settled by file order.

**The order of affixes.** Derivational affixes are matched outward from the stem in written order: on one side, the nearer affix applies first. The parser's application number is not used, because the parser merges two derivations that differ only in that order and keeps one. With derivational affixes on both sides the reading is uncertain, unless one entry covers both sides.

## 3. From labels and features to meaning (step 3)

Each inflectional piece fills typed meaning operations. Voice (passive, reflexive) is here only where the affix is inflectional; where it is derivational, a rule of ADR 0034 handles it.

**Target pipeline (Slice 3, #1868 — replacing the earlier label-cutting DSL proposal).** Instead of parsing raw gloss strings at runtime in WebAssembly with a separator-less label-cutting mini-language, the pack compiler resolves each `CatalogMsa` and `LexEntryInflType` at compile time into compact numeric **`SemOp`** codes (with explicit alternatives for syncretic affixes and an `Unmapped` tag carrying reason metadata), in POS-aware precedence order:

1. **FieldWorks structured features:** `CatalogSourceId` on `PartOfSpeech`, `FsClosedFeature`, `FsSymFeatVal`, `FsComplexFeature`, and `FsFeatStrucType` (e.g. role-scoped agreement containers `cSubjAgr`, `cObjAgr`, `cPossessorAgr`, plus `fDefiniteness`, `fFocus`, `fSwitchRef`, modals and evidentials in `fMood`, individual class features, and `MoInflAffixSlot` hints). Stamping `CatalogSourceId` inside `.fwdata` has zero effect on parsing or `grammarId`.
2. **Shipped standard tag fallback (POS-aware):** `FsSymFeatVal.GlossAbbreviation` then `LexSense.Gloss`, mapped against a unified **GOLD + UniMorph + Leipzig** table handling `.`, `-`, `_`, `:`, ` `, `+`, and standard `/` syncretism.
3. **Optional flat legacy compile-time bridge:** an exact `(msa | slot | gloss, pos?) -> SemOp[]` file for legacy `.fwdata` projects that have not yet stamped `CatalogSourceId`. It carries no separator-less string-cutting DSL and is never shipped into WebAssembly.

**Current Slice 2.5 runtime reader.** Until Slice 3 moves resolution into the compiler, `pg-translate` reads standard Leipzig/UniMorph tags separated by `.`, `-`, `_`, `:`, ` `, or `+`, accepts mixed-case multi-part tags (such as `Sg+Nom`, `Pl+Com`) while still guarding standalone English words, and applies a POS hint so verbal `POSS` (e.g. a possibility modal) does not collide with nominal possessive and verbal `LOC.PASS` (e.g. locative voice/focus) does not misparse as nominal locative case. Unclassified affixes (`CatalogMsaKind::Affix`) stay distinct from derivational affixes (`Kind::Unclassified`) and are reported honestly in `notSaid`.

A piece that no source knows is **named in the result and never printed**, and the reading is uncertain. Two pieces that fill one slot with different values are a tie.

## 4. English (step 4)

- **Three modules:** the meaning slots, the phrase patterns of a language (verb phrase, noun phrase, "who" phrase, comparison), and its word forms. Another output language replaces the last two. English is the only one built, and there is no trait or plug-in for more.
- **Spelling rules are Rust code; irregular forms are data.** The data is a ready-made set, Wikidata's lexemes (CC0), with a small corrections file of our own. The table has a row (language, word, form, value) only where the rules give a wrong form, so table and rules are versioned together. Of 399 fresh forms the rules alone get 103 wrong, with Wikidata 21, and with our corrections 21. These words were drawn because they looked suspicious, so this is not the error rate of running text.
- **The table stays in the compiler.** Compile looks up the project's glosses and stores in the lexicon catalog only the forms this project needs, about 300 to 350 for a large lexicon. Nothing is written into the FieldWorks project, and wasm does not carry the table. Compile and run time find the head word of a phrase gloss ("to run away") with the same function.
- Helping verbs, pronouns and possessive endings stay in the crate. No jsRealB, no WordNet, no table of derived meanings.
- **Two known limits.** A word added at run time has the rules only. A gloss does not say which meaning it has, so "lie" and "hang" get one form each (lied, hung); the project's label file can state another.
- **Scoped layer tree (`MeaningNode`, planned for Slice 4) and three-tier realization.** The current flat 24-byte slot vector cannot represent recursive/category-changing morphology (e.g. a locative noun turned into a plural ablative nominal), copular predicates on nouns (which must not conflate subject with possessor), symmetrical voice pivots, definiteness, or outer modals/evidentials. Slice 4 replaces the flat bag with a recursive layer tree grounded in Bybee's relevance hierarchy:
  - `Clause` (predicate, pivot, `ArgSlot` participants including direct/inverse flip, TAM/polarity/question, outer wrappers);
  - `Nominal` (head or derived node, definiteness, number, possessor, stacked cases, outer wrappers);
  - `Modifier` (head or derived node, degree, outer wrappers);
  - `Wrap` / outer operators (modals, evidentials, clause-linkers, honorifics, discourse markers, directional markers).
  - **Whole-sentence translation is a deferred aim:** keeping `ArgSlot` typed so it can later hold full `Nominal` or `Clause` children (and returning ranked candidate trees for attachment ambiguity) preserves a clean seam for future sentence-level translation without changing the single-word representation today.
  - **Three-tier feature consumption** replaces the all-or-nothing phrase cliff: (1) *directly realized* core grammar (tense, aspect, mood, polarity, question, voice/pivot, arguments, definiteness, number, possessor, case, degree, valency wrappers, modals); (2) *transparent concord* (agreement unmarked in English, recorded in `explain`) and *bounded annotations* (short outer wrappers/parentheticals for evidentials, honorifics, discourse or switch-reference markers); and (3) *unexpressed / unknown / conflicting* values, which honestly fall back to `literal` and `uncertain`.
- **Current Slice 2.5 realization.** Every slot value is said or the phrase is not made; anything left over gives the literal reading with the pieces named. What English leaves unmarked counts as said: one of a number, the present, the perfective in the past, "you" in a command, and a gender on any person but "he", "she" or "it" (3PL.F, 2SG.F, 1SG.F). Two genders for one person are a tie. Closed-class English modal verb stems (`can`, `may`, `must`, `shall`, `will`, `would`, `could`, `should`, `might`, `ought`) take modal forms rather than regular `-s`/`-ed`/`-ing`, while homograph nouns keep normal pluralization. Verb glosses beginning with `"not "` (such as `"not know"`) negate with `do`-support or auxiliary placement instead of inflecting `"not"`.
- **What the verb pattern says.** Statements in any tense, plain, perfect, progressive or (outside the future) habitual, and perfective in the past; conditionals with no tense or the past, plain, progressive or (without a tense) perfect; a plain subjunctive with no tense or the past; an imperative to "you" with no tense, aspect or voice; an infinitive with no tense, aspect or subject. Negation: a statement needs a subject, or a past or future tense, and is not habitual; a conditional or subjunctive needs a subject. Questions: statements with a subject, not negated or habitual. A passive takes no object and is not habitual, an imperative or an infinitive; a reflexive takes no object and needs a subject or the infinitive. A "be" gloss takes no passive.
- **Nouns and adjectives.** A noun says number, one owner, one case and a bare possessive; when an owner has a person without a number, a loose number attaches to the owner (`["1", "PL"]` -> `"our plank"`, while `["1SG", "PL"]` -> `"my planks"`). An adjective says comparison.
- **What the phrases say.** The pronoun for one person of unsaid gender is "he/she". What English cannot say stands in parentheses: "you (pl)", "we (incl.)", "we (excl.)", "we (two)". A verb without a subject label has no pronoun. A person on a noun is its owner ("my plank") unless it is written as the subject. A head word ending in "s" (but not "ss", "us" or "is") and "people", "men", "women", "children" count as plural already, unless the project's forms give a plural. A noun class is not said; it is read only as a number after a third person, or as a letter or number beside a number on a noun. A label part that no rule places makes the reading literal. An irregular form whose gloss adds no label after a full stop marks the reading uncertain.
- **Known gaps.** The part of speech is known only from its English name or abbreviation until `PartOfSpeech.CatalogSourceId` is extracted in Slice 3. An object follows the head word ("put me to bed", "cause me trouble") unless the gloss ends in a preposition from a short list ("look at me"); "on", "in" and "over" count as prepositions there, so "turn on" gives "turn on it", not "turn it on". A "be" gloss takes an object only after a preposition.
- **Input is the meaning, never the source word's order.**
- A gloss is cleaned by general rules only ("to hit", "hit, strike", "(be) big"). The part of speech comes from the entry, not from guessing at the gloss.
- When some piece cannot be expressed, the reading is the grouped literal form with hyphens, marked uncertain.

## 5. The result

`parse` with `analyses: true` takes `translation: true`, or `"explain"` for the steps as well. The CLI has `parse --translate` and `--translate=explain`.

```json
"translation": {
  "status": "ok",
  "readings": [
    { "text": "they fought", "source": "entry", "analyses": [0], "senses": ["…"] },
    { "text": "they hit each other", "source": "composed", "analyses": [1], "senses": ["…"],
      "uncertain": ["affix-order"], "notSaid": [{ "piece": 3, "why": "unknown-label" }] }
  ],
  "truncated": false
}
```

- `status`: `ok`; `partial` when a limit stopped the parse; `unavailable` with a reason (no lexicon catalog, or a pack made before links were kept). A pack that simply has no complex forms is `ok`.
- `source`: `word-gloss`, `entry`, `composed`, `literal` or `name`.
- Readings with the same text are one row. So a host shows "…" exactly when there is more than one row, and there is no separate field for it.
- **Every piece is accounted for.** `notSaid` means something is missing: it marks the reading uncertain. `dropped` means a piece was left out on purpose, with the reason, such as an affix `repeated` directly after itself; that is not uncertain.
- When a reading says every piece, a literal reading of the same stem entry (in a compound, all stems the same) is not shown; its analysis stands under `leftOut` with the reason. A literal reading of another stem stays a row, with its `notSaid`, and keeps the natural fewest-pieces-first order alongside composed and entry readings: a fewer-piece literal reading of the true stem is never unconditionally buried beneath a higher-piece composed reading of an accidental stem. A supplied or guessed root is never the same stem as an entry.
- Requesting `translation: true` also produces `morphOccurrences` on each returned analysis so `notSaid.piece` and `dropped.piece` always resolve directly. Analyses that fail occurrence projection are skipped identically on both the wire array and translation input so indices never drift.
- `dropped` names each such piece as `{piece, why}`; `why` is its reason.
- When the analyses of one row differ in what they leave in doubt or out, `perAnalysis` gives each analysis its own `uncertain`, `notSaid` and `dropped`.
- `uncertain`, `notSaid`, `dropped` and `leftOut` are absent when empty. At most 32 rows; `truncated` says that there were more.
- `analyses` and `senses` say where the text comes from; a host that wants to point at one reading uses them.

**Order.** A person's gloss, then fewest pieces (across `entry`, `composed`, and cross-stem `literal` readings alike, so fluency never outranks parsimony across different stems), then entry order. Only among readings of **one entry** does use decide: the more common inflection pattern first, then sense order.

The optional `pangloss.usual-patterns` table (#1870) is deferred until blind multi-language evaluation confirms gain across both fusional and agglutinative languages. It is keyed by what a pattern **means** (part of speech and the filled slots, such as infinitive or third person plural), not by affix ids or labels. Without it, sense order decides.

This is what a measurement left standing (#1870; 600 places in Swahili and Icelandic, two model raters, 1,200 judgements). The order was chosen on other words, but the idea came after these places had been seen, so they are **not an independent proof**; slice 7 tests on places nobody has looked at.

| Order | First reading right | For unseen word forms |
|---|---:|---:|
| the prototype's earlier order | 964 | not measured |
| no counts | 957 | 957 |
| counts per sense, across entries | 948 | 909 |
| **this order**, 1 to 11 KB compressed | 980 | 980 |
| counts per word | 981 | 957 |
| counts per word where sure, then this order, 63 to 72 KB more | 998 | 980 |

All of its gain is in Icelandic; Swahili does not change. Counts between entries put a more common word that merely looks the same first, and are not used. Counts per sense within one entry decided almost nothing and are left out. The list per word is not built: it holds word forms, which matters for published packs, and its gain did not show on the words used for choosing.

A variant that also counts across entries when they have equally many pieces was slightly better (992) for 70 to 87 KB. It was close on the words used for choosing, and the rule fixed beforehand took the one with less data.

There is no input for an order from outside: nothing would fill it.

**Names.** The request may say `name: true` when the caller saw the word capitalised inside a sentence. It adds a reading with the word as written only when the word has no parse. `parse` sees one word, so it does not decide this itself.

## 6. A person's gloss for a whole word

FieldWorks keeps such a gloss under **one analysis** of a word, not under the word. So it belongs to the reading whose MSAs equal that analysis, and goes first; other analyses keep their own readings. A gloss is imported only if a person approved its analysis. A gloss whose analysis the parser no longer gives is listed in the import report and not shown.

These glosses can come from unpublished texts, and packs are published. So the import takes them only when asked.

In Slice 5 (`#1871`), `wfiGlosses` is keyed by NFC-normalized surface wordform (`BTreeMap<String, Vec<String>>`) rather than analysis MSA sequence, so when opted in, approved glosses for a wordform precede `entry`, `composed`, and `literal` readings across its analyses.

## 7. Format

All new data goes inside `CatalogLexicon` and `CatalogEntry`: per entry its complex-form links and an abstract flag, one marker that links were kept, a deterministic `translationRevision` digest computed at compile time from translation-relevant lexicon inputs (glosses, complex-form links, POS labels, MSA kinds/POS, abstract flags, and word-form exceptions), the irregular English forms of section 4 with the version, source and licence of their table, and (when deferred work lands) the table of section 5. Features come only together with the table that says what each feature and value id means, and only if the compiled grammar does not hold them already. Older readers ignore them, `grammarId` does not move, and serve stays at version 4. A host that stores translations should key caches by `(grammarId, translationRevision)` rather than `grammarId` alone, because a changed gloss changes `translationRevision` without changing `grammarId`.

#1828 changes how a pack is written (numbered ids, a binary format). New fields refer to entries, senses and MSAs by the ids that exist today and hold no copies of text, so that work carries them over unchanged.

## 8. Limits and proof

| Measure | Target |
|---|---|
| Option off | output bytes, work steps and loaded memory as before, except for the new catalog fields |
| Option on, time | measured, no target: +4 to +13 % of parse time over 2,000 words (runs on a busy machine); nothing with the option off |
| Wasm | Target was under 30 KB more compressed; Slices 1–2 measured +34.4 KB brotli. `pg-translate` is gated behind the `translate` Cargo feature on `pg-service` (off by default in `pg-wasm`), recovering that ~34 KB until Slice 3 moves label/feature resolution to compile-time `SemOp`s and re-measures |
| Memory | index size and peak reported for the largest project |

**Tests.** One invented project with a handful of words is the example in the documentation and the end-to-end test. Each rule of ADR 0034 has a test in `pg-translate`. No real words in the repository. This is display and not parse behaviour, so it needs no conformance case.

**Quality.** Evaluation separates **oracle-parse** (gold parses fed to `pg-translate`) from **end-to-end** (parser output), using blind stratified samples across typologically distinct languages so parser errors, lexicon gaps, mapping gaps, and realization errors are never conflated. The option is documented as a *preview* until the hidden 300-word test per language shows two things: the first reading is right at least as often as in the spike, and for at most 5% of the words **no** listed reading is right and nothing is marked uncertain. The second counts more, because a reader cannot see that error. Two more numbers are reported beside them: how often the right reading is listed but not first (often only the sentence can decide), and how many readings a word has, so that a long list cannot pass for a good one.

## 9. Changes to the proposed decisions

1. **ADR 0033, rule 1.** "A person glossed this word" becomes "a person glossed this analysis", and the other readings stay available (section 6).
2. **ADR 0034, application order.** The parser's number is not used. Affixes are matched in written order outward from the stem, and affixes on both sides make a reading uncertain unless an entry settles it (section 2).

## 10. Not chosen

- **A new `translate` operation.** It would repeat the request, limits and errors of `parse`. If a host needs a whole verse at once, `analyze-text` is the place.
- **All irregular forms in the crate.** They would use up to half of the wasm limit, and each further language would add its own.
- **A table voted from several word lists.** It had 5 errors against 14 on test forms that were partly used to tune it, and two of its sources bring notice terms.
- **Growing `pg-realize`.** It renders the interlinear line for everyone; English tables would ride along with it.
- **A match index stored in the pack.** It can be derived in one pass.
- **An order given by the caller, or a ranking trait.** The language model is postponed, and nothing else would use them.
- **Each host composing its own text.** The same word would read differently in Motif and Vern.
