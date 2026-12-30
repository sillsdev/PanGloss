//! Versioned, append-only numeric semantic operations (`SemOp`) compiled from FieldWorks
//! features, catalog IDs, and standard tag tables.
//!
//! Discriminants are **append-only**: never renumber or remove an existing variant. Add new
//! variants at the end with the next unused numeric code.

use serde::{Deserialize, Serialize};

/// Schema version of the serialized `SemOp` IR emitted on `CatalogLexicon` and `--translate=ir`.
pub const IR_SCHEMA_VERSION: u16 = 1;

/// Participant role for person, number, gender, and clusivity operations.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemRole {
    Unspecified = 0,
    Who = 1,
    Whom = 2,
    Owner = 3,
    Erg = 4,
    Abs = 5,
}

/// Grammatical person.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemPerson {
    First = 1,
    Second = 2,
    Third = 3,
    ThirdProx = 4,
    ThirdObv = 5,
    Impersonal = 6,
}

/// Grammatical number.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemNumber {
    Singular = 1,
    Plural = 2,
    Dual = 3,
    Trial = 4,
    Paucal = 5,
}

/// Grammatical gender or animacy.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemGender {
    Masculine = 1,
    Feminine = 2,
    Neuter = 3,
    Animate = 4,
    Inanimate = 5,
    Human = 6,
}

/// First-person clusivity.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemClusivity {
    Inclusive = 1,
    Exclusive = 2,
}

/// Grammatical tense.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemTense {
    Past = 1,
    Present = 2,
    Future = 3,
    NonPast = 4,
    NonFuture = 5,
    RemotePast = 6,
    RecentPast = 7,
    HodiernalPast = 8,
    ImmediatePast = 9,
    NearFuture = 10,
    RemoteFuture = 11,
    FuturePerfect = 12,
    PastPerfect = 13,
    RelativePast = 14,
    RelativePresent = 15,
    RelativeFuture = 16,
    Preterite = 17,
}

/// Grammatical aspect.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemAspect {
    Perfect = 1,
    Progressive = 2,
    Habitual = 3,
    Perfective = 4,
    Imperfective = 5,
    Aorist = 6,
    Durative = 7,
    Punctual = 8,
    Stative = 9,
    Resultative = 10,
    Iterative = 11,
    Frequentative = 12,
    Inchoative = 13,
    Cessative = 14,
    Distributive = 15,
    Continuous = 16,
}

/// Mood, modality, and evidentiality.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemMood {
    Indicative = 1,
    Declarative = 2,
    Imperative = 3,
    Subjunctive = 4,
    Conditional = 5,
    Optative = 6,
    Jussive = 7,
    Interrogative = 8,
    Realis = 9,
    Irrealis = 10,
    Ability = 11,
    Potential = 12,
    Possibility = 13,
    Obligation = 14,
    Necessity = 15,
    Permission = 16,
    Prohibitive = 17,
    Volitive = 18,
    Dubitative = 19,
    Speculative = 20,
    Evidential = 21,
    Quotative = 22,
    Reportative = 23,
    Inferential = 24,
    Deductive = 25,
    Assumptive = 26,
    Visual = 27,
    NonVisual = 28,
    Auditory = 29,
    Sensory = 30,
    Mirative = 31,
    Connegative = 32,
}

/// Voice or Austronesian-style symmetrical focus/pivot.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemVoiceFocus {
    Actor = 1,
    Patient = 2,
    Passive = 3,
    ImpersonalPassive = 4,
    Reflexive = 5,
    Reciprocal = 6,
    Antipassive = 7,
    Middle = 8,
    Locative = 9,
    Instrumental = 10,
    Benefactive = 11,
    Goal = 12,
    Stative = 13,
    Circumstantial = 14,
}

/// Definiteness / specificity.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemDefiniteness {
    Definite = 1,
    Indefinite = 2,
    Specific = 3,
    NonSpecific = 4,
}

/// Nominal case.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemCase {
    Nominative = 1,
    Accusative = 2,
    Ergative = 3,
    Absolutive = 4,
    Genitive = 5,
    Dative = 6,
    Locative = 7,
    Ablative = 8,
    Allative = 9,
    Instrumental = 10,
    Comitative = 11,
    Illative = 12,
    Essive = 13,
    Vocative = 14,
    Benefactive = 15,
    Partitive = 16,
    Inessive = 17,
    Elative = 18,
    Translative = 19,
    Equative = 20,
    Abessive = 21,
    Oblique = 22,
    Attributive = 23,
    Possessive = 24,
}

/// Adjectival / adverbial comparison degree.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemDegree {
    Positive = 1,
    Comparative = 2,
    Superlative = 3,
}

