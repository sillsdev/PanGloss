# export-hc-xml: a snapshot as HermitCrab XML

`pangloss export-hc-xml <snapshot.json> [--out <file.xml>] [--json]` writes the XML (`HermitCrabInput.dtd`) that the C# `XmlLanguageLoader` reads for a pg-snapshot file. Use it to get the oracle input for a synthetic snapshot instead of writing the XML by hand, where it drifts from the snapshot.

The layout follows `HCLoader.cs`, the code FieldWorks uses to build a grammar from a project: one stratum named Morphology (stem entries, affix rules and templates), one named Clitics (clitic and particle entries and rules) and one named Surface; the phonological rules run on Clitics, or on Morphology when the snapshot sets `notOnClitics`, plus the two default compounding rules unless the snapshot sets `noDefaultCompounding`. Morpheme ids in the XML are the snapshot's MSA guids (the representative one where MSAs merge), so parse signatures name the same morphemes in both engines.

## Options

| Option | Meaning |
|---|---|
| `--out <path>` | Write the XML to this new file. Without it the XML is the stdout data. An existing file is never replaced. |
| `--json` | Needs `--out`. Write one `pangloss.export-hc-xml` object to stdout (below). |

Stdout is data and stderr is the log. A refusal exits non-zero, writes no XML and prints one `refused: <code>: <message>` line per cause on stderr.

## `--json` result

```json
{"schema": "pangloss.export-hc-xml", "schemaVersion": 1, "status": "ok",
 "out": "kat.xml", "bytes": 9883, "sha256": "...", "refusals": []}
```

A refused export under `--json` prints one `pangloss.error` document instead ([error.md](error.md)): `code` is `bad_request` and `detail` holds `refusals`, a list of `{"code", "message"}`, and `refusalCount`.

## What it covers

- Phonemes with one or more graphemes, boundary markers and natural classes of segments.
- Rewrite rules with left and right contexts and segment, natural-class and boundary context items, and metathesis rules.
- Stem entries with allomorphs and their environments, variant entries (irregular inflection types included), and clitics (proclitics, enclitics, particles).
- Prefix, suffix and circumfix affixes (inflectional and derivational), affix templates and slots. A required slot that an irregular inflection type fills gets a null affix rule, as in `HCLoader`.
- Allomorph and morpheme ad hoc prohibitions, as co-occurrence rules. Disabled ones are skipped.
- Parts of speech, closed head features, exception ("morphological phonological rule") features, and the parser settings HC XML has a place for.

## What it refuses

The command refuses instead of writing a file that parses differently from the snapshot, either because HC XML cannot say it or because the exporter does not write it yet. Each refusal has a stable `code`:

- Provisional segments: a form spelled with a letter no phoneme or boundary marker owns (`form_not_segmentable`, naming the letter), or a phoneme or boundary without a grapheme (`phoneme_without_grapheme`, `boundary_without_grapheme`). PanGloss reads such letters as provisional segments; HC cannot.
- Parser settings with no XML form (`parser_parameter_unsupported`), listed below.
- Grammar objects the exporter does not write: compounding rules, phonological feature constraints (alpha variables), inflection classes, stem names, reduplication and affix processes, morphosyntactic environments, complex features, pattern forms, other morph types such as infixes, unclassified affixes and stems without a part of speech.
- Cases of covered objects: an ad hoc prohibition naming an item the export did not write (`adhoc_prohibitions_unsupported`), a metathesis context that builds several pattern nodes or a switch index that names no element (`metathesis_unsupported`), and malformed references (`..._unknown`, `..._without_...`).

The exporter reloads its own output through the PanGloss XML loader before it returns, so a file it writes always loads. Entry, rule and allomorph ids carry the MSA guid, with a number added on repeats, so every id is unique.

## Settings and fields, one by one

| Snapshot field | Export |
|---|---|
| `notOnClitics`, `noDefaultCompounding` | written (stratum choice, default compounding rules) |
| `mergeMsas` | written as the compiler reads it: on, the MSAs FieldWorks merges are written once; off, one per MSA. Refused (`msa_merge_unsupported`) when on, the snapshot has no MSA equality and an entry has two MSAs of one class |
| `mergeAnalyses=false`, `guessRoots=false` | refused (`parser_parameter_unsupported`): C# `MergeEquivalentAnalyses` and the `guessRoot` argument are host settings with no XML element |
| `acceptUnspecifiedGraphemes`, `deletionReapplications`, `maxRoots`, `makePartialsFinal`, `strata`, compound and affix max applications | refused (`parser_parameter_unsupported`) |
| `activeParser`, `xample.*`, `phonemeSet`, `inflectableFeatures`, sense definitions, `exemplarCharacters`, `basicIpaSymbol` | not read: HC parsing ignores them |
| other writing systems | only the first vernacular and analysis writing system is read, as in the compiler |
| abstract allomorphs and entries with an empty form | skipped, as `HCLoader` skips them |
| complex-form entry references | not written: only variant references add entries or rules |
| every other object listed under "What it refuses" | refused with its own code |

## Evidence

The committed `docs/divergences/evidence/071/kat-grammar.xml` and `278-generate-batch/grammar.xml` are exports of the snapshots the Rust tests use; see `docs/divergences/evidence/565-export-hc-xml/README.md` for the old-versus-new C# rows. `rust/crates/pg-cli/tests/export_hc_xml.rs` keeps them equal to the exporter's output and checks that PanGloss parses each export with the snapshot's morphemes and surfaces.
