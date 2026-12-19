//! Dense table-index newtypes and authored MPR feature definitions.

/// Index into `Grammar::strata`.
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct StratumId(pub u8);

/// Index into `Grammar::mrules` (all morphological rules, grammar-wide).
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct MRuleId(pub u32);

/// Index into `Grammar::prules` (all phonological rule definitions, grammar-wide).
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct PRuleId(pub u32);

/// Index into `Grammar::templates` (all affix templates, grammar-wide).
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct TemplateId(pub u32);

/// Index into `Grammar::entries` (all lexical entries, grammar-wide).
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct LexEntryId(pub u32);

/// Index into `Grammar::morphemes` — the unified morpheme registry. Both lexical entries
/// and morphemic morphological rules (affix process rules) are morphemes in C#; analysis
/// results are sequences of these ids, and the batch signature is
/// `join("+", morpheme.Id)` over them (M0-verified protocol).
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct MorphemeId(pub u32);

impl MorphemeId {
    /// P11 §4.4: the fabricated (guessed) root's morpheme has no `Grammar` table row — C#'s
    /// `LexEntry` is a fresh object, never registered anywhere. This sentinel stands in for it;
    /// every resolution site must special-case it (never index `Grammar::morphemes` with it).
    /// Content (id/gloss/join string) is delegated to `pg_rules::word::GuessedRoot::text`.
    pub const GUESSED: MorphemeId = MorphemeId(u32::MAX);
}

/// Index into `Grammar::allomorph_owners` — the unified allomorph registry (root allomorphs and
/// affix-process allomorphs), mirroring C#'s `_allomorphs` dictionary keyed by XML id.
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct AllomorphId(pub u32);

impl AllomorphId {
    /// P11 §4.4: the fabricated (guessed) root allomorph has no `Grammar` table row either (C#'s
    /// `RootAllomorph` fabricated by `Morpher.LexicalGuess`, never added to any stratum's trie or
    /// `_allomorphs` dict). Every id-resolution site (`allomorph_owners[..]` etc.) must
    /// special-case this sentinel and delegate to the guessed root's *pattern* allomorph instead
    /// (`pg_rules::word::GuessedRoot::pattern_allo`) — see that module's doc for the full list of
    /// resolution sites this sentinel forces.
    pub const GUESSED: AllomorphId = AllomorphId(u32::MAX);
}

/// Index into `Grammar::natural_classes`.
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct NatClassId(pub u32);

/// Index into `Grammar::stem_names` (`<StemNames><StemName>`, C# `StemName`).
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct StemNameId(pub u32);

/// Index into `Grammar::families` (`<Families><Family>`, C# `LexFamily`).
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct FamilyId(pub u32);

/// Index into `Grammar::char_tables`.
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct TableId(pub u16);

/// A rule-scoped alpha variable (index into the owning rule's `VarTable`).
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct VarId(pub u16);

/// Stable authored identity and current display label for one MPR feature. Indexed in the same
/// order as `Grammar::mpr_names`, so `MprId` remains the compact hot-path representation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MprFeatureDef {
    pub xml_id: String,
    pub name: String,
    pub abbreviation: Option<String>,
    pub description: Option<String>,
}

impl MprFeatureDef {
    /// An MPR feature with no separate abbreviation or description (as HC XML loads).
    pub fn plain(xml_id: String, name: String) -> Self {
        Self {
            xml_id,
            name,
            abbreviation: None,
            description: None,
        }
    }
}
