//! Morpheme records, co-occurrence rules, morphological rules, and output actions.

use pg_featstruct::FsId;

use super::{
    nonempty, AllomorphId, EnvironmentDef, MorphemeId, MprSet, PartRef, PartialMorphemeReason,
    Pattern, SegmentedText, SimpleContext, StemNameId, StratumId, TableId, VarTable,
};

/// Morpheme identity + display data shared by lexical entries and morphemic rules (C#
/// `Morpheme` base). `morph_id` is the `<MorphemeId>` element — the string the batch
/// signature prints; `xml_key` is the `id=` attribute — what other XML constructs reference.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MorphemeInfo {
    pub xml_key: String,
    /// Authored MSA identity, when this morpheme came from a source model with one.
    pub source_msa_guid: Option<String>,
    /// FieldWorks class for `source_msa_guid`, retained for source navigation.
    pub source_msa_class: Option<pg_snapshot::FwClass>,
    /// Authored lexical-entry inflection-type identity for variant-specific morphemes.
    pub source_infl_type_guid: Option<String>,
    /// The lexical entry this morpheme was built for, when it came from one. Output keys carry it so
    /// two morphemes that borrow one MSA (a variant and its main entry) keep distinct keys.
    pub owner: Option<MorphemeOwner>,
    pub morph_id: Option<String>,
    pub gloss: Option<String>,
    /// Which stratum owns this morpheme (C# `Morpheme.Stratum`).
    pub stratum: StratumId,
    pub properties: Vec<(String, String)>,
    /// `<MorphemeCoOccurrenceRules>` entries whose `primaryMorpheme` is this morpheme (C#
    /// `Morpheme.MorphemeCoOccurrenceRules`). Evaluated by `pg-rules::validity` alongside the
    /// per-allomorph `AllomorphCoOccurrenceRuleDef`s (plan W6, `Allomorph.
    /// CheckAllomorphConstraints`, Allomorph.cs:181-201).
    pub co_occurrence: Vec<MorphemeCoOccurrenceRuleDef>,
}

/// The owning lexical entry of a [`MorphemeInfo`], as the compiler keys its published outputs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MorphemeOwner {
    pub entry_guid: String,
    /// True for a variant stem, whose entry output key also carries its inflection type.
    pub keys_by_infl_type: bool,
}

/// Where FieldWorks places a source morph while walking parser annotations.
#[derive(Copy, Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SourceMorphPlacement {
    Append,
    InsertBeforeLast,
}

/// FieldWorks MoForm GUID provenance aligned with one compiled `AllomorphId`.
///
/// Ordinary allomorphs have one slot. Circumfix expansion has one slot for each source half, in
/// surface order. An empty vector or a `None` slot means that the source did not provide an
/// authoritative identity and cannot support the portable parse projection, unless `omitted` is
/// set for the intentional null-affix case.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AllomorphSource {
    /// Authoritative FieldWorks `MoForm.Guid` values; other XML identities are not substitutes.
    pub form_guids: Vec<Option<String>>,
    /// The authored form text of each slot of `form_guids`, with the affix marker its morph type implies (`-ak`, `ta-`); `None` when the source has no text. Words a report for an author; never an id.
    pub form_texts: Vec<Option<String>>,
    /// A null-affix rule is intentionally omitted by FieldWorks' `GetMorphs` projection.
    pub omitted: bool,
    pub placement: SourceMorphPlacement,
}

/// C# `MorphCoOccurrenceAdjacency` (`MorphCoOccurrenceRule.cs`).
#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum CoOccurrenceAdjacency {
    Anywhere,
    SomewhereToLeft,
    SomewhereToRight,
    AdjacentToLeft,
    AdjacentToRight,
}

/// `<MorphemeCoOccurrenceRule>` → C# `MorphemeCoOccurrenceRule` (`MorphCoOccurrenceRule<Morpheme>`).
/// Attached to the primary morpheme's `MorphemeInfo::co_occurrence` — C#'s `Morpheme.
/// MorphemeCoOccurrenceRules` is itself a per-morpheme collection (`XmlLanguageLoader.
/// LoadMorphemeCoOccurrenceRule`: `primaryMorpheme.MorphemeCoOccurrenceRules.Add(rule)`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MorphemeCoOccurrenceRuleDef {
    /// `type="require"` → `true`; `type="exclude"` (DTD default) → `false`.
    pub require: bool,
    pub others: Vec<MorphemeId>,
    pub adjacency: CoOccurrenceAdjacency,
    /// The FieldWorks `MoAdhocProhib` guid, when the rule came from a snapshot; `None` for HC XML, which gives these rules no id.
    pub source_guid: Option<String>,
}

