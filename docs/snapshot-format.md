# PanGloss project snapshot format (v1)

**Crate:** `rust/crates/pg-snapshot`. **Status:** implemented (T1 of `docs/fwdata-import-plan.md`
§6). This document is the field-by-field specification; see that plan for the surrounding
architecture (`.fwdata → pg-fwdata → Snapshot → pg_grammar::compile → Grammar`).

## 0. Conventions

The immutable SQLite projection built from this format is specified in
[`grammar-facts-format.md`](grammar-facts-format.md). It retains the exact Snapshot source digest
separately from `Snapshot::grammar_hash()` and the compiler-bound model fingerprint.
`Snapshot::grammar_hash()` excludes `project.name` (the `.fwdata` file stem) so renaming or copying a `.fwdata` file leaves it unchanged.
`Snapshot::grammar_digest()`, which `import --digest` prints, is `grammar_hash()`
without `lexicon.entries[].citationForm`, `lexicon.homographNumbers`, or `lexicon.missingLexemeForms` when `morphology.parserParameters.strata` is absent or blank
([INTERFACES.md](formats/INTERFACES.md#grammar-digest)).

- **Envelope.** Every document is `{ "schema": "pangloss.snapshot", "schemaVersion": 4, ... }`.
  `Snapshot::from_json` rejects any other format tag or version with a specific error rather
  than a generic parse failure.
- **Naming.** PanGloss-owned camelCase field names — *not* a mirror of LCM/M3Dump class or
  property names. Each field below documents which LCM property it originates from ("←").
- **Cross-references.** Every reference to another object in the snapshot is a FieldWorks GUID,
  rendered as a lowercase-hyphenated string (`Guid.ToString()`'s default format) — never an
  `Hvo` (FieldWorks' in-session integer id, which drifts across loads/sessions and is therefore
  unusable as a durable interchange key).
- **Determinism.** `to_json` is always pretty-printed (two-space indent), fields in Rust
  declaration order (serde's default). Every collection is a plain JSON array; **construction
  order is preserved** — nothing is sorted or reordered by this crate. Where the source LCM
  property is a sequence (`card="seq"`) the order is semantically meaningful (rule order, slot
  order, allomorph disjunctive order, ...); where the source is a collection (`card="col"`) the
  order is simply whatever order the producer (`pg-fwdata`) encountered it in, which is itself
  stable across repeated imports of the same `.fwdata` file.
- **Optional vs. absent.** `Option<T>` fields are omitted from the JSON entirely when `None`
  (`#[serde(skip_serializing_if = "Option::is_none")]`); empty `Vec<T>` fields are likewise
  omitted rather than emitted as `[]`, except where a field is expected on essentially every
  instance (e.g. `LexEntry.allomorphs`), in which case it's always present, even if empty.
- **Validation philosophy.** `Snapshot::validate()` returns `Vec<String>` **warnings** for
  dangling GUID references. It is not exhaustive (see §9) and never turns a reference problem
  into a hard error — real FieldWorks projects contain stale references (the motivating example
  in `docs/fwdata-import-plan.md` §1 is a stale `MoMorphAdhocProhib` that crashes the legacy C#
  exporter), and this pipeline must tolerate them.
- **Source references.** "HCLoader.cs:N" below means `Src/LexText/ParserCore/HCLoader.cs` in the
  FieldWorks repo (line numbers as of FieldWorks HEAD 2026-07-14). "MasterLCModel.xml" means
  `Localizations/LCM/src/SIL.LCModel/MasterLCModel.xml` in the same repo — the authoritative LCM
  schema (property names/cardinality); the compiled `SIL.LCModel` package (not vendored as source
  in that checkout) is where the actual GUID constants for well-known list items (morph types,
  etc.) live — see §5.9.

## 1. Top level (`Snapshot`)

| Field | Type | Notes |
|---|---|---|
| `format` | string | Always `"pangloss-project"`. |
| `version` | integer | Always `2` in this build. |
| `project` | [`Project`](#2-project) | |
| `featureSystems` | [`FeatureSystems`](#3-featuresystems) | |
| `phonology` | [`Phonology`](#4-phonology) | |
| `morphology` | [`Morphology`](#5-morphology) | |
| `lexicon` | [`Lexicon`](#6-lexicon) | |
| `conversionProvenance` | [`ConversionProvenance`](#7-conversionprovenance) | Optional (`#[serde(default)]`); see §7. |

## 2. `project`

| Field | Type | LCM origin |
|---|---|---|
| `name` | string | `LcmCache.ProjectId.Name` (`HCLoader.LoadLanguage`, HCLoader.cs:166). |
| `vernacularWritingSystems` | string[] | `LangProject.CurrentVernacularWritingSystems` (ICU tags), default writing system first. |
| `analysisWritingSystems` | string[] | `LangProject.CurrentAnalysisWritingSystems`, default first. |
| `writingSystems` | `{tag, direction?, defaultFont?}[]`, optional | Display settings from each listed writing system's `WritingSystemStore/<tag>.ldml` as LibPalaso reads them for FieldWorks: `direction` is `rtl` only for `characterOrder` `right-to-left` (`LdmlDataMapper.cs:731`), `defaultFont` is the first font with the Default role, else the first font (`WritingSystemDefinition.cs:1008-1014`). One entry per tag that has an LDML. Display data for hosts (`serve` ready line): not part of `grammarHash`. |

Every writing-system tag used as a key in a `WsForm` anywhere else in the document is expected to
appear in one of these two lists.

## 3. `featureSystems`

FieldWorks has two independent feature systems, loaded identically by
`HCLoader.LoadFeatureSystem` (HCLoader.cs:2650-2667):

| Field | LCM origin |
|---|---|
| `featureSystems.phonological` | `LangProject.PhFeatureSystemOA` |
| `featureSystems.morphosyntactic` | `LangProject.MsFeatureSystemOA` |

Each is a `FeatureSystem`:

| Field | Type | LCM origin |
|---|---|---|
| `closedFeatures` | `ClosedFeature[]` | `FsFeatureSystem.FeaturesOC` filtered to `IFsClosedFeature` (HCLoader.cs:2654-2660). |
| `complexFeatures` | `ComplexFeature[]` | The non-closed remainder of `FeaturesOC` (HCLoader.cs:2661-2664). |

### `ClosedFeature`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `FsClosedFeature.Guid` |
| `name` | string | `FsFeatDefn.Name` (best analysis alternative) |
| `abbreviation` | string | `FsFeatDefn.Abbreviation` (best analysis alternative) — this is what `HCLoader` actually uses as the HC feature's description (HCLoader.cs:2659). |
| `values` | `FeatureValueSymbol[]` | `FsClosedFeature.ValuesOC`, in declaration order. |

### `FeatureValueSymbol`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `FsSymFeatVal.Guid` |
| `name` | string | `FsSymFeatVal.Name` (best analysis alternative). Not read by `HCLoader` (which only consults `Abbreviation`); carried for completeness/legibility. |
| `abbreviation` | string | `FsSymFeatVal.Abbreviation` (best analysis alternative) — the string `HCLoader` actually uses. |

### `ComplexFeature`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `FsComplexFeature.Guid` |
| `name` | string | `FsFeatDefn.Name` (best analysis alternative) |
| `abbreviation` | string | `FsFeatDefn.Abbreviation` (best analysis alternative) |
| `featureType` | guid, optional | `FsComplexFeature.TypeRA` (the `FsFeatStrucType` constraining what may appear inside this feature's value). `HCLoader` never consults this constraint; carried for schema completeness only — not resolved further (no `FsFeatStrucType` section exists in this format), T3 may ignore it. |

### `FeatureStructure` (recursive value type)

Used everywhere a feature structure is attached to something: phoneme features, MSA features,
stem-name regions, inflection-type features, natural-class features, ...

```json
{ "values": [ { "feature": "<guid>", "value": { "kind": "closed", "value": "<guid>" } } ] }
```

| Field | Type | LCM origin |
|---|---|---|
| `values` | `FeatureValue[]` | `FsFeatStruc.FeatureSpecsOC`, in declaration order (`HCLoader.LoadFeatureStruct`, HCLoader.cs:2500-2530). Order carries no semantic weight (feature structures are unordered mathematically) but is preserved for determinism. |

Each `FeatureValue`:

| Field | Type | LCM origin |
|---|---|---|
| `feature` | guid | `IFsFeatureSpecification.FeatureRA` — a `ClosedFeature`/`ComplexFeature` guid, resolved against whichever `FeatureSystem` this structure lives under (phonological or morphosyntactic; the two are never mixed within one structure). |
| `value` | `FeatureValueKind` | tagged: `{"kind":"closed","value":"<guid>"}` (← `IFsClosedValue.ValueRA`, a `FeatureValueSymbol` guid) or `{"kind":"complex","value":{...}}` (← `IFsComplexValue.ValueOA`, a nested `FeatureStructure`). |

## 4. `phonology`

| Field | Type | LCM origin |
|---|---|---|
| `phonemes` | `Phoneme[]` | `PhonologicalDataOA.PhonemeSetsOS[0].PhonemesOC` — `HCLoader` only ever loads the first phoneme set (HCLoader.cs:204). |
| `boundaryMarkers` | `BoundaryMarker[]` | `PhonemeSetsOS[0].BoundaryMarkersOC`, excluding the special word-boundary marker (see `PhonContext.wordBoundary` below). |
| `naturalClasses` | `NaturalClass[]` | `PhonologicalDataOA.NaturalClassesOS`. |
| `environments` | `Environment[]` | `PhonologicalDataOA.EnvironmentsOS`, reached via the closure of every allomorph/rule that references one. |
| `rules` | `PhonologicalRule[]` | `PhonologicalDataOA.PhonRulesOS`, in `OrderNumber` order, `Disabled` rules skipped (HCLoader.cs:302). |
| `featureConstraints` | `FeatureConstraint[]` | `PhonologicalDataOA.FeatConstraints`. |
| `descriptions` | `Record<guid, string>`, optional | Display-only `Description` text (best analysis alternative, trimmed, empty omitted) for phonemes (`PhPhoneme`), natural classes (`PhNaturalClass`), and active phonological rules (`PhRegularRule`, `PhMetathesisRule`), keyed by object GUID. Omitted when empty; excluded from `grammar_hash` and `grammar_digest`. |

### `Phoneme`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `PhPhoneme.Guid` |
| `name` | string | `PhPhoneme.Name` (best analysis alternative) — distinct from `representations`; not read by `HCLoader` itself but useful for diagnostics. |
| `representations` | `WsForm[]` | `PhPhoneme.CodesOS[*].Representation` per writing system, dotted-circle (U+25CC) stripped (`HCLoader.RemoveDottedCircles`, HCLoader.cs:2678-2680). A phoneme with zero representations after stripping is `IHCLoadErrorLogger.InvalidPhoneme` in FieldWorks; `pg-fwdata` reports the same as an import warning rather than dropping the phoneme. |
| `features` | `FeatureStructure`, optional | `PhPhoneme.FeaturesOA`, when non-empty (HCLoader.cs:2675-2676); resolves against `featureSystems.phonological`. |
| `basicIpaSymbol` | string, optional | `PhPhoneme.BasicIPASymbol`. Not read by `HCLoader` (works purely from `representations`); carried as a diagnostic fallback description. |

### `BoundaryMarker`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `PhBdryMarker.Guid` |
| `name` | string | `PhBdryMarker.Name` (best analysis alternative) |
| `representations` | `WsForm[]` | `PhBdryMarker.CodesOS[*].Representation` (best vernacular alternative; HCLoader.cs:2700-2702) |

### `NaturalClass` (tagged: `kind: "segments" | "features"`)

| Variant | Fields | LCM origin |
|---|---|---|
| `segments` | `guid`, `name`, `phonemes: guid[]` | `PhNCSegments.SegmentsRC` — extensional definition (list of member phonemes). `name` ← `PhNaturalClass.Abbreviation` (best analysis alternative) — this, not `Name`, is what `HCLoader` uses (HCLoader.cs:2825) and what environment strings reference in `[Abbr]` notation. |
| `features` | `guid`, `name`, `features: FeatureStructure` | `PhNCFeatures.FeaturesOA` — intensional definition (feature values every member phoneme must include). |

### `Environment`

FieldWorks stores environments as a hand-authored string (e.g. `/_[UnVDent]`, `/#[C]_`) rather
than a structured tree, and `HCLoader` tokenizes/validates that string lazily at load time
(`TokenizeContext`/`IsValidEnvironment`, HCLoader.cs:2260-2457), tolerating malformed strings as
warnings, not hard failures (HCLoader.cs:1184-1197). This format keeps the raw string as-is —
re-tokenizing it is a compiler (T3) concern.

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `PhEnvironment.Guid` |
| `name` | string | `PhEnvironment.Name` (best analysis alternative); often empty. |
| `representation` | string | `PhEnvironment.StringRepresentation` |

### `FeatureConstraint`

One alpha-variable slot (SPE-style Greek-letter agreement/disagreement variables: α, β, γ, ...;
`HCLoader.VariableNames`, HCLoader.cs:37-41).

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `PhFeatureConstraint.Guid` |
| `feature` | guid | `PhFeatureConstraint.FeatureRA`, resolved against `featureSystems.phonological`. |

### `PhonContext` (recursive, tagged: `kind`)

The pattern-tree type used by rewrite-rule structural descriptions/changes, metathesis
descriptions, and affix-process input (`AffixProcess.input`). Mirrors the LCM `PhPhonContext`
hierarchy exactly as `HCLoader.LoadPatternNode` consumes it (HCLoader.cs:2313-2389), plus
`IPhVariable` (used only inside `MoAffixProcess.InputOS`, HCLoader.cs:1338-1346) folded in as
`variable` so callers don't need a second parallel type.

| Variant | Fields | LCM origin |
|---|---|---|
| `sequence` | `members: PhonContext[]` | `PhSequenceContext.MembersRS` |
| `iteration` | `min: int`, `max: int` (`-1` = unbounded), `member: PhonContext` | `PhIterationContext` (`Minimum`/`Maximum`/`MemberRA`) |
| `segment` | `phoneme: guid` | `PhSimpleContextSeg.FeatureStructureRA` (a `PhPhoneme`) |
| `naturalClass` | `naturalClass: guid`, `plusVariables: guid[]`, `minusVariables: guid[]` | `PhSimpleContextNC.FeatureStructureRA` + `.PlusConstrRS`/`.MinusConstrRS` (`FeatureConstraint` guids this occurrence must agree/disagree on; HCLoader.cs:2745-2763) |
| `boundary` | `marker: guid` | `PhSimpleContextBdry.FeatureStructureRA`, when *not* the special word-boundary marker |
| `wordBoundary` | (none) | `PhSimpleContextBdry.FeatureStructureRA.Guid == LangProjectTags.kguidPhRuleWordBdry` (HCLoader.cs:2351, 2489-2498) — the `#` anchor. Deliberately not a `boundary` referencing that well-known guid, since it corresponds to no entry in `boundaryMarkers` (`LoadCharacterDefinitionTable` explicitly excludes it, HCLoader.cs:2698). |
| `variable` | (none) | `IPhVariable` — "match anything"; only ever appears inside `MoAffixProcess.InputOS` in real FieldWorks data. |

### `PhonologicalRule` (tagged: `kind: "rewrite" | "metathesis"`)

#### `rewrite` → `RewriteRule` (← `PhRegularRule`)

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `PhRegularRule.Guid` |
| `name` | string | `PhSegmentRule.Name` (best analysis alternative) |
| `direction` | `"leftToRight" \| "rightToLeft" \| "simultaneous"` | `PhRegularRule.Direction` (int enum 0/1/2; HCLoader.cs:2015-2031). `HCLoader` additionally derives an `ApplicationMode` (iterative vs. simultaneous) from this value at compile time — that derivation is not separately stored here; T3 re-derives it the same way (0/1 → iterative, 2 → simultaneous). |
| `structuralDescription` | `PhonContext[]` | `PhRegularRule.StrucDescOS` (HCLoader.cs:2033-2044) |
| `featureConstraintVariables` | `guid[]` | `PhRegularRule.FeatureConstraints`, in the order `HCLoader` assigns Greek letters (HCLoader.cs:2005-2011); each is a `FeatureConstraint` guid also present in `phonology.featureConstraints`. |
| `rightHandSides` | `RewriteRhs[]` | `PhRegularRule.RightHandSidesOS` |

`RewriteRhs` (← `PhSegRuleRHS`):

| Field | Type | LCM origin |
|---|---|---|
| `structuralChange` | `PhonContext[]` | `PhSegRuleRHS.StrucChangeOS` (HCLoader.cs:2060-2071) |
| `leftContext` | `PhonContext`, optional | `PhSegRuleRHS.LeftContextOA` |
| `rightContext` | `PhonContext`, optional | `PhSegRuleRHS.RightContextOA` |
| `requiredPartsOfSpeech` | `guid[]` | `PhSegRuleRHS.InputPOSesRC`, resolved against `morphology.partsOfSpeech`. |
| `requiredRuleFeatures` | `guid[]` | `PhSegRuleRHS.ReqRuleFeatsRC` (`IPhPhonRuleFeat.ItemRA`: an `MoInflClass` or a `CmPossibility`; HCLoader.cs:2610-2623) — each guid resolves against either `morphology.inflectionClasses` or `morphology.exceptionFeatures`. Each guid is the referenced item itself, **not** expanded to its subclass closure (`HCLoader.LoadAllInflClasses` does that at compile time, HCLoader.cs:2593-2608) — T3 must perform the same expansion using `morphology`'s inflection-class hierarchy. |
| `excludedRuleFeatures` | `guid[]` | `PhSegRuleRHS.ExclRuleFeatsRC`, same shape. |

#### `metathesis` → `MetathesisRule` (← `PhMetathesisRule`)

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `PhMetathesisRule.Guid` |
| `name` | string | `PhSegmentRule.Name` (best analysis alternative) |
| `direction` | `RuleDirection` | `PhMetathesisRule.Direction` (0/1/2, where 2 also behaves as left-to-right for metathesis; HCLoader.cs:2107-2117) |
| `structuralDescription` | `PhonContext[]` | `PhMetathesisRule.StrucDescOS`, left to right |
| `leftSwitchIndex` | integer | `PhMetathesisRule.LeftSwitchIndex` — 0-based index into `structuralDescription` |
| `rightSwitchIndex` | integer | `PhMetathesisRule.RightSwitchIndex` |

`HCLoader` additionally computes derived "middle"/"left env"/"right env" part indices from these
two (`GetStrucChangeIndices`, HCLoader.cs:2119-2120) under an assumed canonical layout; that
derivation is compiler policy over already-complete data and is not duplicated here.

## 5. `morphology`

| Field | Type | LCM origin |
|---|---|---|
| `partsOfSpeech` | `PartOfSpeech[]` | Root-level parts of speech (each carries its own `children`). ← `LangProject.PartsOfSpeechOA` top level. `HCLoader.LoadLanguage`'s `AllPartsOfSpeech` (HCLoader.cs:170) flattens the whole tree at load time — this format keeps the tree shape since flattening it is a trivial, reversible compiler-side step. |
| `compoundRules` | `CompoundRule[]` | `MorphologicalDataOA.CompoundRulesOS`, in declaration order, **including** disabled ones (each carries its own `disabled` flag). When this list is empty *and* `parserParameters.noDefaultCompounding` is false, `HCLoader` synthesizes two default rules (`DefaultCompoundingRules`, HCLoader.cs:1808-1840) — that synthesis is compiler policy, not stored data. |
| `adhocProhibitions` | `AdhocProhibition[]` | `IMoAlloAdhocProhibRepository`/`IMoMorphAdhocProhibRepository.AllInstances()` (HCLoader.cs:341-351), including disabled/dangling ones. |
| `adhocProhibitionGroups` | `AdhocProhibitionGroup[]`, optional | `MoAdhocProhibGr` identity, multilingual rationale, and `Members` references. Current `.fwdata` imports publish this field even when empty; absence means the Snapshot producer did not provide group facts. |
| `exceptionFeatures` | `ExceptionFeature[]` | The registry of "exception feature"/productivity-restriction possibilities referenced (by guid) from MSAs, compound-rule constituent requirements, and rewrite-rule right-hand sides. ← `MorphologicalDataOA.ProdRestrictOA.ReallyReallyAllPossibilities` (HCLoader.cs:180) **and** the `CmPossibility`-typed items of `PhonologicalDataOA.PhonRuleFeats` (HCLoader.cs:2619-2621) — both flattened into one registry since `HCLoader` treats them identically (an opaque, guid-identified `MprFeature`). Each entry: `guid`, `name` ← `CmPossibility.Name`, `abbreviation` ← `CmPossibility.Abbreviation`. |
| `lexEntryInflTypes` | `LexEntryInflType[]` | `ILexEntryInflTypeRepository.AllInstances()` |
| `parserParameters` | `ParserParameters` | `MorphologicalDataOA.ParserParameters` (raw `<ParserParameters><HC>` XML block, parsed by `HCLoader`'s constructor, HCLoader.cs:92-112) |

### `PartOfSpeech`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `PartOfSpeech.Guid` |
| `name` | string | `CmPossibility.Name` (best analysis alternative) |
| `abbreviation` | string | `CmPossibility.Abbreviation` (best analysis alternative) — what `HCLoader` surfaces as the HC feature-symbol description (HCLoader.cs:172) |
| `catalogSourceId` | string, optional | `CmPossibility.CatalogSourceId`, the GOLD id the project took the POS from (`ProperNoun` for GOLD proper noun); absent when the POS was authored by hand. Snapshot format 4 added it; a format 3 file is refused, re-import. |
| `children` | `PartOfSpeech[]` | `CmPossibility.SubPossibilitiesOS`, cast to `IPartOfSpeech` |
| `inflectionClasses` | `InflectionClass[]` | `PartOfSpeech.InflectionClassesOC` — owned directly by this POS, not inherited |
| `defaultInflectionClass` | guid, optional | `PartOfSpeech.DefaultInflectionClassRA`. `HCLoader` walks this up the POS ownership chain when a stem's MSA doesn't specify one (`GetDefaultInflClass`, HCLoader.cs:2634-2648). |
| `inflectableFeatures` | `guid[]` | `PartOfSpeech.InflectableFeats` (`FsFeatDefn` guids; resolves against `featureSystems.morphosyntactic`) |
| `stemNames` | `StemName[]` | `PartOfSpeech.StemNames` |
| `affixSlots` | `AffixSlot[]` | `PartOfSpeech.AffixSlots` |
| `affixTemplates` | `AffixTemplate[]` | `PartOfSpeech.AffixTemplates`, in declaration order; `HCLoader` skips `Disabled` templates and templates with no loaded affixes in any slot (HCLoader.cs:295-300) — the snapshot keeps the full authored list. |

### `InflectionClass`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `MoInflClass.Guid` |
| `name` | string | `MoInflClass.Name` (best analysis alternative) |
| `abbreviation` | string | `MoInflClass.Abbreviation` (best analysis alternative). `HCLoader` represents each inflection class as an opaque `MprFeature` keyed by object identity, not by this string (HCLoader.cs:571-577); carried for legibility. |
| `children` | `InflectionClass[]` | `MoInflClass.SubclassesOC` (`HCLoader.LoadInflClassMprFeature` recurses through these, HCLoader.cs:510-515) |

### `StemName`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `MoStemName.Guid` |
| `name` | string | `MoStemName.Name` (best analysis alternative) — what `HCLoader` uses (HCLoader.cs:221) |
| `abbreviation` | string, optional | `MoStemName.Abbreviation` (best analysis alternative). Not read by `HCLoader`; carried for completeness. |
| `regions` | `FeatureStructure[]` | `MoStemName.RegionsOC`, filtered to non-empty feature structures (HCLoader.cs:210: `fs.Where(fs => !fs.IsEmpty)`); resolves against `featureSystems.morphosyntactic`. A stem name with zero non-empty regions is dropped entirely by `HCLoader` (HCLoader.cs:219-224) — `pg-fwdata` still emits it, leaving that filtering decision to T3. |

### `AffixSlot`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `MoInflAffixSlot.Guid` |
| `name` | string | `MoInflAffixSlot.Name` (best analysis alternative) |
| `optional` | boolean | `MoInflAffixSlot.Optional` |

### `AffixTemplate`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `MoInflAffixTemplate.Guid` |
| `name` | string | `MoInflAffixTemplate.Name` (best analysis alternative) |
| `disabled` | boolean | `MoInflAffixTemplate.Disabled` |
| `prefixSlots` | `guid[]` | `MoInflAffixTemplate.PrefixSlotsRS`, innermost-to-outermost (right-to-left), guids into the owning POS's `affixSlots` |
| `suffixSlots` | `guid[]` | `MoInflAffixTemplate.SuffixSlotsRS`, innermost-to-outermost (left-to-right) |
| `isFinal` | boolean | `MoInflAffixTemplate.Final` (HCLoader.cs:1678) |

Note: `MoInflAffixTemplate` also has `ProcliticSlots`/`EncliticSlots` in the LCM schema; `HCLoader`
never reads them (only `PrefixSlotsRS`/`SuffixSlotsRS`, HCLoader.cs:297), so they are not carried.

### `CompoundRule` (tagged: `kind: "endocentric" | "exocentric"`)

| Variant | Fields | LCM origin |
|---|---|---|
| `endocentric` | `guid`, `name`, `disabled`, `headLast: bool`, `left`/`right: CompoundConstituentRequirement`, `overriding: CompoundOutcome` | `MoEndoCompound` — `headLast` ← `HeadLast`; `left`/`right` ← `LeftMsaOA`/`RightMsaOA`; `overriding` ← `OverridingMsaOA` |
| `exocentric` | `guid`, `name`, `disabled`, `left`/`right: CompoundConstituentRequirement`, `to: CompoundOutcome` | `MoExoCompound` — `to` ← `ToMsaOA` |

`CompoundConstituentRequirement` (← the `PartOfSpeechRA`/`ProdRestrictRC` pair and `MsFeaturesOA` read off a compound
side's `MoStemMsa`; HCLoader.cs:1848-1941 reads only the first two, PanGloss also reads `MsFeaturesOA`):

| Field | Type | LCM origin |
|---|---|---|
| `partOfSpeech` | guid, optional | `MoStemMsa.PartOfSpeechRA` |
| `exceptionFeatures` | `guid[]` | `MoStemMsa.ProdRestrictRC` |
| `features` | `FeatureStructure`, optional (omitted when empty) | `MoStemMsa.MsFeaturesOA`: the inflection features the rule states for this member (for example genitive singular). Additive. `HCLoader` does not read it (LT-22942) and the FLEx screen does not show it. Compiled into the member's required feature structure, so it gates the rule by unifiability, and a non-head's stem name answers to it (divergence [142](divergences/142-compound-nonhead-stem-name.md), #939). `export-hc-xml` refuses a snapshot that sets it. |

`CompoundOutcome` (the output MSA's shape):

| Field | Type | LCM origin |
|---|---|---|
| `partOfSpeech` | guid, optional | `MoStemMsa.PartOfSpeechRA` |
| `inflectionClass` | guid, optional | `MoStemMsa.InflectionClassRA` |

### `MorphType` (closed enum)

`stem | boundStem | root | boundRoot | prefix | suffix | infix | circumfix | proclitic | enclitic
| clitic | particle | phrase | discontigPhrase | prefixingInterfix | infixingInterfix |
suffixingInterfix | simulfix | suprafix`

← FieldWorks' well-known `MoMorphType` possibilities. `pg-fwdata` (T2) owns the guid→variant
mapping table (the `MoMorphTypeTags.kguidMorph*` constants referenced throughout `HCLoader.cs`,
e.g. lines 524-568 [rule-form validity], 591-624 [stem/clitic classification], 837-841 [bound
root/stem], 1423-1435 and 1464-1520 [reduplication hints / affix-process morph-type switch]).
Those GUID literals live in the compiled `SIL.LCModel` NuGet package, not in the source-available
slice of the FieldWorks repo checked out alongside this project — see §5.9 for detail. This
format only needs the closed, named enumeration; the actual guid↔variant table is `pg-fwdata`'s
responsibility, out of scope for this crate.

Bound-ness ("is this allomorph a bound root/stem?") is *derived* from this enum
(`boundRoot`/`boundStem`) rather than a separate flag, matching `HCLoader`'s own `IsBound`
derivation (HCLoader.cs:835-841).

### `AdhocProhibition` (tagged: `kind: "allomorph" | "morpheme"`)

| Variant | Fields | LCM origin |
|---|---|---|
| `allomorph` | `guid`, `disabled`, `primary: guid`, `others: guid[]`, `adjacency` | `MoAlloAdhocProhib` — `primary` ← `FirstAllomorphRA` (an `MoForm` guid, resolves against `lexicon.entries[*].allomorphs`); `others` ← `RestOfAllosRS`, in order |
| `morpheme` | `guid`, `disabled`, `primary: guid`, `others: guid[]`, `adjacency` | `MoMorphAdhocProhib` — `primary` ← `FirstMorphemeRA` (an `MoMorphSynAnalysis` guid, resolves against `lexicon.entries[*].msas`); `others` ← `RestOfMorphsRS` |

`adjacency`: `anywhere | somewhereToLeft | somewhereToRight | adjacentToLeft | adjacentToRight` ←
`MoAdhocProhib.Adjacency` (int enum 0-4; `HCLoader.GetAdjacency`, HCLoader.cs:2241-2258).

### `AdhocProhibitionGroup`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `MoAdhocProhibGr.Guid` |
| `name` | `WsForm[]` | `MoAdhocProhibGr.Name`, retaining every writing-system alternative |
| `description` | `WsForm[]` | `MoAdhocProhibGr.Description`, retaining every writing-system alternative |
| `members` | `guid[]` | `MoAdhocProhibGr.Members`; this is a collection, so the importer sorts and deduplicates its references. The group collection is also sorted by GUID. Members may be prohibitions, nested groups, or unresolved targets. |

Group membership and rationale describe authoring only. `HCLoader` still loads concrete prohibition
repositories independently of their groups, so group membership and group order add no parser
constraint. A group member GUID is not evidence that the referenced object loaded.

### `LexEntryInflType`

Tags a variant `LexEntry` as realizing a specific inflectional cell without an overt inflectional
affix (e.g. English "went" as the past-tense type of "go"). ← `LexEntryInflType`.

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `LexEntryInflType.Guid` |
| `name` | string | `CmPossibility.Name` (best analysis alternative) |
| `abbreviation` | string | `CmPossibility.Abbreviation` (best analysis alternative) |
| `glossPrepend` | string | `LexEntryInflType.GlossPrepend` (best analysis alternative). `HCLoader` omits it when it equals the literal sentinel `"***"` (HCLoader.cs:751-753) — `pg-fwdata` still carries the raw value; T3 must apply the same sentinel check. |
| `glossAppend` | string | `LexEntryInflType.GlossAppend`, same `"***"` sentinel convention |
| `slots` | `guid[]` | `LexEntryInflType.SlotsRC` — affix-template slots this irregular form should be treated as filling |
| `inflectionFeatures` | `FeatureStructure`, optional | `LexEntryInflType.InflFeatsOA`, when non-empty |

### `ParserParameters`

← the `<ParserParameters><HC>` XML block FieldWorks stores as a string on
`MorphologicalDataOA.ParserParameters`, parsed by `HCLoader`'s constructor (HCLoader.cs:92-112).

| Field | Type | LCM origin / default |
|---|---|---|
| `notOnClitics` | boolean | `<NotOnClitics>`. Default **`true`** when the `<HC>` element or this sub-element is absent (HCLoader.cs:95 — note the default-true polarity). |
| `acceptUnspecifiedGraphemes` | boolean | `<AcceptUnspecifiedGraphemes>`, default `false` |
| `noDefaultCompounding` | boolean | `<NoDefaultCompounding>`, default `false` |
| `deletionReapplications` | integer | `<HC><DelReapps>`, default `0`, omitted when `0`; C# `Morpher.DeletionReapplications` (extra analysis passes of deletion rules); negative source values are stored as `0` |
| `maxRoots` | integer, optional | `<HC><MaxRoots>` (not `<XAmple><MaxRoots>`), omitted when absent, which means C# `Morpher.MaxStemCount`'s default `2`; values below `1` are stored as `1`, which C# treats identically |
| `makePartialsFinal` | boolean | `<HC><MakePartialsFinal>`, default `false`, omitted when `false`; C# `Morpher.AlwaysEnforceFinalTemplates` (enforce final templates even when some morphemes are partial) |
| `mergeAnalyses` | boolean | `<HC><MergeAnalyses>`, default **`true`**, omitted when `true` (an older snapshot without the field reads as `true`); C# `Morpher.MergeEquivalentAnalyses` |
| `mergeMsas` | boolean | `<HC><MergeMSAs>`, default **`true`**, omitted when `true` (an older snapshot without the field reads as `true`); whether `HCParser.LoadParser` loads through `HCLoader.Load(cache, logger, out representativeMSAs)`, which loads one morpheme per group of equal MSAs (see `lexicon.msaEquality`) |
| `guessRoots` | boolean | `<HC><GuessRoots>`, default **`true`**, omitted when `true` (an older snapshot without the field reads as `true`); the `guessRoot` argument FieldWorks `HCParser` passes to `Morpher.ParseWord`: guess roots from lexical patterns when the lexicon finds nothing |
| `strata` | string, optional | The raw, unparsed `<Strata>` string (e.g. `"Morphology,(Clitics,Templates),Phonology"`). `HCLoader.ParseStrataString`'s comma/parenthesis tokenizer (HCLoader.cs:120-151) is compiler policy over this string; T3 re-parses it the same way. `None`/absent means the default stratum layout (`Morphology`, `Clitics`, `Surface`) applies. |
| `compoundRuleMaxApplications` | `{compoundRule: guid, maxApplications: integer}[]` | `<CompoundRules>`'s per-rule `maxApps` attribute, keyed by `MoCompoundRule` guid (HCLoader.cs:103-112). A compound rule with no entry here defaults to `maxApplications = 1` (HCLoader.cs:1894). |
| `compoundRuleBeforeCompounding` | `{compoundRule: guid, inflectBeforeCompounding: boolean, deriveBeforeCompounding: boolean, requireAffixedNonHead: boolean}[]` | the compound-rule options "Inflect before compounding" (FieldWorks LT-22721), "Derive before compounding" (our proposal, sillsdev/machine#676), and `requireAffixedNonHead` (opt-in: reject bare-root non-heads so every non-head must carry at least one affix; requires at least one of the other two); omitted when empty, each flag omitted when `false`. A compound rule with no entry has all off. Read from `<CompoundRules><CompoundRule guid inflectBeforeCompounding deriveBeforeCompounding requireAffixedNonHead>`, Boolean attributes beside `maxApps` (Motif writes them; FieldWorks does not store them yet): an absent attribute is false, `true` and `false` are parsed, any other value is false with an `INVALID_PARSER_PARAMETER` warning, setting `requireAffixedNonHead="true"` with both other options false warns (`INVALID_PARSER_PARAMETER`) and treats it as false, and a rule with both `inflectBeforeCompounding` and `deriveBeforeCompounding` off stores no entry. PanGloss honours them (divergence [143](divergences/143-compound-non-head-before-compounding.md)). `export-hc-xml` leaves the options out (hc.dll does not read them). |
| `affixRuleMaxApplications` | `{msa: guid, maxApplications: integer}[]` | `<HC><AffixRules><AffixRule guid maxApps>`, keyed by the representative affix MSA guid (lowercase hyphenated) and omitted when empty; loaded as the rule's HC `multipleApplication` (C# `AffixProcessRule.MaxApplicationCount`, default 1 at AffixProcessRule.cs:28). Read like FieldWorks PR #1263 (LT-22699): `guid` by `Guid.TryParse`, `maxApps` by `int.TryParse` (32-bit signed, whitespace and a sign allowed), then clamped to 1..10, so only counts 2..10 are stored. An unparsable guid or count (including 32-bit overflow) is skipped and the affix applies once; a repeated guid takes the last valid entry; an unknown or non-affix guid is ignored. PanGloss also warns (`INVALID_PARSER_PARAMETER`) for a skipped entry or a count above 10, which never changes a parse. A template-slot rule reaches count 2 only when a stratum rule applies between its two uses (a template walk fills each slot once); a Clitics-stratum rule caps like any rule. Search cost grows with the count; see the CHANGELOG entry. FieldWorks released builds do not read this key yet: divergence [135](divergences/135-affix-max-applications-honoured.md). |

## 6. `lexicon`

| Field | Type | LCM origin |
|---|---|---|
| `entries` | `LexEntry[]` | `LangProject.LexDbOA.Entries` |
| `msaEquality` | `{msa: guid, equalTo: guid[]}[]`, optional | liblcm `EqualsMsa` between the MSAs of one entry, computed by `pg-fwdata` from the raw records (it compares feature-structure detail `FeatureStructure` does not carry: `FsFeatStruc.Type`, feature disjunctions, `RefNumber`/`ValueState`, negated/disjunctive/open/shared values). `equalTo` lists, in `msas` order, every other MSA of the same class `c` for which `c.EqualsMsa(msa)` holds; an MSA it does not list equals no other. Absent means the snapshot was written before this extraction: the compiler then refuses a project with `mergeMsas` on and an entry with two same-class MSAs, since which of them FieldWorks merges is unknown (re-import). |

The `.fwdata` importer ignores `DoNotUseForParsing`, as FieldWorks' parsers do (divergence entry 121):
flagged entries keep all their forms, senses and MSAs. Snapshots written by 0.11.0 to 0.14.0 may carry
`doNotUseForParsing` load decisions and lack the flagged entries; re-import them.

### `LexEntry`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `LexEntry.Guid` |
| `citationForm` | `WsForm[]` | `LexEntry.CitationForm` |
| `lexemeMorphType` | `MorphType` | A convenience cache of `allomorphs[last].morphType` (the lexeme form is always ordered last — see `allomorphs` below). **Not** a distinct LCM property (LCM's `MorphType` lives on `MoForm`/allomorphs, not on `LexEntry`); provided because `HCLoader` repeatedly branches on exactly this value at the entry level (e.g. `ILexEntry.IsCircumfix()`, `HasValidRuleForm`, HCLoader.cs:517-534, both keyed off `entry.LexemeFormOA.MorphTypeRA`). |
| `allomorphs` | `Allomorph[]` | `AlternateFormsOS` **then** `LexemeFormOA` (HCLoader.cs:263: `entry.AlternateFormsOS.Concat(entry.LexemeFormOA)`) — this order matters for disjunctive-ordering semantics. |
| `msas` | `Msa[]` | `LexEntry.MorphoSyntaxAnalysesOC`, in the order of the `.fwdata` `objsur` list. An LCM owning collection is a hash set whose enumeration order is its insertion (load) order, and `HCLoader.RepresentativeMSA` takes the *first* equal, sense-bearing MSA in that order, so this order decides which MSA represents a merged group. |
| `senses` | `Sense[]` | `LexEntry.SensesOS`, in order |
| `entryRefs` | `EntryRef[]` | `LexEntry.EntryRefsOS` |

### `Allomorph`

Covers all three `MoForm` subclasses (`MoStemAllomorph`, `MoAffixAllomorph`, `MoAffixProcess`) in
one shape; fields specific to one kind are simply absent for the others.

| Field | Type | Applies to | LCM origin |
|---|---|---|---|
| `guid` | guid | all | `MoForm.Guid` |
| `morphType` | `MorphType` | all | `MoForm.MorphTypeRA` |
| `isAbstract` | boolean | all | `MoForm.IsAbstract` |
| `forms` | `WsForm[]` | stem, affix (empty for process-only) | `MoForm.Form`. May contain FieldWorks' lexical-pattern bracket notation for reduplication/underspecified segments (e.g. `[C][V]d`, `-[...]`) left verbatim — `HCLoader.IsLexicalPattern`/`Segment` (HCLoader.cs:2532-2571) parse that notation at compile time; T3 must do the same. |
| `environments` | `guid[]` | stem, affix | `MoStemAllomorph.PhoneEnvRC` / `MoAffixAllomorph.PhoneEnvRC`, guids into `phonology.environments` |
| `positions` | `guid[]` | affix (infixes) | `MoAffixAllomorph.PositionRS`, same object kind as `environments` (`HCLoader.GetAffixAllomorphEnvironments` concatenates the two, HCLoader.cs:1167-1170) |
| `stemName` | guid, optional | stem only | `MoStemAllomorph.StemNameRA` |
| `inflectionClasses` | `guid[]` | affix (both `MoAffixAllomorph` and `MoAffixProcess`) | `MoAffixForm.InflectionClassesRC` |
| `msEnvFeatures` | `FeatureStructure`, optional | affix (`MoAffixAllomorph`) | `MoAffixAllomorph.MsEnvFeaturesOA`, when non-empty (HCLoader.cs:1124-1128); resolves against `featureSystems.morphosyntactic` |
| `msEnvPartOfSpeech` | guid, optional | affix (`MoAffixAllomorph`) | `MoAffixAllomorph.MsEnvPartOfSpeechRA`. **Not currently read by `HCLoader`** — no reference found in `HCLoader.cs`; included for schema completeness since it's `msEnvFeatures`' direct sibling in the LCM model. T3 may ignore it. |
| `process` | `AffixProcess`, optional | `MoAffixProcess` only | see below |

### `AffixProcess`

Rule-based (non-concatenative) allomorph realization — ablaut, templatic morphology, etc.
← `MoAffixProcess.InputOS` / `.OutputOS` (`HCLoader.LoadAffixProcessAllomorph`, HCLoader.cs:
1334-1439).

| Field | Type | LCM origin |
|---|---|---|
| `input` | `PhonContext[]` | `MoAffixProcess.InputOS`. Each entry is one numbered "part" of the input, referenced positionally (1-based, list order) by `copyFromInput`/`modifyFromInput` in `output`. |
| `output` | `RuleMapping[]` | `MoAffixProcess.OutputOS`, in order |

`RuleMapping` (tagged: `kind`) — ← `MoRuleMapping`:

| Variant | Fields | LCM origin |
|---|---|---|
| `insertNaturalClass` | `naturalClass: guid` | `MoInsertNC.ContentRA` (a plain `IPhNaturalClass`, no variable constraints) |
| `copyFromInput` | `part: integer` (1-based) | `MoCopyFromInput.ContentRA` (`HCLoader` resolves via `ContentRA.IndexInOwner + 1`, HCLoader.cs:1383) |
| `insertSegments` | `text: string` | `MoInsertPhones.ContentRS` (`IPhTerminalUnit` sequence, concatenated to a string by `HCLoader`, HCLoader.cs:1388-1406) — a literal surface string, re-segmented downstream, same philosophy as `Environment.representation` |
| `modifyFromInput` | `part: integer`, `naturalClass: guid` | `MoModifyFromInput.ContentRA` (part index) / `.ModificationRA` (natural class), HCLoader.cs:1409-1419 |

### `Msa` (tagged: `kind: "stem" | "inflectional" | "derivational" | "unclassified"`)

| Variant | Fields | LCM origin |
|---|---|---|
| `stem` | `guid`, `partOfSpeech?`, `inflectionClass?`, `features?`, `exceptionFeatures[]`, `fromPartsOfSpeech[]`, `slots[]` | `MoStemMsa`. `inflectionClass` ← `InflectionClassRA` (`None` = use owning POS's `defaultInflectionClass`, HCLoader.cs:2625-2632); `exceptionFeatures` ← `ProdRestrictRC`; `fromPartsOfSpeech`/`slots` ← `FromPartsOfSpeechRC`/`SlotsRC` (only meaningful when this stem's allomorphs are clitic-type morph types — the same LCM class doubles as a clitic's "rule" MSA, `LoadCliticAffixProcessRule`, HCLoader.cs:1030-1046) |
| `inflectional` | `guid`, `partOfSpeech?`, `slots[]`, `features?`, `exceptionFeatures[]` | `MoInflAffMsa`. `slots` ← `SlotsRC` (empty ⇒ "partial", `HCLoader` sets `IsPartial = SlotsRC.Count == 0`, HCLoader.cs:982, and the rule applies outside any template, HCLoader.cs:889-890); `features` ← `InflFeatsOA`; `exceptionFeatures` ← `FromProdRestrictRC` |
| `derivational` | `guid`, `fromPartOfSpeech?`, `toPartOfSpeech?`, `fromFeatures?`, `toFeatures?`, `fromInflectionClass?`, `toInflectionClass?`, `fromExceptionFeatures[]`, `toExceptionFeatures[]`, `fromStemName?` | `MoDerivAffMsa` — direct field-for-field mapping of `FromPartOfSpeechRA`/`ToPartOfSpeechRA`/`FromMsFeaturesOA`/`ToMsFeaturesOA`/`FromInflectionClassRA`/`ToInflectionClassRA`/`FromProdRestrictRC`/`ToProdRestrictRC`/`FromStemNameRA` |
| `unclassified` | `guid`, `partOfSpeech?` | `MoUnclassifiedAffixMsa` |

### `Sense`

| Field | Type | LCM origin |
|---|---|---|
| `guid` | guid | `LexSense.Guid` |
| `gloss` | `WsForm[]` | `LexSense.Gloss` |
| `definition` | `WsForm[]` | `LexSense.Definition` |
| `msa` | guid, optional | `LexSense.MorphoSyntaxAnalysisRA` — a guid into **this same entry's** `msas` |

### `EntryRef` (tagged: `kind: "variant" | "complexForm"`)

Both kinds also carry `ref_type: "variant" | "complexForm"` (required) ← `LexEntryRef.RefType` (0, 1), FieldWorks' own classification. It is independent of `kind`, so a complex-form ref with no types is `kind: "variant"`, `ref_type: "complexForm"`. A `RefType` other than 0 or 1 raises an import warning (`FwdataUnrecognizedEnumValue`) and records `variant`. The fields of both kinds are snake_case on the wire.

← `LexEntryRef`, discriminated on whether `VariantEntryTypesRS` or `ComplexEntryTypesRS` was
populated (`pg-fwdata` picks `variant` when both are somehow non-empty, matching FieldWorks UI's
treatment of the two as mutually exclusive in practice).

| Variant | Fields | LCM origin |
|---|---|---|
| `variant` | `guid`, `component_lexemes: guid[]`, `variant_entry_types: guid[]` | `LexEntryRef` with `VariantEntryTypesRS` populated. `component_lexemes` ← `ComponentLexemesRS` (the main entry/sense this is a variant of — each guid may be a `LexEntry` **or** a `LexSense`, LCM's `CmObject` union; resolvers must check both `lexicon.entries` and each entry's `senses`). `variant_entry_types` ← `VariantEntryTypesRS` — each guid may be a plain `LexEntryType` or a `morphology.lexEntryInflTypes` guid (`HCLoader.GetInflTypes`'s `as ILexEntryInflType` downcast, HCLoader.cs:657-679); `HCLoader.LoadLexEntries`/`LoadMorphologicalRules` walk exactly this shape when `entry.SensesOS.Count == 0` (HCLoader.cs:628-651, 852-871) to attach the variant's allomorphs to the *main* entry's MSAs. |
| `complexForm` | `guid`, `component_lexemes: guid[]`, `complex_entry_types: guid[]` | `LexEntryRef` with `ComplexEntryTypesRS` populated and `VariantEntryTypesRS` empty. `HCLoader` walks every entry ref of a sense-less entry as a variant source (HCLoader.cs:639-668), so the compiler builds a variant from it exactly as from a `variant` ref with no types. |

## 7. `conversionProvenance`

**Status:** `pg-fwdata` populates `sourceInventoryStatus`, `sourceCensus`, `sourceObjects`,
`graphToSnapshot`, `importLoadDecisions`, `importIssues` and `writingSystemsRead` on every `.fwdata`/`.fwbackup` import. Absent from a document entirely (every
snapshot written before this schema existed), it deserializes as `schemaVersion: 0` with
`sourceInventoryStatus: "unknown"` — `ConversionProvenance`'s `Default`, and never to be read as
"cleanly imported". Excluded from `Snapshot::grammar_hash`'s digest — that digest's semantic
fields are exactly `format`/`version`/`project`/`featureSystems`/`phonology`/`morphology`/`lexicon`
— so an edit here alone never invalidates a grammar-hash-keyed cache.

`graphToSnapshot`'s six sets form a pipeline, each a subset of the one before it:
`represented ⊆ selected ⊆ considered ⊆ authored ∪ synthesized`, and separately
`rejected ⊆ selected` with `represented ∩ rejected = ∅` (a selected item is always accounted for
by ending up in exactly one of `represented` or `rejected`, never both). `authored` is seeded once
from every tracked `<rt>` header the parser kept; an owner extractor adds `considered` when it
looks at a record, `selected` when it decides to use it, `represented` once the resulting snapshot
object is pushed, `rejected` (alongside an `importIssues` entry) when a selected record cannot be
represented, and `synthesized` for a value invented with no source record (e.g. a defaulted
`lexemeMorphType` when an entry has no usable allomorph). `authored` minus `considered` names
classes this crate's recorder does not yet reach; a non-empty difference is pinned as a named
ratchet test rather than left silent.

A `setting` identity (no owning guid) covers a parser-parameter field read straight from `<Uni>`
rather than from a tracked `<rt>` record: `ParserSetting` for `ActiveParser`,
`AcceptUnspecifiedGraphemes`, and each `XAmple.<Field>` the parser reads, and
`StrataConfiguration` for a present `Strata` string. A setting is `authored` only when its source
element is physically present; a malformed `XAmple` cap is `rejected` (non-fatal,
`invalid-parser-parameter`, `malformedSource`) reusing the same warning `pg-fwdata` already emits
for it, never a second one.

| Field | Type | Notes |
|---|---|---|
| `schemaVersion` | integer | `2` for a full document written by this build; `1` for the minimal stub `import --no-provenance` writes (keeps `sourceInventoryStatus`, `sourceCensus`, `importIssues` and `writingSystemsRead`, empties `sourceObjects`, `graphToSnapshot` and `importLoadDecisions`; compiles cleanly, preserves digest `complete`, and is rejected by `facts`); `0` reads as "no provenance was ever recorded". `Snapshot`'s own `format`/`version` envelope is unrelated. |
| `sourceInventoryStatus` | `"importedComplete" \| "importedWithFatalIssues" \| "synthetic" \| "unknown"` | Whether a real import produced this snapshot, and whether it completed cleanly. `"unknown"` at schema versions `1` or `2`, and any resolved status at version `0`, are impossible pairs — `ConversionProvenance::validate` rejects them. |
| `sourceCensus` | object | A raw tally of the source graph's object classes (`totalOccurrences`, `classOccurrences`, `unhandledClassOccurrences`, `orderedHeaderSha256`) — the denominator `graphToSnapshot`'s stages are measured against. `orderedHeaderSha256` is the lowercase-hex SHA-256 of `"{class}\t{guid}\n"` per `<rt>` header, concatenated in document order (every header, allowed and unknown classes alike). |
| `sourceObjects` | array | One row per raw `<rt>` occurrence in source order: ordinal, class name, raw GUID, canonical GUID when valid, whether the importer handles the class, tracked inventory kind when applicable, whether the streaming reader retained a record, and whether this occurrence repeats a GUID. An empty array is complete only at schema version `2` when the census total is also zero. |
| `graphToSnapshot` | object | Six `InventoryKey` sets — `authored`, `considered`, `selected`, `represented`, `rejected`, `synthesized` — one per conversion-pipeline stage. An `InventoryKey` is a `{ kind, identity }` pair; `identity` is one of `object` (a single guid), `attachment` (owner/target/role), `expansion` (owner/member guids/role), `synthetic` (a stable key for a compiler-created object with no authored guid), `setting` (a named source-wide setting), or `sourceOccurrence` (a source ordinal, class, raw GUID, and optional canonical GUID). |
| `importLoadDecisions` | array | Typed owner decisions at the import stage, including ordinary representation and known omissions such as disabled rules, unreferenced environments, objects from additional phoneme sets, missing GUIDs, and duplicate headers. Unrecorded decisions remain unknown in facts; they are never inferred from inventory-set differences. |
| `writingSystemsRead` | boolean, optional | `true` when the import read the writing system files whole, `false` when it could not. Absent means unknown. `import --digest` and `batch --analyses` report it as `complete`. |
| `importIssues` | array | Problems noticed while converting: `code`, `class` (`malformedSource \| invalidSource \| ambiguousSource \| unrepresentableForHc \| substrateUnresolvable \| migrationDifference`), an optional `source` pointer (`{ kind, id }`), `fatal`, and a human-readable `message`. `pg-fwdata` raises two fatal `invalidSource` codes from raw `<rt>` structure: `invalid-source.duplicate-guid` (a guid shared by two or more `<rt>` records, recognized or not — the first *recognized* record wins and every occurrence is named in the message) and `invalid-source.missing-guid` (a tracked/allowed-class `<rt>` record with no `guid` attribute — the record is dropped). |

## 8. `WsForm` (shared primitive)

```json
{ "ws": "en", "form": "dog" }
```

`ws` is a writing-system tag (ICU locale id), not a GUID — FieldWorks writing systems are
identified by tag, not object GUID, in the raw `.fwdata` XML itself (`AUni ws="..."` /
`AStr ws="..."` attributes). Used for every LCM `MultiUnicode`/`MultiString` field this format
carries.

## 9. What `Snapshot::validate()` checks (and doesn't)

`validate()` is a **light** structural check, not an exhaustive schema validator. It resolves:

- Feature-structure `feature`/`value` guids against the relevant `FeatureSystem`.
- Natural-class member-phoneme guids, and phoneme/natural-class/boundary/feature-constraint guids
  inside every `PhonContext` tree (rewrite/metathesis rules, affix-process input/output).
- Part-of-speech and inflection-class guids everywhere they're referenced (rewrite-rule RHS POS
  requirements, compound rules, MSAs, allomorphs).
- Environment/position/stem-name/affix-slot guids on allomorphs, MSAs, and affix templates.
- Ad-hoc-prohibition `primary`/`others` guids against the full set of allomorph/MSA guids across
  every entry.
- `Sense.msa` against the *same entry's* own `msas`.
- `EntryRef.component_lexemes` against every entry and sense guid in the document.
- Compound-rule `maxApps` and `compoundRuleBeforeCompounding` keys in `parserParameters` against `morphology.compoundRules`.
- `exceptionFeatures`/`fromExceptionFeatures`/`toExceptionFeatures` on MSAs and compound-rule
  constituent requirements, and `requiredRuleFeatures`/`excludedRuleFeatures` on a rewrite rule's
  RHS, against **either** `morphology.inflectionClasses` **or** `morphology.exceptionFeatures`
  (both are valid — `HCLoader.LoadMprFeatures`, HCLoader.cs:2610-2623, accepts either kind for
  the "rule feature" case; a guid resolving to neither is reported as dangling).

It deliberately does **not** check (because this format has no canonical registry to check
against):

- `EntryRef.variant_entry_types`/`complex_entry_types` — may reference either a `LexEntryInflType`
  or a plain `LexEntryType` possibility, the latter not enumerated anywhere in this format.
- The raw text inside `Environment.representation` and `RuleMapping::InsertSegments.text` — these
  are opaque strings re-tokenized by the compiler (T3), not structured references this crate can
  resolve.

## 10. Deferred / out of scope for this crate

- **The `MoMorphType` guid→`MorphType` mapping table.** The actual well-known GUID constants
  (`MoMorphTypeTags.kguidMorph*`) live in the compiled `SIL.LCModel` NuGet package, which is not
  vendored as source anywhere in the FieldWorks checkout available while writing this crate (only
  usage sites were found, e.g. `Src/LexText/ParserCore/HCLoader.cs` and
  `Src/LexText/ParserCore/HCParser.cs`; the constants' *definitions* are compiled, not source).
  Building and maintaining that mapping table is `pg-fwdata`'s (T2's) job — it's the component
  that actually reads raw `.fwdata` XML `class="MoMorphType"` records and their GUIDs.
- **Parsing/validating `Environment.representation` strings and reduplication bracket notation in
  `Allomorph.forms`.** Both are kept as opaque, FieldWorks-native syntax; `pg_grammar::compile`
  (T3) is the intended consumer and owns the tokenizer/parser for them, mirroring `HCLoader`'s own
  lazy, tolerant parsing (HCLoader.cs:2260-2457, 2532-2571).
- **`.fwdata` XML parsing itself, and everything in `HCLoader.cs` that constructs a HermitCrab
  runtime object graph (`Language`, `Stratum`, `Pattern<Word, ShapeNode>`, ...).** That belongs to
  `pg-fwdata` (T2, the extractor) and `pg_grammar::compile` (T3, the compiler) respectively; this
  crate only defines and (de)serializes the data contract between them.
