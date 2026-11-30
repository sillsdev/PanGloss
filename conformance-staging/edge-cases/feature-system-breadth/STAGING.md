# feature-system-breadth

Restored from the oracle pin `aab4c598` (`conformance/edge-cases/feature-system-breadth` there) after the suite
`sillsdev/fieldworks-parser-conformance` retired it as not FieldWorks-producible; see
`conformance/docs/engine-only-fixture-retirement.md`. The suite's reason: 7: `isActive="no"` on a symbolic feature, a complex feature, a feature value, both natural class kinds and a lexical entry; 20: `ExcludedEnvironments` on the allomorph of `eSal`.

It tested: deactivation of feature-system elements, complex features, right-to-left metathesis and an alpha variable.

PanGloss still pins this behavior in its own tests and keeps the engine behavior, so the fixture
stays here as a `local_regression`: it is not proposed upstream and must not graduate. The grammar
and `words.yaml` are the oracle pin's bytes, unchanged.

## Why FieldWorks cannot produce this

PERMANENTLY KEEP-ENGINE-ONLY, not a temporary or deferred verdict: this fixture's whole point is a
census across every feature-system collection kind together, and most of those kinds have no
"present but inactive" state a FieldWorks project can ever produce -- there is no future conversion
pending here, and narrowing it to only the producible kinds would gut the census itself (see
conformance/docs/engine-only-fixture-retirement.md's own row for that reasoning). Most of its
isActive="no" decoys (SymbolicFeature, ComplexFeature, FeatureValue, SegmentNaturalClass,
FeatureNaturalClass, LexicalEntry) sit on collection kinds HCLoader has no Disabled/isActive filter
for at all -- LoadFeatureSystem (HCLoader.cs:2650-2667) adds every feature in FeaturesOC
unconditionally, and no comparable filter exists for natural classes or entries either. Only its
PhonologicalRule/MetathesisRule decoys (HCLoader.cs:302-336) are producible.

Oracle: founding-oracle machine-commit=aab4c59819adb7b366915e09df2fb28c62b8c03a (bytes of the oracle pin's own fixture)
