# bistratal-overlapping-segment-representation

Restored from the oracle pin `aab4c598` (`conformance/edge-cases/bistratal-overlapping-segment-representation` there) after the suite
`sillsdev/fieldworks-parser-conformance` retired it as not FieldWorks-producible; see
`conformance/docs/engine-only-fixture-retirement.md`. The suite's reason: 1: two character tables, one per stratum.

It tested: whether a segment spelled differently on two strata is accepted or refused when each stratum has its own lexicon (the refusal side of shared representation).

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
FieldWorks project TODAY produces this fixture's core premise, below -- there is no future
conversion pending here. (Separately from this producibility verdict: see this fixture's own header
for its own oracle-verification status.) Core premise is two strata assigned two DISTINCT
CharacterDefinitionTables (t1/t2); HCLoader builds exactly one CharacterDefinitionTable per grammar
(LoadCharacterDefinitionTable, HCLoader.cs:2669-2742, invoked once at :204) and assigns that SAME
table to every Stratum it constructs (HCLoader.cs:227,230,233,374) -- two genuinely different tables
in one grammar cannot arise from a FieldWorks project. Originally authored/verified only against
pg_parse::Morpher (HC-Rust); now RE-VERIFIED against the C# founding oracle with no divergence found
-- see this fixture's own header note for the re-verification record.

Oracle: founding-oracle machine-commit=aab4c59819adb7b366915e09df2fb28c62b8c03a (bytes of the oracle pin's own fixture)
