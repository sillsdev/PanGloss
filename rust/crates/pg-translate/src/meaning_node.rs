//! Scoped, recursive, language-independent `MeaningNode` IR and realizer contracts.

use pg_grammar_model::sem_op::{
    SemAspect, SemCase, SemClauseLink, SemClusivity, SemDefiniteness, SemDegree, SemGender,
    SemNumber, SemOp, SemOpSource, SemPerson, SemTense,
};
use serde::Serialize;

#[cfg(feature = "schema")]
fn sem_enum_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "string"
    })
}

#[cfg(feature = "schema")]
fn sem_opt_enum_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": ["string", "null"]
    })
}

#[cfg(feature = "schema")]
fn sem_vec_enum_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "array",
        "items": { "type": "string" }
    })
}

/// Gloss-independent lexical identity of a head morpheme or matched complex form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexHead {
    pub entry: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa: Option<String>,
    /// Opaque sense id (not gloss text), when resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sense_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complex_form_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_proper_name: bool,
    /// Present only for unparsed `#1879` `name: true` fallback or runtime-supplied stems.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_key: Option<String>,
}

/// Grammatical person/number/gender/clusivity bundle on an `ArgSlot`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PersonSpec {
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub person: Option<SemPerson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub number: Option<SemNumber>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub gender: Option<SemGender>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub clusivity: Option<SemClusivity>,
}

impl PersonSpec {
    pub fn is_empty(&self) -> bool {
        self.person.is_none()
            && self.number.is_none()
            && self.gender.is_none()
            && self.clusivity.is_none()
    }
}

/// Argument slot holding a pronoun bundle or an embedded `MeaningNode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "slot", content = "value", rename_all = "kebab-case")]
pub enum ArgSlot {
    Pron(PersonSpec),
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    Node(Box<MeaningNode>),
}

/// Clause participant frame (Bybee's outer agreement layer).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Arguments {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<ArgSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patient: Option<ArgSlot>,
    /// Recipient / benefactive (used by `APPL` and ditransitive verbs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<ArgSlot>,
    /// Ergative/absolutive slots retained unmapped until alignment realization is added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub erg: Option<ArgSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abs: Option<ArgSlot>,
    /// Direct/inverse flip: when true, realization swaps `actor` and `patient` roles.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inverse: bool,
}

/// Syntactic pivot / symmetrical voice selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Pivot {
    #[default]
    Actor,
    Patient,
    Passive,
    ImpersonalPassive,
    Reflexive,
    Reciprocal,
    Antipassive,
    Middle,
    Locative,
    Instrumental,
    Benefactive,
    Goal,
    Circumstantial,
    Stative,
}

/// Valence-changing operations inside `Predicate::Valency` (innermost verbal layer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ValencyOp {
    Causative,
    Applicative,
    Reciprocal,
    Reflexive,
    Passive,
}

/// Derivational category/meaning transforms on `NomHead`, `ModHead`, or `Predicate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub enum DerivationOp {
    Caus,
    Appl,
    Pass,
    Refl,
    Recp,
    Nmlz,
    AgentNmlz,
    InstrumentNmlz,
    ActionNmlz,
    PlaceNmlz,
    Vblz,
    Adjz,
    Advz,
    Relativizer,
    Inf,
    Ptcp,
    PrsPtcp,
    PstPtcp,
    Ger,
    Dim,
    Aug,
    Ord,
    Priv,
    Assoc,
    /// Category change known only from `MoDerivAffMsa.{from,to}_part_of_speech`.
    PosShift {
        from: PosCat,
        to: PosCat,
    },
}

/// Predicate core of a `ClauseNode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Predicate {
    Lex {
        head: LexHead,
    },
    /// Copular predicate keeping `Nominal.owner` distinct from `ClauseNode.args.actor`.
    Copula {
        inner: Box<MeaningNode>,
    },
    /// Valence-wrapped predicate (supports Mirror-Principle inside-out nesting).
    Valency {
        op: ValencyOp,
        inner: Box<Predicate>,
        piece: usize,
    },
    /// Derived verb predicate (`N->V`, `Adj->V`, or `PosShift`).
    Derived {
        op: DerivationOp,
        inner: Box<MeaningNode>,
        piece: usize,
    },
}

