# Morpheme stats: `pangloss.morpheme-stats` 1

How often each morpheme and each group of a grammar occurs in text. `pangloss morpheme-stats <grammar> <text-file>...` writes one document; the counts only reorder answers (the spelling ranking work, #1337) and never accept, reject or hide a word. There are no counts of word or morpheme sequences.

```
pangloss morpheme-stats grammar.xml bible.txt --out stats.json
```

## What is counted

- **Words.** A word is a run of word-forming characters of the grammar's own writing system (the first, or the Unicode baseline when it has none), in NFC. An apostrophe, right single quote or zero-width joiner between two such characters stays in the word; a hyphen ends it. Each file is one text.
- **Tokens and types.** A token is one occurrence. A type is one distinct word *of one text*, so a word found in two texts is two types. That makes the counts of two sets of texts add: `counts(A) + counts(B)` is exactly `counts(A and B)` when the texts are counted as separate texts. Pass one file to count a corpus as one text.
- **Case.** A word is parsed as written; one with no reading is parsed again in lowercase, as `check` does. It is counted once, as written.
- **Readings.** A word's readings are its distinct morpheme sequences with their part of speech. Readings that only guess a root are not readings.
- **Parsed, unparsed, incomplete.** Only words with a reading add to the rows. A word the grammar does not analyse is `unparsed`. A word a work or memory bound stopped is `incomplete`, which says nothing about the grammar; the same word is never counted as unparsed. `totals` reports all of them, because a low parse rate makes every count less reliable.

## Ambiguity

A word with `n` distinct readings gives each reading `1/n` of its tokens and of its type. A morpheme or group in a reading gets that share, once for each time it occurs in the reading, and a group once per reading however many of its members the reading holds. A morpheme in all `n` readings therefore keeps the whole count.

Split counts are integers in units of `1 / splitScale` (`splitScale` is 720720, the least common multiple of 1 to 16), so a split over up to 16 readings is exact and the document does not depend on floating point or on summing order. A word with more than 16 readings rounds each share down. Beside every split count the document keeps the **unambiguous** count: tokens and types of words with exactly one reading, as whole numbers. The gap between the two is what the split moved.

## Document

```json
{
  "schema": "pangloss.morpheme-stats", "schemaVersion": 1,
  "inventoryDigest": "sha256:...", "splitScale": 720720, "texts": 1,
  "totals": {"tokens": 6, "types": 5, "parsedTokens": 5, "parsedTypes": 4,
             "ambiguousTokens": 3, "ambiguousTypes": 2, "unparsedTokens": 1, "unparsedTypes": 1,
             "incompleteTokens": 0, "incompleteTypes": 0},
  "morphemes": [{"key": "eBoluA", "kind": "root", "label": "bolu",
                 "tokensSplit": 1081080, "tokensUnambiguous": 0, "typesSplit": 720720, "typesUnambiguous": 0}],
  "groups": [{"kind": "pos", "key": "posN", "label": "n",
              "tokensSplit": 1441440, "tokensUnambiguous": 0, "typesSplit": 720720, "typesUnambiguous": 0}]
}
```

- `morphemes` lists the morphemes with a count above zero, by `key`: the authored morpheme key (the MSA GUID of a FieldWorks project, the `id` of a HermitCrab XML grammar). `kind` is `root` for a lexical entry and `affix` for a rule.
- `groups` lists the groups with a count above zero, by `kind` then `key`. The grammar defines every group; nothing is fixed per language.

| `kind` | A reading is in it when | `key` |
|---|---|---|
| `pos` | the word's part of speech is | the part of speech id |
| `stemClass` | a root of the reading has this stem class (`ClassSignature`, as `stems` offers it) | the class signature id |
| `inflectionClass` | a root of that class is in this inflection class | the MPR feature id |
| `exceptionFeature` | a root of that class carries this other MPR feature | the MPR feature id |
| `affixSlot` | an affix of the reading is a rule of this slot of an affix template | the slot GUID, else `template/slot` names |

A root that no stem class describes (for example one with only environment-bound allomorphs) is counted as a morpheme and in `pos`, with no class groups.

- `inventoryDigest` is `sha256:` and the digest of the grammar's morpheme keys (with `root` or `affix`) and group keys (with their `kind`), sorted. It binds the counts to the morphemes and classes they name, not to the whole grammar: a change to a phonological rule leaves it as it was, a new root or class changes it. `texts` is how many texts were counted.
- Two documents add only when their `inventoryDigest` matches (`MorphemeStats::add`); they then add field by field, and the union of keys is the result.
- Output is compact JSON on one line, the same bytes at any `--threads` count. Its size is the number of morphemes and groups with a count, never the size of the text. No word of the text is in it.

## Command

`pangloss morpheme-stats <grammar> <text-file>...` accepts HC XML, a snapshot or a FieldWorks project, as `batch` does. `--out <path>` writes the document (stdout when absent), `--threads <n>` sets the parse threads, `--work-cap`, `--word-mem-cap-mib` and `--word-timeout-ms` bound each word as in `batch`. A word a bound stops is `incomplete`; `--word-timeout-ms` makes the counts depend on the machine, so leave it off when the counts must repeat. Exit codes and `--json` error codes are in [INTERFACES.md](INTERFACES.md). Stability: experimental.

Memory: each distinct word of the texts is held once, with its count, until all are read; then the parse threads each hold one word's parser state and one slot per morpheme and group.
