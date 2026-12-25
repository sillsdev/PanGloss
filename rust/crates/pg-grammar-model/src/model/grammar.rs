//! Strata, allomorph ownership, and the immutable top-level [`Grammar`].

use std::collections::BTreeSet;

use crate::chardef::CharDefTable;
use crate::featsys::PhonFeatureSystem;

use super::{
    AffixProcessRuleDef, AffixTemplateDef, AllomorphId, AllomorphSource, FamilyDef, LexEntryDef,
    LexEntryId, MRuleId, MorphRuleDef, MorphemeInfo, MprFeatureDef, MprGroup, MprId, NaturalClass,
    PRuleId, PhonRuleDef, SkippedAllomorphPart, SkippedClassMember, SkippedPatternNode,
    SkippedPhonRule, StemNameDef, StratumId, SynFeatureSystem, TableId, TemplateId,
};

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum MorphRuleOrder {
    Linear,
    Unordered,
}

/// `<Stratum>` → C# `Stratum`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct StratumDef {
    pub name: Option<String>,
    pub table: TableId,
    pub mrule_order: MorphRuleOrder,
    /// Ordered per the `phonologicalRules` attribute.
    pub prules: Vec<PRuleId>,
    /// Ordered per the `morphologicalRules` attribute.
    pub mrules: Vec<MRuleId>,
    pub templates: Vec<TemplateId>,
    pub entries: Vec<LexEntryId>,
}

/// One allomorph registry record: who owns an `AllomorphId`.
#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum AllomorphOwner {
    /// `entries[e].allomorphs[i]`.
    Root(LexEntryId, u16),
    /// `mrules[r]` (an AffixProcess rule), `allomorphs[i]`.
    Affix(MRuleId, u16),
}

