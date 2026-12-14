# Spelling marks: `pangloss-spelling-marks/v1`

The words a person decided are correct or incorrect, as a file a host hands to `serve` or the C ABI. `check` and `suggest` apply them after the language's spelling source has spoken, so a marked word is decided by the mark alone. Marks are no part of `grammarId` or `configHash`.

## The document

```json
{
  "format": "pangloss-spelling-marks/v1",
  "language": "swh",
  "provenance": {"kind": "fieldworks", "projectGuid": "0bd1c2f4-..."},
  "correct": ["..."],
  "incorrect": ["..."]
}
```

- `format` is exact. An unknown version, an unknown member or a document that lists a form in both lists is refused, naming it. There is no reader for any other version.
- `language` is required: the tag the marks bind to, compared whole and ASCII case-insensitively, as a dictionary pack's is.
- `correct` and `incorrect` are NFD, sorted and without duplicates when PanGloss writes them. A reader normalizes to NFD, so a composed and a decomposed spelling are one form. Keys are not case-folded: `check` asks the written form, then the lowercase form when `casePolicy` is `written-then-lower`.
- `provenance` is optional, informational and never read for behaviour. `projectGuid` is the FieldWorks `LangProject` guid, never the project name, which may be private.
- Undecided wordforms (`SpellingStatus` 0) are not listed. A form FieldWorks marks both ways is listed as incorrect and the export warns (`fwdata.conflicting-spelling-marks`).

The file is a pure function of the marks: the same project gives the same bytes, so a checked-in export can be compared byte for byte. Identity is `sourceSha256`, the SHA-256 of the document's canonical bytes (compact JSON of the normalized document), so one document has one hash whether it came from a file, the C ABI or a project. `provenance` is part of the document, so a changed `projectGuid` with identical marks is a new `sourceSha256` and a new cache key; that over-invalidates and is harmless.

## Getting one

`pangloss export-spelling-marks <project.fwdata|project.fwbackup> --out <file> [--language <tag>]` writes the document to a new file (an existing file is never replaced) and says what it wrote on stderr. The default language is the project's default vernacular writing system.

## Using one

- `pangloss serve --spelling-marks <language>=<path>` (repeatable). On a `.fwdata` or `.fwbackup`, `serve` also derives the same document in process from the project's own marks, so a host that points `serve` at a project needs nothing else.
- The C ABI takes them at open: `hc_service_open(grammar, sources_json, len, &service, &ready, &err)`, where `sources_json` is `{"spellingMarks":[<document>, ...]}`. The marks belong to the service, so services on one grammar may hold different marks.

Marks bind to the language's one spelling source, a grammar or a dictionary (ADR 0020). A document for a language no source holds, or two documents for one language, is refused (`bad_request`, with the `language` member); nothing loads partially.

## What the host sees

`ready.capabilities` gains `spellingMarks`, and `ready.spellingMarks` lists each document: `{language, sourceSha256, correct, incorrect, projectGuid?}`. Both are absent when the service holds none, so a client that feature-detects reads absent as no marks.

A host that caches final `check` answers keys on `(grammarId, configHash)` plus the sorted set of `ready.spellingMarks[].sourceSha256`: new marks on the same grammar change what `check` answers and nothing else. PanGloss's own verdict cache needs nothing, because marks are applied after it and never enter it.

A result decided by a mark carries `source: "fieldworks"`, whatever produced the document: the marks document is FieldWorks spelling status in a portable form, and a hand-written one is treated the same way (a host that shows where a verdict came from shows FieldWorks). `suggest` follows the same marks for a grammar and for a dictionary: an approved word answers `accepted` with no suggestions, a rejected word gets suggestions even when its source accepts it, and a rejected word is never offered as a suggestion.

On `serve --project <project>.fwdata`, the document derived from the project is not asked for: if no spelling source holds its language, or a `--spelling-marks` document for the same language replaces it, `serve` drops it with a stderr warning and still starts. An explicit `--spelling-marks` for the project's own language replaces the derived document, and `ready.spellingMarks` then lists only the explicit document's `sourceSha256`. An explicit `--spelling-marks` document for a language no source holds stops `serve` with a `bad_request` naming the language.