/// `<AllomorphCoOccurrenceRule>` → C# `AllomorphCoOccurrenceRule` (`MorphCoOccurrenceRule<Allomorph>`).
/// Attached to the primary allomorph's `co_occurrence` field (`RootAllomorphDef`/
/// `AffixAllomorphDef`) — C#'s `Allomorph.AllomorphCoOccurrenceRules` is a per-*allomorph*
/// collection, distinct from the per-*morpheme* `MorphemeCoOccurrenceRuleDef` above (pinned by
/// `rust/conformance/cooccurrence/allomorph-basic`: two allomorphs of the same morpheme, only one
/// carrying the rule).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AllomorphCoOccurrenceRuleDef {
    pub require: bool,
    pub others: Vec<AllomorphId>,
    pub adjacency: CoOccurrenceAdjacency,
    /// The FieldWorks `MoAdhocProhib` guid, when the rule came from a snapshot; `None` for HC XML, which gives these rules no id.
    pub source_guid: Option<String>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum MorphRuleDef {
    AffixProcess(AffixProcessRuleDef),
    Compounding(CompoundingRuleDef),
    /// `<RealizationalRule>` → C# `RealizationalAffixProcessRule` (W5).
    Realizational(RealizationalRuleDef),
}

impl MorphRuleDef {
    /// `multipleApplication` cap (C# `MaxApplicationCount`), regardless of rule kind. `AffixProcess`
    /// and `Compounding` carry their own `max_apps: u16` (DTD default `1`); `RealizationalRule` has
    /// no such field or gate at all in C# (`RealizationalAffixProcessRule`/`SynthesisRealizational
    /// AffixProcessRule`/`AnalysisRealizationalAffixProcessRule` never reference `MaxApplicationCount`
    /// or check an unapplication count), so it reports `u16::MAX` — every real word's per-rule
    /// unapplication count is far below that, making the `apply_one_mrule` gate a practical no-op,
    /// matching C#'s unconditional application.
    pub fn max_apps(&self) -> u16 {
        match self {
            MorphRuleDef::AffixProcess(def) => def.max_apps,
            MorphRuleDef::Compounding(def) => def.max_apps,
            MorphRuleDef::Realizational(_) => u16::MAX,
        }
    }

    /// `blockable` attr (C# `Blockable`), regardless of rule kind — every rule kind that can
    /// synthesize a word gates `Word::CheckBlocking` on it (`SynthesisAffixProcessRule.cs:204`,
    /// `SynthesisCompoundingRule.cs:198`, `SynthesisRealizationalAffixProcessRule.cs:52`).
    pub fn blockable(&self) -> bool {
        match self {
            MorphRuleDef::AffixProcess(def) => def.blockable,
            MorphRuleDef::Compounding(def) => def.blockable,
            MorphRuleDef::Realizational(def) => def.blockable,
        }
    }

    /// The owning morpheme; compounding rules have none.
    pub fn morpheme(&self) -> Option<MorphemeId> {
        match self {
            MorphRuleDef::AffixProcess(def) => Some(def.morpheme),
            MorphRuleDef::Realizational(def) => Some(def.morpheme),
            MorphRuleDef::Compounding(_) => None,
        }
    }

    /// The authored rule name, trimmed; `None` when blank.
    pub fn authored_name(&self) -> Option<&str> {
        let name = match self {
            MorphRuleDef::AffixProcess(def) => def.name.as_deref(),
            MorphRuleDef::Realizational(def) => def.name.as_deref(),
            MorphRuleDef::Compounding(def) => def.name.as_deref(),
        };
        nonempty(name)
    }

    /// The rule's `AffixProcessAllomorph` list, for the two kinds that have one (`Compounding`
    /// rules have `CompoundingSubruleDef`s instead — a structurally different shape with head/
    /// non-head LHS pairs — so this returns `None` for them). Both `AffixProcess.allomorphs` and
    /// `Realizational.allomorphs` are `Vec<AffixAllomorphDef>` because C#'s `AffixProcessAllomorph`
    /// is literally the same class either rule owns (`LoadAffixProcessAllomorph` is the one loader
    /// method both `TryLoadAffixProcessRule` and `TryLoadRealizationalRule` call) — centralizing the
    /// lookup here is what lets `pg-rules::cache`/`pg-rules::validity` treat an `AllomorphOwner::
    /// Affix` entry uniformly regardless of which of the two rule kinds owns it.
    pub fn affix_allomorphs(&self) -> Option<&[AffixAllomorphDef]> {
        match self {
            MorphRuleDef::AffixProcess(def) => Some(&def.allomorphs),
            MorphRuleDef::Realizational(def) => Some(&def.allomorphs),
            MorphRuleDef::Compounding(_) => None,
        }
    }

