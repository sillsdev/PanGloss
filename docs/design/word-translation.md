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

`pg-translate` takes pieces, not a parse, so every rule has a test without a grammar. A piece is: entry, MSA, irregular-form type, kind (stem, derivational, inflectional), place in the word, and the features of its MSA.

`pg-translate` is the only place that decides what a word means in English. Motif, Vern and the website show its result and do not rebuild it from `analyses`.

## 2. Matching entries (ADR 0034, step 2)

- **By id.** A component link names an entry or a sense. A sense means its entry plus its MSA. A variant counts as its main entry, found through the MSA. Forms and glosses are never compared.
- **Which links.** Select on the link's `ref_type()`, not on the enum arm: a complex form without a type is stored as a variant.
- **Index.** One map from a stem's entry to the complex forms that contain it, built on first use and kept with the loaded grammar. It is derived from the grammar and holds nothing about words, so it is not a memo in the sense of AGENTS.md. Its size is reported.
- **Longest match from the stem outward, no derivational affix skipped,** then again with the result as the new stem.
- **What an entry links is covered, and is not said again.** This holds for inflectional affixes too: an entry for stem + plural prefix already means the plural.
- **A tie is reported,** never settled by file order.

**The order of affixes.** On one side of the stem, the nearer affix applies first; that is the written order and is safe. With derivational affixes on both sides, the parser numbers its rule applications, but it merges two derivations that differ only in that order and keeps one. So the number shows one possible order, not the only one. The translator uses it and marks the reading uncertain, unless one entry covers both sides or the project states the pair. No parser change is needed.

## 3. From labels to meaning (step 3)

Each inflectional piece fills typed slots: who, whom, number, tense, aspect, mood, negation, possessor, case, degree. The first source that knows a piece wins:

1. the project's label file;
2. the standard id that FieldWorks keeps on a feature value (`CatalogSourceId`), set when the feature comes from its built-in catalog;
3. a shipped list of standard gloss labels (`PST`, `3PL`, `NEG`).

**The label file** is a small versioned document (`pangloss.translation-labels`): label to slot value, and the affix pairs of ADR 0034. It is given at compile time, checked then, and stored in the lexicon catalog. It is for labels that no standard covers. A project that uses FieldWorks' catalog features needs none.

A piece that no source knows is **named in the result and never printed**, and the reading is uncertain. Two pieces that fill one slot with different values are a tie.

## 4. English (step 4)

- **Rules are Rust code; irregular forms are data:** one small table written for this project and embedded in the crate. No jsRealB, no WordNet, no table of derived meanings.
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
- `uncertain` and `notSaid` are absent when empty. At most 32 rows; `truncated` says that there were more.
- `analyses` and `senses` say where the text comes from; a host that wants to point at one reading uses them.

**Order.** A person's gloss, then the most common reading, then fewest pieces, entry order and sense order.

"Most common" comes from the **usual-reading list**: one number per sense, how often that sense was meant in text the project has. A reading takes the number of the sense at its core: the matched entry's sense, or else the stem's.

- **Keyed by sense id, not by word.** One number serves every inflected form, also those never seen in text. The key survives every change of affixes, rules and glosses; only deleting the sense loses it.
- **Where it lives.** It is a small versioned file (`pangloss.usual-readings`: sense id, count) given at compile time and stored with the sense in the lexicon catalog, so an app needs no second file. Numbers for senses that no longer exist are dropped, and the compile report says how many.
- **No list, or a sense without a number:** the later rules decide. Readings with a number come before readings without one.
- It holds counts only, no text and no words.

Counting by sense cannot tell apart two readings of one stem ("to write", "they write"). **Open until measured:** a second small table with one number per inflection pattern, keyed by what the pattern means (infinitive, third person plural) and not by its affixes, so that it survives grammar changes too. It is compared on the test words with counts per sense only, counts per word, and no counts.

There is no input for an order from outside: nothing would fill it.

**Names.** The request may say `name: true` when the caller saw the word capitalised inside a sentence. It adds a reading with the word as written only when the word has no parse. `parse` sees one word, so it does not decide this itself.

## 6. A person's gloss for a whole word

FieldWorks keeps such a gloss under **one analysis** of a word, not under the word. So it belongs to the reading whose MSAs equal that analysis, and goes first; other analyses keep their own readings. A gloss is imported only if a person approved its analysis. A gloss whose analysis the parser no longer gives is listed in the import report and not shown.

These glosses can come from unpublished texts, and packs are published. So the import takes them only when asked.

## 7. Format

All new data goes inside `CatalogLexicon` and `CatalogEntry`: per entry its complex-form links and an abstract flag, per MSA its features, and one marker that links were kept. Older readers ignore them, `grammarId` does not move, and serve stays at version 4. A host that stores translations must not use `grammarId` alone as the key, because a changed gloss does not change it.

#1828 changes how a pack is written (numbered ids, a binary format). New fields refer to entries, senses and MSAs by the ids that exist today and hold no copies of text, so that work carries them over unchanged.

## 8. Limits and proof

| Measure | Target |
|---|---|
| Option off | output bytes, work steps and loaded memory as before, except for the new catalog fields |
| Option on, time | under 5% of the parse time over a word list |
| Wasm | under 30 KB more, compressed, for the whole feature; measured in every slice |
| Memory | index size and peak reported for the largest project |

**Tests.** One invented project with a handful of words is the example in the documentation and the end-to-end test. Each rule of ADR 0034 has a test in `pg-translate`. No real words in the repository. This is display and not parse behaviour, so it needs no conformance case.

**Quality.** The option is documented as a *preview* until the hidden 300-word test per language shows two things: the first reading is right at least as often as in the spike, and for at most 5% of the words **no** listed reading is right and nothing is marked uncertain. The second counts more, because a reader cannot see that error. Two more numbers are reported beside them: how often the right reading is listed but not first (often only the sentence can decide), and how many readings a word has, so that a long list cannot pass for a good one.

## 9. Changes to the proposed decisions

1. **ADR 0033, rule 1.** "A person glossed this word" becomes "a person glossed this analysis", and the other readings stay available (section 6).
2. **ADR 0034, application order.** The parser's number is one possible order. Affixes on both sides of the stem therefore make a reading uncertain unless an entry or a stated pair settles it (section 2).

## 10. Not chosen

- **A new `translate` operation.** It would repeat the request, limits and errors of `parse`. If a host needs a whole verse at once, `analyze-text` is the place.
- **Growing `pg-realize`.** It renders the interlinear line for everyone; English tables would ride along with it.
- **A match index stored in the pack.** It can be derived in one pass.
- **An order given by the caller, or a ranking trait.** The language model is postponed, and nothing else would use them.
- **Each host composing its own text.** The same word would read differently in Motif and Vern.
