//! Rewrite (phonological) rule application: `synthesize` applies a rule forward, `analyze`
//! un-applies it. The three rewrite shapes — feature-change, deletion/narrowing, and epenthesis —
//! are dispatched by C#'s LHS-vs-RHS child-count rule.
//!
//! HermitCrab threads three engine-only symbolic features through matching that the frozen
//! `pg_shape`/`pg_fst` contracts do not encode as lanes, so each has a local stand-in:
//! - **`Type`** becomes `NodeKind` plus which nodes reach the matcher at all (synthesis feeds
//!   segments and boundaries, analysis only segments) plus the anchor endpoints;
//! - **`Modified`** becomes `MutNode::dirty`. The iterative loop's primary termination is still the
//!   cursor advance; `dirty` only provides the re-match guard C#'s `Modified=Clean` LHS gives;
//! - **`Deletion`** becomes `MutNode::deleted` on synthesis, a physical delete on analysis.
//!
//! `pg_fst` can bind neither alpha variables nor `UseDefaults` feature defaults, so a compiled FST
//! here is an over-approximation: every site that matches one must re-check the candidate span
//! against real node lanes afterwards.

use pg_featstruct::{FeatureStruct, FeatureValue};
use pg_fst::{
    CompileInput, CompileNode, Direction, Fst, FstResult, Segment, Transduce, ENTIRE_MATCH,
};
use pg_grammar_model::chardef::{CharDefId, CharDefKind, CharDefTable};
use pg_grammar_model::featsys::FlatIndex;
use pg_grammar_model::model::{
    Grammar, MprSet, NaturalClass, NaturalClassKind, PRuleId, Pattern, PatternNode, RewriteMode,
    RewriteRuleDef, RewriteSubruleDef, StratumId, TableId,
};
use pg_shape::{CdBits, CdSet, EffectiveCdSet, NodeFlags, NodeKind, Shape, ShapeBuilder};

use crate::bridge::{
    pattern_var_occurrences, AgreementNode, PatternBridge, StrRepMatcher, VarOccur, UNCONSTRAINED,
};
use crate::observations::{Decision, MprGateOwner, Recorder};
use crate::stats::PRuleStatsCtx;
use crate::trace::{FailureReason, TraceHandle, TraceSink};
use crate::word::Word;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

// Mutable working shape — C# `Shape` plus the Optional/Deleted/Dirty flags `pg_shape` omits.

// Crate-visible: `crate::metathesis` reuses this "resolve to concrete node data before mutating" discipline for its own synthesis reorder.
#[derive(Clone, Debug)]
pub(crate) struct MutNode {
    pub(crate) kind: NodeKind,
    pub(crate) char_def: u32,
    pub(crate) from_input: bool,
    pub(crate) cd_set: CdSet,
    pub(crate) lanes: Vec<u64>,
    /// Features authored with every symbol: their lane equals the full mask like an absent feature's, but C# keeps them present so `UseDefaults` leaves them alone. Taken from the node's char-def; empty for nearly every node. Carried unchanged within one rule application, even when a featured rewrite sets `char_def` to NO_CHAR_DEF (stale-retained, not cleared); the next rule re-derives it from the shape's `char_def`, so a node a featured rule touched reads as absent again. Mostly harmless and closer to C# than before; it matters only for grammars that author a full set, which FieldWorks does not produce.
    pub(crate) explicit_full: Vec<u32>,
    /// Present full values created by a rewrite, rather than absent feature lanes.
    pub(crate) generated_full: Vec<u32>,
    pub(crate) unresolved_variables: Vec<u32>,
    pub(crate) optional: bool,
    /// C# `Annotation.IsIterative`: an optional node a later match may consume repeatedly (a Kleene star).
    pub(crate) iterative: bool,
    /// C# `Annotation.FeatureStruct[Deletion] == Deleted` (synthesis narrow marks then filters).
    pub(crate) deleted: bool,
    /// C# `Modified == Dirty` — set after a node is (un)rewritten so the iterative matcher, whose
    /// LHS carries `Modified=Clean`, will not re-match it.
    pub(crate) dirty: bool,
    /// Where the node sat in the rule's input, for re-anchoring morphs after synthesis: twice its input index for an input node or a node that replaced one, `None` for an inserted node.
    pub(crate) input_key: Option<u32>,
}

impl MutNode {
    /// Whether feature `f` is present with its full symbol set, so a default must not replace it.
    fn is_explicit_full(&self, f: usize) -> bool {
        self.explicit_full.contains(&(f as u32)) || self.generated_full.contains(&(f as u32))
    }

    fn contains_strrep(&self, cd: u32) -> bool {
        if self.char_def != pg_shape::NO_CHAR_DEF {
            self.char_def == cd
        } else {
            match &self.cd_set {
                CdSet::Unrestricted => true,
                CdSet::Members(bits) => bits.contains(cd),
            }
        }
    }

    /// Whether the node's spelling set meets `members`: C# unifies a node's StrRep with a class's, which succeeds exactly when they share a spelling.
    fn admits_any_strrep(&self, members: &[CharDefId]) -> bool {
        members.iter().any(|cd| self.contains_strrep(cd.0))
    }

    fn add_strrep(&mut self, g: &Grammar, table: &CharDefTable, cd: u32) {
        if self.char_def != pg_shape::NO_CHAR_DEF {
            self.cd_set = CdSet::Members(CdBits::from_ids([self.char_def, cd]));
        } else if let CdSet::Members(bits) = &mut self.cd_set {
            bits.insert(cd);
        }
        self.char_def = pg_shape::NO_CHAR_DEF;
        self.lanes[pg_grammar_model::membership::width(&g.phon_features) - 1] |=
            table.get(CharDefId(cd)).membership_bits();
    }

    fn rewrite_identity(
        &mut self,
        g: &Grammar,
        table: &CharDefTable,
        rhs: &PatternNode,
        strrep: bool,
    ) {
        if strrep {
            // C# priority-unions the RHS feature structure, whose StrRep is the literal's spelling or the union of a segment class's members; a one-member class is its literal.
            let spellings = match (rhs, segment_class_members(g, rhs)) {
                (PatternNode::CharDef(cd), _) => std::slice::from_ref(cd),
                (_, Some(members)) => members,
                _ => return,
            };
            match spellings {
                [cd] => {
                    self.char_def = cd.0;
                    self.cd_set = CdSet::Unrestricted;
                }
                _ => {
                    self.char_def = pg_shape::NO_CHAR_DEF;
                    self.cd_set = CdSet::Members(CdBits::from_ids(spellings.iter().map(|cd| cd.0)));
                }
            }
            self.lanes[pg_grammar_model::membership::width(&g.phon_features) - 1] = spellings
                .iter()
                .fold(0, |acc, cd| acc | table.get(*cd).membership_bits());
        } else {
            // Featured: the node's features changed, so what it was no longer says what it is.
            self.char_def = pg_shape::NO_CHAR_DEF;
            self.cd_set = CdSet::Unrestricted;
        }
    }
}

/// The members of a segment-list class node, which on a featureless grammar is all the class says; `None` for any other node.
fn segment_class_members<'a>(g: &'a Grammar, node: &PatternNode) -> Option<&'a [CharDefId]> {
    let PatternNode::Context(sc) = node else {
        return None;
    };
    match &g.natural_classes[sc.nat_class.0 as usize].kind {
        NaturalClassKind::Segments(members) => Some(members),
        NaturalClassKind::Feature(_) => None,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct MutShape {
    pub(crate) w: usize,
    pub(crate) nodes: Vec<MutNode>,
    strrep: Option<StrRepMatcher>,
    /// Identity lanes for environment matching on a featured grammar, where `strrep` stays `None`; see `StrRepMatcher::identity`.
    identity: Option<StrRepMatcher>,
}

impl MutShape {
    pub(crate) fn from_shape(s: &Shape) -> Self {
        let w = s.feat_width() as usize;
        let nodes = (0..s.len())
            .map(|i| MutNode {
                kind: s.kind(i),
                char_def: s.char_def(i),
                from_input: true,
                cd_set: match s.node_cd_set(i) {
                    EffectiveCdSet::Members(bits) => CdSet::Members(bits.clone()),
                    EffectiveCdSet::Singleton(_) | EffectiveCdSet::Unrestricted => {
                        CdSet::Unrestricted
                    }
                },
                lanes: s.node_lanes(i).to_vec(),
                explicit_full: Vec::new(),
                generated_full: s.generated_full_features(i).collect(),
                unresolved_variables: s.unresolved_variable_features(i).collect(),
                optional: s.flags(i).is_optional(),
                iterative: s.flags(i).is_iterative(),
                deleted: false,
                dirty: false,
                input_key: Some(2 * i as u32),
            })
            .collect();
        MutShape {
            w,
            nodes,
            strrep: None,
            identity: None,
        }
    }

    /// A shape whose segments are matched by spelling on a featureless grammar (`strrep` is `Some` only there), carrying each node's spelling set as the input shape recorded it.
    pub(crate) fn from_shape_strrep(s: &Shape, strrep: Option<StrRepMatcher>) -> Self {
        let mut result = Self::from_shape(s);
        result.strrep = strrep;
        if strrep.is_some() {
            for (i, node) in result.nodes.iter_mut().enumerate() {
                if let EffectiveCdSet::Members(bits) = s.node_cd_set(i) {
                    node.cd_set = CdSet::Members(bits.clone());
                }
            }
        }
        result
    }

    fn for_rewrite(g: &Grammar, table: &CharDefTable, s: &Shape) -> Self {
        let mut result = Self::from_shape(s);
        result.strrep = StrRepMatcher::new(g, table);
        result.identity = Some(StrRepMatcher::identity(g, table));
        for (i, node) in result.nodes.iter_mut().enumerate() {
            if let EffectiveCdSet::Members(bits) = s.node_cd_set(i) {
                node.cd_set = CdSet::Members(bits.clone());
            }
            node.explicit_full = explicit_full_of(table, node.char_def);
        }
        result
    }

    /// The input key of each node `to_shape` keeps, an inserted node taking the odd key just after the node before it; `None` when the rule kept every one of `input_len` interior nodes in place and inserted none. C# keeps a deleted node in the shape, so its morph annotations stay put; `Word::remap_morph_orders` uses these keys to keep morph positions aligned the same way.
    pub(crate) fn anchor_keys(&self, input_len: usize) -> Option<Vec<u32>> {
        let mut keys = Vec::new();
        let mut previous = 0;
        for node in &self.nodes {
            if matches!(node.kind, NodeKind::LeftAnchor | NodeKind::RightAnchor) || node.deleted {
                continue;
            }
            let key = node.input_key.unwrap_or(previous | 1);
            keys.push(key);
            previous = key;
        }
        let unchanged = keys.len() == input_len
            && keys
                .iter()
                .enumerate()
                .all(|(index, &key)| key == 2 * (index as u32 + 1));
        (!unchanged).then_some(keys)
    }

    /// Freeze back to an immutable `Shape`: drop deleted nodes, carry Optional (segments via the
    /// delete-then-reinsert workaround, since `ShapeBuilder` has no "set flags on existing node" —
    /// a flagged API gap; boundaries get Optional natively from `push_boundary`).
    pub(crate) fn to_shape(&self) -> Shape {
        let w = self.w as u32;
        let interior: Vec<&MutNode> = self
            .nodes
            .iter()
            .filter(|n| {
                !matches!(n.kind, NodeKind::LeftAnchor | NodeKind::RightAnchor) && !n.deleted
            })
            .collect();
        let mut b = ShapeBuilder::with_features_capacity(w, interior.len());
        for (i, n) in interior.iter().enumerate() {
            match n.kind {
                NodeKind::Segment if n.char_def == pg_shape::NO_CHAR_DEF => {
                    b.push_segment_with_lanes_and_set(&n.lanes, n.cd_set.clone());
                }
                NodeKind::Segment => b.push_segment_with_lanes(n.char_def, &n.lanes),
                NodeKind::Boundary => b.push_boundary_with_lanes(n.char_def, &n.lanes),
                _ => unreachable!(),
            }
            b.set_generated_full(i + 1, &n.generated_full);
            b.set_unresolved_variables(i + 1, &n.unresolved_variables);
        }
        let mut shape = b.finish();
        // Segments that must be Optional: delete + reinsert with the OPTIONAL flag.
        let optional_positions: Vec<usize> = interior
            .iter()
            .enumerate()
            .filter(|(_, n)| n.optional && n.kind == NodeKind::Segment)
            .map(|(i, _)| i + 1) // +1 for the left anchor
            .collect();
        if !optional_positions.is_empty() {
            let mut m = ShapeBuilder::from_shape(&shape);
            for idx in optional_positions {
                let n = interior[idx - 1];
                let flags = NodeFlags(
                    NodeFlags::OPTIONAL | if n.iterative { NodeFlags::ITERATIVE } else { 0 },
                );
                m.delete(idx);
                if n.char_def == pg_shape::NO_CHAR_DEF {
                    m.insert_with_set(idx, flags, &n.lanes, n.cd_set.clone());
                } else {
                    m.insert(idx, NodeKind::Segment, n.char_def, flags, &n.lanes);
                }
                m.set_generated_full(idx, &n.generated_full);
                m.set_unresolved_variables(idx, &n.unresolved_variables);
            }
            shape = m.freeze();
        }
        shape
    }

    /// Build the FST segment sequence and node-index mapping under the matcher filter. Analysis
    /// excludes boundaries; synthesis adds them as optional segments. Deleted nodes are skipped.
    ///
    /// A `Segment`-kind node's own optional flag must also produce an optional segment, not just
    /// boundaries — see `crate::morph::segs_of` for the same requirement. It matters both for a
    /// LATER phonological rule re-scanning a shape this one marked, and for the morphological
    /// analysis that reuses those Optional segments off the frozen shape `analyze` returns.
    pub(crate) fn segs(&self, include_boundaries: bool) -> (Vec<Segment>, Vec<usize>) {
        let mut segs = Vec::new();
        let mut node_of = Vec::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if n.deleted {
                continue;
            }
            let mut lanes = n.lanes.clone();
            if let Some(strrep) = self.strrep.or(self.identity) {
                if matches!(n.kind, NodeKind::Segment | NodeKind::Boundary) {
                    strrep.input(&mut lanes, n.char_def, &n.cd_set);
                }
            }
            match n.kind {
                NodeKind::Segment => {
                    let seg = if n.optional {
                        Segment::optional(lanes).with_iterative(n.iterative)
                    } else {
                        Segment::new(lanes)
                    };
                    segs.push(seg.with_explicit_full(segment_full_markers(n)));
                    node_of.push(i);
                }
                NodeKind::Boundary if include_boundaries => {
                    segs.push(Segment::optional(lanes));
                    node_of.push(i);
                }
                _ => {}
            }
        }
        (segs, node_of)
    }
}

// Feature-constraint helpers (the "which features does this node pin, and to what" resolution).

/// The features a char-def authors with every symbol; empty for a node without char-def identity.
fn explicit_full_of(table: &CharDefTable, char_def: u32) -> Vec<u32> {
    if char_def == pg_shape::NO_CHAR_DEF {
        return Vec::new();
    }
    table
        .get(CharDefId(char_def))
        .explicit_full_features()
        .to_vec()
}

// High indexes tag rewrite provenance in the Segment full-feature list.
fn segment_full_markers(node: &MutNode) -> Vec<u32> {
    let mut markers = node.explicit_full.clone();
    for &feature in &node.generated_full {
        markers.push(feature);
        markers.push(u32::MAX - feature);
    }
    markers
}

fn generated_full(segment: &Segment, feature: usize) -> bool {
    segment.explicit_full.contains(&(u32::MAX - feature as u32))
}

fn generated_full_of(g: &Grammar, table: &CharDefTable, node: &PatternNode) -> Vec<u32> {
    let PatternNode::Context(sc) = node else {
        return Vec::new();
    };
    (0..g.phon_features.len())
        .filter(|&f| {
            if sc.vars.iter().any(|v| v.feature.0 as usize == f) {
                return false;
            }
            match &g.natural_classes[sc.nat_class.0 as usize].kind {
                NaturalClassKind::Feature(pairs) => pairs
                    .iter()
                    .any(|(feature, bits)| feature.0 as usize == f && bits.0 == full_mask(g, f)),
                NaturalClassKind::Segments(members) => {
                    !members.is_empty()
                        && members
                            .iter()
                            .all(|cd| !table.get(*cd).feature_is_defaulted(FlatIndex(f as u32)))
                        && members
                            .iter()
                            .fold(0, |bits, cd| bits | table.get(*cd).feature_lanes()[f])
                            == full_mask(g, f)
                }
            }
        })
        .map(|f| f as u32)
        .collect()
}

fn full_mask(g: &Grammar, f: usize) -> u64 {
    pg_grammar_model::membership::mask(&g.phon_features, f)
}

/// The `(feature, symbol-bits)` pairs a `Context` or `CharDef` pattern node **pins**. A feature is
/// pinned iff the node constrains it to a proper subset of its symbols; alpha-variable features
/// count as unpinned, since the compiled FST cannot bind them.
pub fn node_pins(g: &Grammar, table: &CharDefTable, node: &PatternNode) -> Vec<(usize, u64)> {
    let w = pg_grammar_model::membership::width(&g.phon_features);
    let mut pins: Vec<(usize, u64)> = match node {
        PatternNode::Context(sc) => {
            let alpha: HashSet<usize> = sc.vars.iter().map(|v| v.feature.0 as usize).collect();
            match &g.natural_classes[sc.nat_class.0 as usize].kind {
                NaturalClassKind::Feature(pairs) => pairs
                    .iter()
                    .filter(|(f, _)| !alpha.contains(&(f.0 as usize)))
                    .map(|(f, b)| (f.0 as usize, b.0))
                    .collect(),
                NaturalClassKind::Segments(segs) => (0..w)
                    .filter_map(|f| {
                        let bits = segs
                            .iter()
                            .fold(0u64, |acc, cd| acc | table.get(*cd).matching_lanes()[f]);
                        (bits != full_mask(g, f)).then_some((f, bits))
                    })
                    .collect(),
            }
        }
        PatternNode::CharDef(cd) => {
            let lanes = table.get(*cd).literal_constraint_lanes();
            (0..w)
                .filter(|&f| lanes[f] != full_mask(g, f))
                .map(|f| (f, lanes[f]))
                .collect()
        }
        _ => Vec::new(),
    };
    if let PatternNode::Context(context) = node {
        pins.retain(|(lane, _)| *lane < g.phon_features.len());
        pins.push((
            g.phon_features.len(),
            pg_grammar_model::membership::class_bits(
                &g.natural_classes[context.nat_class.0 as usize],
                g.phon_features.type_flat(),
            ),
        ));
    }
    pins
}