/// Core mood (distinct from outer `ModalOp` / `EvidOp` wrappers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CoreMood {
    Indicative,
    Imperative,
    Subjunctive,
    Conditional,
    Optative,
    Jussive,
    Irrealis,
    Infinitive,
}

/// Clause-level aspect/tense/core-mood/polarity/question (Bybee middle layers).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TamPol {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_vec_enum_schema"))]
    pub aspects: Vec<SemAspect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub tense: Option<SemTense>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mood: Option<CoreMood>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub negated: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub question: bool,
}

/// Finite or non-finite verbal/copular clause node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClauseNode {
    pub pred: Box<Predicate>,
    pub pivot: Pivot,
    pub args: Arguments,
    pub tam: TamPol,
    /// Number attached without a role letter (merged into `actor` when present, else imperative/loose).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub loose_number: Option<SemNumber>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub loose_clusivity: Option<SemClusivity>,
}

/// Head of a `NominalNode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum NomHead {
    Lex {
        head: LexHead,
    },
    Derived {
        op: DerivationOp,
        inner: Box<MeaningNode>,
        piece: usize,
    },
}

/// Nominal node (nouns, proper names, nominalizations, and relativized nominals).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct NominalNode {
    pub head: Box<NomHead>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub definiteness: Option<SemDefiniteness>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub number: Option<SemNumber>,
    /// Possessor (`ArgSlot` allows future whole-sentence NP possessors like "the king's house").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ArgSlot>,
    /// Stacked cases in inner-to-outer order (e.g. `[Locative, Ablative]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_vec_enum_schema"))]
    pub cases: Vec<SemCase>,
    /// Bare possessive marker without an overt possessor person.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub possessive_mark: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub loose_clusivity: Option<SemClusivity>,
}

