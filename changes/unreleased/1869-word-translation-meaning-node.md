---
kind: feat
issues: [1869, 1879]
---
Word translation Slice 4 replaces the flat slot-based phrase builder with a recursive, gloss-independent `MeaningNode` IR and a single three-tier English realizer, and adds opt-in proper-name support.

- `pg-translate` builds scoped `MeaningNode` trees inside-out from compiled `SemOp`s and `MoDerivAffMsa` `From/ToPOS` transitions (`node_builder`), supporting stacked nominals/cases, copula-on-noun/adjective, paired circumfixes without `AffixOrder` doubt, modals, evidentials, symmetrical voice, single-affix derivations, and valence plus one category-changing derivation (`MAX_DERIV_DEPTH = 1`).
- `realize::realize_node` is now the single English realizer for both the `MeaningNode` path and legacy/runtime-gloss `Meaning` paths (`english::phrase` delegates via `meaning_to_node`). Unmapped inflectional pieces in `Source::Literal` emit bracketed markers instead of silently dropping.
- `IrReading` adds optional gloss-independent `meaningNode`, `realizationTier`, `concordAbsorbed`, and `buildConflicts` fields on native/CLI `--translate=ir` builds (`pg-wasm` stays free of `MeaningNode` tables and IR output).
- `parse` adds optional `name: true` (CLI `--name`), returning an unparsed word's surface form unchanged with `source: "name"` (`#1879`). Parsed proper nouns preserve capitalization, absorb definiteness, and avoid plural spelling rules.
