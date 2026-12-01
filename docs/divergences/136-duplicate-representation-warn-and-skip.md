# 136: A duplicate phoneme or boundary representation in a FieldWorks project is skipped with a warning; hc.dll throws

Kind: behavioural (loader only).
Status: temporary: remove when Machine `CharacterDefinitionTable.Add` skips a later duplicate (first definition wins, skipped whole, warning recorded) and the oracle build includes it. Owner decision 2026-12-01: a duplicate representation is a grammar mistake, not a reason to refuse to parse. Issue: sillsdev/PanGloss#640. The intended direction is upstream adopting warn-and-skip; the Machine change is with the conformance lead.

## What differs

When two phonemes or boundary markers claim the same NFD-normalized representation:

| Engine | Behaviour |
|---|---|
| C# `hc.dll` (machine) | `CharacterDefinitionTable.Add` throws `ArgumentException` ("The table already contains a character definition with one of the specified representations", `CharacterDefinitionTable.cs:60-66`), so `HCLoader` fails and FLEx cannot load the project. |
| PanGloss, `.fwdata` and snapshot import | Loads. The earlier definition wins; the later one is skipped **whole** (a later definition with several spellings contributes none of them, even the ones that do not collide). The skip is recorded as `grammar.phoneme.nfd-collision` or `grammar.boundary.nfd-collision` (`IssueClass::AmbiguousSource`), and the compiled table is identical to one built without the duplicate. |

A boundary marker colliding with an earlier phoneme, or the reverse, is the same case. The synthetic `__null__` and `__dot__` boundaries are appended after authored definitions and are skipped the same way.

## Gap: the HC XML path still refuses

Only the FieldWorks/snapshot compile path skips. A hand-authored HermitCrab XML grammar with a repeated spelling reaches `CharDefTable::from_raw`, which returns `DuplicateRepresentation` (pinned by `pg-grammar-model/src/chardef/tests.rs`), matching hc.dll today. Once Machine adopts warn-and-skip the XML path should skip too; it is not changed here.

## Rust site

`pg-grammar/src/compile/chardef.rs::build_raw` (the `seen_nfd` check before a definition is admitted).

## C# site

machine `CharacterDefinitionTable.cs:60-66` (`Add`).

## Verification

`pg-grammar/src/compile/tests.rs::duplicate_phoneme_and_boundary_representations_load_with_a_warning_and_the_first_wins` pins: load succeeds, one warning and one issue per duplicate, first definition keeps its spelling, the later definition's extra spellings are not registered, and the table has the same size and owners as the table without the duplicates. `phoneme_collision_warning_names_the_other_phoneme` pins the warning text.

The fieldworks-parser-conformance branch `dup-representation-warn` holds `edge-cases/duplicate-representation-first-wins`, written for the fixed reference; it cannot land until the reference contains the Machine change, and PanGloss would fail it through the XML path until the gap above is closed. No `known-conformance-divergences` entry is added because the case is not in the pinned suite.
