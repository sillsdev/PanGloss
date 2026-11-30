# fusional-realizational-morphology

Restored from the oracle pin `aab4c598` (`conformance/languages/fusional-realizational-morphology` there) after the suite
`sillsdev/fieldworks-parser-conformance` retired it as not FieldWorks-producible; see
`conformance/docs/engine-only-fixture-retirement.md`. The suite's reason: 3, 4, 9, 10: `RealizationalRule` `rrPast`, three custom MPR groups, `outputObligatoryFeatures` on a compound, required and excluded MPR features on the compound head (`mrCompoundConstrained`).

It tested: a fusional language with realizational tense, ablaut, stem names and constrained compounding.

PanGloss still pins this behavior in its own tests and keeps the engine behavior, so the fixture
stays here as a `local_regression`: it is not proposed upstream and must not graduate. The grammar
and `words.yaml` are the oracle pin's bytes, unchanged.

## Why FieldWorks cannot produce this

CONVERSION HISTORY: the pre-conversion grammar named three blockers here (LexicalEntry.family;
RealizationalRule; mrCompoundConstrained's per-subrule HeadMorphologicalInput requiredMPRFeatures/
excludedMPRFeatures). Per this task's triage, only the FIRST is converted -- the
realizational/family-blocking section (duc/tul/ducit/ducunt) now uses ruleFeatures +
excludedMPRFeatures (the edge-cases/mpr-gated-exception pattern; the excluding rule, mrPast2, moved
into a new AffixTemplate Slot so the exclusion is genuinely producible, not merely relocated) -- see
mrPast2's own grammar.xml comment for the full mechanism and edge-cases/morphotactic-attribute-
breadth's own conversion for the same pattern applied elsewhere. Family-blocking on the COMPOUNDING
side (the former genlav/corriv words, famCompBlock/famHNBlock) had no available substitute --
CompoundingSubrule's own requiredMPRFeatures/excludedMPRFeatures is "No" in fieldworks-
producibility.tsv (the required half a LOADER GAP: LibLCM models a head inflection-class requirement
on the compound rule's Left/Right MSA that HCLoader never reads; the excluded half a DATA-MODEL
LIMIT: LibLCM has no excluded-class concept for a compound head), with no template-placement carve-
out the way the ordinary-MorphologicalRule version has -- so that material is REMOVED outright, not
converted; see conformance/docs/engine-only-fixture-retirement.md.

KEEP-ENGINE-ONLY for what remains. Each blocker below is classified as a LOADER GAP (LibLCM models
the construct and HCLoader never projects it -- a future loader could close it) or a DATA-MODEL
LIMIT (LibLCM has no such concept at all). Because at least one data-model limit remains
(outputObligatoryFeatures), no loader change on its own would make this fixture producible; and
converting any blocker away would also gut what "fusional-realizational-morphology" is actually
testing, which is the second, independent reason none is a CONVERT candidate. What still blocks
this fixture:
- RealizationalRule (rrPast, ferid/feresid): never constructed by any HCLoader rule loader (all
  five Load*AffixProcessRule methods build AffixProcessRule only). LOADER GAP -- HCLoader.cs:977's
  own TODO says "use realizational affix process rules".
- mrCompoundConstrained's two CompoundingSubrules (mitlav/ficlav) set HeadMorphologicalInput
  requiredMPRFeatures/excludedMPRFeatures, never populated by LoadEndoCompoundingRule/
  LoadExoCompoundingRule (HCLoader.cs:1842-2001): the required half is a LOADER GAP (MoStemMsa.
  InflectionClass on LeftMsa/RightMsa, UI-exposed, never read), the excluded half a DATA-MODEL
  LIMIT. Independently, the two subrules' MPR features differ (one requires mprSubA, the other
  excludes it) -- also non-producible under PROTOCOL.md section 9's "requiredMPRFeatures must be
  identical across every subrule of one rule" usage check.
- mrCompoundConstrained's own outputObligatoryFeatures="featTense": CompoundingRule.
  outputObligatoryFeatures is "No" in fieldworks-producibility.tsv. DATA-MODEL LIMIT -- LibLCM has
  no output-obligatory-feature concept anywhere (nearest is PartOfSpeech.InflectableFeats, a
  percolation filter, not an obligation), and HCLoader never touches
  CompoundingRule.ObligatorySyntacticFeatures either.
- ThemeGroup/AllGroup/AnyGroup (the mpr-groups section): all three are custom-named
  MorphologicalPhonologicalRuleFeatureGroup elements; HCLoader only ever builds three hardcoded
  groups ("inflClasses", "exceptionFeatures", "lexEntryInflTypes") -- the three LibLCM sources of
  MPR features; there is no user-defined group concept to project (DATA-MODEL LIMIT). See
  edge-cases/morphotactic-attribute-breadth's own conversion for a fixture that DOES use one of the
  three real names.

Oracle: founding-oracle machine-commit=aab4c59819adb7b366915e09df2fb28c62b8c03a (bytes of the oracle pin's own fixture)
