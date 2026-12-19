//! Immutable grammar runtime tables (plan §5.5) — the compile target of the XML loader and
//! the input to every downstream crate (pg-fst pattern compile, pg-rules, pg-parse).
//!
//! Faithful to the object model `XmlLanguageLoader.cs` constructs, flattened to id-indexed
//! tables: every cross-reference is a dense `u32`/`u16` newtype into a `Vec` on `Grammar`.
//! Ordering matters everywhere and mirrors the C# loader exactly: strata in document order,
//! a stratum's rules in the order of its `morphologicalRules`/`phonologicalRules` id-list
//! attributes (ids not found are silently skipped, as C# `TryGetValue` does), subrules in
//! document order, template slots in document order.
//!
//! ## v1 implemented surface (everything else must lint `Unsupported`, plan §8 layer 6)
//! Verified against all three reference grammars (Indonesian / Amharic / Sena), which contain
//! **zero** of: `RealizationalRule`, `StemName`, `Family` (with entries),
//! `MorphemeCoOccurrenceRule`, `AllomorphCoOccurrenceRule`, `FootFeatures`. `FootFeatures`
//! (language-level) lints as unsupported-v1 → managed fallback (the plan's pre-agreed §5.7 cut
//! line), never a silent wrong parse. Also linted: >63 symbols in any symbolic feature, `AlphaVariable` in an allomorph environment (C# would throw KeyNotFound there too —
//! the per-environment variable scope is always empty in `LoadAllomorphEnvironment`).
//!
//! `MetathesisRule` (phase 2, W4), `MorphemeCoOccurrenceRule`/`AllomorphCoOccurrenceRule`
//! (phase 2, W6): ported. `StemName`/`Family`/`RealizationalRule` (phase 2, W5, the
//! "realizational cluster"): ported — see `StemNameDef`, `FamilyDef`,
//! `RealizationalRuleDef` and `pg_rules::{validity, morph, stratum}`. No reference grammar
//! uses any of these five (still zero occurrences in Indonesian/Amharic/Sena), but they are
//! real, loadable, unlinted surface now.

use pg_featstruct::{FsId, SymbolBits};
use pg_shape::Shape;
use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::chardef::{CharDefId, CharDefTable};
use crate::featsys::{FlatIndex, PhonFeatureSystem};

// --- Id newtypes ---------------------------------------------------------------------------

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

pub use crate::mpr::{MprId, MprIds, MprSet};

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

mod display_name;
pub(crate) mod dump;
pub mod mpr_group;
#[cfg(test)]
mod mpr_set_tests;
pub mod partial_facts;
mod skipped;
pub use skipped::{
    SkippedAllomorphPart, SkippedClassMember, SkippedCompoundOption, SkippedPatternNode,
};

