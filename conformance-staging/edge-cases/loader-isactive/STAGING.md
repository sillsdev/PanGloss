# loader-isactive

Restored from the oracle pin `aab4c598` (`conformance/edge-cases/loader-isactive` there) after the suite
`sillsdev/fieldworks-parser-conformance` retired it as not FieldWorks-producible; see
`conformance/docs/engine-only-fixture-retirement.md`. The suite's reason: 7: a second, inactive `PhonologicalFeatureSystem` block.

It tested: the loader uses only the active feature-system block.

PanGloss still pins this behavior in its own tests and keeps the engine behavior, so the fixture
stays here as a `local_regression`: it is not proposed upstream and must not graduate. The grammar
and `words.yaml` are the oracle pin's bytes, unchanged.

## Why FieldWorks cannot produce this

PERMANENTLY KEEP-ENGINE-ONLY, not a temporary or deferred verdict: LibLCM has exactly one
phonological feature system per project, so no FieldWorks project can ever produce a second,
inactive one -- there is no future conversion pending here. Exercises PhonologicalFeatureSystem
isActive="no" via a SECOND PhonologicalFeatureSystem block; HCLoader loads exactly one phonological
feature system per grammar directly from LibLCM (HCLoader.cs:198, LoadFeatureSystem at :2650-2667,
unconditional over FeaturesOC) -- there is no "a second, inactive feature-system block" state a
FieldWorks project can produce.

Oracle: founding-oracle machine-commit=aab4c59819adb7b366915e09df2fb28c62b8c03a (bytes of the oracle pin's own fixture)