/// Full `W`-lane vector for a pattern node, unconstrained lanes being `full_mask` — the driver's
/// feature-math representation, distinct from the FST-facing `UNCONSTRAINED`.
pub fn node_full_lanes(g: &Grammar, table: &CharDefTable, node: &PatternNode) -> Vec<u64> {
    let w = pg_grammar_model::membership::width(&g.phon_features);
    let mut lanes: Vec<u64> = (0..w).map(|f| full_mask(g, f)).collect();
    for (f, bits) in node_pins(g, table, node) {
        lanes[f] = bits;
    }
    lanes
}

// Matching (target + environments) on top of the frozen FST.

/// Compile a lane sequence (DOCUMENT order) to a target FST traversed in `dir`; the `RightToLeft` reversal must happen HERE because `pg_fst` never reorders internally, unlike C#'s matcher.
fn compile_lane_fst(lanes_seq: &[Vec<u64>], dir: Direction, deterministic: bool) -> Fst {
    let mut nodes: Vec<CompileNode> = lanes_seq
        .iter()
        .map(|l| CompileNode::Constraint(l.clone()))
        .collect();
    if dir == Direction::RightToLeft {
        nodes.reverse();
    }
    CompileInput::new(nodes)
        .deterministic(deterministic)
        .compile_with_direction(dir)
}

/// `compile_lane_fst`, but wraps each row in a named group ("g0".."g{N-1}", stable across the right-to-left reorder) so a caller can recover which segment each row consumed; only a group's START offset is trustworthy, since an Optional-skip during traversal can widen a group's END tag instead.
fn compile_lane_fst_grouped(
    lanes_seq: &[Vec<u64>],
    dir: Direction,
    deterministic: bool,
) -> (Fst, Vec<String>) {
    let names: Vec<String> = (0..lanes_seq.len()).map(|i| format!("g{i}")).collect();
    let mut nodes: Vec<CompileNode> = lanes_seq
        .iter()
        .zip(&names)
        .map(|(l, name)| CompileNode::Group {
            name: name.clone(),
            children: vec![CompileNode::Constraint(l.clone())],
        })
        .collect();
    if dir == Direction::RightToLeft {
        nodes.reverse(); // physical traversal order only -- each Group node keeps its own `name`.
    }
    let fst = CompileInput::new(nodes)
        .deterministic(deterministic)
        .compile_with_direction(dir);
    (fst, names)
}

/// Shared width-mismatch guard. A nondeterministic match over a `segs` sequence containing Optional
/// segments can report an `ENTIRE_MATCH` span WIDER than the pattern that matched: the traversal's
/// "skip the next Optional annotation" branch reuses the same arc two segments ahead, and the
/// registers it writes record the skipped segment's extent too. Any call site that then indexes a
/// per-pattern-position array positionally must reject such a span first — for `ana_epenthesis`
/// that means a silent wrong mutation, for synthesis an out-of-bounds panic. A
/// too-narrow span cannot occur, since every arc consumes at least one segment, hence equality.
///
/// **Residual.** The guard assumes a tight, exactly-`pattern_len`-wide alternative always survives
/// alongside the over-wide one. That is false when an earlier rule's unapply has interposed an
/// Optional segment between every candidate pair of this pattern's real target positions — then no
/// tight alternative exists and the match is lost. `ana_feature` and `ana_narrow_general` instead
/// recover their rows through `compile_lane_fst_grouped`'s per-row captures; other positional
/// callers remain exposed in principle.
///
/// **A bounded `Quantifier` spanning the whole LHS or RHS is deliberately unsupported.** Such a
/// pattern has one node whatever its min/max, so every caller's plain node count rejects any real
/// match wider than one segment, and the quantifier's grouping is invisible to this machinery
/// rather than merely mis-measured. There is no C# behavior to converge on: its rule-spec
/// constructors cast every LHS/RHS child to a constraint type that a quantifier does not inherit
/// from, so C# throws on load for the same shape, even though its own DTD and loader permit it.
/// Loading it without crashing is the deliberate choice. Environments are the contrasting case —
/// there a quantifier is a pure existence test with no positional array, C# handles it, and so
/// does this module.
#[inline]
pub(crate) fn width_matches(target_nodes: &[usize], pattern_len: usize) -> bool {
    target_nodes.len() == pattern_len
}

/// All match spans (in segment-position space) of `fst` over `segs`, sorted ascending, deduped.
pub(crate) fn all_spans(fst: &Fst, segs: &[Segment]) -> Vec<(usize, usize)> {
    if segs.is_empty() {
        return Vec::new();
    }
    let results = Transduce::new(fst, segs).all_matches();
    let mut spans: Vec<(usize, usize)> = results
        .iter()
        .filter_map(|r| fst.get_offsets(ENTIRE_MATCH, &r.registers))
        .map(|(a, b)| (a as usize, b as usize))
        .collect();
    spans.sort_unstable();
    spans.dedup();
    spans
}

/// Finds each target row's real segment position despite Optional skips.
fn grouped_target_positions(target: &Fst, names: &[String], segs: &[Segment]) -> Vec<Vec<usize>> {
    let rtl = target.direction() == Direction::RightToLeft;
    let mut rows: Vec<_> = Transduce::new(target, segs)
        .all_matches()
        .iter()
        .map(|r| {
            names
                .iter()
                .map(|name| {
                    let (a, b) = target
                        .get_offsets(name, &r.registers)
                        .unwrap_or_else(|| panic!("target capture {name} was not resolved"));
                    let pos = if rtl { b - 1 } else { a };
                    let pos = usize::try_from(pos)
                        .expect("target capture must identify a nonnegative node");
                    assert!(
                        pos < segs.len(),
                        "target capture {name} exceeds the segment sequence"
                    );
                    pos
                })
                .collect::<Vec<_>>()
        })
        .collect();
    rows.sort_unstable();
    rows.dedup();
    rows
}

/// `all_spans`, reordered to the direction-side-first scan order an Iterative pick-one-then-rescan loop needs; keyed off `target.direction()` so synthesis (compiled in the rule's direction) and analysis (compiled reversed) both scan correctly through one function.
fn ordered_spans(target: &Fst, segs: &[Segment]) -> Vec<(usize, usize)> {
    let mut spans = all_spans(target, segs);
    if target.direction() == Direction::RightToLeft {
        spans.reverse();
    }
    spans
}

/// A compiled environment, already lifted from a model `Pattern` with its anchors as flags. Also
/// serves `crate::validity`'s allomorph-environment gate, which needs the same anchored
/// suffix/prefix matching — one shared XML shape feeds both.
pub(crate) struct EnvFst {
    fst: Fst,
    anchor_start: bool,
    anchor_end: bool,
    /// The env is a bare word-boundary anchor (`#`) with no segment constraints.
    only_anchor: bool,
    node_vars: Vec<Vec<VarOccur>>,
    /// The capture-group name for each var-bearing `node_vars` entry (`None` if unwrapped); recovers which segment a quantifier elsewhere in the pattern let that node consume, since compilation erases variable-governed lanes before the FST is built and C# needs no such recovery (its arcs bind variables live).
    group_names: Vec<Option<String>>,
    agreement: Option<Vec<AgreementNode>>,
    binding_nodes: Option<Vec<AgreementNode>>,
    defaults: Vec<(usize, u64, u64)>,
    /// `(feature, full mask, sentinel bit)` per feature; an allomorph environment gives a segment lacking the feature the sentinel, so a pinned value fails as in C# subsumption.
    absent_sentinels: Vec<(usize, u64, u64)>,
    /// Per pinned feature, the distinct value sets the allomorph environment pins; `env_input` recodes a segment's lane to the sets it lies inside, so a segment with several values passes only a pin that contains all of them, as in C# subsumption.
    containment: Vec<crate::bridge::ContainmentTable>,
    synthesis: bool,
}

/// Compile a rewrite synthesis environment with C#'s segment-boundary-anchor filter and
/// subsumption matching. Analysis and allomorph environments use their own constructors.
pub(crate) fn compile_env(g: &Grammar, table_id: TableId, env: Option<&Pattern>) -> Option<EnvFst> {
    compile_env_impl(g, table_id, env, false, false, true)
}

/// Allomorph environments use the identity lane carried by `crate::morph::segs_of`.
/// Rewrite environments use `compile_env` and its featureless literal encoding instead.
///
/// The split is not merely about precision. Allomorph environments feed the disjunctive re-check,
/// where an environment that OVER-matches flips into wrongly REJECTING the word — a passed-over
/// allomorph "matching" spuriously kills every parse through it.
pub(crate) fn compile_env_allomorph(
    g: &Grammar,
    table_id: TableId,
    env: Option<&Pattern>,
) -> Option<EnvFst> {
    compile_env_impl(g, table_id, env, false, true, false)
}

/// Compile an environment for phonological **analysis**, stripping boundary constraints as C#'s
/// analysis subrule spec does.
///
/// The analysis matcher's filter admits segments and anchors only, so a boundary node never reaches
/// the traversal at all and a literal boundary constraint left in the pattern could never match. C#
/// drops the constraint entirely, which — with its matcher transparently stepping over physical
/// boundaries mid-traversal — makes a morpheme boundary invisible during analysis-side environment
/// matching: "delete before a boundary then `a`" degenerates to "the next real segment is `a`".
///
/// This port's `ana_*` functions mirror the same filter by building their match universe with
/// boundaries excluded. Without this stripping, any analysis subrule whose environment mentions a
/// morpheme boundary silently fails every time.
pub(crate) fn compile_env_analysis(
    g: &Grammar,
    table_id: TableId,
    env: Option<&Pattern>,
) -> Option<EnvFst> {
    compile_env_impl(g, table_id, env, true, false, false)
}

fn compile_env_impl(
    g: &Grammar,
    table_id: TableId,
    env: Option<&Pattern>,
    strip_boundaries: bool,
    id_lane: bool,
    synthesis: bool,
) -> Option<EnvFst> {
    try_compile_env_impl(
        g,
        table_id,
        env,
        strip_boundaries,
        id_lane,
        synthesis,
        &[],
        false,
    )
    .expect("environment compiles")
}

/// `compile_env` for an untrusted pattern (query text rather than a loaded grammar): a bridge failure comes back as `Err` instead of a panic. `extra_classes` are the classes the pattern defines itself, numbered after the grammar's own.
pub(crate) fn try_compile_env(
    g: &Grammar,
    table_id: TableId,
    env: &Pattern,
    extra_classes: &[NaturalClass],
) -> Result<Option<EnvFst>, String> {
    try_compile_env_impl(
        g,
        table_id,
        Some(env),
        false,
        false,
        true,
        extra_classes,
        false,
    )
    .map_err(|e| e.to_string())
}

/// `try_compile_env` whose segment test is the one rule application compiles for a rule's target (`lhs_fst`): features decide, and identity only on a featureless grammar. A segment the engine's target FST accepts is accepted here, so the matcher never under-matches the engine.
pub(crate) fn try_compile_env_as_engine(
    g: &Grammar,
    table_id: TableId,
    env: &Pattern,
    extra_classes: &[NaturalClass],
) -> Result<Option<EnvFst>, String> {
    try_compile_env_impl(
        g,
        table_id,
        Some(env),
        false,
        false,
        true,
        extra_classes,
        true,
    )
    .map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
fn try_compile_env_impl(
    g: &Grammar,
    table_id: TableId,
    env: Option<&Pattern>,
    strip_boundaries: bool,
    id_lane: bool,
    synthesis: bool,
    extra_classes: &[NaturalClass],
    engine_target: bool,
) -> Result<Option<EnvFst>, crate::bridge::BridgeError> {
    let Some(env) = env else { return Ok(None) };
    let stripped;
    let nodes: &[PatternNode] = if strip_boundaries {
        let table = &g.char_tables[table_id.0 as usize];
        stripped = strip_boundary_nodes(table, &env.nodes);
        &stripped
    } else {
        &env.nodes
    };
    if nodes.is_empty() {
        return Ok(None); // C#: an empty (or fully boundary-stripped) environment pattern installs no matcher.
    }
    let owned_pattern;
    let pat_ref: &Pattern = if strip_boundaries {
        owned_pattern = Pattern {
            nodes: nodes.to_vec(),
        };
        &owned_pattern
    } else {
        env
    };
    let bridge = PatternBridge::new(g)
        .with_table(table_id)
        .with_extra_classes(extra_classes)
        .id_lane(id_lane);
    let bridge = if engine_target {
        bridge.strrep(true)
    } else {
        bridge.identity_lanes(!id_lane || crate::bridge::id_lane_width(g, table_id).is_none())
    };
    let mut compiled = bridge.compile_pattern(pat_ref)?;
    let only_anchor = compiled.top_level_len == 0 && (compiled.anchor_start || compiled.anchor_end);
    let agreement = compiled
        .agreement_nodes
        .iter()
        .any(AgreementNode::has_repeated_vars)
        .then(|| compiled.agreement_nodes.clone());

    // Wrap each var-bearing top-level node in a named capture group so its matched segment is recoverable independent of any quantifier elsewhere in the pattern; see `EnvFst::group_names`.
    let containment = if id_lane {
        compiled.encode_containment(g)
    } else {
        Vec::new()
    };
    let group_names: Vec<Option<String>> = compiled
        .node_vars
        .iter()
        .enumerate()
        .map(|(i, occs)| {
            if occs.is_empty() {
                None
            } else {
                Some(format!("av{i}"))
            }
        })
        .collect();
    for (i, name) in group_names.iter().enumerate() {
        if let Some(name) = name {
            let child = std::mem::replace(
                &mut compiled.input.nodes[i],
                CompileNode::Constraint(Vec::new()),
            );
            compiled.input.nodes[i] = CompileNode::Group {
                name: name.clone(),
                children: vec![child],
            };
        }
    }

    Ok(Some(EnvFst {
        fst: compiled
            .input
            .compile_with_direction(Direction::LeftToRight),
        anchor_start: compiled.anchor_start,
        anchor_end: compiled.anchor_end,
        only_anchor,
        node_vars: compiled.node_vars,
        group_names,
        agreement,
        binding_nodes: (synthesis || compiled.uses_alpha_vars).then_some(compiled.agreement_nodes),
        synthesis,
        containment,
        absent_sentinels: if id_lane {
            (0..g.phon_features.len())
                .filter_map(|f| {
                    let full = full_mask(g, f);
                    let outside = !full;
                    (outside != 0).then(|| (f, full, outside & outside.wrapping_neg()))
                })
                .collect()
        } else {
            Vec::new()
        },
        defaults: if id_lane {
            Vec::new()
        } else {
            (0..g.phon_features.len())
                .filter_map(|f| {
                    g.phon_features
                        .default_bits(FlatIndex(f as u32))
                        .map(|bits| (f, full_mask(g, f), bits))
                })
                .collect()
        },
    }))
}

impl EnvFst {
    /// Every `(start, end)` span (half-open, in `segs` positions) where this pattern matches anywhere in `segs`, honouring its `#` anchors; sorted ascending and deduped. The query seam of `crate::pattern_match`; alpha-variable agreement is not resolved here.
    pub(crate) fn find_spans(&self, segs: &[Segment]) -> Vec<(usize, usize)> {
        if self.only_anchor {
            let all_optional = |s: &[Segment]| s.iter().all(|x| x.optional);
            return match (self.anchor_start, self.anchor_end) {
                (true, true) if all_optional(segs) => vec![(0, segs.len())],
                (true, false) => vec![(0, 0)],
                (false, true) => vec![(segs.len(), segs.len())],
                _ => Vec::new(),
            };
        }
        if segs.is_empty() {
            return Vec::new();
        }
        let input = env_input(self, segs);
        let results = Transduce::new(&self.fst, input)
            .anchored(self.anchor_start, self.anchor_end)
            .all_matches();
        let mut spans: Vec<(usize, usize)> = results
            .iter()
            .filter_map(|r| self.fst.get_offsets(ENTIRE_MATCH, &r.registers))
            .map(|(a, b)| (a as usize, b as usize))
            .collect();
        spans.sort_unstable();
        spans.dedup();
        spans
    }
}

fn env_input<'a>(env: &EnvFst, segs: &'a [Segment]) -> std::borrow::Cow<'a, [Segment]> {
    if env.defaults.is_empty() && env.absent_sentinels.is_empty() && env.containment.is_empty() {
        return std::borrow::Cow::Borrowed(segs);
    }
    let mut input = segs.to_vec();
    for segment in &mut input {
        for &(feature, full, sentinel) in &env.absent_sentinels {
            if segment.lanes.get(feature) == Some(&full)
                && !segment.explicit_full.contains(&(feature as u32))
            {
                segment.lanes[feature] = sentinel;
            }
        }
        for (feature, sets) in &env.containment {
            // An all-ones lane is a feature-less shape's padding (the guessed-root and validity gates build root allomorph shapes with no feature lanes on purpose), which means features are ignored, so it keeps matching any pin as it did before #634. No debug assert can hold here: those gates reach this loop with such shapes, and every shape built from character definitions carries the feature's full mask or a narrower set instead.
            if let Some(lane) = segment.lanes.get_mut(*feature).filter(|l| **l != u64::MAX) {
                let value = *lane;
                *lane = sets
                    .iter()
                    .enumerate()
                    .filter(|(_, set)| value & !**set == 0)
                    .fold(crate::bridge::CONTAIN_RESERVED, |bits, (j, _)| {
                        bits | 1 << j
                    });
            }
        }
        for &(feature, mask, default) in &env.defaults {
            if segment.lanes.get(feature) == Some(&mask)
                && !segment.explicit_full.contains(&(feature as u32))
            {
                segment.lanes[feature] = default;
            }
        }
    }
    std::borrow::Cow::Owned(input)
}

/// C# `DeepCloneExceptBoundaries`: drops nodes denoting a literal boundary char-def, recursing into quantifiers; a pre-segmented `Segments` node could embed a boundary too, but that shape only occurs on allomorphs, which take the unstripped `compile_env` path instead.
fn strip_boundary_nodes(table: &CharDefTable, nodes: &[PatternNode]) -> Vec<PatternNode> {
    nodes
        .iter()
        .filter_map(|n| match n {
            PatternNode::CharDef(cd) if table.get(*cd).kind() == CharDefKind::Boundary => None,
            PatternNode::Quantifier { min, max, children } => {
                let filtered = strip_boundary_nodes(table, children);
                if filtered.is_empty() {
                    None
                } else {
                    Some(PatternNode::Quantifier {
                        min: *min,
                        max: *max,
                        children: filtered,
                    })
                }
            }
            other => Some(other.clone()),
        })
        .collect()
}