pub use crate::syn_pos::{PosDisplayInfo, PosInfo, SynFeatureSystem};

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SynFeature {
    pub xml_id: String,
    pub name: String,
    pub kind: SynFeatureKind,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum SynFeatureKind {
    /// Symbols as `(xml_id, name)` in declaration order; `default_symbol` is the index of the `defaultSymbol` attribute's symbol, if declared.
    Symbolic {
        symbols: Vec<(String, String)>,
        default_symbol: Option<u32>,
    },
    Complex,
}

impl SynFeatureSystem {
    /// Resolve a feature by XML id.
    pub fn feature_by_xml_id(&self, xml_id: &str) -> Option<pg_featstruct::FeatId> {
        self.features
            .iter()
            .position(|f| f.xml_id == xml_id)
            .map(|i| pg_featstruct::FeatId(i as u16))
    }

    /// Resolve a symbol of `feat` by XML id → its bit index.
    pub fn symbol_index(&self, feat: pg_featstruct::FeatId, symbol_xml_id: &str) -> Option<u32> {
        match &self.features.get(feat.0 as usize)?.kind {
            SynFeatureKind::Symbolic { symbols, .. } => symbols
                .iter()
                .position(|(id, _)| id == symbol_xml_id)
                .map(|i| i as u32),
            SynFeatureKind::Complex => None,
        }
    }

    /// The full-domain bitmask for `feat` (`pg_featstruct::full_mask(symbol count)`), i.e. every
    /// bit `pg_featstruct::ops::add` needs to detect a symbolic value that now allows every
    /// declared symbol (`SymbolicFeatureValue.HasAllSet`, `SymbolicFeatureValue.cs:134-137`) and
    /// so must be deleted rather than kept (`FeatureStruct.cs:499-500`). `Complex` features have
    /// no symbol domain of their own (their "all instantiated" test is nested-struct emptiness,
    /// not a bitmask), so they report `0`, which is never consulted by `add` for a `Complex`
    /// value.
    pub fn mask(&self, feat: pg_featstruct::FeatId) -> u64 {
        match &self.features[feat.0 as usize].kind {
            SynFeatureKind::Symbolic { symbols, .. } => {
                pg_featstruct::full_mask(symbols.len() as u32)
            }
            SynFeatureKind::Complex => 0,
        }
    }
}

// --- Patterns (authored AST; pg-fst compiles these at M2) -------------------------------------

/// A rule-scoped variable table (`<VariableFeatures>`): `VarId` → (name, phonological
/// feature). Alpha variables always range over *phonological* symbolic features
/// (`XmlLanguageLoader.LoadVariables` resolves against `PhonologicalFeatureSystem`).
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct VarTable {
    /// Indexed by `VarId.0`: `(xml_id, name, feature)`.
    pub vars: Vec<(String, String, FlatIndex)>,
}

impl VarTable {
    pub fn by_xml_id(&self, xml_id: &str) -> Option<VarId> {
        self.vars
            .iter()
            .position(|(id, _, _)| id == xml_id)
            .map(|i| VarId(i as u16))
    }
}

/// An `<AlphaVariable>` occurrence inside a `SimpleContext`: agree (+) or disagree (−) with
/// the binding of `var` for symbolic feature `feature`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AlphaVar {
    pub feature: FlatIndex,
    pub var: VarId,
    /// `polarity="plus"` (default) → true.
    pub plus: bool,
}

/// A `<SimpleContext>`: a natural-class constraint plus alpha-variable agreements.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SimpleContext {
    pub nat_class: NatClassId,
    pub vars: Vec<AlphaVar>,
}

/// One node of an authored phonetic pattern (C# `PatternNode<Word, ShapeNode>` tree as built
/// by `LoadPatternNodes`/`LoadPhoneticTemplate`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PatternNode {
    /// `<SimpleContext>` → constraint on a shape node's phonological features.
    Context(SimpleContext),
    /// `<Segment>`/`<BoundaryMarker>` → constraint carrying that char def's feature struct (match = feature unifiability, not char-def identity).
    CharDef(CharDefId),
    /// `<OptionalSegmentSequence min max>`; `max == None` means unbounded (C# −1).
    Quantifier {
        min: u32,
        max: Option<u32>,
        children: Vec<PatternNode>,
    },
    /// `<Segments><PhoneticShape>` → a group of per-node constraints from segmenting the shape string against `table`, boundary nodes included.
    Segments {
        table: TableId,
        shape: SegmentedText,
    },
    /// `initialBoundaryCondition`/`finalBoundaryCondition` on a `<PhoneticTemplate>` → a left/right side anchor constraint.
    Anchor(AnchorSide),
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum AnchorSide {
    Left,
    Right,
}

/// A pre-segmented phonetic shape string (C# `Segments`): the original text plus the shape
/// produced by segmenting it against a char-def table at load time (so segmentation errors
/// surface at load, exactly like the C# `Segments` ctor).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SegmentedText {
    pub text: String,
    pub shape: Shape,
}

/// An authored pattern: an ordered node sequence, optionally named (LHS parts of
/// morphological rules are named "1", "2", … / "head_1", … in C#; here the name is the
/// `PartRef` the RHS uses to reference the captured span).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Pattern {
    pub nodes: Vec<PatternNode>,
}

/// Reference to a captured LHS part from a morphological RHS action. C# names parts
/// `"{prefix}{i}"` with 1-based `i`; here 0-based indices into the respective LHS lists.
#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum PartRef {
    /// Affix-process LHS part (`MorphologicalInput` sequence `index`).
    Input(u16),
    /// Compounding head LHS part.
    Head(u16),
    /// Compounding non-head LHS part.
    NonHead(u16),
}

