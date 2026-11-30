# export-hc-xml round trip (#565)

`kat.json` is the 071 kat snapshot plus phonemes `r`, `n`, `s` (HC XML cannot carry the provisional segments the raw snapshot relies on); `kat-278.json` also applies the `generate_batch_target.rs` edits (second `ranna` MSA, `mergeMsas=false`, the `k` derivational suffix). `make-snapshots.py` writes both from the 071 snapshot.

`regenerate.sh` exports each to `fixtures/edge-cases/export-hc-xml-<name>/grammar.xml`, writes a `words.yaml` whose signatures are PanGloss's parse of that XML, and replays both with the pinned C# `hc-conformance` self-check (machine pin 1ddef2bd). Result: 2 fixtures passed, 32 words, every signature and traced rule equal to C#.

## Hand-written XML against the export (C# `hc.dll`, same words)

| Hand file | Words | Result |
|---|---|---|
| `278-generate-batch/grammar.xml` | 23 over the verb, voicing and `-s`/`k` shapes | Same parse sets, morphs and parse counts (`rannas` twice, one per stem MSA). The one difference is `kad`: the hand file has no `kat` noun entry, which the export of the snapshot includes. |
| `071/kat-grammar.xml` | 12 | Same on every word the hand file can segment (`kad` parses, the rest fail). It lacks `r`, `n`, `s`, so `rannas` and `katas` are "invalid segment"; the export of the raw 071 snapshot is refused for the same reason (`form_not_segmentable`). |

No hand file gave a different parse for a word both could read. The phonological rule sits on the Clitics stratum in both (a snapshot with `notOnClitics` puts it on Morphology).
