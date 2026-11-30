# loader-isactive-breadth

Restored from the oracle pin `aab4c598` (`conformance/edge-cases/loader-isactive-breadth` there) after the suite
`sillsdev/fieldworks-parser-conformance` retired it as not FieldWorks-producible; see
`conformance/docs/engine-only-fixture-retirement.md`. The suite's reason: 1, 7, 8: three character tables, `isActive="no"` on more than a dozen kinds, `family` twice.

It tested: an inactive decoy beside the live declaration for each collection the XML loader filters.

PanGloss still pins this behavior in its own tests and keeps the engine behavior, so the fixture
stays here as a `local_regression`: it is not proposed upstream and must not graduate. The grammar
and `words.yaml` are the oracle pin's bytes, unchanged.

## Why FieldWorks cannot produce this

PERMANENTLY KEEP-ENGINE-ONLY, not a temporary or deferred verdict: this fixture's whole point is a
census of isActive tolerance across many collection kinds together, and most of those kinds have no
"present but inactive" state a FieldWorks project can ever produce -- there is no future conversion
pending here, and narrowing it to only the producible kinds would both gut the census and duplicate
fixtures that already cover those kinds individually. Probes isActive="no" on 13 collection kinds;
HCLoader has a Disabled-filter equivalent for only
CompoundRule/AffixTemplate/PhonologicalRule+MetathesisRule/AllomorphCoOccurrenceRule/
MorphemeCoOccurrenceRule (HCLoader.cs:241,295,302,342,348) -- for every other kind this fixture
probes (LexicalEntry, Allomorph, Stratum, Language itself, etc.) an object is either in the LibLCM
project or it does not exist; there is no "present but inactive" state to produce.

Oracle: founding-oracle machine-commit=aab4c59819adb7b366915e09df2fb28c62b8c03a (bytes of the oracle pin's own fixture)