// --- Natural classes ---------------------------------------------------------------------------

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct NaturalClass {
    pub xml_id: String,
    pub name: Option<String>,
    /// The class's full Name in the analysis writing system, when the source keeps one apart from `name`; `None` otherwise.
    pub full_name: Option<String>,
    pub kind: NaturalClassKind,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum NaturalClassKind {
    /// `<FeatureNaturalClass>`: a phonological feature struct as sparse `(lane, symbols)` constraints, sorted by lane.
    Feature(Vec<(FlatIndex, SymbolBits)>),
    /// `<SegmentNaturalClass>`: an explicit segment list.
    Segments(Vec<CharDefId>),
}

// --- Environments ------------------------------------------------------------------------------

/// An allomorph environment (`RequiredEnvironments`/`ExcludedEnvironments` → C#
/// `AllomorphEnvironment`). `left`/`right` are phonetic templates (anchors encoded as
/// pattern nodes); `None` = no template on that side.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct EnvironmentDef {
    /// true = required (`ConstraintType.Require`), false = excluded.
    pub require: bool,
    pub left: Option<Pattern>,
    pub right: Option<Pattern>,
    /// Authored source identity/text for diagnostics. This is deliberately excluded from semantic
    /// environment equality: equivalent loaded patterns remain equivalent regardless of provenance.
    pub source: Option<EnvironmentSource>,
}

impl std::fmt::Debug for EnvironmentDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvironmentDef")
            .field("require", &self.require)
            .field("left", &self.left)
            .field("right", &self.right)
            .finish()
    }
}

/// Optional authored representation retained for trace explanations.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EnvironmentSource {
    pub id: Option<String>,
    /// The FieldWorks `PhEnvironment` guid; set only by the snapshot compiler, never from HC XML, whose `id` is not a FieldWorks identity.
    pub guid: Option<String>,
    pub text: Option<String>,
}

impl PartialEq for EnvironmentDef {
    fn eq(&self, other: &Self) -> bool {
        self.require == other.require && self.left == other.left && self.right == other.right
    }
}

impl Eq for EnvironmentDef {}

impl EnvironmentDef {
    pub fn new(require: bool, left: Option<Pattern>, right: Option<Pattern>) -> Self {
        Self {
            require,
            left,
            right,
            source: None,
        }
    }
}

// --- Phonological rules --------------------------------------------------------------------------

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum RewriteMode {
    Iterative,
    Simultaneous,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Dir {
    LeftToRight,
    RightToLeft,
}

/// One `<PhonologicalRuleDefinitions>` member: either a `<PhonologicalRule>` (C# `RewriteRule`) or a
/// `<MetathesisRule>` (C# `MetathesisRule`). A single unified, ordered `Vec` (rather than two
/// parallel per-kind `Vec`s) because C#'s own `Stratum.PhonologicalRules` is one ordered
/// `IPhonologicalRule` list — the two kinds can be freely interleaved via a stratum's
/// `phonologicalRules` id-list, and that document/id-list order is what the synthesis/analysis
/// cascades apply in.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum PhonRuleDef {
    Rewrite(RewriteRuleDef),
    Metathesis(MetathesisRuleDef),
}

fn parse_skipped_rule_kind(s: &str) -> Result<&'static str, String> {
    match s {
        "rewrite" => Ok("rewrite"),
        "metathesis" => Ok("metathesis"),
        other => Err(format!("unknown skipped rule kind {other:?}")),
    }
}

fn parse_skipped_rule_status(s: &str) -> Result<&'static str, String> {
    match s {
        "not_compiled" => Ok("not_compiled"),
        "disabled" => Ok("disabled"),
        other => Err(format!("unknown skipped rule status {other:?}")),
    }
}

/// A source phonological rule that is not in `Grammar::prules`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SkippedPhonRule {
    pub guid: String,
    pub name: Option<String>,
    /// `rewrite` or `metathesis`.
    pub kind: &'static str,
    /// `not_compiled` (the build failed) or `disabled` (the loader does not load it).
    pub status: &'static str,
    pub reason: String,
}

impl<'de> serde::Deserialize<'de> for SkippedPhonRule {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Wire {
            guid: String,
            name: Option<String>,
            kind: String,
            status: String,
            reason: String,
        }
        let wire = Wire::deserialize(d)?;
        Ok(SkippedPhonRule {
            guid: wire.guid,
            name: wire.name,
            kind: parse_skipped_rule_kind(&wire.kind).map_err(serde::de::Error::custom)?,
            status: parse_skipped_rule_status(&wire.status).map_err(serde::de::Error::custom)?,
            reason: wire.reason,
        })
    }
}

