# English word forms

The forms of English words that PanGloss's spelling rules get wrong. The compiler copies the rows a
project's glosses need into its lexicon catalog; the wasm module does not carry the table.

| File | Holds |
|---|---|
| `word-forms-en-cc0.tsv` | rows from the Wikidata lexemes dump of 2026-12-23, licence CC0-1.0 |
| `word-forms-en-corrections.tsv` | rows written for this project, which win |
| `word-forms-en-merged.tsv` | the two applied; the compiler reads this one |
| `make_word_forms_en.py` | makes the tables; its `rule` function is the spelling rules |

The columns are language, word, form (`pl`, `3sg`, `past`, `pp`, `ing`, `cmp`, `sup`) and value.
A change to the rules changes the table, `pg-translate`'s `word_forms` and its `rules.tsv` together.