/// Left environment holds iff some suffix of `segs[0..left_end]`, ending adjacent to the target,
/// matches the env; a bare `#` left env holds iff the target is at the word start.
///
/// The nested `Option` is so `resolve_bindings` can reuse this same traversal's registers instead
/// of re-running the FST. Outer `None` means the environment failed — reject the candidate;
/// `Some(None)` means none was authored, a vacuous pass with nothing to bind; `Some(Some(r))` means
/// matched, with `r.registers` holding the capture groups.
pub(crate) fn left_env_match(
    env: &Option<EnvFst>,
    segs: &[Segment],
    left_end: usize,
) -> Option<Option<Vec<FstResult>>> {
    let Some(env) = env else { return Some(None) };
    if env.only_anchor {
        // C#'s anchored traversal skips Optional annotations, so only optional segments may precede the target.
        return segs[..left_end].iter().all(|s| s.optional).then_some(None);
    }
    if left_end == 0 {
        return empty_env_match(env);
    }
    let slice = env_input(env, &segs[..left_end]);
    let traversal = Transduce::new(&env.fst, slice).anchored(env.anchor_start, true);
    env_matches(env, traversal)
}

/// Bool projection of `left_env_match` for callers that don't need alpha-variable bindings
/// (the narrow/epenthesis rule shapes, whose reference-grammar instances use no variables).
pub(crate) fn left_env_ok(env: &Option<EnvFst>, segs: &[Segment], left_end: usize) -> bool {
    left_env_match(env, segs, left_end).is_some()
}

/// Right environment holds iff a prefix of `segs[right_start..]`, starting adjacent to the target,
/// matches the env; a bare `#` right env holds iff the target is at the word end. See
/// `left_env_match` for the nested-`Option` shape.
pub(crate) fn right_env_match(
    env: &Option<EnvFst>,
    segs: &[Segment],
    right_start: usize,
) -> Option<Option<Vec<FstResult>>> {
    let Some(env) = env else { return Some(None) };
    if env.only_anchor {
        // Mirror of `left_env_match`: a re-inserted Optional segment after the target must not hide the word end.
        return segs[right_start.min(segs.len())..]
            .iter()
            .all(|s| s.optional)
            .then_some(None);
    }
    if right_start >= segs.len() {
        return empty_env_match(env);
    }
    let slice = env_input(env, &segs[right_start..]);
    let traversal = Transduce::new(&env.fst, slice).anchored(true, env.anchor_end);
    env_matches(env, traversal)
}

fn env_matches(env: &EnvFst, traversal: Transduce<'_>) -> Option<Option<Vec<FstResult>>> {
    let matches = if env.agreement.is_some() {
        traversal.all_matches()
    } else {
        traversal.first_match().into_iter().collect()
    };
    (!matches.is_empty()).then_some(Some(matches))
}

fn empty_env_match(env: &EnvFst) -> Option<Option<Vec<FstResult>>> {
    env.fst.states()[env.fst.start() as usize]
        .accepting
        .then(|| Some(Vec::new()))
}

/// Bool projection of `right_env_match` for callers that don't need alpha-variable bindings.
pub(crate) fn right_env_ok(env: &Option<EnvFst>, segs: &[Segment], right_start: usize) -> bool {
    right_env_match(env, segs, right_start).is_some()
}

// Variable-bearing environments must wait for target bindings; variable-free ones retain the FST path.
fn left_env_match_for_binding(
    env: &Option<EnvFst>,
    segs: &[Segment],
    end: usize,
) -> Option<Option<Vec<FstResult>>> {
    if env.as_ref().is_some_and(|env| env.binding_nodes.is_some()) {
        Some(None)
    } else {
        left_env_match(env, segs, end)
    }
}

fn right_env_match_for_binding(
    env: &Option<EnvFst>,
    segs: &[Segment],
    start: usize,
) -> Option<Option<Vec<FstResult>>> {
    if env.as_ref().is_some_and(|env| env.binding_nodes.is_some()) {
        Some(None)
    } else {
        right_env_match(env, segs, start)
    }
}

// Bind alpha variables in target, left-environment, then right-environment order.

/// Bindings carry symbol bits, their feature index, and full-set matching provenance.
pub(crate) type Bindings = HashMap<u16, (u64, usize, bool)>;

/// Bind or check an alpha variable using synthesis subsumption or analysis unification.
fn bind_or_check(
    g: &Grammar,
    bindings: &mut Bindings,
    occ: &VarOccur,
    node_bits: u64,
    synthesis: bool,
    permissive_full: bool,
) -> bool {
    let mask = full_mask(g, occ.feature);
    match bindings.get(&occ.var) {
        None => {
            // GetVariableValue(Agree): agree → the node's set; disagree → its negation within mask.
            let bound = if occ.plus {
                node_bits
            } else {
                mask & !node_bits
            };
            bindings.insert(occ.var, (bound, occ.feature, !permissive_full));
            true
        }
        Some(&(b, _, _)) => {
            // A disagreeing occurrence uses the complement of the binding.
            let eff = if occ.plus { b } else { mask & !b };
            if synthesis && !permissive_full {
                node_bits & !eff == 0
            } else {
                eff & node_bits != 0
            }
        }
    }
}

fn rewrite_variable_bits(g: &Grammar, occ: &VarOccur, node: &MutNode) -> u64 {
    let bits = node.lanes[occ.feature];
    if bits == full_mask(g, occ.feature) && !node.is_explicit_full(occ.feature) {
        g.phon_features
            .default_bits(FlatIndex(occ.feature as u32))
            .unwrap_or(bits)
    } else {
        bits
    }
}

/// Bind the focus nodes' alpha variables in match order (reversed for a right-to-left rule); `None` when a bound variable is violated.
fn bind_target_nodes<'a>(
    g: &Grammar,
    target: impl Fn(usize) -> &'a MutNode,
    lhs_vars: &[Vec<VarOccur>],
    synthesis: bool,
    reverse_target: bool,
) -> Option<Bindings> {
    let mut bindings: Bindings = HashMap::default();
    for k in (0..lhs_vars.len()).map(|i| {
        if reverse_target {
            lhs_vars.len() - 1 - i
        } else {
            i
        }
    }) {
        let node = target(k);
        for occ in &lhs_vars[k] {
            let bits = rewrite_variable_bits(g, occ, node);
            let permissive_full = bits == full_mask(g, occ.feature)
                && !node.generated_full.contains(&(occ.feature as u32));
            if !bind_or_check(g, &mut bindings, occ, bits, synthesis, permissive_full) {
                return None;
            }
        }
    }
    Some(bindings)
}

/// Resolve alpha-variable bindings for a candidate in C#'s `MatchSubrule` order (target, then left env, then right env); `None` means a bound variable was violated and the candidate must be rejected.
#[allow(clippy::too_many_arguments)]
fn resolve_bindings(
    g: &Grammar,
    ms: &MutShape,
    node_of: &[usize],
    target_nodes: &[usize],
    segs: &[Segment],
    s: usize,
    e: usize,
    lhs_vars: &[Vec<VarOccur>],
    left: &Option<EnvFst>,
    left_match: &Option<Vec<FstResult>>,
    right: &Option<EnvFst>,
    right_match: &Option<Vec<FstResult>>,
    synthesis: bool,
    reverse_target: bool,
) -> Option<Bindings> {
    // (1) target nodes, in match order.
    let target = |k: usize| &ms.nodes[target_nodes[k]];
    let mut bindings = bind_target_nodes(g, target, lhs_vars, synthesis, reverse_target)?;

    if let Some(env) = left {
        if let Some(nodes) = &env.binding_nodes {
            bindings = match_binding_environment(g, env, nodes, &segs[..s], true, &bindings)?;
        } else if let Some(matches) = left_match {
            bindings = bind_environment(g, ms, node_of, env, matches, (0, true), &bindings)?;
        }
    }
    if let Some(env) = right {
        if let Some(nodes) = &env.binding_nodes {
            bindings = match_binding_environment(g, env, nodes, &segs[e..], false, &bindings)?;
        } else if let Some(matches) = right_match {
            bindings = bind_environment(g, ms, node_of, env, matches, (e, false), &bindings)?;
        }
    }

    Some(bindings)
}

pub(crate) fn independent_env_ok(
    g: &Grammar,
    env: &Option<EnvFst>,
    segs: &[Segment],
    boundary: usize,
    reverse: bool,
) -> bool {
    let Some(compiled) = env else {
        return true;
    };
    if let Some(nodes) = &compiled.binding_nodes {
        let input = if reverse {
            &segs[..boundary]
        } else {
            &segs[boundary..]
        };
        match_binding_environment(g, compiled, nodes, input, reverse, &Bindings::default())
            .is_some()
    } else if reverse {
        left_env_ok(env, segs, boundary)
    } else {
        right_env_ok(env, segs, boundary)
    }
}

fn environment_bindings(
    g: &Grammar,
    segs: &[Segment],
    s: usize,
    e: usize,
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
    mut bindings: Bindings,
) -> Option<Bindings> {
    if let Some(env) = left {
        if let Some(nodes) = &env.binding_nodes {
            bindings = match_binding_environment(g, env, nodes, &segs[..s], true, &bindings)?;
        } else if !left_env_ok(left, segs, s) {
            return None;
        }
    }
    if let Some(env) = right {
        if let Some(nodes) = &env.binding_nodes {
            bindings = match_binding_environment(g, env, nodes, &segs[e..], false, &bindings)?;
        } else if !right_env_ok(right, segs, e) {
            return None;
        }
    }
    Some(bindings)
}

/// Whether the target span `[start, end)` of `segs` has both environments, checked as a rule application checks them, with `bindings` (the target's alpha variables, from [`bind_exact_span`]) already bound; a side that is `None` holds. The query seam of `crate::pattern_match` for `target / left _ right`.
pub(crate) fn environment_holds(
    g: &Grammar,
    segs: &[Segment],
    start: usize,
    end: usize,
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
    bindings: Bindings,
) -> bool {
    environment_bindings(g, segs, start, end, left, right, bindings).is_some()
}

impl EnvFst {
    /// Whether the pattern holds an alpha variable, which the compiled FST cannot bind, so its spans are a superset until [`bind_exact_span`] confirms them.
    pub(crate) fn uses_alpha(&self) -> bool {
        self.binding_nodes
            .as_ref()
            .is_some_and(|nodes| nodes.iter().any(AgreementNode::has_vars))
    }
}

/// The alpha-variable bindings with which `env` matches all of `span` and nothing else, found by the walk a rule's environment runs; `None` when no assignment of the variables lets it. A pattern with no variables binds nothing and matches when its constraints hold. The span's own anchors are the caller's concern.
pub(crate) fn bind_exact_span(g: &Grammar, env: &EnvFst, span: &[Segment]) -> Option<Bindings> {
    let nodes = env.binding_nodes.as_ref()?;
    let defaulted = env_input(env, span);
    let input: Vec<&Segment> = defaulted.iter().collect();
    let mut tasks = Vec::new();
    push_binding_nodes(&mut tasks, nodes, false);
    walk_binding_environment(
        g,
        &input,
        false,
        true,
        input.len(),
        env.synthesis,
        tasks,
        0,
        Bindings::default(),
    )
    .map(|(_, bindings)| bindings)
}

fn apply_variable_bindings(
    g: &Grammar,
    node: &mut MutNode,
    vars: &[VarOccur],
    bindings: &Bindings,
) {
    for occ in vars {
        if let Some(&(bits, _, present)) = bindings.get(&occ.var) {
            let mask = full_mask(g, occ.feature);
            node.unresolved_variables
                .retain(|&f| f as usize != occ.feature);
            node.lanes[occ.feature] = if occ.plus { bits } else { mask & !bits };
            node.generated_full.retain(|&f| f as usize != occ.feature);
            if present && node.lanes[occ.feature] == mask {
                node.generated_full.push(occ.feature as u32);
            }
        }
    }
}

#[derive(Clone)]
enum BindingTask<'a> {
    Node(&'a AgreementNode),
    Repeat {
        children: &'a [AgreementNode],
        min: u32,
        max: Option<u32>,
        count: u32,
        stalled: bool,
    },
    RepeatAfter {
        children: &'a [AgreementNode],
        min: u32,
        max: Option<u32>,
        count: u32,
        previous: usize,
    },
}

fn push_binding_nodes<'a>(
    tasks: &mut Vec<BindingTask<'a>>,
    nodes: &'a [AgreementNode],
    reverse: bool,
) {
    if reverse {
        tasks.extend(nodes.iter().map(BindingTask::Node));
    } else {
        tasks.extend(nodes.iter().rev().map(BindingTask::Node));
    }
}

fn synthesis_constraint_matches(g: &Grammar, segment: &Segment, lanes: &[u64]) -> bool {
    pg_featstruct::flat_unifiable(&segment.lanes, lanes)
        && (0..g.phon_features.len()).all(|f| {
            let actual = segment.lanes.get(f).copied().unwrap_or(u64::MAX);
            let wanted = lanes.get(f).copied().unwrap_or(u64::MAX);
            // Absent and legacy authored full values remain permissive.
            (actual == full_mask(g, f) && !generated_full(segment, f)) || actual & wanted == actual
        })
}

fn binding_constraint_can_match(
    g: &Grammar,
    nodes: &[AgreementNode],
    segment: &Segment,
    bindings: &Bindings,
    synthesis: bool,
) -> bool {
    nodes.iter().any(|node| {
        if !pg_fst::work::consume() {
            return false;
        }
        match node {
            AgreementNode::Constraint { lanes, vars } => {
                let mut candidate = bindings.clone();
                (if synthesis {
                    synthesis_constraint_matches(g, segment, lanes)
                } else {
                    pg_featstruct::flat_unifiable(&segment.lanes, lanes)
                }) && vars.iter().all(|occ| {
                    bind_or_check(
                        g,
                        &mut candidate,
                        occ,
                        segment.lanes[occ.feature],
                        synthesis,
                        segment.lanes[occ.feature] == full_mask(g, occ.feature)
                            && !generated_full(segment, occ.feature),
                    )
                })
            }
            AgreementNode::Alternation(branches) => {
                binding_constraint_can_match(g, branches, segment, bindings, synthesis)
            }
            AgreementNode::Group(children) | AgreementNode::Repeat { children, .. } => {
                binding_constraint_can_match(g, children, segment, bindings, synthesis)
            }
        }
    })
}

fn match_binding_environment(
    g: &Grammar,
    env: &EnvFst,
    nodes: &[AgreementNode],
    segs: &[Segment],
    reverse: bool,
    bindings: &Bindings,
) -> Option<Bindings> {
    let defaulted = env_input(env, segs);
    let input: Vec<&Segment> = if reverse {
        defaulted.iter().rev().collect()
    } else {
        defaulted.iter().collect()
    };
    let mut tasks = Vec::new();
    push_binding_nodes(&mut tasks, nodes, reverse);
    let anchored = if reverse {
        env.anchor_start
    } else {
        env.anchor_end
    };
    // A mandatory segment no constraint can match bounds the endpoint.
    let furthest = input
        .iter()
        .position(|segment| {
            !segment.optional
                && !binding_constraint_can_match(g, nodes, segment, bindings, env.synthesis)
        })
        .unwrap_or(input.len());
    if pg_fst::work::stopped() {
        return None;
    }
    walk_binding_environment(
        g,
        &input,
        reverse,
        anchored,
        furthest,
        env.synthesis,
        tasks,
        0,
        bindings.clone(),
    )
    .map(|(_, bindings)| bindings)
}

#[allow(clippy::too_many_arguments)]
fn walk_binding_environment<'a>(
    g: &Grammar,
    input: &[&Segment],
    reverse: bool,
    anchored: bool,
    furthest: usize,
    synthesis: bool,
    mut tasks: Vec<BindingTask<'a>>,
    pos: usize,
    bindings: Bindings,
) -> Option<(usize, Bindings)> {
    if !pg_fst::work::consume() {
        return None;
    }
    let Some(task) = tasks.pop() else {
        return (!anchored || input[pos..].iter().all(|segment| segment.optional))
            .then_some((pos, bindings));
    };
    match task {
        BindingTask::Node(AgreementNode::Constraint { lanes, vars }) => {
            let mut candidate = pos;
            let mut best: Option<(usize, Bindings)> = None;
            while let Some(segment) = input.get(candidate) {
                if !pg_fst::work::consume() {
                    return None;
                }
                let mut next = bindings.clone();
                if (if synthesis {
                    synthesis_constraint_matches(g, segment, lanes)
                } else {
                    pg_featstruct::flat_unifiable(&segment.lanes, lanes)
                }) && vars.iter().all(|occ| {
                    bind_or_check(
                        g,
                        &mut next,
                        occ,
                        segment.lanes[occ.feature],
                        synthesis,
                        segment.lanes[occ.feature] == full_mask(g, occ.feature)
                            && !generated_full(segment, occ.feature),
                    )
                }) {
                    if let Some(found) = walk_binding_environment(
                        g,
                        input,
                        reverse,
                        anchored,
                        furthest,
                        synthesis,
                        tasks.clone(),
                        candidate + 1,
                        next,
                    ) {
                        if found.0 == furthest {
                            return Some(found);
                        }
                        if best.as_ref().is_none_or(|current| found.0 > current.0) {
                            best = Some(found);
                        }
                    }
                }
                if !segment.optional {
                    break;
                }
                candidate += 1;
            }
            if pg_fst::work::stopped() {
                None
            } else {
                best
            }
        }
        BindingTask::Node(AgreementNode::Alternation(branches)) => {
            let mut best: Option<(usize, Bindings)> = None;
            for branch in branches {
                let mut next = tasks.clone();
                next.push(BindingTask::Node(branch));
                if let Some(found) = walk_binding_environment(
                    g,
                    input,
                    reverse,
                    anchored,
                    furthest,
                    synthesis,
                    next,
                    pos,
                    bindings.clone(),
                ) {
                    if found.0 == furthest {
                        return Some(found);
                    }
                    if best.as_ref().is_none_or(|current| found.0 > current.0) {
                        best = Some(found);
                    }
                }
            }
            if pg_fst::work::stopped() {
                None
            } else {
                best
            }
        }
        BindingTask::Node(AgreementNode::Group(children)) => {
            push_binding_nodes(&mut tasks, children, reverse);
            walk_binding_environment(
                g, input, reverse, anchored, furthest, synthesis, tasks, pos, bindings,
            )
        }
        BindingTask::Node(AgreementNode::Repeat { min, max, children }) => {
            tasks.push(BindingTask::Repeat {
                children,
                min: *min,
                max: *max,
                count: 0,
                stalled: false,
            });
            walk_binding_environment(
                g, input, reverse, anchored, furthest, synthesis, tasks, pos, bindings,
            )
        }
        BindingTask::Repeat {
            children,
            min,
            max,
            count,
            stalled,
        } => {
            let mut best: Option<(usize, Bindings)> = None;
            if max.is_none_or(|max| count < max) && (!stalled || count < min) {
                let mut next = tasks.clone();
                next.push(BindingTask::RepeatAfter {
                    children,
                    min,
                    max,
                    count: count + 1,
                    previous: pos,
                });
                push_binding_nodes(&mut next, children, reverse);
                if let Some(found) = walk_binding_environment(
                    g,
                    input,
                    reverse,
                    anchored,
                    furthest,
                    synthesis,
                    next,
                    pos,
                    bindings.clone(),
                ) {
                    if found.0 == furthest {
                        return Some(found);
                    }
                    best = Some(found);
                }
            }
            if count >= min {
                if let Some(found) = walk_binding_environment(
                    g, input, reverse, anchored, furthest, synthesis, tasks, pos, bindings,
                ) {
                    if found.0 == furthest {
                        return Some(found);
                    }
                    if best.as_ref().is_none_or(|current| found.0 > current.0) {
                        best = Some(found);
                    }
                }
            }
            if pg_fst::work::stopped() {
                None
            } else {
                best
            }
        }
        BindingTask::RepeatAfter {
            children,
            min,
            max,
            count,
            previous,
        } => {
            tasks.push(BindingTask::Repeat {
                children,
                min,
                max,
                count,
                stalled: previous == pos,
            });
            walk_binding_environment(
                g, input, reverse, anchored, furthest, synthesis, tasks, pos, bindings,
            )
        }
    }
}

