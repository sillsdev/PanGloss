# mpr-overwrite-order-dependence

Restored from the oracle pin `aab4c598` (`conformance/edge-cases/mpr-overwrite-order-dependence` there) after the suite
`sillsdev/fieldworks-parser-conformance` retired it as not FieldWorks-producible; see
`conformance/docs/engine-only-fixture-retirement.md`. The suite's reason: 4: an overwrite group and an append group.

It tested: on an unordered stratum, an overwrite group keeps only what the last rule wrote, so the result depends on application order.

PanGloss still pins this behavior in its own tests and keeps the engine behavior, so the fixture
stays here as a `local_regression`: it is not proposed upstream and must not graduate. The grammar
and `words.yaml` are the oracle pin's bytes, unchanged.

## Why FieldWorks cannot produce this

PERMANENTLY KEEP-ENGINE-ONLY, not a temporary or deferred verdict: HCLoader only ever builds three
hardcoded, always-Overwrite groups, so neither a custom-named group nor an append-policy group has
any FieldWorks-producible substitute to convert into -- there is no future conversion pending here.
Entire premise is two custom-named MorphologicalPhonologicalRuleFeatureGroup elements (one
outputType="overwrite", one outputType="append"); HCLoader only ever builds three hardcoded groups
(HCLoader.cs:168-192) and never sets a group's Output away from its Overwrite default -- neither a
custom group nor an append-policy group can come from a FieldWorks project.

Oracle: founding-oracle machine-commit=aab4c59819adb7b366915e09df2fb28c62b8c03a (bytes of the oracle pin's own fixture)
