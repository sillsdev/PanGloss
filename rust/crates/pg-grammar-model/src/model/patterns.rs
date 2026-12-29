//! Authored phonetic patterns, natural classes, and allomorph environments.

use pg_featstruct::SymbolBits;
use pg_shape::Shape;

use crate::chardef::CharDefId;
use crate::featsys::FlatIndex;

use super::{NatClassId, TableId, VarId};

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
    /// A segment list whose members have features: C# `SegmentNaturalClass` keeps what the members share and loses which sounds were listed, so it matches by `pairs`; `listed` is for reports.
    SharedFeatures {
        listed: Vec<CharDefId>,
        pairs: Vec<(FlatIndex, SymbolBits)>,
    },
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