/// `<PhonologicalRule>` → C# `RewriteRule`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RewriteRuleDef {
    pub xml_id: String,
    pub name: Option<String>,
    pub mode: RewriteMode,
    pub dir: Dir,
    pub vars: VarTable,
    /// `PhoneticInput` — empty pattern if absent (epenthesis rules).
    pub lhs: Pattern,
    pub subrules: Vec<RewriteSubruleDef>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RewriteSubruleDef {
    /// `requiredPartsOfSpeech` as a POS symbol set (C# builds `FS{POS: set}`; empty = no
    /// constraint — attribute absent).
    pub required_pos: Option<SymbolBits>,
    pub required_mpr: MprSet,
    pub excluded_mpr: MprSet,
    /// `PhoneticOutput` — empty pattern if absent (deletion rules).
    pub rhs: Pattern,
    pub left_env: Option<Pattern>,
    pub right_env: Option<Pattern>,
    /// P13: whether analysis un-application of
    /// this subrule must repeat to a fixpoint (C# `AnalysisRewriteRule`'s `ReapplyType.
    /// SelfOpaquing`) rather than run once (`ReapplyType.Normal`). Computed ONCE at grammar-load
    /// time (`pg_grammar::load::load_rewrite_subrule`) — a static fact about the rule's own
    /// patterns, no per-word state — mirroring `required_pos`/`required_mpr`'s own
    /// computed-at-load-and-stored-here convention.
    ///
    /// - **Feature** subrule (`lhs.len() == rhs.len()`, both nonzero): `rule.mode ==
    ///   Simultaneous && ` some RHS pin is not feature-unifiable with every Segment-typed node of
    ///   the subrule's own left/right environment (C# `AnalysisRewriteRule.cs:106-120`'s
    ///   `IsUnifiable` precheck, `AnalysisRewriteRule.cs:75-80`). `false` whenever `rule.mode ==
    ///   Iterative` (Iterative's `AnalysisRewriteRule.Apply` `Normal` branch, one pass, no fixpoint
    ///   needed regardless of unifiability).
    /// - **Epenthesis** subrule (`lhs.len() == 0`): `rule.mode == Simultaneous`, unconditionally —
    ///   no unifiability precheck for this branch (`AnalysisRewriteRule.cs:75-80`).
    /// - **Narrow/Expansion** subrule (`0 < rhs.len() < lhs.len()` or `rhs.len() > lhs.len() > 0`):
    ///   irrelevant, always `false` — analysis for this kind is already unconditionally the
    ///   Simultaneous+Deletion-reapply shape regardless of `rule.mode`
    ///   (`ana_narrow_deletion`/`ana_narrow_general`), so this
    ///   field is never read for that kind.
    pub self_opaquing: bool,
}

/// `<MetathesisRule>` → C# `MetathesisRule`. Reorders (synthesis) / feature-unions (analysis) two
/// captured spans of one match pattern — see `pg_rules::metathesis` for the engine, and
/// `rust/docs/phase2-completed/metathesis-w4.md` for the C# class map this ports.
///
/// No MPR/POS gating fields: C#'s `MetathesisRule` has no `PhonologicalSubrule`-equivalent (the whole
/// rule is one pattern, not a list of gated subrules), and both
/// `AnalysisMetathesisRuleSpec.IsApplicable`/`SynthesisMetathesisRuleSpec.IsApplicable` hardcode
/// `return true` — the DTD's `<MetathesisRule>` element offers no `requiredMPRFeatures`/
/// `excludedMPRFeatures`/`requiredPartsOfSpeech` attribute at all, so this is not just an unimplemented
/// gate but a construct with no XML surface to author it.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct MetathesisRuleDef {
    pub xml_id: String,
    pub name: Option<String>,
    pub dir: Dir,
    /// `StructuralDescription > PhoneticTemplate`: the full match pattern (anchors + plain nodes),
    /// document order. Same node vocabulary `RewriteRuleDef.lhs` uses; no `Group` node kind exists
    /// (see the loader's `load_metathesis_rule` doc for why one isn't needed) — the two switch
    /// members are instead identified positionally by `left_switch`/`right_switch` below.
    pub pattern: Pattern,
    /// Index into `pattern.nodes` (full node-list space, anchors included) of the element tagged by
    /// the `leftSwitch`/`rightSwitch` XML attribute respectively. `XmlLanguageLoader.LoadMetathesisRule`
    /// binds `MetathesisRule.LeftSwitchName` to whichever pattern element the `leftSwitch` IDREF
    /// points at (internally renamed `"r"`; the C# naming is an implementation detail, not a
    /// "physically left" claim — see the loader doc for the full derivation).
    ///
    /// What ends up FIRST in the synthesized output is whichever of `left_switch`/`right_switch`
    /// is physically LAST in `pattern.nodes` — tag-name-agnostic, driven purely by document-order
    /// position and NOT by which member carries which tag (verified by direct trace of
    /// `pg_rules::metathesis::synthesize_cached_traced`'s own `synthesis_reorder`/`move_nodes_after` algorithm).
    /// Every attested grammar tags the physically-last of the two `left_switch` — the only
    /// convention any real HermitCrab fixture this repo has seen uses, e.g.
    /// `conformance/languages/metathesis-phase-isolation`'s `mrSimpleMeta`/`mrComplexMeta`
    /// — so there tag order and physical order agree. They do NOT agree under the reverse tagging
    /// (`left_switch` physically first), which is DTD-legal and reachable via
    /// `pg_grammar_gen::build::metathesis::build`'s own recipe; see
    /// `pg_rules::metathesis::build_analysis_pattern`'s doc for the citation trail and how the
    /// analysis side was fixed to match this real behavior.
    pub left_switch: u32,
    pub right_switch: u32,
}