    pub const fn health_kind_label(&self) -> &'static str {
        match self {
            Self::Compounding(_) => "compounding rule",
            Self::AffixProcess(_) => "affix-process rule",
            Self::Realizational(_) => "realizational rule",
        }
    }
}

/// `<RealizationalRule>` → C# `RealizationalAffixProcessRule` (W5). Unlike `AffixProcessRuleDef`,
/// there is no `partial`/`max_apps`/`out_syn_fs`/`obligatory_features`/`is_template_rule` — none of
/// those C# fields exist on `RealizationalAffixProcessRule` (verified against the class itself and
/// its `Synthesis`/`AnalysisRealizationalAffixProcessRule` companions: synthesis caps the rule at
/// one application per word; there is no `IsPartial`/`IsLastAppliedRuleFinal` interaction, no `ObligatorySyntacticFeatures`, no
/// `OutMprFeatures` application on synthesis either — see `pg_rules::morph`'s realizational doc for
/// the citation-by-citation diff against the regular affix path).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct RealizationalRuleDef {
    pub morpheme: MorphemeId,
    pub name: Option<String>,
    pub blockable: bool,
    /// `{head, foot}`-only requirement FS (no POS attribute on `<RealizationalRule>` — DTD has no
    /// `requiredPartsOfSpeech`; `XmlLanguageLoader.TryLoadRealizationalRule` never reads a POS
    /// attribute either).
    pub required_syn_fs: FsId,
    /// `<RealizationalFeatures>`, wrapped in the head feature (C#: `FeatureStruct.New().Feature
    /// (_headFeature).EqualTo(LoadFeatureStruct(realFeatElem, ...)).Value` — i.e. the loaded FS
    /// becomes the *value of* the head feature, not merged at the top level). Empty FS (not
    /// wrapped) if `<RealizationalFeatures>` is absent.
    pub real_fs: FsId,
    pub allomorphs: Vec<AffixAllomorphDef>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct AffixProcessRuleDef {
    pub morpheme: MorphemeId,
    pub name: Option<String>,
    pub blockable: bool,
    pub partial_reason: Option<PartialMorphemeReason>,
    /// `multipleApplication` attr; C# default `MaxApplicationCount = 1`.
    pub max_apps: u16,
    /// `{POS, head, foot}` requirement FS (interned; empty FS if nothing declared).
    pub required_syn_fs: FsId,
    /// Output FS priority-unioned onto the word on (un)application.
    pub out_syn_fs: FsId,
    /// `outputObligatoryFeatures` — syntactic features that must be present in the final
    /// word FS for a parse that used this rule.
    pub obligatory_features: Vec<pg_featstruct::FeatId>,
    /// `requiredStemName` (W5): the root allomorph applying this rule must carry this exact
    /// `StemName` (C# `AffixProcessRule.RequiredStemName`, gated in `SynthesisAffixProcessRule.cs:
    /// 107-120` by reference equality against `input.RootAllomorph.StemName`). `None` (the DTD
    /// default) never gates.
    pub required_stem_name: Option<StemNameId>,
    /// Subrules in document order (C# allomorph order = declaration order; first match wins
    /// on synthesis).
    pub allomorphs: Vec<AffixAllomorphDef>,
    /// `MorphemicMorphologicalRule.IsTemplateRule` (C# `MorphemicMorphologicalRule.cs:9`,
    /// `AffixTemplate.cs:39-50`): `true` iff any `AffixTemplateSlot` anywhere in the grammar
    /// references this rule. A load-time (not per-application) computation — set once after all
    /// strata/templates are loaded (`pg_grammar::load`'s post-pass), not re-derived per word.
    /// Gates `synth_affix`/`synth_affix_cached`'s two final/non-final-template-interaction checks
    /// (`SynthesisAffixProcessRule.cs:64-105`'s `!_rule.IsTemplateRule &&` guard on both): those
    /// checks exist to gate an *ordinary* rule applied after a template finished, not the
    /// template's own slot rules, which C# never subjects to them regardless of the word's
    /// `IsLastAppliedRuleFinal` state.
    pub is_template_rule: bool,
    /// The authored `isCliticRule` attribute (C# `MorphemicMorphologicalRule.IsCliticRule`);
    /// `None` when absent. Read it through `Grammar::affix_rule_is_clitic`, never directly: an
    /// absent value defers to the owning stratum's name.
    pub is_clitic_rule: Option<bool>,
}

