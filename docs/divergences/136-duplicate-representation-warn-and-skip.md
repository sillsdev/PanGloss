# 136: A duplicate phoneme or boundary representation in a FieldWorks project is skipped with a warning; hc.dll throws

Kind: behavioural (loader only).
Status: temporary: remove when Machine `CharacterDefinitionTable.Add` skips a later duplicate (first definition wins, skipped whole, warning recorded) and the oracle build includes it. Owner decision 2026-12-01: a duplicate representation is a grammar mistake, not a reason to refuse to parse. Issue: sillsdev/PanGloss#640. The intended direction is upstream adopting warn-and-skip; `sillsdev/machine#665` is merged on `sillsdev/machine` `master` and awaits `fpc` `reference.commit` / PanGloss oracle pin refresh (`sillsdev/fieldworks-parser-conformance#224`).

## What differs

When two phonemes or boundary markers claim the same NFD-normalized representation:

| Engine | Behaviour |
|---|---|
| C# `hc.dll` (machine) | `CharacterDefinitionTable.Add` throws `ArgumentException` ("The table already contains a character definition with one of the specified representations", `CharacterDefinitionTable.cs:60-66`), so `HCLoader` fails and FLEx cannot load the project. |
| PanGloss, `.fwdata` and snapshot import | Loads. The earlier definition wins; the later one is skipped **whole** (a later definition with several spellings contributes none of them, even the ones that do not collide). The skip is recorded as `grammar.phoneme.nfd-collision` or `grammar.boundary.nfd-collision` (`IssueClass::AmbiguousSource`), and the compiled table is identical to one built without the duplicate. |

A boundary marker colliding with an earlier phoneme, or the reverse, is the same case. The synthetic `__null__` and `__dot__` boundaries are appended after authored definitions and are skipped the same way.

## The standard morpheme boundary

LibLCM's standard morpheme boundary (`kguidPhRuleMorphBdry`, `3bde17ce-e39a-4bae-8a5c-a8d96fd4cb56`) keeps its spelling against any phoneme or custom boundary marker, in either order: the custom definition is the one skipped. Everything else is first-wins. HCLoader's built-in null marker (`^0`, `*0`, `&0`, `∅`) and syllable boundary (`.`) are loaded first, so they likewise keep those spellings against any phoneme or custom marker, in either order. The HC XML path carries no such identity, so there the first definition in document order wins.

## A reference to a skipped definition

Owner decision 2026-12-01, never refuse: a loss caused by a duplicate never refuses the load, on either path, and never resolves to the definition that kept the spelling. A segment natural class that contains a skipped phoneme is dropped **whole**, with one `grammar.natclass.segments-member-unresolved` warning for the class; it does not keep its other members. This is HCLoader's own rule: `TryLoadNaturalClass` (`HCLoader.cs:2851-2862`) returns false when a member has no `m_charDefs` entry, and `LoadCharacterDefinitionTable` (`:2786-2790`) then never adds the class to the table. A class dropped because a member has no representation at all is dropped the same way. A phonological-rule pattern node naming a skipped definition or a dropped class is omitted with one `grammar.rule.node-dropped` warning per node and the rule keeps its other nodes (a node naming a phoneme with no representation is dropped the same way); this is what HCLoader does (`LoadPatternNode` returns false at `HCLoader.cs:2367-2437`, and `LoadRewriteRule` `:2074-2145` skip the node and keep the rule; a metathesis rule that loses a switch node is dropped whole, as machine#665 does). An allomorph environment naming one is discarded whole and the allomorph gets a blank environment in its place (`IsValidEnvironment` `:1255-1320`, `GetValidEnvironments` `:1234-1246`), and an affix-process allomorph whose input or output names one is dropped and logged (`:1397-1465`, caught at `:1153`); the HC XML path does the same, one warning each. A rule that is itself dropped (a metathesis rule that loses a switch node) is warned about once, not once more per node. A rewrite iteration whose member is dropped is dropped too (`:2380-2396`). The exemption is keyed on the skip itself; a rule lost for any other reason still refuses the load. FieldWorks #1273 likewise leaves a skipped marker out of `m_charDefs`.

## HC XML path

`CharDefTable::from_raw` (the loader for hand-authored HermitCrab XML and for the fpc suite) behaves the same way: the later definition is skipped whole and listed in `CharDefTable::skipped_duplicates()`. It no longer returns an error, and the `DuplicateRepresentation` error variants are gone. The record lives on the table; `pg_grammar::char_def_skip_warnings` turns it into the same `grammar.phoneme.nfd-collision` / `grammar.boundary.nfd-collision` warnings, which the CLI prints on an XML load, together with the dropped classes and rules (`skipped_class_members`, `skipped_prules`). Grammar health rates both codes a warning.

## Rust site

`pg-grammar/src/compile/chardef.rs::build_raw` (the `seen_nfd` check before a definition is admitted) for the FieldWorks path; `pg-grammar-model/src/chardef.rs::from_raw` for the HC XML path.

## C# site

machine `CharacterDefinitionTable.cs:60-66` (`Add`).

## Verification

`pg-grammar/src/compile/tests.rs::duplicate_phoneme_and_boundary_representations_load_with_a_warning_and_the_first_wins` pins: load succeeds, one warning and one issue per duplicate, first definition keeps its spelling, the later definition's extra spellings are not registered, and the table has the same size and owners as the table without the duplicates. `phoneme_collision_warning_names_the_other_phoneme` pins the warning text.

`pg-grammar/src/load/tests.rs::hc_xml_duplicate_representation_skips_the_later_definition_whole` and `pg-grammar-model/src/chardef/tests.rs::duplicate_representation_across_defs_skips_the_later_one_whole` pin the XML path.

The fieldworks-parser-conformance branch `dup-representation-warn` holds `edge-cases/duplicate-representation-first-wins`, written for the fixed reference; it cannot land until the reference contains the Machine change. Until the reference contains the upstream fix, bumping the conformance pin past that branch needs an exception entry for the case in the same bump (the reference throws).
