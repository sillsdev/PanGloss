# Morpheme stats: `pangloss.morpheme-stats` 2

How the words of a text are built in a grammar: which stem classes occur, which roots under them, and which affix sequences follow. `pangloss morpheme-stats <grammar> <text-file>...` writes one document; the counts only reorder answers (the spelling ranking work, #1389) and never accept, reject or hide a word.

```
pangloss morpheme-stats grammar.xml bible.txt --out stats.json
```

**Privacy.** The root rows let a reader reconstruct most distinct words of the counted text, so counts from a private text must be treated as private as the text itself. Version 1 held no word of the text; version 2 does not promise that, and a version 1 document is refused.

## What is counted

- **Words.** A word is a run of word-forming characters of the grammar's own writing system (the first, or the Unicode baseline when it has none), in NFC. An apostrophe, right single quote or zero-width joiner between two such characters stays in the word; a hyphen ends it. Each file is one text.
- **Types.** A type is one distinct word *of one text*, so a word found in two texts is two types. Every count below is over types, never tokens, so the counts of two sets of texts add: `counts(A) + counts(B)` is exactly `counts(A and B)` when the texts are counted as separate texts. Pass one file to count a corpus as one text.
- **Case.** A word is parsed as written; one with no reading of its own (a guessed reading is no reading) is parsed again in lowercase when that differs, the rule `check` and `suggest` use. It is counted once, as written. A word stopped by a cap in either parse is `incomplete`.
- **Parsed, unparsed, incomplete.** Only words with a reading add to the rows. A word the grammar does not analyse is `unparsed`. A word a work or memory bound stopped is `incomplete`, which says nothing about the grammar; the same word is never counted as unparsed. `totals` reports all of them, because a low parse rate makes every count less reliable.

## Readings and ambiguity

A reading is counted by its roots and its affixes. A reading with one root is a **single** reading; one with several roots is a **compound** reading. A root no stem class describes (for example one with only environment-bound allomorphs) belongs to one shared class with the key `""` (no class), which is listed in `classes` only when the grammar has such roots, and counted and scored like any other class; a grammar with no stem classes at all then works from its root and affix counts alone.

A word with `n` distinct readings gives each reading `1/n` of its type. Counts are integers in units of `1 / splitScale` (`splitScale` is 720720, the least common multiple of 1 to 16), so a split over up to 16 readings is exact and the document does not depend on floating point or summing order. When `n` does not divide `splitScale` (it first fails at 17), each reading gets `splitScale / n` rounded down and the remaining units go one each to the first readings in sorted order, so the shares always add to exactly `splitScale`.

With `--weighting em` the even split is only the first round. Each round then fits the scoring below to the counts so far and re-divides every word's type over its readings in proportion to the probability that scoring gives each reading, until a round moves less than 1 in 10,000 of the units or `--em-rounds` (default 10, at most 100) is reached. A far-fetched split of a common word then keeps only the little of its type its own counts earn, instead of as much as the common reading. A word with one reading, and a word none of whose readings has a probability, divide as before. The division is computed in floating point and rounded to whole units that add to exactly `splitScale`, so the document is the same bytes at any `--threads` count on one build, but the counts of separate texts no longer add to those of the texts together, and live `documentStats` counts stay `uniform`. The default stays `uniform`. Every parsed word's readings are held until the rounds are done.

A single reading of root `r` of class `c` with affix sequence `a` adds its share to the class row `(c, a)`, the root row `(r, a)` and the root total of `r`, and one share to `singleReadings`. A compound reading adds its share to `compoundReadings` only. A stem the user added to the session has no grammar root key, so a single reading adds its share to the class row `(c, a)` and `singleReadings` with no root row or root total (and leaves `inventoryDigest` unchanged); when ranking, its reading is scored with a root count of 0 in its stem class (or the shared no-class / unseen class when none is carried), and each active added stem counts in its class's size. A repeated row, a repeated root total, or counts whose sum passes 2^64 refuse the document.

## Document

```json
{
  "schema": "pangloss.morpheme-stats", "schemaVersion": 2,
  "inventoryDigest": "sha256:...", "splitScale": 720720, "texts": 1,
  "totals": {"tokens": 6, "types": 5, "parsedTypes": 4, "unparsedTypes": 1, "incompleteTypes": 0},
  "compoundReadings": 0, "singleReadings": 1441440,
  "classes": ["csN"], "affixes": ["afPl"], "roots": ["eBolu", "eKele"],
  "seqs": [[], [0]],
  "classRows": [[0, [[0, 720720], [1, 720720]]]],
  "rootTotals": [[0, 720720], [1, 720720]],
  "rootRows": [[0, [[0, 720720]]], [1, [[1, 720720]]]]
}
```

- `classes`, `affixes` and `roots` are the keys in use, each sorted and written once: the class signature id, and the authored morpheme key (the MSA GUID of a FieldWorks project, the `id` of a HermitCrab XML grammar). Everything else refers to them by position.
- `seqs` lists the affix sequences (each an array of positions in `affixes`, in word order), sorted.
- `classRows` is `[class, [[seq, count], ...]]` and `rootRows` is `[root, [[seq, count], ...]]`, each by position, with counts in split units above zero. `rootTotals` is `[root, count]`: the readings of each root.
- `inventoryDigest` is `sha256:` and the digest of the grammar's morpheme keys (with `root` or `affix`) and group keys, sorted. It binds the counts to the morphemes and classes they name, not to the whole grammar. `texts` is how many texts were counted.
- Two documents add only when their `inventoryDigest` matches (`MorphemeStats::add`); the union of keys is the result.
- A key the grammar does not have, a position past a key list, a zero count or a repeated row is refused.
- Output is compact JSON on one line, the same bytes at any `--threads` count. Its size grows with the distinct (root, affix sequence) pairs of the text, not with its length.

## Scoring

The counts become probabilities at load, with no stored probabilities. Every level is a Witten-Bell estimate `(n + u * parent) / (N + u)` of its parent: the class, then the root given its class, then the affix slot pattern given the class, then the exact sequence given class and pattern, and last the sequence given the root. Here `N` is the type count of the level, `n` the count of the item and `u` the number of distinct items seen. A word's score is `-ln` of the sum over its readings of the product of these, and a compound reading is weighted by `(1-q) q^(k-1)` for `k` roots with `q = (compoundReadings + 0.5) / (compoundReadings + singleReadings + 1)`.

## Command

`pangloss morpheme-stats <grammar> <text-file>...` accepts HC XML, a snapshot or a FieldWorks project, as `batch` does. `--out <path>` writes the document (stdout when absent), `--threads <n>` sets the parse threads, `--weighting uniform|em` and `--em-rounds <n>` choose how an ambiguous word's type divides (above), `--work-cap`, `--word-mem-cap-mib` and `--word-timeout-ms` bound each word as in `batch`. A word a bound stops is `incomplete`; `--word-timeout-ms` makes the counts depend on the machine, so leave it off when the counts must repeat. Exit codes and `--json` error codes are in [INTERFACES.md](INTERFACES.md). Stability: experimental.

Memory: each text is read line by line and never held whole; each distinct word of a text is held once, with its count, until all texts are read, and a text with more than 2,000,000 distinct words (a whole Bible has about 56,000) is refused with `bad_request` naming the limit, never cut short.

For live incremental counting of open editor documents inside `pangloss serve`, the C ABI and WASM, see Op `documentStats` in [serve-protocol.md](serve-protocol.md); when a live document's coverage is `complete`, its `stats` snapshot matches `pangloss morpheme-stats` byte for byte.
