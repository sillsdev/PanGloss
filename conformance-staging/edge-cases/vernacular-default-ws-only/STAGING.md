# vernacular-default-ws-only

Synthetic. Pins that an allomorph with no form in the project's default vernacular writing system is dropped, as HCLoader drops it, rather than loaded from another writing system's form (sillsdev/PanGloss#594; Motif #399 is the real-world case: phonemic default plus a script writing system).

## What it pins

`rust/crates/pg-parse/tests/data/vernacular-default-ws-only/project.fwdata` has two vernacular writing systems (`fx` default, `fs`). Stem `ba` and suffix `-ta` have an `fx` form (controls); stem `da` and suffix `-da` have an `fs` form only. `grammar.xml` and `words.yaml` are what HCLoader emits for it and the oracle replay of that: `IsValidLexEntryForm` and `IsValidRuleForm` (HCLoader.cs:549-598) read `Form.VernacularDefaultWritingSystem.Text` and skip an entry whose text is empty. `pg-parse/tests/adhoc_fieldworks_witnesses.rs` imports the project and checks PanGloss agrees with `words.yaml`: `ba` and `bata` parse, `da` and `bada` do not. The project also has a phoneme whose only representation is an `fs` `t`; HCLoader reports it invalid and leaves it out (HCLoader.cs:2729-2737), and `pg-parse/tests/adhoc_fieldworks_witnesses.rs` checks PanGloss rejects it too (parse results cannot show this: substrate completion re-adds undeclared graphemes). Before the fix `best_ws` fell back to the `fs` form, so `da` and `bada` parsed.

## Oracle and limits

Oracle: C# hc.dll (founding oracle) at Machine `ba6dfa106feaee1b6f6dd1529a0644053d9dd145`, hc-conformance self-check on the hand-filtered `grammar.xml` (the grammar HCLoader would emit, written by hand); it passes, so it witnesses the expected parses, not the writing-system rule, which rests on the HCLoader source cites.

Graduation: the staged `words.yaml` states `fieldworks_producible: true` as this repo's gate requires; the suite dropped that key, so the PR omits it. The PR carries `grammar.xml` and `words.yaml` only; the suite requires a LibLCM-authored witness for a `fieldworks/` directory and this project is hand-written. `words.yaml` rows are hc.dll's output on `grammar.xml` at the Machine pin (hc-conformance self-check). HC-XML carries no writing systems, so the C# replay cannot see the project. The project is hand-written, not LibLCM-authored, and C# FieldWorks has not loaded it; that the HCLoader output omits `da` and `-da` rests on the HCLoader source cited above.

upstream: https://github.com/sillsdev/fieldworks-parser-conformance/pull/96
