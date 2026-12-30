# Word lists: `pangloss-word-lists/v2`

The words a person accepted as correct and the words they asked not to be flagged, one document per language. A host stores the file; PanGloss defines what it means. This page covers the document and the FieldWorks import. The serve op that loads it into a session, and how `check` and `suggest` use it, are in [serve-protocol.md](serve-protocol.md), "Op `wordLists`" (PanGloss #1328).

## The document

A TOML file, written and edited by a person.

```toml
format = "pangloss-word-lists/v2"
language = "swh"

# words accepted as correct
accepted = [
  "kitabu",
]
# not words of the language; don't flag them
ignored = ["Yerusalemu"]

# optional: accepted by check, never offered as suggestions
accept_without_suggest = ["rareform"]

# optional: Tier-0 misspelled -> intended overrides
[overrides]
"teh" = "the"
```

- `format` is read first, so a document of another version is refused naming the version found and the one expected. A UTF-8 byte order mark at the start of the text is ignored.
- `format` is exact. Text that is not TOML, an unknown version, an unknown key or table (named in the refusal), a missing required key, or a word in more than one of `accepted`, `ignored`, and `accept_without_suggest` is refused, naming it. There is no reader for any other version: v1 was JSON and is not read.
- `language` is required, and holds no leading or trailing white space: the tag the lists bind to, compared whole and ASCII case-insensitively, as a dictionary pack's is.
- `accepted`: words the person says are correct. `ignored`: words the person asked not to be flagged, with no claim that they are words of the language (a name, a foreign word). `accept_without_suggest` (optional, defaults to `[]`): words accepted by `check` (`status: "accepted"`, `source: "wordlist"`) but never offered by `suggest`. The three lists are pairwise disjoint. `accepted` and `ignored` are required; an empty list is `[]`.
- `[overrides]` (optional table): maps single-word `misspelled` keys to single-word `intended` corrections checked at Tier-0 in `suggest` (after `never_offered` / `accept_without_suggest` suppression and `check`/vouched target validation). Conflicting NFD-equivalent keys are refused.
- An entry is one word: not empty and holding no whitespace. Anything else is refused, naming the entry.
- Comments (`#` to the end of the line), blank lines and any array layout are allowed and have no meaning: a reader drops them, and they never change the hash. A tool that rewrites the file (the import writes a new one) writes the canonical text below and keeps none.
- A reader normalizes every entry to NFD, sorts and removes duplicates, so a writer need not: a composed and a decomposed spelling are one word, and the order of entries never matters. Entries are not case-folded; `kitabu` and `Kitabu` are two entries.
- **Canonical form.** The canonical text of a document is its normalized lists written as: `format = "..."` line, `language = "..."` line, then `accepted` and `ignored` in that order, each either `name = []` when empty or `name = [` followed by one word per line (two spaces, a double-quoted basic string, a comma) and `]`, then optional `accept_without_suggest = [...]` when non-empty, then optional blank line and `[overrides]` with quoted `"misspelled" = "intended"` lines sorted by key when non-empty, with every line ending in `\n`, no comments and no extra blank lines. Strings escape `"`, `\` and control characters (`\uXXXX`) and nothing else.
- Identity is `sourceSha256`, the SHA-256 of the canonical text's UTF-8 bytes, so one document has one hash however it was written.
- The file written by `import-fieldworks-words` is the canonical text, a pure function of its words, so a diff shows only the words that changed.

There is one reader function (`WordListsDocument::from_text`), so a host's path, an inline document and an import all read the same rules.

## Importing a FieldWorks added-word dictionary

FieldWorks keeps the words a person adds in a Hunspell `.dic` file, one per writing system.

```
pangloss import-fieldworks-words --language <tag> (--dic <file> | --dir <folder>) --out <file> [--force] [--json]
```

It writes a new document with the words as `accepted` and an empty `ignored`. A host merges it into its own file. An existing `--out` is refused unless `--force` is passed (which overwrites it in place). With neither `--dic` nor `--dir`, Windows reads `%APPDATA%\hunspell`; elsewhere one of them is required because FieldWorks has no fixed place there.

Reading the `.dic` (the rules vern applied, unchanged):

- A leading byte order mark is dropped. Lines split on `\n` or `\r\n`, and each is trimmed.
- Blank lines and lines starting `#` are skipped. Line 0 is skipped when it is only digits (the entry count).
- A word is the leading run of characters that are not `/`, white space or `\`, where `\x` stands for `x`. The first unescaped `/` starts the flags and white space starts the morphological fields; both are dropped. A line with no such run (for example `/abc`) is skipped.
- The placeholder `XXPatternWordDoNotDeleteXX` is skipped. Where the rules above say white space (trimming, ending a word) it is JavaScript's `\s`: Unicode white space plus U+FEFF, but not U+0085.
- Words are NFD and deduplicated.
- An entry that still holds white space after escapes (`a\ b`), U+0085 included, is left out, because a word-lists entry holds no white space. vern kept such an entry, which no word can match. Each is listed in the `--json` result with its 1-based line (`skipped: [{line, entry, reason}]`) and echoed on stderr.

Finding the file in a folder (`--dir`): the file stem has `_` turned into `-` (`fil_Latn_PH` is `fil-Latn-PH`); the file whose tag equals `--language` wins, else the tag falls back to shorter forms (`fil-Latn-PH`, `fil-Latn`, `fil`), ASCII case-insensitively. A tag that starts `qaa` to `qtz`, `x`, `mis`, `mul` or `und` names no language by that part, so it is never shortened past the name after `x` (`qaa-x-abc` does not take `qaa.dic`), and without such a name it is not shortened. Only `.dic` files count. If two files share a tag, the later name in sorted order wins.

Errors (exit 1, `--json` prints a `pangloss.error`): `dictionary_not_found` (no file for the language), `dictionary_unreadable` (cannot be read), `dictionary_malformed` (not UTF-8, empty, holds a NUL byte, or has no count line, placeholder or word), `output_unwritable` (including an existing `--out` without `--force`), `bad_request`. A malformed file is never an empty list. Without `--force`, a rerun with an existing `--out` fails, even when the bytes would be identical; a write that fails part-way removes the file it created. `usage` (exit 2) covers a missing `--language` or `--out`, and `--dic` with `--dir`.
