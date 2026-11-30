# suffixing-extension-slot-ordering-single-stem-name

The oracle pin's `languages/suffixing-extension-slot-ordering` (`aab4c598`) under a distinct name: the suite rebuilt the stem names of `languages/suffixing-extension-slot-ordering`, so it no longer has exactly one. See
`conformance/docs/engine-only-fixture-retirement.md`.

`rust/crates/pg-foma-backend/tests/orthogonal_basis_group_a.rs` still pins the old shape (the `require`
polarity, or the single one-region stem name). The grammar and `words.yaml` are the oracle pin's bytes,
unchanged. It is a `local_regression`: PanGloss keeps the engine behavior, it is not proposed upstream and
must not graduate. The graduation guard forbids one name in both roots, which is why this copy has its own name.

## Why FieldWorks cannot produce this

PERMANENTLY KEEP-ENGINE-ONLY, not a temporary or deferred verdict: this fixture is also this suite's
sole remaining witness of Word.CheckBlocking's family+stratum precondition (see
conformance/docs/engine-only-fixture-retirement.md's own revision note on this row), so even the one
convertible-looking share (family-blocking) must stay unconverted, permanently, to avoid destroying
that witness suite-wide. Same three defects as fusional-realizational-morphology
(LexicalEntry.family, RealizationalRule, and CompoundingRule.outputObligatoryFeatures -- HCLoader
never sets ObligatorySyntacticFeatures on a CompoundingRule, HCLoader.cs:1842-2001), plus a
MorphologicalOutput MPRFeatures write from inside an AffixTemplate slot (same HCLoader.cs:976-1006
gap as prefixal-discontinuous-slot-dependency).

Oracle: founding-oracle machine-commit=aab4c59819adb7b366915e09df2fb28c62b8c03a (bytes of the oracle pin's own fixture)