/// The complete immutable grammar (plan §6.1 grammar tier): built once by the loader,
/// wrapped in `Arc` behind the FFI, `Send + Sync`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Grammar {
    pub name: Option<String>,
    /// The phonological (segment-domain) symbolic feature system. Resolves every
    /// `crate::featsys::FlatIndex` appearing in natural-class feature constraints,
    /// alpha-variable feature references, and simple contexts. Owned here because — as in the
    /// C# `Language` — the character-definition tables and phonetic patterns are only
    /// interpretable against it, and downstream crates (pg-fst pattern compile, pg-rules) need
    /// it alongside the tables. Built by the loader's phonology pass.
    pub phon_features: PhonFeatureSystem,
    /// Character-definition tables in document order; `TableId` indexes this `Vec`. Resolves
    /// every `crate::chardef::CharDefId` in natural-class segment lists, `SegmentedText`
    /// shapes, and `PatternNode::CharDef` nodes.
    pub char_tables: Vec<CharDefTable>,
    pub syn_features: SynFeatureSystem,
    /// Grammar-tier interner for all syntactic-domain tree feature structures. Every `FsId`
    /// in these tables resolves here. `FsId` of the empty FS is interned first (id 0).
    pub fs_interner: pg_featstruct::Interner<pg_featstruct::FeatureStruct>,
    pub mpr_names: Vec<String>,
    /// Authored identities parallel to `Self::mpr_names` and indexed by `MprId`.
    pub mpr_features: Vec<MprFeatureDef>,
    pub mpr_groups: Vec<MprGroup>,
    /// `<StemNames><StemName>` (W5), in document order; `StemNameId` indexes this `Vec`.
    pub stem_names: Vec<StemNameDef>,
    /// `<Families><Family>` (W5), in document order; `FamilyId` indexes this `Vec`.
    pub families: Vec<FamilyDef>,
    pub natural_classes: Vec<NaturalClass>,
    pub morphemes: Vec<MorphemeInfo>,
    pub allomorph_owners: Vec<AllomorphOwner>,
    /// Source MoForm identities parallel to `allomorph_owners`.
    pub allomorph_sources: Vec<AllomorphSource>,
    pub prules: Vec<PhonRuleDef>,
    /// Phonological rules of the source that never became a `prules` entry, so a reader of the grammar can see what is absent.
    pub skipped_prules: Vec<SkippedPhonRule>,
    /// Natural-class members an HC XML load dropped because the definition they name was skipped for a duplicate representation.
    pub skipped_class_members: Vec<SkippedClassMember>,
    /// Phonological-rule pattern nodes an HC XML load dropped because they name a skipped definition or a dropped class.
    pub skipped_pattern_nodes: Vec<SkippedPatternNode>,
    /// Allomorph environments and allomorphs an HC XML load dropped for the same reason.
    pub skipped_allomorph_parts: Vec<SkippedAllomorphPart>,
    pub mrules: Vec<MorphRuleDef>,
    pub templates: Vec<AffixTemplateDef>,
    pub entries: Vec<LexEntryDef>,
    pub strata: Vec<StratumDef>,
    /// C# `Morpher.DeletionReapplications`: extra analysis passes of each deletion/narrowing/expansion rewrite subrule. FieldWorks reads it from `<HC><DelReapps>`; `<HermitCrabInput>` XML cannot carry it, so it is 0 there.
    pub deletion_reapplications: u32,
    /// C# `Morpher.MaxStemCount`, the default for `pg_parse::Morpher`'s own cap. FieldWorks reads it from `<HC><MaxRoots>`; `<HermitCrabInput>` XML cannot carry it, so it is C#'s constructor default 2 there.
    pub max_stem_count: u32,
    /// C# `Morpher.AlwaysEnforceFinalTemplates`, the default for `pg_parse::Morpher`'s own policy. FieldWorks reads it from `<HC><MakePartialsFinal>`; `<HermitCrabInput>` XML cannot carry it, so it is `false` there.
    pub always_enforce_final_templates: bool,
    /// C# `Morpher.MergeEquivalentAnalyses`, the default for `pg_parse::Morpher`'s own policy. FieldWorks reads it from `<HC><MergeAnalyses>`; `<HermitCrabInput>` XML cannot carry it, so it is `true` there.
    pub merge_equivalent_analyses: bool,
    /// FieldWorks `HCLoader`'s `representativeMSAs` under `<HC><MergeMSAs>`: each MSA guid the
    /// loader looked up that was loaded as a different, equal MSA of its entry, mapped to that
    /// representative. Analyses name the representative, so a stored or requested MSA guid is
    /// mapped through this before comparing. Empty when merging is off or nothing merged.
    pub representative_msas: std::collections::BTreeMap<String, String>,
    /// Each authored sense GUID mapped to the entry GUID that owns it and the MSA GUID it points at (`LexSense.MorphoSyntaxAnalysisRA`), so a request can address a sense. Empty for a grammar with no authored senses (HC XML). A sense with no MSA is absent.
    pub sense_msas: std::collections::BTreeMap<String, (String, String)>,
    /// Non-empty authored gloss per sense GUID in the default analysis writing system, parallel to `sense_msas`. Empty for HC XML grammars.
    pub sense_glosses: std::collections::BTreeMap<String, String>,
    /// Non-empty authored citation form per entry GUID in the default vernacular writing system. Empty for HC XML grammars.
    pub entry_citation_forms: std::collections::BTreeMap<String, String>,
    /// Multi-WS display-only lexicon catalog for `lexiconSearch` and `lexiconEntry`. `None` for HC XML grammars and older packs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lexicon_catalog: Option<crate::catalog::CatalogLexicon>,
    /// The `guessRoot` argument the project's host passes to C# `Morpher.ParseWord`. FieldWorks reads it from `<HC><GuessRoots>` (default `true`); `<HermitCrabInput>` XML cannot carry it, and the C# `hc` tool parses with `guessRoot = false`, so it is `false` there.
    pub guess_roots: bool,
    /// Kinds of source object the compiler rejected, so a reader knows a reference to a class, environment, feature or rule may have been dropped rather than never made. Empty for HC XML, which records its drops in the `skipped_*` fields.
    pub rejected_kinds: std::collections::BTreeSet<pg_snapshot::InventoryKind>,
    /// FieldWorks environment GUIDs an allomorph names (as environment or position) that no `EnvironmentDef::source` carries: the compiler built them into patterns or dropped them, so no environment object stands for them. Empty for HC XML.
    pub unplaced_environments: std::collections::BTreeSet<String>,
    /// Two natural classes of the source share a name (the abbreviation environment tokens resolve a class by, the first winning), counted before the compiler drops or compacts any class. False for HC XML, whose classes are all kept.
    pub class_names_collide: bool,
}

/// Why [`Grammar::allomorph_by_xml_key`] found no single allomorph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllomorphKeyError {
    /// No allomorph carries the key (an empty key is never carried).
    Missing,
    /// Several allomorphs carry the key, in registry order; the loader's own index keeps only the last.
    Duplicate(Vec<AllomorphId>),
}

