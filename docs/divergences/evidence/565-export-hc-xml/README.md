# export-hc-xml: the test grammars are now exports (#565)

`071/kat-grammar.xml` and `278-generate-batch/grammar.xml` used to be hand-written. They are now `pangloss export-hc-xml` output for `071/kat-snapshot.json` and `278-generate-batch/snapshot.json`, the exact snapshots the Rust tests load. `generate_batch_target.rs` reads the committed 278 snapshot instead of editing the 071 one in code, so there is one copy. `rust/crates/pg-cli/tests/export_hc_xml.rs` fails if a grammar.xml differs from the export, and checks that PanGloss parses each export with the snapshot's own morphemes and surfaces. `regenerate.sh` redoes the exports and the C# `GenerateWords` rows.

The 071 snapshot gained phonemes `r`, `n`, `s` (guids ...a0 to ...a2), which HC XML needs because it cannot carry provisional segments; the hand 278 file already had them.

## Oracle rows, old hand XML against the export (C# `hc.dll`, machine pin 1ddef2bd)

| Grammar | Word | Hand XML | Export |
|---|---|---|---|
| 071 | `rannas` | invalid segment at position 1 | parses: `ranna s` |
| 071 | `ranna`, `rannat`, `rannad`, `rannak`, `rannask`, `rannaks`, `rannakk`, `rannaksk`, `rannassk`, `rannaskk`, `rannaas`, `rannatas`, `rannadas` | invalid segment | no valid parses |
| 071 | `kats`, `kads`, `kadas`, `katas` | invalid segment | no valid parses |
| 278 | `kad` | no valid parses (no `kat` noun entry) | parses: `kad` |

30 words per grammar, every other word identical. C# `GenerateWords` on the exported 278 grammar (10 rows of `hc-generate.tsv`, both ranna MSAs, five derivation orders) is byte-identical to the committed rows, so the generate expectations in `generate_batch_target.rs` stand.

Structural differences of the hand files that no word exposed: no Noun part of speech, no `kat` entry, no `Latinate` rule feature, no default compounding rules and no null or dot boundaries in the hand 278 file; the `-s` Number=plural was an output feature in the hand file and is a required feature in the export, which follows the PanGloss compiler's port of `HCLoader` (verify against FieldWorks if a verb with Number=sg ever matters); the `afterVowel` environment moved from `RequiredEnvironments` into the rule input. 

`071/kat-csharp-*.tsv` and the other 071 receipts are history from a FieldWorks-built grammar on older Machine revisions and are left as they were.

C# agreement is checked here, by hand, with `regenerate.sh` and the pinned driver; CI replays the committed `hc-generate.tsv` rows against the generate code and the golden XML against the exporter. The exports are not staged under `conformance-staging/` because staged fixtures need an upstream PR or a not-producible row.
