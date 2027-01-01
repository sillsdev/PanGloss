use crate::bridge::StrRepMatcher;
use pg_fst::{Segment, SegmentLanes};
use pg_grammar_model::chardef::{CharDefId, CharDefTable};
use pg_grammar_model::featsys::FlatIndex;
use pg_grammar_model::model::{Grammar, NaturalClassKind, PatternNode};
use pg_shape::{CdBits, CdSet, EffectiveCdSet, NodeFlags, NodeKind, Shape, ShapeBuilder};
use rustc_hash::FxHashSet as HashSet;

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
    /// Where the node sat in the rule's input, for re-anchoring morphs after synthesis: twice its input index for a kept input node, `None` for a replacement or inserted node.
    pub(crate) input_key: Option<u32>,
    /// For a `Kind::Narrow` replacement node, the `input_key` of the first LHS node it replaced (used only for morph-span attribution, never morph order).
    pub(crate) replaced_key: Option<u32>,
    /// The deletion subrule (by address) that restored this node in the current rule application; 0 for every other node.
    pub(crate) restored_by: usize,
    /// `NodeFlags::PINNED`: a restored deletion copy whose `cd_set` no featured rewrite widens until its stratum's phonological rules are undone.
    pub(crate) pinned: bool,
}

impl MutNode {
    /// Whether feature `f` is present with its full symbol set, so a default must not replace it.
    pub(super) fn is_explicit_full(&self, f: usize) -> bool {
        self.explicit_full.contains(&(f as u32)) || self.generated_full.contains(&(f as u32))
    }

    pub(super) fn contains_strrep(&self, cd: u32) -> bool {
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
    pub(super) fn admits_any_strrep(&self, members: &[CharDefId]) -> bool {
        members.iter().any(|cd| self.contains_strrep(cd.0))
    }

    pub(super) fn add_strrep(&mut self, g: &Grammar, table: &CharDefTable, cd: u32) {
        if self.char_def != pg_shape::NO_CHAR_DEF {
            self.cd_set = CdSet::Members(CdBits::from_ids([self.char_def, cd]));
        } else if let CdSet::Members(bits) = &mut self.cd_set {
            bits.insert(cd);
        }
        self.char_def = pg_shape::NO_CHAR_DEF;
        self.lanes[pg_grammar_model::membership::width(&g.phon_features) - 1] |=
            table.get(CharDefId(cd)).membership_bits();
    }

    pub(super) fn rewrite_identity(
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
            if !self.pinned {
                self.cd_set = CdSet::Unrestricted;
            }
        }
    }
}