/// Inter-clausal linking / subordination / switch-reference.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemClauseLink {
    Rel = 1,
    Conv = 2,
    Ss = 3,
    Ds = 4,
    Seq = 5,
    Sim = 6,
    Cond = 7,
    Purp = 8,
    Ger = 9,
}

/// Derivational and category-changing operations.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemDerivOp {
    Caus = 1,
    Appl = 2,
    Pass = 3,
    Refl = 4,
    Recp = 5,
    Nmlz = 6,
    AgentNmlz = 7,
    ActionNmlz = 8,
    Vblz = 9,
    Cop = 10,
    Inf = 11,
    Ptcp = 12,
    PrsPtcp = 13,
    PstPtcp = 14,
    Redup = 15,
    Pluractional = 16,
    Dim = 17,
    Aug = 18,
    Ord = 19,
    Priv = 20,
    Assoc = 21,
    Deic = 22,
    Hon = 23,
    InstrumentNmlz = 24,
    PlaceNmlz = 25,
    Adjz = 26,
    Advz = 27,
}

/// Agreement / class markers absorbed transparently when English does not mark them.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemConcord {
    NounClass = 1,
    Case = 2,
    Number = 3,
    Gender = 4,
    Animacy = 5,
    Definiteness = 6,
    Person = 7,
}

/// One typed semantic operation with a stable append-only numeric discriminant.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum SemOp {
    Person { role: SemRole, value: SemPerson } = 1,
    Number { role: SemRole, value: SemNumber } = 2,
    LooseNumber { value: SemNumber } = 3,
    Gender { role: SemRole, value: SemGender } = 4,
    Clusivity { role: SemRole, value: SemClusivity } = 5,
    LooseClusivity { value: SemClusivity } = 6,
    Tense { value: SemTense } = 7,
    Aspect { value: SemAspect } = 8,
    Mood { value: SemMood } = 9,
    Negation = 10,
    Affirmative = 11,
    Voice { value: SemVoiceFocus } = 12,
    Definiteness { value: SemDefiniteness } = 13,
    Case { value: SemCase } = 14,
    Degree { value: SemDegree } = 15,
    ClauseLink { value: SemClauseLink } = 16,
    Deriv { value: SemDerivOp } = 17,
    Concord { kind: SemConcord } = 18,
    Question = 19,
    Inverse = 20,
}

impl SemOp {
    /// Returns this variant's stable append-only numeric code.
    pub const fn code(self) -> u16 {
        match self {
            Self::Person { .. } => 1,
            Self::Number { .. } => 2,
            Self::LooseNumber { .. } => 3,
            Self::Gender { .. } => 4,
            Self::Clusivity { .. } => 5,
            Self::LooseClusivity { .. } => 6,
            Self::Tense { .. } => 7,
            Self::Aspect { .. } => 8,
            Self::Mood { .. } => 9,
            Self::Negation => 10,
            Self::Affirmative => 11,
            Self::Voice { .. } => 12,
            Self::Definiteness { .. } => 13,
            Self::Case { .. } => 14,
            Self::Degree { .. } => 15,
            Self::ClauseLink { .. } => 16,
            Self::Deriv { .. } => 17,
            Self::Concord { .. } => 18,
            Self::Question => 19,
            Self::Inverse => 20,
        }
    }
}

/// Which compile-time resolution step produced an MSA's `SemOp` bundle.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemOpSource {
    /// FieldWorks `CatalogSourceId` and/or `FsFeatStruc` features.
    FwCatalogId,
    /// Reserved (append-only) for FieldWorks `MoInflAffixSlot` role inference.
    FwSlot,
    /// Shipped POS-aware GOLD / UniMorph / Leipzig fallback table.
    StdTag,
    /// Optional flat compile-time override map (whole label → `Vec<Vec<SemOp>>`).
    OverrideMap,
    /// Could not be resolved to any `SemOp`.
    #[default]
    Unmapped,
}

/// Structured warning code emitted during compile-time `SemOp` resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SemWarningCode {
    UnmappedTag,
    UnknownCatalogId,
    UnknownFeature,
    UnknownSlot,
    MissingFwGloss,
    AmbiguousTag,
    UnsupportedDerivation,
}

/// Non-fatal compile-time diagnostic for semantic resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SemCompileWarning {
    pub code: SemWarningCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    pub message: String,
}

/// Compiled `SemOp` bundle stored per affix `CatalogMsa`.
///
/// Most affixes carry one alternative (`alternatives.len() == 1`). Syncretic or ambiguous labels
/// carry multiple alternatives and set `ambiguous = true`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CompiledMsaSemantics {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<Vec<SemOp>>,
    pub source: SemOpSource,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ambiguous: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmapped_reason: Option<SemWarningCode>,
}
