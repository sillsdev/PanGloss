# cross-table-root-respelling

Restored from the oracle pin `aab4c598` (`conformance/edge-cases/cross-table-root-respelling` there) after the suite
`sillsdev/fieldworks-parser-conformance` retired it as not FieldWorks-producible; see
`conformance/docs/engine-only-fixture-retirement.md`. The suite's reason: 1: tables `tIn` and `tFin`.

It tested: a root entered on an inner stratum surfaces spelled by the final table's segment with the same feature bundle, with no phonological rule.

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
pending here (this remains true regardless of which PanGloss FST-backend capability this fixture
happens to validate; see conformance/docs/engine-only-fixture-retirement.md's own row for that
separate consequence). Core premise (cross-table respelling) requires two distinct
CharacterDefinitionTables (tIn/tFin) across strata; HCLoader builds exactly one table per grammar
and reuses it for every stratum (HCLoader.cs:204,227-233,374,2669-2742) -- same gap as edge-
cases/bistratal-overlapping-segment-representation.

Oracle: founding-oracle