/// The members of a segment-list class node, which on a featureless grammar is all the class says; `None` for any other node.
pub(super) fn segment_class_members<'a>(
    g: &'a Grammar,
    node: &PatternNode,
) -> Option<&'a [CharDefId]> {
    let PatternNode::Context(sc) = node else {
        return None;
    };
    match &g.natural_classes[sc.nat_class.0 as usize].kind {
        NaturalClassKind::Segments(members) => Some(members),
        NaturalClassKind::Feature(_) | NaturalClassKind::SharedFeatures { .. } => None,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct MutShape {
    pub(crate) w: usize,
    pub(crate) nodes: Vec<MutNode>,
    pub(super) strrep: Option<StrRepMatcher>,
    /// Identity lanes for environment matching on a featured grammar, where `strrep` stays `None`; see `StrRepMatcher::identity`.
    pub(super) identity: Option<StrRepMatcher>,
    /// The nodes the running same-length or epenthesis pass marked dirty; empty between passes.
    pub(super) pass_marks: Vec<usize>,
    /// Whether that pass added a lane bit, a spelling or an optional node, which a matched and rewritten site need not.
    pub(super) pass_changed: bool,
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
                replaced_key: None,
                restored_by: 0,
                pinned: s.flags(i).is_pinned(),
            })
            .collect();
        MutShape {
            w,
            nodes,
            strrep: None,
            identity: None,
            pass_marks: Vec::new(),
            pass_changed: false,
        }
    }

    /// Mark node `n` for the rest of this pass, leaving an earlier mark to whoever set it.
    pub(super) fn mark(&mut self, n: usize) {
        if !self.nodes[n].dirty {
            self.nodes[n].dirty = true;
            self.pass_marks.push(n);
        }
    }

    /// Un-apply an inserted node: it becomes optional and is marked.
    pub(super) fn unapply_inserted(&mut self, n: usize) {
        self.pass_changed |= !self.nodes[n].optional;
        self.nodes[n].optional = true;
        self.mark(n);
    }

    /// Run `pass` as C# runs one subrule, clearing its marks after it as `IterativePhonologicalPatternRule.Apply` does with `ResetDirty()`, and again while `repeat` and it changes the shape. Narrowing's marks stay (#1736, #1740). Returns whether it applied and whether the shape changed.
    pub(super) fn run_passes(
        &mut self,
        repeat: bool,
        mut pass: impl FnMut(&mut Self) -> bool,
    ) -> (bool, bool) {
        let (mut applied, mut changed) = (false, false);
        loop {
            self.pass_changed = false;
            applied |= pass(self);
            for n in self.pass_marks.drain(..) {
                self.nodes[n].dirty = false;
            }
            changed |= self.pass_changed;
            if !(repeat && self.pass_changed) {
                return (applied, changed);
            }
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

    pub(super) fn for_rewrite(g: &Grammar, table: &CharDefTable, s: &Shape) -> Self {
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

    /// The input key of each node `to_shape` keeps, an inserted or replacement node taking the odd key just after the node before it (including deleted nodes); `None` when the rule kept every one of `input_len` interior nodes in place and inserted none. C# keeps a deleted node in the shape, so its morph annotations stay put; `Word::remap_morph_orders` uses these keys to keep morph positions aligned the same way.
    pub(crate) fn anchor_keys(&self, input_len: usize) -> Option<Vec<u32>> {
        let mut keys = Vec::new();
        let mut previous = 0;
        for node in &self.nodes {
            if matches!(node.kind, NodeKind::LeftAnchor | NodeKind::RightAnchor) {
                continue;
            }
            if node.deleted {
                if let Some(key) = node.input_key {
                    previous = key;
                }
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

    /// Like `anchor_keys`, except a `Kind::Narrow` replacement reads `replaced_key` so morph-span attribution sees which input node it replaced without affecting morph order.
    pub(crate) fn span_keys(&self) -> Vec<u32> {
        let mut keys = Vec::new();
        let mut previous = 0;
        for node in &self.nodes {
            if matches!(node.kind, NodeKind::LeftAnchor | NodeKind::RightAnchor) {
                continue;
            }
            if node.deleted {
                if let Some(key) = node.input_key.or(node.replaced_key) {
                    previous = key;
                }
                continue;
            }
            let key = node.input_key.or(node.replaced_key).unwrap_or(previous | 1);
            keys.push(key);
            previous = key;
        }
        keys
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
                    NodeFlags::OPTIONAL
                        | if n.iterative { NodeFlags::ITERATIVE } else { 0 }
                        | if n.pinned { NodeFlags::PINNED } else { 0 },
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
    /// boundaries — see `crate::morph::transfer::segs_of` for the same requirement. It matters both for a
    /// LATER phonological rule re-scanning a shape this one marked, and for the morphological
    /// analysis that reuses those Optional segments off the frozen shape `analyze` returns.
    pub(crate) fn segs(&self, include_boundaries: bool) -> (Vec<Segment>, Vec<usize>) {
        let mut segs = Vec::new();
        let mut node_of = Vec::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if n.deleted {
                continue;
            }
            let mut lanes = SegmentLanes::from_slice(&n.lanes);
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
pub(super) fn explicit_full_of(table: &CharDefTable, char_def: u32) -> Vec<u32> {
    if char_def == pg_shape::NO_CHAR_DEF {
        return Vec::new();
    }
    table
        .get(CharDefId(char_def))
        .explicit_full_features()
        .to_vec()
}

// High indexes tag rewrite provenance in the Segment full-feature list.
pub(super) fn segment_full_markers(node: &MutNode) -> Vec<u32> {
    let mut markers = node.explicit_full.clone();
    for &feature in &node.generated_full {
        markers.push(feature);
        markers.push(u32::MAX - feature);
    }
    markers
}

pub(super) fn generated_full(segment: &Segment, feature: usize) -> bool {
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
                // By members, not pairs: a list's full union is no constraint, and what it writes still meets no narrower one.
                NaturalClassKind::Segments(members)
                | NaturalClassKind::SharedFeatures {
                    listed: members, ..
                } => {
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

pub(super) fn full_mask(g: &Grammar, f: usize) -> u64 {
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
                NaturalClassKind::Feature(pairs)
                | NaturalClassKind::SharedFeatures { pairs, .. } => pairs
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

/// Build a fresh segment `MutNode` from an RHS/LHS pattern node; `optional` sets the Optional flag (used by analysis re-insertion of deleted segments). Residual: a `PatternNode::Context` RHS produces a `NO_CHAR_DEF`/`CdSet::Unrestricted` node, unexercised since `Kind::Epenthesis` has zero occurrences in the three reference grammars.
pub(super) fn new_seg_node(
    g: &Grammar,
    table: &CharDefTable,
    node: &PatternNode,
    optional: bool,
) -> MutNode {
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

pub(super) fn count_class_identity(nodes: &[MutNode], times: usize) {
    let n = nodes
        .iter()
        .filter(|n| matches!(n.cd_set, CdSet::Members(_)) && n.char_def == pg_shape::NO_CHAR_DEF)
        .count();
    if n > 0 {
        CLASS_IDENTITY_NODES.with(|c| c.set(c.get() + (n * times) as u64));
    }
}

/// On a featureless grammar a re-inserted segment-class node keeps the class's members, as C#'s node keeps the union of their StrReps (`SegmentNaturalClass.cs`).
pub(super) fn with_class_identity(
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
pub(super) fn new_seg_node_dirty(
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
        replaced_key: None,
        restored_by: 0,
        pinned: false,
    }
}

// Compile-once cache: `crate::cache::RuleCache`'s per-phonological-rule slice.

#[cfg(test)]
mod tests {
    use super::MutShape;

    /// A site can be rewritten without the shape changing, as an alpha variable on both sides does, so a repeating pass stops on the shape and not on the rewrite.
    #[test]
    fn a_repeating_pass_that_changes_nothing_runs_once() {
        let mut ms = MutShape {
            w: 0,
            nodes: Vec::new(),
            strrep: None,
            identity: None,
            pass_marks: Vec::new(),
            pass_changed: false,
        };
        let mut runs = 0;
        let outcome = ms.run_passes(true, |_| {
            runs += 1;
            runs < 3
        });
        assert_eq!((outcome, runs), ((true, false), 1));
    }
}
