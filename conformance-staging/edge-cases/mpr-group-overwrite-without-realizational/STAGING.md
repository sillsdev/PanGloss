# mpr-group-overwrite-without-realizational

Restored from the oracle pin `aab4c598` (`conformance/edge-cases/mpr-group-overwrite-without-realizational` there) after the suite
`sillsdev/fieldworks-parser-conformance` retired it as not FieldWorks-producible; see
`conformance/docs/engine-only-fixture-retirement.md`. The suite's reason: 4: a custom-named group (`ThemeGroup`).

It tested: an overwrite-mode MPR group in a grammar with no realizational rule.

PanGloss still pins this behavior in its own tests and keeps the engine behavior, so the fixture
stays here as a `local_regression`: it is not proposed upstream and must not graduate. The grammar
and `words.yaml` are the oracle pin's bytes, unchanged.

## Why FieldWorks cannot produce this

Entire premise is a custom-named MorphologicalPhonologicalRuleFeatureGroup ("ThemeGroup" over
mprA/mprB); LoadLanguage (HCLoader.cs:168-192) only ever builds exactly three hardcoded groups
(inflClasses/exceptionFeatures/lexEntryInflTypes) -- a user-named group over user-chosen features
cannot come from a FieldWorks project regardless of its outputType.

Oracle: founding-oracle machine-commit=aab4c59819adb7b366915e09df2fb28c62b8c03a (bytes of the oracle pin's own fixture)