fn bind_environment(
    g: &Grammar,
    ms: &MutShape,
    node_of: &[usize],
    env: &EnvFst,
    matches: &[FstResult],
    location: (usize, bool),
    bindings: &Bindings,
) -> Option<Bindings> {
    let (offset, reverse) = location;
    if matches.is_empty() {
        return Some(bindings.clone()); // The nullable environment consumed no variable occurrences.
    }
    for result in matches {
        if let Some(nodes) = &env.agreement {
            let (a, b) = env.fst.get_offsets(ENTIRE_MATCH, &result.registers)?;
            let start = offset + a as usize;
            let end = offset + b as usize;
            let mut input: Vec<&MutNode> = node_of
                .get(start..end)?
                .iter()
                .map(|&i| &ms.nodes[i])
                .collect();
            if reverse {
                input.reverse();
            }
            if let Some((_, found)) =
                agreement_sequence(g, nodes, &input, reverse, vec![(0, bindings.clone())])
                    .into_iter()
                    .find(|(pos, _)| input[*pos..].iter().all(|n| n.optional))
            {
                return Some(found);
            }
        } else {
            let mut found = bindings.clone();
            for (i, occs) in env.node_vars.iter().enumerate() {
                if occs.is_empty() {
                    continue;
                }
                let name = env.group_names[i]
                    .as_deref()
                    .expect("variable capture installed");
                let Some((a, _)) = env.fst.get_offsets(name, &result.registers) else {
                    continue;
                };
                let Some(&node) = node_of.get(offset + a as usize) else {
                    continue;
                };
                for occ in occs {
                    if !bind_or_check(
                        g,
                        &mut found,
                        occ,
                        ms.nodes[node].lanes[occ.feature],
                        false,
                        ms.nodes[node].lanes[occ.feature] == full_mask(g, occ.feature)
                            && !ms.nodes[node]
                                .generated_full
                                .contains(&(occ.feature as u32)),
                    ) {
                        return None;
                    }
                }
            }
            return Some(found);
        }
    }
    None
}

type AgreementState = (usize, Bindings);

fn agreement_sequence(
    g: &Grammar,
    nodes: &[AgreementNode],
    input: &[&MutNode],
    reverse: bool,
    mut states: Vec<AgreementState>,
) -> Vec<AgreementState> {
    for i in 0..nodes.len() {
        let node = &nodes[if reverse { nodes.len() - 1 - i } else { i }];
        states = states
            .into_iter()
            .flat_map(|state| agreement_node(g, node, input, reverse, state))
            .collect();
        if pg_fst::work::stopped() {
            return Vec::new();
        }
    }
    states
}

fn agreement_node(
    g: &Grammar,
    node: &AgreementNode,
    input: &[&MutNode],
    reverse: bool,
    state: AgreementState,
) -> Vec<AgreementState> {
    if !pg_fst::work::consume() {
        return Vec::new();
    }
    match node {
        AgreementNode::Group(children) => {
            agreement_sequence(g, children, input, reverse, vec![state])
        }
        AgreementNode::Alternation(branches) => branches
            .iter()
            .flat_map(|branch| agreement_node(g, branch, input, reverse, state.clone()))
            .collect(),
        AgreementNode::Constraint { lanes, vars } => {
            let (mut pos, bindings) = state;
            let mut matched = Vec::new();
            while let Some(segment) = input.get(pos) {
                let mut found = bindings.clone();
                if pg_featstruct::flat_unifiable(&segment.lanes, lanes)
                    && vars.iter().all(|occ| {
                        bind_or_check(
                            g,
                            &mut found,
                            occ,
                            segment.lanes[occ.feature],
                            false,
                            segment.lanes[occ.feature] == full_mask(g, occ.feature)
                                && !segment.generated_full.contains(&(occ.feature as u32)),
                        )
                    })
                {
                    matched.push((pos + 1, found));
                }
                if !segment.optional {
                    break;
                }
                pos += 1;
            }
            matched
        }
        AgreementNode::Repeat { min, max, children } => {
            let limit =
                max.map_or_else(|| input.len().saturating_add(*min as usize), |m| m as usize);
            let mut layers = vec![vec![state]];
            for count in 1..=limit {
                let previous = layers.last().expect("initial repetition layer");
                let next = agreement_sequence(g, children, input, reverse, previous.clone());
                if pg_fst::work::stopped() {
                    return Vec::new();
                }
                if next.is_empty() {
                    break;
                }
                let unchanged = next.iter().all(|s| previous.contains(s));
                layers.push(next);
                if unchanged && count >= *min as usize {
                    break;
                }
            }
            layers
                .into_iter()
                .enumerate()
                .rev()
                .filter(|(count, _)| *count >= *min as usize)
                .flat_map(|(_, states)| states)
                .collect()
        }
    }
}

/// docs/research/rewrite-usedefaults-confirm.md
/// Confirm C#'s `UseDefaults` matcher flag on a matched target.
fn pattern_defaults_ok(
    g: &Grammar,
    ms: &MutShape,
    target_nodes: &[usize],
    pattern_lanes: &[Vec<u64>],
) -> bool {
    for (k, row) in pattern_lanes.iter().enumerate() {
        let node = target_nodes[k];
        for (f, &bits) in row.iter().take(g.phon_features.len()).enumerate() {
            let mask = full_mask(g, f);
            if bits == mask {
                continue; // unpinned at this position -- nothing for UseDefaults to confirm
            }
            if f < g.phon_features.len()
                && ms.nodes[node].lanes[f] == mask
                && !ms.nodes[node].is_explicit_full(f)
            {
                if let Some(default_bits) = g.phon_features.default_bits(FlatIndex(f as u32)) {
                    if default_bits & bits == 0 {
                        return false;
                    }
                }
            }
        }
    }
    true
}

// Subrule dispatch (C# LHS-vs-RHS child-count rule).

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum Kind {
    Feature,
    Narrow, // deletion (rhs empty) or narrowing/expansion
    Epenthesis,
}

fn classify(rule: &RewriteRuleDef, sr: &RewriteSubruleDef) -> Kind {
    let t = rule.lhs.nodes.len();
    let r = sr.rhs.nodes.len();
    if t == 0 {
        Kind::Epenthesis
    } else if t == r {
        Kind::Feature
    } else {
        Kind::Narrow
    }
}

/// C# `SynthesisRewriteSubruleSpec.IsApplicable`: required-POS plus required/excluded MPR gating,
/// checked dynamically against the *word currently being synthesized* — not a static property of
/// the subrule. Treating either half as static makes every subrule declaring one unconditionally
/// inapplicable, which is silent: the subrule simply never fires, and the resynthesized surface
/// then cannot equal the input, so the whole parse fails however correct the rest of it was.
///
/// **Synthesis only.** C#'s analysis-side subrule spec does not override the base `IsApplicable`,
/// which returns true unconditionally, so unapplication is never MPR- or POS-gated. `analyze` must
/// not call this.
///
/// `pub` because `pg_foma` calls it at grammar-compile time to partition lexical entries into
/// groups agreeing on every gated subrule. Reusing the engine's own predicate is what makes the
/// two paths provably agree rather than re-deriving MPR match-types and the POS vacuous-pass rule.
pub fn subrule_applicable(
    g: &Grammar,
    sr: &RewriteSubruleDef,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
) -> bool {
    subrule_gate_reason(g, sr, syn_fs, mpr, None, None).is_none()
}

/// The POS half of `subrule_applicable`: vacuously satisfied unless both sides are present, in which case they must share at least one symbol; the mask argument is unused on that arm, hence the `0`.
fn required_pos_ok(
    g: &Grammar,
    required_pos: &Option<pg_featstruct::SymbolBits>,
    syn_fs: &FeatureStruct,
) -> bool {
    let Some(req) = required_pos else { return true };
    match syn_fs.get(g.syn_features.pos) {
        None => true,
        Some(FeatureValue::Symbolic(bits)) => bits.overlaps(false, *req, false, 0),
        Some(FeatureValue::Complex(_)) => {
            debug_assert!(
                false,
                "the syntactic POS feature must be symbolic, never complex"
            );
            true
        }
    }
}

// C# selects the first matching subrule at each target.
struct SynthesisSite {
    nodes: Vec<usize>,
    subrule: usize,
    prepared: usize,
    bindings: Bindings,
}

struct PreparedSynthesisSubrule {
    index: usize,
    kind: Kind,
    rhs_vars: Vec<Vec<VarOccur>>,
    rhs_pins: Vec<Vec<(usize, u64)>>,
    rhs_nodes: Vec<MutNode>,
}

/// The per-subrule data `apply_synthesis_site` reads, shared by the site loop and the block application.
fn prepare_synthesis_subrule(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    index: usize,
) -> PreparedSynthesisSubrule {
    let sr = &rule.subrules[index];
    let kind = classify(rule, sr);
    PreparedSynthesisSubrule {
        index,
        kind,
        rhs_vars: pattern_var_occurrences(&sr.rhs),
        rhs_pins: if kind == Kind::Feature {
            sr.rhs
                .nodes
                .iter()
                .map(|n| node_pins(g, table, n))
                .collect()
        } else {
            Vec::new()
        },
        rhs_nodes: if kind == Kind::Feature {
            Vec::new()
        } else {
            sr.rhs
                .nodes
                .iter()
                .map(|n| {
                    new_seg_node_dirty(
                        g,
                        table,
                        n,
                        false,
                        kind == Kind::Narrow || rule.mode == RewriteMode::Iterative,
                    )
                })
                .collect()
        },
    }
}

struct RewriteGateObserver<'a> {
    recorder: &'a dyn Recorder,
    rule: PRuleId,
    word: &'a Word,
}

#[allow(clippy::too_many_arguments)]
fn synthesize_sites(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    ms: &mut MutShape,
    target: Option<&Fst>,
    envs: &[(&Option<EnvFst>, &Option<EnvFst>)],
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
    probe: bool,
    stats: Option<PRuleStatsCtx>,
    observation: Option<&RewriteGateObserver<'_>>,
) -> Vec<SubruleOutcome> {
    let mut outcomes = Vec::with_capacity(rule.subrules.len());
    let mut eligible = Vec::new();
    for (index, sr) in rule.subrules.iter().enumerate() {
        let reason =
            subrule_gate_reason(g, sr, syn_fs, mpr, stats, observation.map(|o| (o, index)));
        outcomes.push(SubruleOutcome::NotApplied(
            reason.unwrap_or(FailureReason::Pattern),
        ));
        if reason.is_none() {
            eligible.push(prepare_synthesis_subrule(g, table, rule, index));
        }
    }
    if eligible.is_empty() {
        return outcomes;
    }
    let lhs_vars = pattern_var_occurrences(&rule.lhs);
    let lhs_lanes: Vec<_> = rule
        .lhs
        .nodes
        .iter()
        .zip(&lhs_vars)
        .map(|(n, vars)| {
            let mut lanes = node_full_lanes(g, table, n);
            for var in vars {
                lanes[var.feature] = full_mask(g, var.feature);
            }
            lanes
        })
        .collect();
    let dir = dir_of(rule);
    let mut cursor: Option<usize> = None;
    let mut pending = Vec::new();
    loop {
        if !pg_fst::work::consume() {
            break;
        }
        let (segs, node_of) = ms.segs(true);
        let sites: Vec<(usize, usize, Vec<usize>)> = if let Some(target) = target {
            ordered_spans(target, &segs)
                .into_iter()
                .filter_map(|(s, e)| {
                    let nodes = node_of[s..e].to_vec();
                    if !width_matches(&nodes, rule.lhs.nodes.len()) || nodes.is_empty() {
                        return None;
                    }
                    let pos = if dir == Direction::LeftToRight {
                        nodes[0]
                    } else {
                        *nodes.last().unwrap()
                    };
                    if cursor.is_some_and(|c| {
                        if dir == Direction::LeftToRight {
                            pos < c
                        } else {
                            pos > c
                        }
                    }) {
                        return None;
                    }
                    if nodes.iter().any(|&n| {
                        ms.nodes[n].dirty
                            || !matches!(ms.nodes[n].kind, NodeKind::Segment | NodeKind::Boundary)
                    }) || nodes.iter().enumerate().any(|(i, &node)| {
                        let segment = Segment::new(ms.nodes[node].lanes.clone())
                            .with_explicit_full(segment_full_markers(&ms.nodes[node]));
                        !synthesis_constraint_matches(g, &segment, &lhs_lanes[i])
                    }) || !pattern_defaults_ok(g, ms, &nodes, &lhs_lanes)
                    {
                        return None;
                    }
                    Some((s, e, nodes))
                })
                .collect()
        } else {
            let mut sites: Vec<_> = ms
                .nodes
                .iter()
                .enumerate()
                .filter_map(|(node, n)| {
                    if n.deleted || !matches!(n.kind, NodeKind::Segment | NodeKind::LeftAnchor) {
                        return None;
                    }
                    if cursor.is_some_and(|c| {
                        if dir == Direction::LeftToRight {
                            node < c
                        } else {
                            node > c
                        }
                    }) {
                        return None;
                    }
                    let gap = match n.kind {
                        NodeKind::LeftAnchor => 0,
                        NodeKind::RightAnchor => segs.len(),
                        _ => node_of.iter().position(|&v| v == node)? + 1,
                    };
                    Some((gap, gap, vec![node]))
                })
                .collect();
            if dir == Direction::RightToLeft {
                sites.reverse();
            }
            sites
        };
        let mut selected = None;
        for (s, e, nodes) in sites {
            if !pg_fst::work::consume() {
                break;
            }
            let mut matching = None;
            for (prepared, sr) in eligible.iter().enumerate() {
                if sr.kind == Kind::Feature
                    && nodes.iter().any(|&n| ms.nodes[n].kind != NodeKind::Segment)
                {
                    continue;
                }
                let (left, right) = envs[sr.index];
                let bindings = if target.is_none() {
                    environment_bindings(g, &segs, s, e, left, right, Bindings::default())
                } else {
                    let Some(lm) = left_env_match_for_binding(left, &segs, s) else {
                        continue;
                    };
                    let Some(rm) = right_env_match_for_binding(right, &segs, e) else {
                        continue;
                    };
                    resolve_bindings(
                        g,
                        ms,
                        &node_of,
                        &nodes,
                        &segs,
                        s,
                        e,
                        &lhs_vars,
                        left,
                        &lm,
                        right,
                        &rm,
                        true,
                        dir == Direction::RightToLeft,
                    )
                };
                if let Some(bindings) = bindings {
                    matching = Some(SynthesisSite {
                        nodes,
                        subrule: sr.index,
                        prepared,
                        bindings,
                    });
                    break;
                }
            }
            if let Some(site) = matching {
                if target.is_none()
                    && rule.mode == RewriteMode::Iterative
                    && (rule.subrules[site.subrule].rhs.nodes.is_empty()
                        || ms
                            .nodes
                            .len()
                            .saturating_add(rule.subrules[site.subrule].rhs.nodes.len())
                            > 256)
                {
                    break;
                }
                outcomes[site.subrule] = SubruleOutcome::Applied;
                if rule.mode == RewriteMode::Simultaneous {
                    pending.push(site);
                } else {
                    selected = Some(site);
                    break;
                }
            }
        }
        if rule.mode == RewriteMode::Simultaneous {
            break;
        }
        let Some(site) = selected else {
            break;
        };
        cursor = apply_synthesis_site(g, table, rule, ms, &site, &eligible[site.prepared], probe);
        if cursor.is_none() {
            break;
        }
    }
    if rule.mode == RewriteMode::Simultaneous {
        for i in 0..pending.len() {
            let (done, remaining) = pending.split_at_mut(i + 1);
            let site = &done[i];
            let insertion_after = *site.nodes.last().unwrap();
            let before = ms.nodes.len();
            apply_synthesis_site(g, table, rule, ms, site, &eligible[site.prepared], true);
            let added = ms.nodes.len() - before;
            if added > 0 {
                for later in remaining {
                    for node in &mut later.nodes {
                        if *node > insertion_after {
                            *node += added;
                        }
                    }
                }
            }
        }
    }
    outcomes
}

