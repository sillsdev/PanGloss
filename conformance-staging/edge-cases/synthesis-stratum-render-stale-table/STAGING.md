# synthesis-stratum-render-stale-table

Restored from the oracle pin `aab4c598` (`conformance/edge-cases/synthesis-stratum-render-stale-table` there) after the suite
`sillsdev/fieldworks-parser-conformance` retired it as not FieldWorks-producible; see
`conformance/docs/engine-only-fixture-retirement.md`. The suite's reason: 1: tables `tRoot` and `tFace`.

It tested: the parse signature is spelled with a stratum's table that synthesis carried forward.

PanGloss still pins this behavior in its own tests and keeps the engine behavior, so the fixture
stays here as a `local_regression`: it is not proposed upstream and must not graduate. The grammar
and `words.yaml` are the oracle pin's bytes, unchanged.

## Why FieldWorks cannot produce this

KEEP-ENGINE-ONLY until the FieldWorks side gains a projection for it -- a loader/tooling gap, NOT a
data-model limit. LibLCM CAN represent this: PhPhonData.PhonemeSetsOS is an unbounded owning
sequence whose own model comment says it is a collection "to allow for phonological descriptions at
multiple levels (strata)", and each IMoStratum carries a settable PhonemesRA reference to its own
PhPhonemeSet. What is missing is any producer and any consumer: HCLoader reads PhonemeSetsOS[0] and
reuses that one table for every stratum, never touching StrataOS/PhonemesRA, and the shipped
FieldWorks UI hardcodes index 0 and self-repairs to exactly one (Src/xWorks/RecordList.cs). So no
FieldWorks project TODAY produces this fixture's core premise -- there is no future conversion
pending here. Core premise requires two distinct CharacterDefinitionTables (tRoot/tFace) across
strata; same HCLoader single-table gap (HCLoader.cs:204,227-233,374,2669-2742) as edge-
cases/bistratal-overlapping-segment-representation.

Oracle: founding-oracle