impl Grammar {
    /// Reduces excess capacity in the large, long-lived lexical registries and their rows.
    ///
    /// This preserves all values and IDs; it is intended for use once grammar assembly is complete.
    pub fn shrink_to_fit(&mut self) {
        self.morphemes.shrink_to_fit();
        self.allomorph_owners.shrink_to_fit();
        self.allomorph_sources.shrink_to_fit();
        self.entries.shrink_to_fit();
        for entry in &mut self.entries {
            entry.allomorphs.shrink_to_fit();
            for allomorph in &mut entry.allomorphs {
                allomorph.environments.shrink_to_fit();
                allomorph.co_occurrence.shrink_to_fit();
                allomorph.properties.shrink_to_fit();
            }
        }
        for morpheme in &mut self.morphemes {
            morpheme.properties.shrink_to_fit();
            morpheme.co_occurrence.shrink_to_fit();
        }
    }

    /// The XML id of allomorph `id`: the author's grammar.xml id for an XML grammar, an opaque per-grammar key for a snapshot-compiled one (never store it). `None` when `id` is not in the registry or its XML carried no `id`.
    pub fn allomorph_xml_key(&self, id: AllomorphId) -> Option<&str> {
        let key = match *self.allomorph_owners.get(id.0 as usize)? {
            AllomorphOwner::Root(entry, i) => {
                &self
                    .entries
                    .get(entry.0 as usize)?
                    .allomorphs
                    .get(i as usize)?
                    .xml_key
            }
            AllomorphOwner::Affix(rule, i) => {
                &self
                    .mrules
                    .get(rule.0 as usize)?
                    .affix_allomorphs()?
                    .get(i as usize)?
                    .xml_key
            }
        };
        (!key.is_empty()).then_some(key.as_str())
    }

    /// The allomorph whose XML id is `key` (opaque and per-grammar for a snapshot-compiled grammar); a key shared by several allomorphs is an error, not a pick.
    pub fn allomorph_by_xml_key(&self, key: &str) -> Result<AllomorphId, AllomorphKeyError> {
        let hits: Vec<AllomorphId> = (0..self.allomorph_owners.len() as u32)
            .map(AllomorphId)
            .filter(|&id| self.allomorph_xml_key(id) == Some(key))
            .collect();
        match hits.as_slice() {
            [] => Err(AllomorphKeyError::Missing),
            [one] => Ok(*one),
            _ => Err(AllomorphKeyError::Duplicate(hits)),
        }
    }

    /// The MSA guid FieldWorks loads in place of `msa_guid` (`ParseAnalysis.RepresentativeMSA`), itself when none.
    pub fn representative_msa<'a>(&'a self, msa_guid: &'a str) -> &'a str {
        self.representative_msas
            .get(msa_guid)
            .map_or(msa_guid, String::as_str)
    }

    /// C# `MorphemicMorphologicalRule.GetIsCliticRule()`: the authored `isCliticRule`, else whether
    /// the rule's owning stratum is named exactly `Clitics` (the name FieldWorks' `HCLoader` gives
    /// its clitic stratum). A clitic rule is exempt from the final/non-final template gates and
    /// leaves the word's template state untouched in both directions.
    pub fn affix_rule_is_clitic(&self, rule: &AffixProcessRuleDef) -> bool {
        // PORT-CORRESPONDENCE: a rule with no owning stratum (`Stratum == null`) is not a clitic.
        rule.is_clitic_rule.unwrap_or_else(|| {
            self.morphemes
                .get(rule.morpheme.0 as usize)
                .and_then(|m| self.strata.get(m.stratum.0 as usize))
                .and_then(|sd| sd.name.as_deref())
                == Some("Clitics")
        })
    }

    /// C# `Morpher.IsBlockingStratum`: a stratum with phonological rules, or the last stratum
    /// `admitted` accepts. A non-blocking stratum hands its words on without closing them off, so
    /// template state crosses it in both directions.
    pub fn is_blocking_stratum(
        &self,
        stratum: StratumId,
        admitted: impl Fn(StratumId) -> bool,
    ) -> bool {
        if !self.strata[stratum.0 as usize].prules.is_empty() {
            return true;
        }
        (0..self.strata.len())
            .rev()
            .map(|i| StratumId(i as u8))
            .find(|&s| admitted(s))
            == Some(stratum)
    }

    /// Unicode scalars recognized by the character tables referenced by this grammar's strata.
    pub fn orthographic_characters(&self) -> BTreeSet<char> {
        let tables: BTreeSet<_> = self.strata.iter().map(|stratum| stratum.table).collect();
        tables
            .into_iter()
            .filter_map(|table| self.char_tables.get(table.0 as usize))
            .flat_map(CharDefTable::orthographic_characters)
            .collect()
    }

    /// Resolve a dense MPR id to its stable authored identity and current display label.
    #[inline]
    pub fn mpr_feature(&self, id: MprId) -> Option<&MprFeatureDef> {
        self.mpr_features.get(id.0 as usize)
    }
}