fn apply_synthesis_site(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    ms: &mut MutShape,
    site: &SynthesisSite,
    prepared: &PreparedSynthesisSubrule,
    probe: bool,
) -> Option<usize> {
    let sr = &rule.subrules[site.subrule];
    let rhs_vars = &prepared.rhs_vars;
    let first = site.nodes[0];
    let last = *site.nodes.last().unwrap();
    match prepared.kind {
        Kind::Feature => {
            let nodes: Vec<_> = if rule.mode == RewriteMode::Simultaneous {
                (first..=last).take(sr.rhs.nodes.len()).collect()
            } else {
                site.nodes.clone()
            };
            for (k, &node) in nodes.iter().enumerate() {
                for &(f, bits) in &prepared.rhs_pins[k] {
                    ms.nodes[node]
                        .unresolved_variables
                        .retain(|&feature| feature as usize != f);
                    ms.nodes[node].lanes[f] = bits;
                    ms.nodes[node]
                        .generated_full
                        .retain(|&feature| feature as usize != f);
                }
                apply_variable_bindings(g, &mut ms.nodes[node], &rhs_vars[k], &site.bindings);
                ms.nodes[node].dirty = true;
                ms.nodes[node].rewrite_identity(g, table, &sr.rhs.nodes[k], ms.strrep.is_some());
            }
            if dir_of(rule) == Direction::LeftToRight {
                Some(last + 1)
            } else {
                first.checked_sub(1)
            }
        }
        Kind::Narrow => {
            let mut inserted = prepared.rhs_nodes.clone();
            for (node, vars) in inserted.iter_mut().zip(rhs_vars) {
                apply_variable_bindings(g, node, vars, &site.bindings);
            }
            let key = ms.nodes[first].input_key;
            for node in &mut inserted {
                node.input_key = key;
            }
            let count = inserted.len();
            ms.nodes.splice(last + 1..last + 1, inserted);
            if probe && rule.mode == RewriteMode::Simultaneous {
                let mut deleted = 0;
                for node in &mut ms.nodes[first..=last] {
                    if !node.deleted {
                        node.deleted = true;
                        deleted += 1;
                        if deleted == rule.lhs.nodes.len() {
                            break;
                        }
                    }
                }
            } else if probe {
                for &n in &site.nodes {
                    ms.nodes[n].deleted = true;
                }
            } else {
                for &n in site.nodes.iter().rev() {
                    ms.nodes.remove(n);
                }
            }
            if dir_of(rule) == Direction::LeftToRight {
                Some(if probe {
                    last + 1 + count
                } else {
                    first + count
                })
            } else {
                first.checked_sub(1)
            }
        }
        Kind::Epenthesis => {
            if rule.mode == RewriteMode::Iterative
                && (ms.nodes.len().saturating_add(sr.rhs.nodes.len()) > 256
                    || sr.rhs.nodes.is_empty())
            {
                return None;
            }
            let mut inserted = prepared.rhs_nodes.clone();
            for (node, vars) in inserted.iter_mut().zip(rhs_vars) {
                apply_variable_bindings(g, node, vars, &site.bindings);
            }
            if rule.mode == RewriteMode::Iterative && dir_of(rule) == Direction::RightToLeft {
                inserted.reverse();
            }
            let count = inserted.len();
            ms.nodes.splice(first + 1..first + 1, inserted);
            Some(if dir_of(rule) == Direction::RightToLeft {
                first + count.saturating_sub(1)
            } else {
                first + 1
            })
        }
    }
}

type OwnedSynthesisEnvironments = Vec<(Option<EnvFst>, Option<EnvFst>)>;

fn compile_synthesis_matchers(
    g: &Grammar,
    table_id: TableId,
    rule: &RewriteRuleDef,
) -> (Option<Fst>, OwnedSynthesisEnvironments) {
    let target =
        (!rule.lhs.nodes.is_empty()).then(|| lhs_fst(g, table_id, &rule.lhs, dir_of(rule), true));
    let envs = rule
        .subrules
        .iter()
        .map(|sr| {
            (
                compile_env(g, table_id, sr.left_env.as_ref()),
                compile_env(g, table_id, sr.right_env.as_ref()),
            )
        })
        .collect();
    (target, envs)
}

fn synthesis_envs(pc: &PruleCache) -> Vec<(&Option<EnvFst>, &Option<EnvFst>)> {
    pc.subrules
        .iter()
        .map(|sc| (&sc.syn_left, &sc.syn_right))
        .collect()
}

fn shape_for_outcomes(ms: &MutShape, outcomes: &[SubruleOutcome], input: &Shape) -> Vec<Shape> {
    rewrite_for_outcomes(ms, outcomes, input)
        .map(|rewritten| rewritten.shape)
        .into_iter()
        .collect()
}

/// A synthesis rewrite that applied: its shape, and where each input node went when the rule deleted or inserted one.
pub(crate) struct SynthesisRewrite {
    pub(crate) shape: Shape,
    /// `MutShape::anchor_keys` of the result: where each kept node sat in the input. `None` when no node was deleted or inserted.
    pub(crate) anchor_keys: Option<Vec<u32>>,
}

fn rewrite_for_outcomes(
    ms: &MutShape,
    outcomes: &[SubruleOutcome],
    input: &Shape,
) -> Option<SynthesisRewrite> {
    outcomes
        .iter()
        .any(|o| matches!(o, SubruleOutcome::Applied))
        .then(|| SynthesisRewrite {
            shape: ms.to_shape(),
            anchor_keys: ms.anchor_keys(input.len().saturating_sub(2)),
        })
}

// Public API.

/// Apply `rule` forward to `input`: the rewritten shape in a one-element vec if it applied, empty
/// otherwise. A thin wrapper passing empty MPR and syntactic FS, so every subrule gate is vacuously
/// satisfied. A caller that needs real gating must use `synthesize_with_mpr` directly.
pub fn synthesize(g: &Grammar, rule: &RewriteRuleDef, input: &Shape) -> Vec<Shape> {
    synthesize_with_mpr(g, rule, input, &FeatureStruct::EMPTY, &MprSet::EMPTY)
}

/// Identical to `synthesize`, but gates each subrule against the synthesizing word's actual
/// syntactic FS and MPR set rather than assuming empty ones. See `subrule_applicable`.
///
/// Recompiles every subrule's matchers per call, deliberately: this entry point is also used on
/// standalone, non-grammar-resident fixtures with no index into a `RuleCache`. The real pipeline
/// calls `synthesize_with_mpr_cached`.
pub fn synthesize_with_mpr(
    g: &Grammar,
    rule: &RewriteRuleDef,
    input: &Shape,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
) -> Vec<Shape> {
    let table_id = TableId(0);
    let table = &g.char_tables[table_id.0 as usize];
    let mut ms = MutShape::for_rewrite(g, table, input);
    let (target, owned_envs) = compile_synthesis_matchers(g, table_id, rule);
    let envs: Vec<_> = owned_envs
        .iter()
        .map(|(left, right)| (left, right))
        .collect();
    let outcomes = synthesize_sites(
        g,
        table,
        rule,
        &mut ms,
        target.as_ref(),
        &envs,
        syn_fs,
        mpr,
        false,
        None,
        None,
    );
    shape_for_outcomes(&ms, &outcomes, input)
}