impl AffixProcessRuleDef {
    pub fn is_partial(&self) -> bool {
        self.partial_reason.is_some()
    }
}

/// `<MorphologicalSubrule>` → C# `AffixProcessAllomorph`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct AffixAllomorphDef {
    /// Registry id (co-occurrence rules and morph records reference allomorphs).
    pub id: AllomorphId,
    /// The `<MorphologicalSubrule id="...">` attribute; empty when the XML carries none. From an XML grammar this is the grammar.xml id. A grammar compiled from a snapshot has no XML, so its keys are opaque (form guid(s) plus an occurrence count) and valid only within that one compiled grammar; never store them. Read it through `Grammar::allomorph_xml_key`.
    pub xml_key: String,
    pub environments: Vec<EnvironmentDef>,
    /// The `PhEnvironment` GUIDs this pass was built from, whichever side became pattern: the compiler puts a suffix's left side, a prefix's right side, an infix's both sides and a circumfix's inner sides into `lhs`, so `environments` alone does not name them. Empty for XML grammars and passes with no environment.
    pub env_guids: Vec<String>,
    /// `<AllomorphCoOccurrenceRule>`s whose `primaryAllomorph` is this subrule's allomorph
    /// (plan W6; the XML id C#'s `_allomorphs` dict keys AffixProcessAllomorphs by is the
    /// `<MorphologicalSubrule id="...">` attribute, not the owning rule's own id).
    pub co_occurrence: Vec<AllomorphCoOccurrenceRuleDef>,
    /// Head/foot requirement FS on the subrule itself (no POS at this level in C#).
    pub required_syn_fs: FsId,
    pub vars: VarTable,
    pub required_mpr: MprSet,
    pub excluded_mpr: MprSet,
    pub out_mpr: MprSet,
    pub redup_hint: ReduplicationHint,
    /// `MorphologicalInput` phonetic sequences, in order — the parts the RHS references.
    pub lhs: Vec<Pattern>,
    pub rhs: Vec<OutputAction>,
    pub properties: Vec<(String, String)>,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum ReduplicationHint {
    Prefix,
    Suffix,
    Implicit,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OutputAction {
    /// `<CopyFromInput index="..">`.
    Copy(PartRef),
    /// `<InsertSegments>`.
    InsertSegments {
        table: TableId,
        shape: SegmentedText,
    },
    /// `<ModifyFromInput index=".."><SimpleContext..>`.
    Modify(PartRef, SimpleContext),
    /// `<InsertSimpleContext>`.
    InsertContext(SimpleContext),
}

/// `<CompoundingRule>` → C# `CompoundingRule`. Not a morpheme (no `MorphemeId`).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CompoundingRuleDef {
    pub xml_id: String,
    /// ← the `MoCompoundRule` it was compiled from; `None` for a synthesized or HC-XML rule.
    pub source_guid: Option<String>,
    pub name: Option<String>,
    pub blockable: bool,
    pub max_apps: u16,
    /// FieldWorks LT-22721 "Inflect before compounding" (docs/divergences/143): the non-head may carry a non-final inflectional template. Default `false`; a `true` is dropped at load (the rule loads with it off, with a warning) until the engine honours it.
    pub inflect_before_compounding: bool,
    /// "Derive before compounding", our proposal (sillsdev/machine#676; docs/divergences/143): the non-head may carry derivational affixes. Default `false`; dropped like `inflect_before_compounding`.
    pub derive_before_compounding: bool,
    pub head_required_syn_fs: FsId,
    pub non_head_required_syn_fs: FsId,
    pub out_syn_fs: FsId,
    pub head_prod_restrictions_mpr: MprSet,
    pub non_head_prod_restrictions_mpr: MprSet,
    pub output_prod_restrictions_mpr: MprSet,
    pub obligatory_features: Vec<pg_featstruct::FeatId>,
    pub subrules: Vec<CompoundingSubruleDef>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CompoundingSubruleDef {
    pub vars: VarTable,
    pub required_mpr: MprSet,
    pub excluded_mpr: MprSet,
    pub out_mpr: MprSet,
    pub head_lhs: Vec<Pattern>,
    pub non_head_lhs: Vec<Pattern>,
    pub rhs: Vec<OutputAction>,
}
