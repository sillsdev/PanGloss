# loader-default-symbol

Restored from the oracle pin `aab4c598` (`conformance/edge-cases/loader-default-symbol` there) after the suite
`sillsdev/fieldworks-parser-conformance` retired it as not FieldWorks-producible; see
`conformance/docs/engine-only-fixture-retirement.md`. The suite's reason: 2: a `defaultSymbol`.

It tested: an under-specified segment counts as the default value (nasal +), so a rule that targets oral segments must not apply to it.

PanGloss still pins this behavior in its own tests and keeps the engine behavior, so the fixture
stays here as a `local_regression`: it is not proposed upstream and must not graduate. The grammar
and `words.yaml` are the oracle pin's bytes, unchanged.

## Why FieldWorks cannot produce this

KEEP-ENGINE-ONLY until the FieldWorks side gains a writer -- a loader gap, NOT a data-model limit.
LibLCM CAN express a feature default: FsFeatDefn (base of the FsClosedFeature that stands in for
SymbolicFeature) owns a Default property of type FsFeatureSpecification, whose own model comment
reads "Feature of number might have a default value of singular" (MasterLCModel.xml:1342-1345).
HCLoader simply never reads it. Deleting this fixture would leave SymbolicFeature.defaultSymbol
unwitnessed anywhere in the suite, and would also discard the regression that a future writer would
need. Exercises SymbolicFeature.defaultSymbol; LoadFeatureSystem (HCLoader.cs:2650-2667) never sets
a default value on any SymbolicFeature it builds -- the engine's DefaultSymbolID/DefaultValue has no
HCLoader writer.

Oracle: founding-oracle machine-commit=aab4c59819adb7b366915e09df2fb28c62b8c03a (bytes of the oracle pin's own fixture)
