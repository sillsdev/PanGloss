# export-hc-xml: a snapshot as HermitCrab XML

`pangloss export-hc-xml <snapshot.json> [--out <file.xml>] [--json]` writes the XML (`HermitCrabInput.dtd`) that the C# `XmlLanguageLoader` reads for a pg-snapshot file. Use it to get the oracle input for a synthetic snapshot instead of writing the XML by hand, where it drifts from the snapshot.

The layout follows `HCLoader.cs`, the code FieldWorks uses to build a grammar from a project: one stratum named Morphology (stem entries, affix rules and templates, and the phonological rules), one named Clitics and one named Surface, plus the two default compounding rules unless the snapshot sets `noDefaultCompounding`. Morpheme ids in the XML are the snapshot's MSA guids, so parse signatures name the same morphemes in both engines.

## Options

| Option | Meaning |
|---|---|
| `--out <path>` | Write the XML to this new file. Without it the XML is the stdout data. An existing file is never replaced. |
| `--json` | Needs `--out`. Write one `pangloss-export-hc-xml` object to stdout (below). |

Stdout is data and stderr is the log. A refusal exits non-zero, writes no XML and prints one `refused: <code>: <message>` line per cause on stderr.

## `--json` result

```json
{"schema": "pangloss-export-hc-xml", "schemaVersion": 1, "status": "ok",
 "out": "kat.xml", "bytes": 9883, "sha256": "...", "refusals": []}
```

A refused export has `"status": "refused"` and `refusals`, a list of `{"code", "message"}`; it has no `out`, `bytes` or `sha256`.

## What it covers

Phonemes with one or more graphemes, boundary markers, natural classes of segments, rewrite rules with left and right contexts and segment, natural-class and boundary context items, stem entries with allomorphs and their environments, prefix and suffix affixes (inflectional and derivational), affix templates and slots, parts of speech, closed head features, exception ("morphological phonological rule") features, and the parser settings HC XML has a place for.

## What it refuses

HC XML cannot say these, so the command refuses instead of writing a file that parses differently from the snapshot. Each refusal has a stable `code`:

- Provisional segments: a form spelled with a letter no phoneme or boundary marker owns (`form_not_segmentable`, naming the letter), or a phoneme or boundary without a grapheme (`phoneme_without_grapheme`, `boundary_without_grapheme`). PanGloss reads such letters as provisional segments; HC cannot.
- Parser settings with no XML form (`parser_parameter_unsupported`): `acceptUnspecifiedGraphemes`, `deletionReapplications`, `maxRoots`, `makePartialsFinal`, extra strata, and the compounding and affix application limits.
- Grammar objects the exporter does not write: compounding rules, ad hoc prohibitions, inflection types and classes, MSA equality gates, metathesis, feature constraints, entry references, stem names, reduplication and affix processes, morphosyntactic environments, complex features, pattern forms and several malformed references (`..._unsupported`, `..._unknown`, `..._without_...`).

The exporter reloads its own output through the PanGloss XML loader before it returns, so a file it writes always loads.

## Round-trip evidence

`docs/divergences/evidence/565-export-hc-xml/` holds two fully defined variants of the 071 kat snapshot, their exported XML, and self-check fixtures that the pinned C# `hc-conformance` driver replays (`regenerate.sh`). The Rust test `rust/crates/pg-cli/tests/export_hc_xml.rs` checks the golden XML and that PanGloss parses the export like the snapshot.