/// Use the grammar-resident rule's compiled matchers.
#[cfg(test)]
pub(crate) fn synthesize_with_mpr_cached(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    input: &Shape,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
    cache: &crate::cache::RuleCache,
) -> Vec<Shape> {
    synthesize_with_mpr_cached_stats(g, pid, rule, input, syn_fs, mpr, cache, None)
        .map(|rewritten| rewritten.shape)
        .into_iter()
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn synthesize_with_mpr_cached_stats(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    input: &Shape,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
    cache: &crate::cache::RuleCache,
    stats: Option<PRuleStatsCtx>,
) -> Option<SynthesisRewrite> {
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let table = &g.char_tables[table_id.0 as usize];
    let mut ms = MutShape::for_rewrite(g, table, input);
    let pc = cache.prule_rewrite(pid);
    let outcomes = synthesize_sites(
        g,
        table,
        rule,
        &mut ms,
        pc.syn_target.as_ref(),
        &synthesis_envs(pc),
        syn_fs,
        mpr,
        false,
        stats,
        None,
    );
    rewrite_for_outcomes(&ms, &outcomes, input)
}

// C# `SynthesisRewriteRule.Apply` traces post-hoc from a per-subrule-index side channel (gate-failure reason, or success) rather than inline; readout reports the FIRST successful index and stops, mirroring the same gate order `subrule_applicable` checks.

/// One subrule's outcome, corresponding to C#'s `CurrentRuleResults[i]` side channel.
#[derive(Clone, Copy)]
enum SubruleOutcome {
    Applied,
    NotApplied(FailureReason),
}

/// Evaluate the shared gates in trace order; `None` means every gate passed.
fn subrule_gate_reason(
    g: &Grammar,
    sr: &RewriteSubruleDef,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
    stats: Option<PRuleStatsCtx>,
    observation: Option<(&RewriteGateObserver<'_>, usize)>,
) -> Option<FailureReason> {
    let pos_ok = required_pos_ok(g, &sr.required_pos, syn_fs);
    if let (Some(ctx), Some(pos)) = (stats, sr.required_pos) {
        ctx.stats.record_gate(
            crate::stats::ObjectKind::PhonRule,
            ctx.id.0,
            crate::stats::GateFeature::Pos(pos.0),
            pos_ok,
        );
    }
    if !pos_ok {
        return Some(FailureReason::RequiredSyntacticFeatureStruct);
    }
    let stats_owner = stats.map(|ctx| (ctx.stats, crate::stats::ObjectKind::PhonRule, ctx.id.0));
    if let Some((observation, subrule)) = observation {
        crate::gates::mpr_reason_recorded(
            g,
            &sr.required_mpr,
            &sr.excluded_mpr,
            observation.word,
            stats_owner,
            observation.recorder,
            MprGateOwner::RewriteSubrule {
                rule: observation.rule,
                subrule,
            },
        )
    } else {
        crate::gates::mpr_reason(g, &sr.required_mpr, &sr.excluded_mpr, mpr, stats_owner)
    }
}

/// Fires trace events for every subrule in index order, stopping at the first applied one, passing the SAME final-state `out_word` snapshot to every call — a verified C# quirk: even a failed subrule reports the rule's end state, not the state when it was tried.
fn report_subrule_outcomes(
    trace: &dyn TraceSink,
    parent: TraceHandle,
    pid: PRuleId,
    outcomes: &[SubruleOutcome],
    input: &Word,
    out_word: &Word,
) {
    for (i, outcome) in outcomes.iter().enumerate() {
        match outcome {
            SubruleOutcome::Applied => {
                trace.phonological_rule_applied(parent, pid, i as i32, input, out_word);
                break;
            }
            SubruleOutcome::NotApplied(reason) => {
                trace.phonological_rule_not_applied(parent, pid, i as i32, out_word, *reason);
            }
        }
    }
}

/// `synthesize_with_mpr`'s traced sibling, recompiling per call for hand-built fixtures with no
/// `RuleCache` index. `pid` serves only as the trace tree's rule identity, so a fixture with no
/// grammar-resident prule table may pass any nominal value. With no live `Word` to draw a cursor
/// from, the caller's `parent` is used as-is and the trace snapshot is built internally.
#[allow(clippy::too_many_arguments)]
pub fn synthesize_with_mpr_traced(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    input: &Shape,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Shape> {
    if !trace.is_tracing() {
        return synthesize_with_mpr(g, rule, input, syn_fs, mpr);
    }
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let table = &g.char_tables[table_id.0 as usize];
    let mut ms = MutShape::for_rewrite(g, table, input);
    let (target, owned_envs) = compile_synthesis_matchers(g, table_id, rule);
    let envs: Vec<_> = owned_envs
        .iter()
        .map(|(left, right)| (left, right))
        .collect();
    let outcomes = synthesize_sites(
        g,
        table,
        rule,
        &mut ms,
        target.as_ref(),
        &envs,
        syn_fs,
        mpr,
        false,
        None,
        None,
    );
    let result = shape_for_outcomes(&ms, &outcomes, input);
    let mut out_word = Word::new(
        result.first().cloned().unwrap_or_else(|| input.clone()),
        StratumId(0),
    );
    out_word.syn_fs = syn_fs.clone();
    out_word.mpr = mpr.clone();
    let mut in_word = Word::new(input.clone(), StratumId(0));
    in_word.syn_fs = syn_fs.clone();
    in_word.mpr = mpr.clone();
    report_subrule_outcomes(trace, parent, pid, &outcomes, &in_word, &out_word);
    result
}

/// The cache-aware sibling of `synthesize_with_mpr_traced`, and the real pipeline's traced entry
/// point. It takes a whole `&Word` rather than a shape/FS/MPR triple so the trace snapshot carries
/// the word's real state and the cursor can fall back to `input.trace` like every other call site.
pub fn synthesize_with_mpr_cached_traced(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    input: &Word,
    cache: &crate::cache::RuleCache,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Shape> {
    synthesize_with_mpr_cached_traced_stats(g, pid, rule, input, cache, trace, parent, None)
        .map(|rewritten| rewritten.shape)
        .into_iter()
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn synthesize_with_mpr_cached_traced_stats(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    input: &Word,
    cache: &crate::cache::RuleCache,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    stats: Option<PRuleStatsCtx>,
) -> Option<SynthesisRewrite> {
    let mode = trace.mode();
    if matches!(mode, crate::trace::TraceMode::Off) {
        return synthesize_with_mpr_cached_stats(
            g,
            pid,
            rule,
            &input.shape,
            &input.syn_fs,
            &input.mpr,
            cache,
            stats,
        );
    }
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let table = &g.char_tables[table_id.0 as usize];
    let mut ms = MutShape::for_rewrite(g, table, &input.shape);
    let pc = cache.prule_rewrite(pid);
    let observation = mode.recorder().map(|recorder| RewriteGateObserver {
        recorder,
        rule: pid,
        word: input,
    });
    let outcomes = synthesize_sites(
        g,
        table,
        rule,
        &mut ms,
        pc.syn_target.as_ref(),
        &synthesis_envs(pc),
        &input.syn_fs,
        &input.mpr,
        false,
        stats,
        observation.as_ref(),
    );
    let result = rewrite_for_outcomes(&ms, &outcomes, &input.shape);
    if let Some(observation) = observation {
        if result.is_none() {
            crate::observations::record_or_cut(
                observation.recorder,
                input,
                Decision::RewriteNoOutput {
                    rule: pid,
                    analysis: false,
                },
            );
        }
        return result;
    }
    let mut out_word = input.clone();
    out_word.shape = result
        .as_ref()
        .map_or_else(|| input.shape.clone(), |rewritten| rewritten.shape.clone());
    report_subrule_outcomes(
        trace,
        input.trace.unwrap_or(parent),
        pid,
        &outcomes,
        input,
        &out_word,
    );
    result
}

/// The reapplications a deletion subrule gets. With the deletion pruning on, a one-segment deletion re-inserts a Kleene star (any number of copies) in one pass, so it gets none (`docs/divergences/141-deletion-star.md`).
fn del_reapps(g: &Grammar, rule: &RewriteRuleDef, sr: &RewriteSubruleDef, prune: bool) -> u32 {
    if star_deletion(rule, sr, prune) {
        0
    } else {
        g.deletion_reapplications
    }
}

/// A deletion of exactly one segment, with the deletion pruning (and so the star) on.
fn star_deletion(rule: &RewriteRuleDef, sr: &RewriteSubruleDef, prune: bool) -> bool {
    prune && sr.rhs.nodes.is_empty() && rule.lhs.nodes.len() == 1
}

/// C# `ReapplyType.Deletion`: one pass, then up to `reapplications` more while the previous pass matched.
fn reapply_deletion(reapplications: u32, mut pass: impl FnMut() -> bool) -> bool {
    let mut applied = false;
    for _ in 0..=reapplications {
        if !pass() {
            break;
        }
        applied = true;
    }
    applied
}

/// Un-apply `rule` to `input` (C# `AnalysisRewriteRule.Apply`). Returns the un-applied shape in a
/// one-element vec if any subrule un-applied, else an empty vec.
///
/// Recompiles on every call — see `synthesize_with_mpr`'s doc for why (standalone test fixtures
/// with no grammar-resident index). The real pipeline calls `analyze_cached`.
pub fn analyze(
    g: &Grammar,
    rule: &RewriteRuleDef,
    input: &Shape,
    stats: Option<PRuleStatsCtx>,
) -> Vec<Shape> {
    analyze_with(g, rule, input, stats, true)
}

/// [`analyze`] with Machine's `RemoveRedundantDeletionUnapplications` given: `prune` drops the redundant deletion re-insertions of `redundant_deletion_gap`.
pub fn analyze_with(
    g: &Grammar,
    rule: &RewriteRuleDef,
    input: &Shape,
    stats: Option<PRuleStatsCtx>,
    prune: bool,
) -> Vec<Shape> {
    if let Some(ctx) = stats {
        ctx.stats
            .record_prule_attempt(ctx.stratum, ctx.id, ctx.direction, input.len() as u64);
    }
    let table_id = TableId(0);
    let table = &g.char_tables[table_id.0 as usize];
    let mut ms = MutShape::for_rewrite(g, table, input);
    let mut applied = false;

    for sr in &rule.subrules {
        // `sr.self_opaquing` (Feature/Epenthesis only, always false for Narrow) gates a repeat-until-fixpoint loop, matching C#'s repeat-until-no-change.
        let did = match classify(rule, sr) {
            Kind::Feature => {
                let target_lanes = ana_feature_target_lanes(g, table, rule, sr);
                let (target, names) =
                    compile_lane_fst_grouped(&target_lanes, reverse(dir_of(rule)), false);
                let left = compile_env_analysis(g, table_id, sr.left_env.as_ref());
                let right = compile_env_analysis(g, table_id, sr.right_env.as_ref());
                if sr.self_opaquing {
                    let mut any = false;
                    while ana_feature(g, table, rule, sr, &mut ms, &target, &names, &left, &right) {
                        any = true;
                    }
                    any
                } else {
                    ana_feature(g, table, rule, sr, &mut ms, &target, &names, &left, &right)
                }
            }
            Kind::Narrow => reapply_deletion(del_reapps(g, rule, sr, prune), || {
                let left = compile_env_analysis(g, table_id, sr.left_env.as_ref());
                let right = compile_env_analysis(g, table_id, sr.right_env.as_ref());
                if sr.rhs.nodes.is_empty() {
                    ana_narrow_deletion(g, table, rule, sr, &mut ms, &left, &right, prune)
                } else {
                    let lanes = ana_epenthesis_target_lanes(g, table, sr);
                    let (target, names) =
                        compile_lane_fst_grouped(&lanes, reverse(dir_of(rule)), false);
                    ana_narrow_general(g, table, rule, sr, &mut ms, &target, &names, &left, &right)
                }
            }),
            Kind::Epenthesis => {
                let target_lanes = ana_epenthesis_target_lanes(g, table, sr);
                let target = (!target_lanes.is_empty())
                    .then(|| compile_lane_fst(&target_lanes, reverse(dir_of(rule)), false));
                let left = compile_env_analysis(g, table_id, sr.left_env.as_ref());
                let right = compile_env_analysis(g, table_id, sr.right_env.as_ref());
                if sr.self_opaquing {
                    let mut any = false;
                    while ana_epenthesis(
                        g,
                        table,
                        sr,
                        &mut ms,
                        target.as_ref(),
                        sr.rhs.nodes.len(),
                        &left,
                        &right,
                        rule.mode,
                        reverse(dir_of(rule)),
                    ) {
                        any = true;
                    }
                    any
                } else {
                    ana_epenthesis(
                        g,
                        table,
                        sr,
                        &mut ms,
                        target.as_ref(),
                        sr.rhs.nodes.len(),
                        &left,
                        &right,
                        rule.mode,
                        reverse(dir_of(rule)),
                    )
                }
            }
        };
        applied |= did;
    }

    let result = if applied {
        vec![ms.to_shape()]
    } else {
        Vec::new()
    };
    if let Some(ctx) = stats {
        ctx.stats
            .record_prule_outcome(ctx.stratum, ctx.id, ctx.direction, result.len() as u64);
    }
    result
}

/// The cache-aware sibling of `analyze`, used by the real pipeline. See `synthesize_with_mpr_cached`
/// for the `pid`/`rule` correspondence contract.
pub(crate) fn analyze_cached(
    g: &Grammar,
    pid: pg_grammar_model::model::PRuleId,
    rule: &RewriteRuleDef,
    input: &Shape,
    cache: &crate::cache::RuleCache,
    stats: Option<PRuleStatsCtx>,
    prune: bool,
) -> Vec<Shape> {
    if let Some(ctx) = stats {
        ctx.stats
            .record_prule_attempt(ctx.stratum, ctx.id, ctx.direction, input.len() as u64);
    }
    // Owning-table resolution: see `synthesize_with_mpr_cached`.
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let table = &g.char_tables[table_id.0 as usize];
    let mut ms = MutShape::for_rewrite(g, table, input);
    let mut applied = false;
    let pc = cache.prule_rewrite(pid);

    for (i, sr) in rule.subrules.iter().enumerate() {
        if !pg_fst::work::consume() {
            break;
        }
        let sc = &pc.subrules[i];
        // Same `self_opaquing` repeat-wrapper as `analyze` (§4.4) -- see that function's doc.
        let did = match classify(rule, sr) {
            Kind::Feature => {
                let target = sc
                    .ana_target
                    .as_ref()
                    .expect("Feature subrule always has a compiled ana target");
                let names = sc
                    .ana_target_names
                    .as_ref()
                    .expect("Feature subrule always has compiled ana target group names");
                if sr.self_opaquing {
                    let mut any = false;
                    while ana_feature(
                        g,
                        table,
                        rule,
                        sr,
                        &mut ms,
                        target,
                        names,
                        &sc.ana_left,
                        &sc.ana_right,
                    ) {
                        any = true;
                    }
                    any
                } else {
                    ana_feature(
                        g,
                        table,
                        rule,
                        sr,
                        &mut ms,
                        target,
                        names,
                        &sc.ana_left,
                        &sc.ana_right,
                    )
                }
            }
            Kind::Narrow => reapply_deletion(del_reapps(g, rule, sr, prune), || {
                if sr.rhs.nodes.is_empty() {
                    ana_narrow_deletion(
                        g,
                        table,
                        rule,
                        sr,
                        &mut ms,
                        &sc.ana_left,
                        &sc.ana_right,
                        prune,
                    )
                } else {
                    let names = sc
                        .ana_target_names
                        .as_deref()
                        .expect("Narrow-general subrule always has compiled group names");
                    ana_narrow_general(
                        g,
                        table,
                        rule,
                        sr,
                        &mut ms,
                        sc.ana_target
                            .as_ref()
                            .expect("Narrow-general subrule always has a compiled ana target"),
                        names,
                        &sc.ana_left,
                        &sc.ana_right,
                    )
                }
            }),
            Kind::Epenthesis => {
                if sr.self_opaquing {
                    let mut any = false;
                    while ana_epenthesis(
                        g,
                        table,
                        sr,
                        &mut ms,
                        sc.ana_target.as_ref(),
                        sr.rhs.nodes.len(),
                        &sc.ana_left,
                        &sc.ana_right,
                        rule.mode,
                        reverse(dir_of(rule)),
                    ) {
                        any = true;
                    }
                    any
                } else {
                    ana_epenthesis(
                        g,
                        table,
                        sr,
                        &mut ms,
                        sc.ana_target.as_ref(),
                        sr.rhs.nodes.len(),
                        &sc.ana_left,
                        &sc.ana_right,
                        rule.mode,
                        reverse(dir_of(rule)),
                    )
                }
            }
        };
        applied |= did;
    }

    let result = if applied {
        vec![ms.to_shape()]
    } else {
        Vec::new()
    };
    if let Some(ctx) = stats {
        ctx.stats
            .record_prule_outcome(ctx.stratum, ctx.id, ctx.direction, result.len() as u64);
    }
    result
}

// Phonological rule tracing, analysis side: unlike synthesis's post-hoc readout, C# traces INLINE per subrule (no `FailureReason`, since analysis has no MPR/POS gate to attribute a failure to).

/// `analyze`'s traced sibling, recompiling per call. `pid` is a nominal trace-tree identity for
/// fixtures with no grammar-resident prule table. No `&Word` is needed, analysis having no gate to
/// carry, so the caller's `parent` is used as-is.
// Bundling these would hide that the list is its untraced sibling's, plus a sink, a parent handle and the pruning switch.
#[allow(clippy::too_many_arguments)]
pub fn analyze_traced(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    input: &Shape,
    stats: Option<PRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    prune: bool,
) -> Vec<Shape> {
    if !trace.is_tracing() {
        return analyze_with(g, rule, input, stats, prune);
    }
    if let Some(ctx) = stats {
        ctx.stats
            .record_prule_attempt(ctx.stratum, ctx.id, ctx.direction, input.len() as u64);
    }
    // Owning-table resolution: see `synthesize_with_mpr_cached`.
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let table = &g.char_tables[table_id.0 as usize];
    let mut ms = MutShape::for_rewrite(g, table, input);
    let mut applied = false;

    for (i, sr) in rule.subrules.iter().enumerate() {
        if !pg_fst::work::consume() {
            break;
        }
        let did = match classify(rule, sr) {
            Kind::Feature => {
                let target_lanes = ana_feature_target_lanes(g, table, rule, sr);
                let (target, names) =
                    compile_lane_fst_grouped(&target_lanes, reverse(dir_of(rule)), false);
                let left = compile_env_analysis(g, table_id, sr.left_env.as_ref());
                let right = compile_env_analysis(g, table_id, sr.right_env.as_ref());
                if sr.self_opaquing {
                    let mut any = false;
                    while ana_feature(g, table, rule, sr, &mut ms, &target, &names, &left, &right) {
                        any = true;
                    }
                    any
                } else {
                    ana_feature(g, table, rule, sr, &mut ms, &target, &names, &left, &right)
                }
            }
            Kind::Narrow => reapply_deletion(del_reapps(g, rule, sr, prune), || {
                let left = compile_env_analysis(g, table_id, sr.left_env.as_ref());
                let right = compile_env_analysis(g, table_id, sr.right_env.as_ref());
                if sr.rhs.nodes.is_empty() {
                    ana_narrow_deletion(g, table, rule, sr, &mut ms, &left, &right, prune)
                } else {
                    let lanes = ana_epenthesis_target_lanes(g, table, sr);
                    let (target, names) =
                        compile_lane_fst_grouped(&lanes, reverse(dir_of(rule)), false);
                    ana_narrow_general(g, table, rule, sr, &mut ms, &target, &names, &left, &right)
                }
            }),
            Kind::Epenthesis => {
                let target_lanes = ana_epenthesis_target_lanes(g, table, sr);
                let target = (!target_lanes.is_empty())
                    .then(|| compile_lane_fst(&target_lanes, reverse(dir_of(rule)), false));
                let left = compile_env_analysis(g, table_id, sr.left_env.as_ref());
                let right = compile_env_analysis(g, table_id, sr.right_env.as_ref());
                if sr.self_opaquing {
                    let mut any = false;
                    while ana_epenthesis(
                        g,
                        table,
                        sr,
                        &mut ms,
                        target.as_ref(),
                        sr.rhs.nodes.len(),
                        &left,
                        &right,
                        rule.mode,
                        reverse(dir_of(rule)),
                    ) {
                        any = true;
                    }
                    any
                } else {
                    ana_epenthesis(
                        g,
                        table,
                        sr,
                        &mut ms,
                        target.as_ref(),
                        sr.rhs.nodes.len(),
                        &left,
                        &right,
                        rule.mode,
                        reverse(dir_of(rule)),
                    )
                }
            }
        };
        applied |= did;
        let snap = Word::new(ms.to_shape(), StratumId(0));
        if did {
            trace.phonological_rule_unapplied(parent, pid, i as i32, &snap);
        } else {
            trace.phonological_rule_not_unapplied(parent, pid, i as i32, &snap);
        }
    }

    let result = if applied {
        vec![ms.to_shape()]
    } else {
        Vec::new()
    };
    if let Some(ctx) = stats {
        ctx.stats
            .record_prule_outcome(ctx.stratum, ctx.id, ctx.direction, result.len() as u64);
    }
    result
}

/// The cache-aware sibling of `analyze_traced`, called by the analysis stratum driver's prule
/// sweep. An untracing sink short-circuits straight back to `analyze_cached`.
// Bundling these would hide that the list is its untraced sibling's, plus a sink and a parent handle.
#[allow(clippy::too_many_arguments)]
pub fn analyze_cached_traced(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    input: &Shape,
    cache: &crate::cache::RuleCache,
    stats: Option<PRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    prune: bool,
) -> Vec<Shape> {
    if !trace.is_tracing() {
        return analyze_cached(g, pid, rule, input, cache, stats, prune);
    }
    if let Some(ctx) = stats {
        ctx.stats
            .record_prule_attempt(ctx.stratum, ctx.id, ctx.direction, input.len() as u64);
    }
    // Owning-table resolution: see `synthesize_with_mpr_cached`.
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let table = &g.char_tables[table_id.0 as usize];
    let mut ms = MutShape::for_rewrite(g, table, input);
    let mut applied = false;
    let pc = cache.prule_rewrite(pid);

    for (i, sr) in rule.subrules.iter().enumerate() {
        if !pg_fst::work::consume() {
            break;
        }
        let sc = &pc.subrules[i];
        let did = match classify(rule, sr) {
            Kind::Feature => {
                let target = sc
                    .ana_target
                    .as_ref()
                    .expect("Feature subrule always has a compiled ana target");
                let names = sc
                    .ana_target_names
                    .as_ref()
                    .expect("Feature subrule always has compiled ana target group names");
                if sr.self_opaquing {
                    let mut any = false;
                    while ana_feature(
                        g,
                        table,
                        rule,
                        sr,
                        &mut ms,
                        target,
                        names,
                        &sc.ana_left,
                        &sc.ana_right,
                    ) {
                        any = true;
                    }
                    any
                } else {
                    ana_feature(
                        g,
                        table,
                        rule,
                        sr,
                        &mut ms,
                        target,
                        names,
                        &sc.ana_left,
                        &sc.ana_right,
                    )
                }
            }
            Kind::Narrow => reapply_deletion(del_reapps(g, rule, sr, prune), || {
                if sr.rhs.nodes.is_empty() {
                    ana_narrow_deletion(
                        g,
                        table,
                        rule,
                        sr,
                        &mut ms,
                        &sc.ana_left,
                        &sc.ana_right,
                        prune,
                    )
                } else {
                    let names = sc
                        .ana_target_names
                        .as_deref()
                        .expect("Narrow-general subrule always has compiled group names");
                    ana_narrow_general(
                        g,
                        table,
                        rule,
                        sr,
                        &mut ms,
                        sc.ana_target
                            .as_ref()
                            .expect("Narrow-general subrule always has a compiled ana target"),
                        names,
                        &sc.ana_left,
                        &sc.ana_right,
                    )
                }
            }),
            Kind::Epenthesis => {
                if sr.self_opaquing {
                    let mut any = false;
                    while ana_epenthesis(
                        g,
                        table,
                        sr,
                        &mut ms,
                        sc.ana_target.as_ref(),
                        sr.rhs.nodes.len(),
                        &sc.ana_left,
                        &sc.ana_right,
                        rule.mode,
                        reverse(dir_of(rule)),
                    ) {
                        any = true;
                    }
                    any
                } else {
                    ana_epenthesis(
                        g,
                        table,
                        sr,
                        &mut ms,
                        sc.ana_target.as_ref(),
                        sr.rhs.nodes.len(),
                        &sc.ana_left,
                        &sc.ana_right,
                        rule.mode,
                        reverse(dir_of(rule)),
                    )
                }
            }
        };
        applied |= did;
        let snap = Word::new(ms.to_shape(), StratumId(0));
        if did {
            trace.phonological_rule_unapplied(parent, pid, i as i32, &snap);
        } else {
            trace.phonological_rule_not_unapplied(parent, pid, i as i32, &snap);
        }
    }

    let result = if applied {
        vec![ms.to_shape()]
    } else {
        Vec::new()
    };
    if let Some(ctx) = stats {
        ctx.stats
            .record_prule_outcome(ctx.stratum, ctx.id, ctx.direction, result.len() as u64);
    }
    result
}

// Feature-change (LHS.count == RHS.count).

/// The `ana_feature` target FST's per-node lanes (FST-facing `LHS ⊕ RHS` priority-union), factored out so cache construction compiles this target once rather than per call.
fn ana_feature_target_lanes(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
) -> Vec<Vec<u64>> {
    ana_feature_target(g, table, rule, sr).0
}

/// Resolve lanes and bindings from the effective analysis target; overwritten LHS variables cannot bind the surface.
fn ana_feature_target(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
) -> (Vec<Vec<u64>>, Vec<Vec<VarOccur>>) {
    let lhs_vars = pattern_var_occurrences(&rule.lhs);
    let rhs_vars = pattern_var_occurrences(&sr.rhs);
    rule.lhs
        .nodes
        .iter()
        .zip(&sr.rhs.nodes)
        .enumerate()
        .map(|(k, (lhs_n, rhs_n))| {
            let mut lanes = node_full_lanes(g, table, lhs_n);
            let pins = node_pins(g, table, rhs_n);
            let mut vars = lhs_vars[k].clone();
            vars.retain(|occ| {
                !pins.iter().any(|&(f, _)| f == occ.feature)
                    && !rhs_vars[k].iter().any(|rhs| rhs.feature == occ.feature)
            });
            for &(f, bits) in &pins {
                lanes[f] = bits;
            }
            for occ in &rhs_vars[k] {
                lanes[occ.feature] = full_mask(g, occ.feature);
            }
            vars.extend(rhs_vars[k].iter().cloned());
            let mut lanes = to_fst_lanes(g, &lanes);
            if let Some(strrep) = StrRepMatcher::new(g, table) {
                if let PatternNode::CharDef(cd) = rhs_n {
                    strrep.constrain(&mut lanes, cd.0);
                } else if let Some(members) = segment_class_members(g, rhs_n) {
                    // A class inside one identity chunk constrains the FST exactly; a wider one is left to `ana_feature`'s `admits_any_strrep` check, since one lane row cannot express alternatives across chunks.
                    let chunks = strrep.chunks_of(members.iter().map(|cd| cd.0));
                    if let [(chunk, bits)] = chunks[..] {
                        strrep.constrain_chunk(&mut lanes, chunk, bits);
                    }
                } else if let PatternNode::CharDef(cd) = lhs_n {
                    strrep.constrain(&mut lanes, cd.0);
                }
            }
            (lanes, vars)
        })
        .unzip()
}

/// C# `FeatureAnalysisRewriteRuleSpec`: the analysis target is the `LHS ⊕ RHS` priority-union (reversed direction, nondeterministic); must use `compile_lane_fst_grouped` and its per-row groups, never a positional `node_of[s..e]` slice — an earlier rule's vacuous unapply can interpose an Optional segment between two real target positions, making every candidate over-wide and the rule silently unapply nothing.
#[allow(clippy::too_many_arguments)]
fn ana_feature(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    ms: &mut MutShape,
    target: &Fst,
    names: &[String],
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
) -> bool {
    // RHS alpha-variable occurrences, positionally aligned to `sr.rhs.nodes` (needed by the target pattern, see `ana_feature_target_lanes`, and the changed-feature set below).
    let rhs_vars = pattern_var_occurrences(&sr.rhs);
    let lhs_vars = pattern_var_occurrences(&rule.lhs);

    // The spellings the LHS node stands for, which unapplying adds back to the surface node; only a featureless grammar carries them.
    let input_spellings: Vec<Option<&[CharDefId]>> = rule
        .lhs
        .nodes
        .iter()
        .map(|node| match (ms.strrep, node) {
            (None, _) => None,
            (Some(_), PatternNode::CharDef(cd)) => Some(std::slice::from_ref(cd)),
            (Some(_), _) => segment_class_members(g, node),
        })
        .collect();
    // The spellings the RHS class gives the surface node: a segment class on the right says which surface nodes the rule could have produced.
    let output_classes: Vec<Option<&[CharDefId]>> = sr
        .rhs
        .nodes
        .iter()
        .map(|node| ms.strrep.and(segment_class_members(g, node)))
        .collect();

    // Recomputed rather than threaded in: the same recompile-per-call tradeoff `analyze` makes.
    let (target_lanes, target_vars) = ana_feature_target(g, table, rule, sr);

    // C# subtracts matching LHS and RHS variables before resolving bindings.
    let changed: Vec<Vec<(usize, u64)>> = rule
        .lhs
        .nodes
        .iter()
        .zip(&sr.rhs.nodes)
        .enumerate()
        .map(|(k, (lhs_n, rhs_n))| {
            let lhs_lanes = node_full_lanes(g, table, lhs_n);
            let mut fs: Vec<(usize, u64)> = node_pins(g, table, rhs_n)
                .into_iter()
                .filter(|&(f, bits)| lhs_lanes[f] != bits)
                .map(|(f, bits)| (f, lhs_lanes[f] & !bits))
                .collect();
            for occ in &rhs_vars[k] {
                if !lhs_vars[k].contains(occ) && !fs.iter().any(|&(f, _)| f == occ.feature) {
                    fs.push((occ.feature, full_mask(g, occ.feature)));
                }
            }
            fs
        })
        .collect();

    // Which tag half is trustworthy is DIRECTION-DEPENDENT: LTR keeps a row's START fresh, RTL's `get_offsets` swap makes the END fresh instead — and the LTR branch has no full-pipeline coverage (this target always compiles reversed from the rule's own direction), pinned only by `group_probe_diag`'s unit test.
    let rtl = target.direction() == Direction::RightToLeft;
    let recover_pos = |name: &str, regs: &[pg_fst::Register]| -> Option<usize> {
        target
            .get_offsets(name, regs)
            .map(|(a, b)| if rtl { (b - 1) as usize } else { a as usize })
    };

    let mut applied = false;
    // A site rejected once stays rejected: one directional scan decides each site exactly once.
    let mut rejected: HashSet<usize> = HashSet::default();
    loop {
        if !pg_fst::work::consume() {
            return false;
        }
        let (segs, node_of) = ms.segs(false); // analysis filter: Segment|Anchor (no boundaries)
        let mut acted = false;

        // `filter_map` fails open on an unresolved group offset; sort+dedup gives a stable ascending order, then `rtl` reverses it to descending when this target compiles `RightToLeft` — the same direction-first scan order `ordered_spans` gives its `(s, e)`-tuple callers.
        let mut candidates: Vec<Vec<usize>> = Transduce::new(target, &segs)
            .all_matches()
            .iter()
            .filter_map(|r| {
                names
                    .iter()
                    .map(|name| recover_pos(name, &r.registers))
                    .collect::<Option<Vec<usize>>>()
            })
            .collect();
        candidates.sort_unstable();
        candidates.dedup();
        if rtl {
            candidates.reverse();
        }

        for row_starts in candidates {
            let s = row_starts[0];
            if rejected.contains(&s) {
                continue;
            }
            let target_nodes: Vec<usize> = row_starts.iter().map(|&pos| node_of[pos]).collect();
            let e = row_starts[row_starts.len() - 1] + 1;
            if target_nodes.iter().any(|&n| ms.nodes[n].dirty) {
                continue;
            }
            let Some(left_match) = left_env_match_for_binding(left, &segs, s) else {
                rejected.insert(s);
                continue;
            };
            let Some(right_match) = right_env_match_for_binding(right, &segs, e) else {
                rejected.insert(s);
                continue;
            };
            // Alpha-variable agreement (C# threads `match.VariableBindings` through the analysis matcher and env matchers exactly as synthesis does); reject violating candidates.
            if resolve_bindings(
                g,
                ms,
                &node_of,
                &target_nodes,
                &segs,
                s,
                e,
                &target_vars,
                left,
                &left_match,
                right,
                &right_match,
                false,
                false,
            )
            .is_none()
            {
                rejected.insert(s);
                continue;
            }
            // UseDefaults confirm, same as synthesis's analogous call, but against the analysis target's combined `LHS ⊕ RHS` lanes; see `pattern_defaults_ok`.
            if !pattern_defaults_ok(g, ms, &target_nodes, &target_lanes) {
                rejected.insert(s);
                continue;
            }
            if target_nodes.iter().enumerate().any(|(k, &node)| {
                output_classes[k].is_some_and(|m| !ms.nodes[node].admits_any_strrep(m))
            }) {
                rejected.insert(s);
                continue;
            }
            // IsUnapplicationNonvacuous (C# `FeatureAnalysisRewriteRuleSpec.cs`): nonvacuous iff some changed feature's current value does not already superset the bits being OR'd in — i.e. the OR would actually add bits, not merely "isn't already fully unconstrained".
            let nonvacuous = target_nodes.iter().enumerate().any(|(k, &node)| {
                changed[k]
                    .iter()
                    .any(|&(f, neg)| ms.nodes[node].lanes[f] & neg != neg)
                    || rhs_vars[k].iter().any(|occ| {
                        let mask = full_mask(g, occ.feature);
                        ms.nodes[node].lanes[occ.feature] & mask != mask
                    })
                    || input_spellings[k].is_some_and(|spellings| {
                        spellings
                            .iter()
                            .any(|cd| !ms.nodes[node].contains_strrep(cd.0))
                    })
            });
            if !nonvacuous {
                rejected.insert(s);
                continue;
            }
            for (k, &node) in target_nodes.iter().enumerate() {
                for &(f, neg) in &changed[k] {
                    let mask = full_mask(g, f);
                    let previous = ms.nodes[node].lanes[f];
                    ms.nodes[node].lanes[f] |= neg;
                    if previous != mask
                        && ms.nodes[node].lanes[f] == mask
                        && !ms.nodes[node].generated_full.contains(&(f as u32))
                    {
                        ms.nodes[node].generated_full.push(f as u32);
                    }
                }
                ms.nodes[node].dirty = true;
                if let Some(spellings) = input_spellings[k] {
                    for cd in spellings {
                        ms.nodes[node].add_strrep(g, table, cd.0);
                    }
                } else if ms.strrep.is_none() {
                    ms.nodes[node].char_def = pg_shape::NO_CHAR_DEF;
                    ms.nodes[node].cd_set = CdSet::Unrestricted;
                }
            }
            applied = true;
            acted = true;
            break;
        }
        if !acted {
            break;
        }
    }
    applied
}

// Narrow: deletion (RHS empty) / narrowing / expansion.

/// C# `RewriteRuleSpec.RedundantMatch` for the re-insertion at `gap`: the match holds only by skipping an optional neighbour, so the gap beyond it builds the same candidate; C# takes the left neighbour as the raw previous node; PanGloss cannot test a boundary there, so one before the gap skips the left test and prunes less.
fn redundant_deletion_gap(
    g: &Grammar,
    segs: &mut [Segment],
    gap: usize,
    boundary_before_gap: bool,
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
) -> bool {
    // Whether `node` is optional and the environment on one side fails once it is mandatory.
    let fails_mandatory = |segs: &mut [Segment], node: usize, side_left: bool| -> bool {
        let env = if side_left { left } else { right };
        if env.is_none() || !segs[node].optional {
            return false;
        }
        segs[node].optional = false;
        let holds = if side_left {
            environment_bindings(
                g,
                segs,
                node + 1,
                node + 1,
                left,
                &None,
                Bindings::default(),
            )
        } else {
            environment_bindings(g, segs, node, node, &None, right, Bindings::default())
        };
        segs[node].optional = true;
        holds.is_none()
    };
    if gap > 0 && !boundary_before_gap && fails_mandatory(segs, gap - 1, true) {
        return true;
    }
    if gap >= segs.len() || right.is_none() || !segs[gap].optional {
        return false; // the right test needs an optional neighbour and a right environment
    }
    // The right test runs after the left environment matched, so left bindings suppress it.
    let left_binds = environment_bindings(g, segs, gap, gap, left, &None, Bindings::default())
        .is_none_or(|b| !b.is_empty());
    !left_binds && fails_mandatory(segs, gap, false) && !fails_mandatory(segs, gap, true)
}

/// The empty-RHS branch of C#'s narrowing analysis: match a single site node, then re-insert the LHS segments as **optional** after it; sites are collected against the un-mutated shape and applied descending. With `prune` (Machine's `RemoveRedundantDeletionUnapplications`) a one-subrule rule with a one-node LHS skips the sites [`redundant_deletion_gap`] finds redundant.
#[allow(clippy::too_many_arguments)]
fn ana_narrow_deletion(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    ms: &mut MutShape,
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
    prune: bool,
) -> bool {
    debug_assert!(
        sr.rhs.nodes.is_empty(),
        "ana_narrow_deletion is the IsTargetEmpty branch only"
    );
    let star = star_deletion(rule, sr, prune);
    let lhs_nodes: Vec<MutNode> = rule
        .lhs
        .nodes
        .iter()
        .map(|n| with_class_identity(g, table, n, new_seg_node(g, table, n, true))) // re-inserted deleted segment is OPTIONAL
        .map(|mut n| {
            n.iterative = star; // a one-segment deletion re-inserts any number of copies
            n
        })
        .collect();

    // Sites: gaps after each segment node where the (deleted) LHS could sit and both environments hold; insertion goes after the site node.
    let lhs_vars = pattern_var_occurrences(&rule.lhs);
    let (mut segs, node_of) = ms.segs(false);
    let mut sites: Vec<(usize, Bindings)> = Vec::new(); // shape node index after which to insert
    let prune = star;
    // Whether a live boundary node lies strictly between shape nodes `a` and `b`.
    let boundary_between = |a: usize, b: usize| {
        ms.nodes[a + 1..b]
            .iter()
            .any(|n| !n.deleted && n.kind == NodeKind::Boundary)
    };

    // The word-initial gap is a real site: C#'s substitute pattern matches the left anchor (node 0, here) and inserts right after it; without this a word-initial deletion can't be re-inserted.
    if let Some(bindings) = environment_bindings(g, &segs, 0, 0, left, right, Bindings::default()) {
        if !(prune && redundant_deletion_gap(g, &mut segs, 0, false, left, right)) {
            sites.push((0, bindings));
        }
    }
    for (site, &node) in node_of.iter().enumerate() {
        if !pg_fst::work::consume() {
            return false;
        }
        let left_end = site + 1; // context up to and including the site node
        let right_start = site + 1;
        if let Some(bindings) = environment_bindings(
            g,
            &segs,
            left_end,
            right_start,
            left,
            right,
            Bindings::default(),
        ) {
            if prune {
                let next = node_of.get(site + 1).copied().unwrap_or(ms.nodes.len());
                if redundant_deletion_gap(
                    g,
                    &mut segs,
                    left_end,
                    boundary_between(node, next),
                    left,
                    right,
                ) {
                    continue;
                }
            }
            sites.push((node, bindings));
        }
    }
    if sites.is_empty() {
        return false;
    }
    // Apply descending so earlier insertions don't shift later site indices.
    count_class_identity(&lhs_nodes, sites.len());
    let mut changed = false;
    for (site_node, bindings) in sites.iter().rev() {
        let mut inserted = lhs_nodes.clone();
        for (node, vars) in inserted.iter_mut().zip(&lhs_vars) {
            node.unresolved_variables = vars.iter().map(|occ| occ.feature as u32).collect();
            apply_variable_bindings(g, node, vars, bindings);
        }
        // Machine 1ddef2bd `RewriteRuleSpec.MatchSubrule` runs this analysis right to left and inserts after the matched node's raw `Prev`, so the node lands just before the next segment or anchor, past any boundary (v12-072).
        let at = (site_node + 1..ms.nodes.len())
            .find(|&j| ms.nodes[j].kind != NodeKind::Boundary)
            .unwrap_or(ms.nodes.len());
        // "Any number" next to the same "any number" is still that star: a gap already holding an identical star beside the insertion point gains nothing, and a second node would only repeat every match around it.
        if star
            && lhs_vars.iter().all(Vec::is_empty)
            && [at.checked_sub(1), Some(at)]
                .into_iter()
                .flatten()
                .filter_map(|j| ms.nodes.get(j))
                .any(|n| same_star(n, &inserted[0]))
        {
            continue;
        }
        ms.nodes.splice(at..at, inserted);
        changed = true;
    }
    changed
}

/// Whether `a` is the same Kleene star as `b`: both optional and iterative segments with the same spelling and features.
fn same_star(a: &MutNode, b: &MutNode) -> bool {
    !a.deleted
        && a.kind == NodeKind::Segment
        && b.kind == NodeKind::Segment
        && a.optional
        && a.iterative
        && b.optional
        && b.iterative
        && a.char_def == b.char_def
        && a.cd_set == b.cd_set
        && a.lanes == b.lanes
        && a.explicit_full == b.explicit_full
        && a.generated_full == b.generated_full
        && a.unresolved_variables == b.unresolved_variables
}

/// The non-empty-RHS branch zips LHS segments into captured RHS nodes, inserts LHS leftovers as Optional, and marks surplus RHS nodes Optional. Matches apply descending because index-based nodes do not survive insertion.
#[allow(clippy::too_many_arguments)]
fn ana_narrow_general(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    ms: &mut MutShape,
    target: &Fst,
    names: &[String],
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
) -> bool {
    // The matched pattern here is the RHS, so its own alpha-variable occurrences get bound during matching (target position k ↔ RHS node k); the reconstructed LHS nodes consume those bindings before either insertion or union.
    let rhs_vars = pattern_var_occurrences(&sr.rhs);
    let lhs_vars = pattern_var_occurrences(&rule.lhs);
    let rhs_lanes: Vec<_> = sr
        .rhs
        .nodes
        .iter()
        .map(|n| node_full_lanes(g, table, n))
        .collect();
    let lhs_template: Vec<MutNode> = rule
        .lhs
        .nodes
        .iter()
        .map(|n| new_seg_node_dirty(g, table, n, true, false)) // C# inserts optional leftovers without dirty marks
        .collect();

    // Analysis filter: Segment|Anchor (no boundaries), matching `ana_feature`/the deletion case.
    let (segs, node_of) = ms.segs(false);
    let mut matches: Vec<(usize, usize, Vec<usize>, Bindings)> = Vec::new();
    let mut consider = |s: usize, e: usize, target_nodes: Vec<usize>| {
        if !pattern_defaults_ok(g, ms, &target_nodes, &rhs_lanes) {
            return;
        }
        let Some(left_match) = left_env_match_for_binding(left, &segs, s) else {
            return;
        };
        let Some(right_match) = right_env_match_for_binding(right, &segs, e) else {
            return;
        };
        let Some(bindings) = resolve_bindings(
            g,
            ms,
            &node_of,
            &target_nodes,
            &segs,
            s,
            e,
            &rhs_vars,
            left,
            &left_match,
            right,
            &right_match,
            false,
            false,
        ) else {
            return;
        };
        matches.push((s, e, target_nodes, bindings));
    };

    for positions in grouped_target_positions(target, names, &segs) {
        if !pg_fst::work::consume() {
            return false;
        }
        let s = *positions
            .first()
            .expect("narrowing target must capture each non-empty RHS position");
        let e = positions
            .last()
            .expect("narrowing target must capture each non-empty RHS position")
            + 1;
        let target_nodes: Vec<usize> = positions.iter().map(|&pos| node_of[pos]).collect();
        consider(s, e, target_nodes);
    }
    if matches.is_empty() {
        return false;
    }

    // Apply descending (by match start) so earlier splices don't shift not-yet-applied matches' node indices.
    for (_, _, target_nodes, bindings) in matches.into_iter().rev() {
        // Resolve RHS alpha-variable bindings onto the reconstructed LHS before unioning or inserting it.
        let mut resolved_lhs = lhs_template.clone();
        for (node, vars) in resolved_lhs.iter_mut().zip(&lhs_vars) {
            node.unresolved_variables = vars.iter().map(|occ| occ.feature as u32).collect();
            apply_variable_bindings(g, node, vars, &bindings);
        }

        let mut target_segments = target_nodes.iter().copied();
        let mut leftovers = Vec::new();
        let mut zipper = true;
        for (index, lhs_node) in resolved_lhs.into_iter().enumerate() {
            // C# stops the zipper at an unbound input variable.
            let unresolved = lhs_vars
                .get(index)
                .is_some_and(|vars| vars.iter().any(|occ| !bindings.contains_key(&occ.var)));
            // C# NarrowAnalysisRewriteRuleSpec.Unapply:67–88 leaves symbolic captures unconsumed.
            if zipper && lhs_node.kind == NodeKind::Segment && !unresolved {
                if let Some(target_node) = target_segments
                    .clone()
                    .next()
                    .filter(|&node| ms.nodes[node].unresolved_variables.is_empty())
                {
                    target_segments.next();
                    union_narrowing_node(g, table, &mut ms.nodes[target_node], &lhs_node);
                    continue;
                }
            }
            zipper = false;
            leftovers.push(lhs_node);
        }
        for target_node in target_segments {
            ms.nodes[target_node].optional = true;
        }
        let insert_at = *target_nodes.last().unwrap() + 1;
        ms.nodes.splice(insert_at..insert_at, leftovers);
    }
    true
}

/// Unions a resolved LHS Segment into a captured RHS Segment: lane-wise OR, and StrRep union unless either side is unrestricted, as `FeatureStruct.Union` drops a missing key.
fn union_narrowing_node(g: &Grammar, table: &CharDefTable, target: &mut MutNode, lhs: &MutNode) {
    debug_assert_eq!(target.kind, NodeKind::Segment);
    debug_assert_eq!(lhs.kind, NodeKind::Segment);
    debug_assert_eq!(
        target.lanes.len(),
        lhs.lanes.len(),
        "narrowing union nodes must use the same feature-lane width"
    );
    let target_has_strrep =
        target.char_def != pg_shape::NO_CHAR_DEF || matches!(&target.cd_set, CdSet::Members(_));
    let lhs_has_strrep = lhs.char_def != pg_shape::NO_CHAR_DEF;

    for f in 0..target.lanes.len() {
        let mask = full_mask(g, f);
        let before = target.lanes[f];
        let lhs_present = lhs.lanes[f] != mask || lhs.is_explicit_full(f);
        let target_present = before != mask || target.is_explicit_full(f);
        target.lanes[f] |= lhs.lanes[f];
        if f < g.phon_features.len() && target.lanes[f] == mask {
            if !lhs_present || !target_present {
                target
                    .generated_full
                    .retain(|&feature| feature as usize != f);
            } else if (before != mask || lhs.generated_full.contains(&(f as u32)))
                && !target.generated_full.contains(&(f as u32))
            {
                target.generated_full.push(f as u32);
            }
        }
    }

    if target_has_strrep && lhs_has_strrep {
        target.add_strrep(g, table, lhs.char_def);
    } else {
        target.char_def = pg_shape::NO_CHAR_DEF;
        target.cd_set = CdSet::Unrestricted;
    }
}

// Epenthesis (LHS empty).

/// The `ana_epenthesis` target FST's per-node lanes (RHS segment sequence, FST-facing), factored out for [`RuleCache`](crate::cache::RuleCache) to compile once; empty means a degenerate no-op subrule with no target at all.
fn ana_epenthesis_target_lanes(
    g: &Grammar,
    table: &CharDefTable,
    sr: &RewriteSubruleDef,
) -> Vec<Vec<u64>> {
    sr.rhs
        .nodes
        .iter()
        .map(|n| {
            let mut lanes = to_fst_lanes(g, &node_full_lanes(g, table, n));
            if let (Some(strrep), PatternNode::CharDef(cd)) = (StrRepMatcher::new(g, table), n) {
                strrep.constrain(&mut lanes, cd.0);
            }
            lanes
        })
        .collect()
}

/// C# `EpenthesisAnalysisRewriteRuleSpec` (reapply Normal/SelfOpaquing): matches the epenthesized segment(s) and marks them **optional** rather than deleting, so a later lexical lookup may skip them; the nonvacuous guard skips already-optional nodes.
#[allow(clippy::too_many_arguments)]
fn epenthesis_target_environments_match(
    g: &Grammar,
    ms: &MutShape,
    segs: &[Segment],
    target_nodes: &[usize],
    target_vars: &[Vec<VarOccur>],
    s: usize,
    e: usize,
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
) -> bool {
    let mut bindings = Bindings::default();
    for (&node, vars) in target_nodes.iter().zip(target_vars) {
        for occ in vars {
            let bits = rewrite_variable_bits(g, occ, &ms.nodes[node]);
            if !bind_or_check(
                g,
                &mut bindings,
                occ,
                bits,
                false,
                bits == full_mask(g, occ.feature)
                    && !ms.nodes[node]
                        .generated_full
                        .contains(&(occ.feature as u32)),
            ) {
                return false;
            }
        }
    }
    environment_bindings(g, segs, s, e, left, right, bindings).is_some()
}

#[allow(clippy::too_many_arguments)]
fn ana_epenthesis(
    g: &Grammar,
    table: &CharDefTable,
    sr: &RewriteSubruleDef,
    ms: &mut MutShape,
    target: Option<&Fst>,
    expected_len: usize,
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
    mode: RewriteMode,
    dir: Direction,
) -> bool {
    let Some(target) = target else {
        return false; // no RHS material to have epenthesized (see `ana_epenthesis_target_lanes`).
    };

    let target_vars = pattern_var_occurrences(&sr.rhs);
    let target_lanes: Vec<_> = sr
        .rhs
        .nodes
        .iter()
        .map(|n| node_full_lanes(g, table, n))
        .collect();
    if mode == RewriteMode::Simultaneous {
        let (segs, node_of) = ms.segs(false);
        let mut applied = false;
        for (s, e) in all_spans(target, &segs) {
            if !pg_fst::work::consume() {
                return false;
            }
            let target_nodes: Vec<usize> = node_of[s..e].to_vec();
            // WHY: Reject an over-wide Optional-skip span before it can mark the wrong extra node.
            if !width_matches(&target_nodes, expected_len) {
                continue;
            }
            if !pattern_defaults_ok(g, ms, &target_nodes, &target_lanes) {
                continue;
            }
            if !epenthesis_target_environments_match(
                g,
                ms,
                &segs,
                &target_nodes,
                &target_vars,
                s,
                e,
                left,
                right,
            ) {
                continue;
            }
            // WHY: Require at least one target node that is not already optional.
            if target_nodes.iter().all(|&n| ms.nodes[n].optional) {
                continue;
            }
            for &n in &target_nodes {
                ms.nodes[n].optional = true;
                ms.nodes[n].dirty = true;
            }
            applied = true;
        }
        return applied;
    }

    // WHY: IterativePhonologicalPatternRule.cs marks one target dirty, then resumes in matcher direction.
    let mut cursor = None;
    let mut applied = false;
    loop {
        if !pg_fst::work::consume() {
            return false;
        }
        let (segs, node_of) = ms.segs(false);
        let mut spans = all_spans(target, &segs);
        if dir == Direction::RightToLeft {
            spans.reverse();
        }
        let mut acted = false;
        for (s, e) in spans {
            if !pg_fst::work::consume() {
                return false;
            }
            let target_nodes: Vec<usize> = node_of[s..e].to_vec();
            if target_nodes.is_empty()
                || target_nodes.iter().any(|&n| ms.nodes[n].dirty)
                || !width_matches(&target_nodes, expected_len)
                || !pattern_defaults_ok(g, ms, &target_nodes, &target_lanes)
                || !epenthesis_target_environments_match(
                    g,
                    ms,
                    &segs,
                    &target_nodes,
                    &target_vars,
                    s,
                    e,
                    left,
                    right,
                )
                || target_nodes.iter().all(|&n| ms.nodes[n].optional)
            {
                continue;
            }
            let start_node = *target_nodes.first().expect("nonempty epenthesis target");
            let end_node = *target_nodes.last().expect("nonempty epenthesis target");
            let beyond = match dir {
                Direction::LeftToRight => end_node + 1,
                Direction::RightToLeft => start_node.saturating_sub(1),
            };
            if let Some(start) = cursor {
                if (dir == Direction::LeftToRight && start_node < start)
                    || (dir == Direction::RightToLeft && start_node > start)
                {
                    continue;
                }
            }
            for &n in &target_nodes {
                ms.nodes[n].optional = true;
                ms.nodes[n].dirty = true;
            }
            cursor = Some(beyond);
            applied = true;
            acted = true;
            break;
        }
        if !acted {
            break;
        }
    }
    applied
}

// Small shared builders.

fn dir_of(rule: &RewriteRuleDef) -> Direction {
    dir_from_model(rule.dir)
}

/// `pg_grammar_model::model::Dir` → `pg_fst::Direction`. `pub(crate)` so `pg_rules::metathesis` (whose
/// `MetathesisRuleDef.dir` is the same model `Dir`) can reuse it instead of duplicating the match.
pub(crate) fn dir_from_model(d: pg_grammar_model::model::Dir) -> Direction {
    match d {
        pg_grammar_model::model::Dir::LeftToRight => Direction::LeftToRight,
        pg_grammar_model::model::Dir::RightToLeft => Direction::RightToLeft,
    }
}

pub(crate) fn reverse(d: Direction) -> Direction {
    match d {
        Direction::LeftToRight => Direction::RightToLeft,
        Direction::RightToLeft => Direction::LeftToRight,
    }
}

/// Convert driver full-mask lanes to FST-facing lanes (unconstrained `full_mask` → `u64::MAX`) so the compiled constraint canonicalizes and matches identically.
fn to_fst_lanes(g: &Grammar, lanes: &[u64]) -> Vec<u64> {
    lanes
        .iter()
        .enumerate()
        .map(|(f, &l)| {
            if l == full_mask(g, f) {
                UNCONSTRAINED
            } else {
                l
            }
        })
        .collect()
}

/// Compile an LHS `Pattern` to a target FST via the bridge (deterministic for synthesis).
fn lhs_fst(
    g: &Grammar,
    table_id: TableId,
    lhs: &Pattern,
    dir: Direction,
    deterministic: bool,
) -> Fst {
    let bridge = PatternBridge::new(g)
        .with_table(table_id)
        .strrep(true)
        .deterministic(deterministic);
    let mut compiled = bridge.compile_pattern(lhs).expect("LHS compiles");
    // `pg_fst` never reorders internally (see `compile_lane_fst`); unreversed, a right-to-left multi-segment LHS matches only its own mirror image.
    if dir == Direction::RightToLeft {
        compiled.input.nodes.reverse();
    }
    compiled.input.compile_with_direction(dir)
}

/// Build a fresh segment `MutNode` from an RHS/LHS pattern node; `optional` sets the Optional flag (used by analysis re-insertion of deleted segments). Residual: a `PatternNode::Context` RHS produces a `NO_CHAR_DEF`/`CdSet::Unrestricted` node, unexercised since `Kind::Epenthesis` has zero occurrences in the three reference grammars.
fn new_seg_node(g: &Grammar, table: &CharDefTable, node: &PatternNode, optional: bool) -> MutNode {
    // C# `AddAfter` never sets `Optional`; callers set it explicitly themselves (e.g. `ana_narrow`'s re-inserted deleted segment). Use `new_seg_node_dirty` when `dirty` needs to differ from `optional` (see `apply_synthesis_site`).
    new_seg_node_dirty(g, table, node, optional, optional)
}

thread_local! {
    static CLASS_IDENTITY_NODES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Nodes a class deletion re-inserted with the class's char-def set as their identity, on this thread since the last call; resets the count.
pub fn take_class_identity_nodes() -> u64 {
    CLASS_IDENTITY_NODES.with(|c| c.replace(0))
}

fn count_class_identity(nodes: &[MutNode], times: usize) {
    let n = nodes
        .iter()
        .filter(|n| matches!(n.cd_set, CdSet::Members(_)) && n.char_def == pg_shape::NO_CHAR_DEF)
        .count();
    if n > 0 {
        CLASS_IDENTITY_NODES.with(|c| c.set(c.get() + (n * times) as u64));
    }
}

/// On a featureless grammar a re-inserted segment-class node keeps the class's members, as C#'s node keeps the union of their StrReps (`SegmentNaturalClass.cs`).
fn with_class_identity(
    g: &Grammar,
    table: &CharDefTable,
    pattern: &PatternNode,
    mut node: MutNode,
) -> MutNode {
    let PatternNode::Context(sc) = pattern else {
        return node;
    };
    if !g.phon_features.is_empty() || node.char_def != pg_shape::NO_CHAR_DEF {
        return node;
    }
    let nc = &g.natural_classes[sc.nat_class.0 as usize];
    if let NaturalClassKind::Segments(_) = &nc.kind {
        if let members @ CdSet::Members(_) = pg_grammar_model::segment::nat_class_cd_set(table, nc)
        {
            node.cd_set = members;
        }
    }
    node
}

/// Whether every node has one concrete spelling before inheritance or variable binding.
///
/// The fresh node precedes class identity or inherited refinements, so singleton output is
/// sufficient even for partial-feature classes. Variables and structural pattern forms
/// are refused until their possible outputs have an explicit spelling proof.
pub fn pattern_has_single_spellings(
    g: &Grammar,
    table: &CharDefTable,
    nodes: &[PatternNode],
) -> bool {
    nodes.iter().all(|pattern| {
        match pattern {
            PatternNode::CharDef(cd)
                if table.get(*cd).kind() == pg_grammar_model::chardef::CharDefKind::Boundary =>
            {
                return true;
            }
            PatternNode::CharDef(_) => {}
            PatternNode::Context(context) if context.vars.is_empty() => {}
            PatternNode::Context(_)
            | PatternNode::Quantifier { .. }
            | PatternNode::Segments { .. }
            | PatternNode::Anchor(_) => return false,
        }
        let node = new_seg_node(g, table, pattern, false);
        crate::surface_probe::has_single_spelling(table, node.char_def, &node.cd_set, &node.lanes)
    })
}

/// Like `new_seg_node` but lets `dirty` differ from `optional` (C#'s `AddAfter` + separate `SetDirty`). `kind` must resolve from the char-def table for `PatternNode::CharDef` (a `BoundaryMarker` is a real top-level LHS/RHS element, e.g. Amharic `prule7`) rather than defaulting to `Segment`: a boundary char-def has no phonological features, so mis-kinding it as `Segment` makes it a wildcard that unifies with any affix material, corrupting analysis-side matching.
fn new_seg_node_dirty(
    g: &Grammar,
    table: &CharDefTable,
    node: &PatternNode,
    optional: bool,
    dirty: bool,
) -> MutNode {
    let (char_def, kind) = match node {
        PatternNode::CharDef(cd) => {
            let kind = match table.get(*cd).kind() {
                pg_grammar_model::chardef::CharDefKind::Segment => NodeKind::Segment,
                pg_grammar_model::chardef::CharDefKind::Boundary => NodeKind::Boundary,
            };
            (cd.0, kind)
        }
        // feature-only inserted node: no char-def identity (Context RHS); always Segment.
        _ => (u32::MAX, NodeKind::Segment),
    };
    MutNode {
        kind,
        char_def,
        from_input: false,
        cd_set: CdSet::Unrestricted,
        lanes: node_full_lanes(g, table, node),
        explicit_full: explicit_full_of(table, char_def),
        generated_full: generated_full_of(g, table, node),
        unresolved_variables: Vec::new(),
        optional,
        iterative: false,
        deleted: false,
        dirty,
        input_key: None,
    }
}

// Compile-once cache: `crate::cache::RuleCache`'s per-phonological-rule slice.

/// Per-subrule precompiled matchers. Every field mirrors exactly one compile call the uncached
/// `synthesize_with_mpr`/`analyze` would otherwise make per subrule per call: `syn_left`/
/// `syn_right` serve `synthesize_sites` for every rewrite kind; `ana_left`/`ana_right`
/// likewise serve `ana_feature`/`ana_narrow_deletion`/`ana_narrow_general`/`ana_epenthesis`;
/// `ana_target` is `Some` for `Kind::Feature`, `Kind::Epenthesis` (when its RHS is non-empty), and
/// `Kind::Narrow` when its RHS is non-empty (`ana_narrow_general` — the deletion case,
/// `ana_narrow_deletion`, walks raw LHS pattern nodes directly and never compiles a target FST).
pub(crate) struct SubruleCache {
    pub(crate) syn_left: Option<EnvFst>,
    pub(crate) syn_right: Option<EnvFst>,
    pub(crate) ana_left: Option<EnvFst>,
    pub(crate) ana_right: Option<EnvFst>,
    pub(crate) ana_target: Option<Fst>,
    /// `Some` (one name per `ana_target` row, "g0".."g{N-1}") for `Kind::Feature` and every
    /// non-deletion `Kind::Narrow` subrule (narrowing and expansion); see `compile_lane_fst_grouped`'s
    /// doc and their per-position capture paths. `None` for epenthesis and deletion.
    pub(crate) ana_target_names: Option<Vec<String>>,
}

/// Per-phonological-rule precompiled matchers. `syn_target` is the rule-level synthesis LHS target
/// (`lhs_fst(rule.lhs, dir_of(rule), true)`) — identical for every `Kind::Feature`/`Kind::Narrow`
/// subrule of this rule (both call it with the exact same arguments, since the LHS pattern lives on
/// the *rule*, not the subrule), so it is compiled once per rule, not once per subrule. `None` iff
/// `rule.lhs` is empty (every subrule is then `Kind::Epenthesis`, which never reads `syn_target`).
pub(crate) struct PruleCache {
    pub(crate) syn_target: Option<Fst>,
    pub(crate) subrules: Vec<SubruleCache>,
}

/// Build the compile-once cache for one phonological rule (`crate::cache::RuleCache::build` calls
/// this once per `g.prules` entry). Faithfully mirrors the uncached functions' own compile calls —
/// see `SubruleCache`'s doc for exactly which kind reads which field.
pub(crate) fn build_prule_cache(
    g: &Grammar,
    table_id: TableId,
    rule: &RewriteRuleDef,
) -> PruleCache {
    let table = &g.char_tables[table_id.0 as usize];
    let syn_target =
        (!rule.lhs.nodes.is_empty()).then(|| lhs_fst(g, table_id, &rule.lhs, dir_of(rule), true));
    let subrules = rule
        .subrules
        .iter()
        .map(|sr| {
            let (ana_target, ana_target_names) = match classify(rule, sr) {
                Kind::Feature => {
                    let lanes = ana_feature_target_lanes(g, table, rule, sr);
                    let (fst, names) =
                        compile_lane_fst_grouped(&lanes, reverse(dir_of(rule)), false);
                    (Some(fst), Some(names))
                }
                Kind::Epenthesis => {
                    let lanes = ana_epenthesis_target_lanes(g, table, sr);
                    (
                        (!lanes.is_empty())
                            .then(|| compile_lane_fst(&lanes, reverse(dir_of(rule)), false)),
                        None,
                    )
                }
                // The general-narrowing/expansion case (`ana_narrow_general`) reuses `ana_epenthesis_target_lanes`'s formula ("the RHS segment sequence, FST-facing") rather than duplicating it; the pure-deletion case (`ana_narrow_deletion`) still compiles no FST at all.
                Kind::Narrow => {
                    if sr.rhs.nodes.is_empty() {
                        (None, None)
                    } else {
                        let lanes = ana_epenthesis_target_lanes(g, table, sr);
                        let (fst, names) =
                            compile_lane_fst_grouped(&lanes, reverse(dir_of(rule)), false);
                        (Some(fst), Some(names))
                    }
                }
            };
            SubruleCache {
                syn_left: compile_env(g, table_id, sr.left_env.as_ref()),
                syn_right: compile_env(g, table_id, sr.right_env.as_ref()),
                ana_left: compile_env_analysis(g, table_id, sr.left_env.as_ref()),
                ana_right: compile_env_analysis(g, table_id, sr.right_env.as_ref()),
                ana_target,
                ana_target_names,
            }
        })
        .collect();
    PruleCache {
        syn_target,
        subrules,
    }
}

// docs/research/rewrite-probe-position-stability.md
// Probing-only synthesis for `hc_hybrid::surface`'s `SurfacePhonology` port: soft-deletes instead of physically removing nodes, since C# never removes a node either.

/// Outcome of applying one `RewriteRuleDef`'s subrules to a probing `MutShape` (`probe_apply_rule_cached`).
pub(crate) enum ProbeOutcome {
    NoMatch,
    Applied,
    /// An empty-LHS (`Kind::Epenthesis`) rule was reached; refused rather than approximated, since no reference grammar exercises this shape -- see the module note above.
    Refused,
}

/// Apply the shared synthesis loop while retaining deleted nodes for position tracking.
pub(crate) fn probe_apply_rule_cached(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    ms: &mut MutShape,
    cache: &crate::cache::RuleCache,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
) -> ProbeOutcome {
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let table = &g.char_tables[table_id.0 as usize];
    let pc = cache.prule_rewrite(pid);
    if rule.lhs.nodes.is_empty() {
        return if rule
            .subrules
            .iter()
            .any(|sr| subrule_applicable(g, sr, syn_fs, mpr))
        {
            ProbeOutcome::Refused
        } else {
            ProbeOutcome::NoMatch
        };
    }
    let outcomes = synthesize_sites(
        g,
        table,
        rule,
        ms,
        pc.syn_target.as_ref(),
        &synthesis_envs(pc),
        syn_fs,
        mpr,
        true,
        None,
        None,
    );
    if outcomes
        .iter()
        .any(|o| matches!(o, SubruleOutcome::Applied))
    {
        ProbeOutcome::Applied
    } else {
        ProbeOutcome::NoMatch
    }
}

/// Run every phonological rule of one stratum over a probing `MutShape`, in declaration order --
/// the probing analog of a `LinearRuleCascade<Word,int>`'s single-pass-per-rule application. Every
/// forward rule this port's `synthesize`/`synthesize_with_mpr` can apply yields AT MOST ONE result
/// (`vec![ms.to_shape()]` or empty, never a branching set), so `LinearRuleCascade`'s general
/// recursive "first terminal derivation" (`SurfacePhonology.cs`'s `cascade.Apply(word).
/// DefaultIfEmpty(word).First()`) degenerates to a straight sequential fold here -- there is no
/// branching to search, so applying each rule once, in order, to the SAME persistent `ms` already
/// computes exactly that "first" result. `dirty` is reset before each rule (matching every real
/// call site's `MutShape::from_shape`, which always starts `dirty: false`); `deleted` is NEVER
/// reset -- that is the entire point of this probing path (module note above).
pub(crate) fn probe_synthesize_stratum(
    g: &Grammar,
    prules: &[pg_grammar_model::model::PRuleId],
    ms: &mut MutShape,
    cache: &crate::cache::RuleCache,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
) -> ProbeOutcome {
    for &pid in prules {
        for n in ms.nodes.iter_mut() {
            n.dirty = false;
        }
        match &g.prules[pid.0 as usize] {
            pg_grammar_model::model::PhonRuleDef::Rewrite(r) => {
                if let ProbeOutcome::Refused =
                    probe_apply_rule_cached(g, pid, r, ms, cache, syn_fs, mpr)
                {
                    return ProbeOutcome::Refused;
                }
            }
            pg_grammar_model::model::PhonRuleDef::Metathesis(_) => {
                // Unreachable on the three reference grammars (verified: zero `<MetathesisRule>`s); refuse rather than silently mis-track positions if one is ever added.
                return ProbeOutcome::Refused;
            }
        }
    }
    ProbeOutcome::NoMatch // caller only inspects `Refused` vs. not; see `probe_synthesize_all_strata`.
}

/// Regression pins for `compile_lane_fst_grouped`'s per-row `Group` capture: it recovers each row's REAL matched position across an interposed Optional non-matching segment, and WHICH tag half (start vs end) is reliable flips with compile direction, matching `ana_feature`'s `recover_pos` assumption.
#[cfg(test)]
mod group_probe_diag;

mod block;
pub use block::{focus_outputs, BlockNode};

#[cfg(test)]
#[path = "rewrite_synthesis_tests.rs"]
mod rewrite_synthesis_tests;