/// Head of a `ModifierNode` (adjectives, adverbs, participles, ordinals).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ModHead {
    Lex {
        head: LexHead,
    },
    Derived {
        op: DerivationOp,
        inner: Box<MeaningNode>,
        piece: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ModifierNode {
    pub head: Box<ModHead>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_opt_enum_schema"))]
    pub degree: Option<SemDegree>,
    /// True when the modifier functions adverbially (`V->Adv`, `Adj->Adv`, converbs).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub adverbial: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ModalOp {
    Ability,
    Potential,
    Possibility,
    Obligation,
    Necessity,
    Permission,
    Prohibitive,
    Volitive,
    Dubitative,
    Speculative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum EvidOp {
    Evidential,
    Quotative,
    Reportative,
    Inferential,
    Deductive,
    Assumptive,
    Visual,
    NonVisual,
    Auditory,
    Sensory,
    Mirative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub enum DiscourseOp {
    Emphatic,
    Even,
    Only,
    Contrast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub enum DirOp {
    Ventive,
    Itive,
    Upward,
    Downward,
}

/// Outer semantic wrappers placed outside `Clause`, `Nominal`, or `Modifier`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "wrap", rename_all = "kebab-case")]
pub enum WrapOp {
    Modal {
        op: ModalOp,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        negated: bool,
    },
    Evidential {
        op: EvidOp,
    },
    ClauseLink {
        #[cfg_attr(feature = "schema", schemars(schema_with = "sem_enum_schema"))]
        link: SemClauseLink,
    },
    Connegative,
    Honorific,
    Deictic,
    Redup,
    Pluractional,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    Discourse {
        op: DiscourseOp,
    },
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    Directional {
        op: DirOp,
    },
    /// Outer negation wrapping a modal (`not + modal`).
    NegOuter,
}

/// Scoped, recursive, language-independent meaning tree grounded in Bybee's Relevance Hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "node", rename_all = "kebab-case")]
pub enum MeaningNode {
    Clause(ClauseNode),
    Nominal(NominalNode),
    Modifier(ModifierNode),
    Wrap {
        op: WrapOp,
        inner: Box<MeaningNode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        piece: Option<usize>,
    },
}

/// Normalized category read from `CatalogPos` (prefers `catalog_source_id`, then name/abbr).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum PosCat {
    Verb,
    Noun,
    ProperNoun,
    Adjective,
    Adverb,
    Numeral,
    Other,
}

/// Transition metadata read from `CatalogMsa.{from_part_of_speech, to_part_of_speech}`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MsaPosTransition {
    pub from: Option<PosCat>,
    pub to: Option<PosCat>,
}

/// Three-tier realization classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum RealizationTier {
    /// Core grammar rendered directly in natural English.
    Tier1Direct,
    /// Unmarked-in-English agreement/concord absorbed transparently (logged in `explain`).
    Tier2Transparent,
    /// Outer semantic operator rendered with a short wrapper or bounded parenthetical.
    Tier2Annotated,
    /// Unexpressed, unknown, conflicting, or unsupported construction -> honest `Literal` + `Uncertain`.
    Tier3Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ConcordNote {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece: Option<usize>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct AnnotationNote {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece: Option<usize>,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct UnconsumedOp {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece: Option<usize>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deriv_depth_exceeded: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ConflictKind {
    SlotValueMismatch,
    AmbiguousRole,
    CategoryMismatch,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    UnsupportedOp,
}

/// Named conflict fulfilling ADR 0034 ("both are named").
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct BuildConflict {
    pub kind: ConflictKind,
    /// Layer path, e.g. `"root"`, `"inner"`, `"wrap[0].inner"`.
    pub layer_path: String,
    pub piece_a: usize,
    pub msa_a: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece_b: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_b: Option<String>,
    pub detail: String,
}

/// Output of `realize::realize_node`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealizeResult {
    pub text: String,
    /// Worst (highest-numbered) tier encountered across all consumed ops.
    pub tier: RealizationTier,
    pub concord_absorbed: Vec<ConcordNote>,
    pub annotations: Vec<AnnotationNote>,
    pub unconsumed: Vec<UnconsumedOp>,
}

/// Gloss-free input for `node_builder::build_meaning_node`.
#[derive(Debug, Clone)]
pub struct NodePieceInput {
    pub place: usize,
    #[allow(dead_code)]
    pub entry: String,
    pub msa: String,
    pub kind: crate::Kind,
    pub position: Option<crate::Position>,
    pub ops: Vec<SemOp>,
    #[allow(dead_code)]
    pub sem_source: SemOpSource,
    #[allow(dead_code)]
    pub ambiguous: bool,
    pub pos_transition: MsaPosTransition,
    /// True when this piece is the secondary half of a paired circumfix.
    pub is_circumfix_pair_secondary: bool,
}

#[derive(Debug, Clone)]
pub struct NodeBuildInput {
    pub head: LexHead,
    pub head_pos: PosCat,
    /// Ordered pieces NOT covered by a complex form and NOT adjacent repeats.
    pub pieces: Vec<NodePieceInput>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeBuildOutput {
    pub node: MeaningNode,
    pub conflicts: Vec<BuildConflict>,
    pub concord_absorbed: Vec<ConcordNote>,
    /// Pieces whose `SemOp`s had no node representation (force Tier 3 `NotSaid`).
    pub unsupported_pieces: Vec<(usize, SemOp)>,
    /// True when two or more non-valence derivational affixes stacked beyond `MAX_DERIV_DEPTH`.
    pub deriv_depth_exceeded: Vec<usize>,
}

/// Gloss lookup seam passed only to the realizer (never to `node_builder`).
pub trait GlossLookup {
    fn gloss_of(&self, head: &LexHead) -> Option<String>;
}