// --- Morphological rules --------------------------------------------------------------------------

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

// --- Affix templates --------------------------------------------------------------------------

/// `<AffixTemplate>` → C# `AffixTemplate`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct AffixTemplateDef {
    /// Original FieldWorks `MoInflAffixTemplate.Guid` for snapshot compilation.
    pub source_guid: Option<String>,
    pub name: Option<String>,
    pub is_final: bool,
    /// POS-only requirement FS (empty FS if attribute absent).
    pub required_syn_fs: FsId,
    pub slots: Vec<SlotDef>,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum TemplateSlotZone {
    Prefix,
    Suffix,
    LegacyUnspecified,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SlotDef {
    /// Original FieldWorks `MoInflAffixSlot.Guid` for snapshot compilation; `None` for HC XML, whose slots have no id.
    pub source_guid: Option<String>,
    pub name: Option<String>,
    pub optional: bool,
    pub zone: TemplateSlotZone,
    /// Rules in the slot's `morphologicalRules` id-list order (missing ids skipped, as C#).
    /// `AffixProcess`, `Compounding`, or `Realizational` rules (C# DTD comment: "refers to one or
    /// more MorphologicalRule or RealizationalRule IDs" — resolved through the same `local_mr` map
    /// as every other rule reference, so no loader-side distinction is needed here).
    pub rules: Vec<MRuleId>,
}

// --- Lexicon ------------------------------------------------------------------------------------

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

// --- StemNames / Families (W5 "realizational cluster") --------------------------------------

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

// --- MPR feature groups --------------------------------------------------------------------------

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum MprGroupMatchType {
    All,
    Any,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum MprGroupOutput {
    Overwrite,
    Append,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct MprGroup {
    pub name: Option<String>,
    pub match_type: MprGroupMatchType,
    pub output: MprGroupOutput,
    pub members: MprSet,
}

// --- Strata + the whole grammar -------------------------------------------------------------------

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
    /// Compound before-compounding options an HC XML load dropped (warned once per rule).
    pub skipped_compound_options: Vec<SkippedCompoundOption>,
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
}

impl PartialMorphemeIdentity {
    pub fn reason(&self) -> PartialMorphemeReason {
        match self {
            Self::LexicalEntry { reason, .. } | Self::MorphologicalRule { reason, .. } => *reason,
        }
    }
}

impl MorphRuleDef {
    pub const fn health_kind_label(&self) -> &'static str {
        match self {
            Self::Compounding(_) => "compounding rule",
            Self::AffixProcess(_) => "affix-process rule",
            Self::Realizational(_) => "realizational rule",
        }
    }
}

impl Grammar {
    /// Resolve a dense MPR id to its stable authored identity and current display label.
    #[inline]
    pub fn mpr_feature(&self, id: MprId) -> Option<&MprFeatureDef> {
        self.mpr_features.get(id.0 as usize)
    }
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}
