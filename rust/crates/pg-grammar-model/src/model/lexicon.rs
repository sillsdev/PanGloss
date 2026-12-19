//! Lexical entries, root allomorphs, stem names, families, and partial-morpheme identity.

use pg_featstruct::FsId;

use super::{
    AllomorphCoOccurrenceRuleDef, AllomorphId, EnvironmentDef, FamilyId, LexEntryId, MRuleId,
    MorphemeId, MprSet, SegmentedText, StemNameId,
};

/// `<LexicalEntry>` → C# `LexEntry`. Entries with zero loadable allomorphs are dropped
/// (C# `TryLoadLexEntry` returns false).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct LexEntryDef {
    /// Stable identity of the authored lexical entry. For HC XML this is `LexicalEntry@id`; for
    /// snapshot compilation it is the source `LexEntry.Guid`, not the MSA guid used by the
    /// morpheme registry.
    pub authored_id: String,
    /// Original FieldWorks `LexEntry.Guid` when compiled from a project snapshot. HC XML IDs are
    /// grammar-local and therefore leave this unset.
    pub source_guid: Option<String>,
    pub morpheme: MorphemeId,
    pub syn_fs: FsId,
    pub mpr: MprSet,
    pub partial_reason: Option<PartialMorphemeReason>,
    pub allomorphs: Vec<RootAllomorphDef>,
    /// `LexicalEntry@family` (W5): the `<Family>` this entry belongs to, if any (C# `LexEntry.
    /// Family`). `None` for every entry the DTD's `family` IDREF attribute omits.
    pub family: Option<FamilyId>,
    /// The FieldWorks lexeme morph type of the entry; `None` from HC XML, which carries none.
    pub lexeme_morph_type: Option<pg_snapshot::morphology::MorphType>,
}

impl LexEntryDef {
    /// True for a stem, bound stem or root; also true when the morph type is unknown, as in HC XML.
    pub fn is_root_morph(&self) -> bool {
        use pg_snapshot::morphology::MorphType;
        self.lexeme_morph_type
            .is_none_or(|m| matches!(m, MorphType::Stem | MorphType::BoundStem | MorphType::Root))
    }

    pub fn is_partial(&self) -> bool {
        self.partial_reason.is_some()
    }
}

/// `<Allomorph>` → C# `RootAllomorph`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct RootAllomorphDef {
    pub id: AllomorphId,
    /// The `<Allomorph id="...">` attribute; empty when the XML carries none. From an XML grammar this is the grammar.xml id. A grammar compiled from a snapshot has no XML, so its keys are opaque (form guid plus an occurrence count) and valid only within that one compiled grammar; never store them. Read it through `Grammar::allomorph_xml_key`.
    pub xml_key: String,
    /// The `<PhoneticShape>` segmented against the owning stratum's table at load
    /// (`Segments(table, str, true)`; an all-boundary shape throws `InvalidShape` in C# and
    /// drops the allomorph via the error handler).
    pub shape: SegmentedText,
    pub is_bound: bool,
    pub environments: Vec<EnvironmentDef>,
    /// `<AllomorphCoOccurrenceRule>`s whose `primaryAllomorph` is this allomorph (plan W6).
    pub co_occurrence: Vec<AllomorphCoOccurrenceRuleDef>,
    pub properties: Vec<(String, String)>,
    /// `Allomorph@stemName` (W5): the `<StemName>` this allomorph is restricted to (C#
    /// `RootAllomorph.StemName`). `None` for an unrestricted (default-fallback) allomorph.
    pub stem_name: Option<StemNameId>,
    /// P11 §4.2: C# `RootAllomorph`'s ctor classification (`RootAllomorph.cs:16-29`) — computed
    /// once at load, mirroring C#'s compute-once-at-construction (kept allocation-free at
    /// `Morpher`-build time). `true` iff any interior shape node has `flags.is_iterative()`, or
    /// (`flags.is_optional()` and `kind != NodeKind::Boundary`). A pattern allomorph is diverted
    /// into `Morpher.lexical_patterns` and excluded from the root trie (P11 chunk 2) rather than
    /// being a normal trie-indexed root.
    pub is_pattern: bool,
}

/// `<StemName>` → C# `StemName`. `regions` are `{POS, head}` feature structures built exactly
/// like `RequiredSyntacticFeatureStruct` (`XmlLanguageLoader.LoadStemName`: the `partsOfSpeech`
/// attribute, plus each `<Region>`'s optional `AssignedHeadFeatures`; `AssignedFootFeatures` is
/// dead here for the same reason `FootFeatures` is unsupported grammar-wide — see this module's
/// top doc).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct StemNameDef {
    pub xml_id: String,
    pub name: Option<String>,
    /// At least one region (C# ctor throws `ArgumentException` on an empty region list; the
    /// loader always supplies `<Regions><Region+>`, so this is never empty in practice).
    pub regions: Vec<FsId>,
}

/// `<Family>` → C# `LexFamily`. `entries` are populated in document order as `<LexicalEntry
/// family="...">` references are resolved (C# `family.Entries.Add(entry)`,
/// `XmlLanguageLoader.cs:463-465`) — **only** for entries that go on to load at least one
/// allomorph; an entry dropped for having zero loadable allomorphs is a documented, deliberately
/// unmatched C# edge case (see `try_load_lex_entry`'s doc) that this port does not reproduce.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct FamilyDef {
    pub name: Option<String>,
    pub entries: Vec<LexEntryId>,
}

/// Why FieldWorks marked a source analysis partial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PartialMorphemeReason {
    StemWithoutCategory,
    InflectionalAffixWithoutTemplateSlot,
    UnclassifiedAffix,
    /// HC-XML carries only a boolean `partial` marker for morphological rules, not its cause.
    Unspecified,
}

/// One typed member of the canonical partial-morpheme inventory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartialMorphemeIdentity {
    LexicalEntry {
        id: LexEntryId,
        reason: PartialMorphemeReason,
        authored_id: String,
        display_name: String,
        internal_id: String,
    },
    MorphologicalRule {
        id: MRuleId,
        reason: PartialMorphemeReason,
        authored_id: String,
        display_name: String,
        internal_id: String,
        rule_kind: &'static str,
    },
}

impl PartialMorphemeIdentity {
    pub fn authored_id(&self) -> &str {
        match self {
            Self::LexicalEntry { authored_id, .. }
            | Self::MorphologicalRule { authored_id, .. } => authored_id,
        }
    }

    pub fn display_name(&self) -> &str {
        match self {
            Self::LexicalEntry { display_name, .. }
            | Self::MorphologicalRule { display_name, .. } => display_name,
        }
    }

    pub fn internal_id(&self) -> &str {
        match self {
            Self::LexicalEntry { internal_id, .. }
            | Self::MorphologicalRule { internal_id, .. } => internal_id,
        }
    }

    pub fn rule_kind(&self) -> Option<&'static str> {
        match self {
            Self::LexicalEntry { .. } => None,
            Self::MorphologicalRule { rule_kind, .. } => Some(*rule_kind),
        }
    }

    pub fn reason(&self) -> PartialMorphemeReason {
        match self {
            Self::LexicalEntry { reason, .. } | Self::MorphologicalRule { reason, .. } => *reason,
        }
    }
}
