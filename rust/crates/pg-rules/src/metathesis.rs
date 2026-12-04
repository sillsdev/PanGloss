//! Metathesis rule application: synthesis (physical node reorder) / analysis
//! (feature union). Ports `SIL.Machine.Morphology.HermitCrab/PhonologicalRules/{MetathesisRule,
//! AnalysisMetathesisRule(Spec),SynthesisMetathesisRule(Spec)}.cs`. Driven from the same
//! `MutShape` working-shape machinery `pg_rules::rewrite` uses (reused, not duplicated — both
//! ports independently need the "resolve to concrete node data before mutating" discipline the C#
//! implementation also calls for).
//!
//! ## Model shape (deliberate divergence from an authored-`Group`-kind design)
//! `pg_grammar_model::model::MetathesisRuleDef` carries ONE compiled pattern (no separate LHS/RHS split,
//! no environments — C#'s `IPhonologicalPatternSubruleSpec.LeftEnvironmentMatcher`/
//! `RightEnvironmentMatcher` are hardcoded `null` for both Analysis/SynthesisMetathesisRuleSpec) plus
//! two switch positions (`left_switch`/`right_switch`, indices into `pattern.nodes`). An authored
//! `PatternNode::Group` kind (+ a `CompileNode::Group` case in `pg_rules::bridge::PatternBridge`)
//! could represent a switch, but this port does that lowering **post-hoc**
//! instead (`compile_switch_pattern`): compile the plain pattern via `PatternBridge` as usual, then
//! wrap the two switch positions' already-compiled nodes in a named `pg_fst::CompileNode::Group` and
//! recover their matched spans via `Fst::get_offsets` after a match — exactly the technique
//! `pg_rules::rewrite::compile_env_impl` already uses to recover alpha-variable positions, and the
//! same primitive `pg_rules::morph::compile_parts` uses for affix-part captures. This
//! is strictly less new surface (no model/bridge change at all) and is justified by a fact only
//! discovered while building fixtures for this rule: a real grammar's switch group is **always
//! exactly one shape node wide** (`<Segments>`/`<OptionalSegmentSequence>` switch-tagging is DTD-legal
//! but fails to compile against the real C# engine — see
//! `rust/conformance/metathesis/complex_rule/README.md`'s finding), so there is nothing for a
//! model-level Group to usefully wrap that post-hoc wrapping doesn't already achieve. A matched
//! group can still be wider than its node: C# gives a skipped optional boundary to the group of the
//! node matched just before it, so every swap across a boundary moves a multi-node range, and the
//! multi-node machinery below is exercised by real grammars.
//!
//! ## Synthesis (forward, physical reorder)
//! Pattern compiled in *document* order (no swap — mirrors `SynthesisMetathesisRuleSpec`'s ctor,
//! which clones every node as-is, only pinning `Modified=Clean` on the two switch nodes), matched
//! with `rule.dir` over `Segment+Boundary+Anchor` (C# `SynthesisMetathesisRule`'s
//! `MatcherSettings.Filter`), deterministic (C# never sets `Nondeterministic` here). On a match,
//! `synthesis_reorder` physically swaps the two switch ranges (see its doc for the exact
//! node-identity algorithm — a faithful, not shortcut, port of `MoveNodesAfter`); a node strictly
//! between them keeps its slot untouched.
//!
//! ## Analysis (reverse, feature union)
//! Pattern REBUILT (`build_analysis_pattern`), physical-position-driven (see that function's own
//! doc for two fixes vs. an earlier revision, both discovered building `pg_foma`'s FST-metathesis
//! containment suite, `pg_foma::tests::phase_c_metathesis`):
//! 1. **Switch order**: C#'s own `AnalysisMetathesisRuleSpec` ctor (`AnalysisMetathesisRuleSpec.
//!    cs:19-45`) always re-adds `leftGroupName`'s node first, `rightGroupName`'s second — a
//!    TAG-NAME-driven order. For every attested grammar (`left_switch` tagging whichever node is
//!    physically LAST), this coincides with `synthesis_reorder`'s own PHYSICAL-position-driven
//!    behavior (physically-last always ends up first — see that function's doc), so the two
//!    conventions were indistinguishable until `pg_grammar_gen::build::metathesis::build`'s own
//!    recipe exposed the "reversed" case (`left_switch` tagging the physically-FIRST node): C#'s
//!    tag-driven rebuild there would search for the surface's ORIGINAL, un-swapped arrangement (a
//!    vacuous no-op), disagreeing with what synthesis actually produces. This port instead orders
//!    by PHYSICAL position unconditionally (whichever of `left_switch`/`right_switch` is physically
//!    LAST goes first, physically FIRST goes second) — identical output to C#'s tag-driven order for
//!    every attested shape, and additionally a true inverse of `synthesis_reorder` for the reversed
//!    one.
//! 2. **Middle node preserved**: a node strictly between the two switches (by original physical
//!    position) is no longer dropped — it is kept in its own slot, between the two (now reordered)
//!    switch nodes, UNLESS it resolves to a `CharDefKind::Boundary` (a literal `<BoundaryMarker>`):
//!    a boundary is excluded from the analysis match sequence entirely regardless of pattern shape
//!    (`MutShape::segs(false)`'s own `NodeKind::Boundary` exclusion, "Segment+Anchor only, no
//!    boundaries" below), so keeping one in the rebuilt pattern would require a match position that
//!    can never be satisfied — dropping it is not just harmless but necessary. This is why C#'s own
//!    unconditional drop (`AnalysisMetathesisRuleSpec.cs:27-45`'s `TakeWhile(!Group)` on both ends)
//!    never surfaced as a problem in the one real shape its own conformance suite exercises there
//!    (`mrComplexMeta`'s `<BoundaryMarker>`, `metathesis-phase-isolation`'s `mu+?i` word, ported as
//!    `csharp_port_metathesis.rs::complex_rule`) — a boundary is dropped either way. A genuine middle
//!    SEGMENT context node (never attested in any real HermitCrab fixture C#'s own conformance suite
//!    carries, but DTD-legal and reachable via `pg_grammar_gen`) is instead preserved, matching
//!    `synthesis_reorder`'s real behavior (`synthesis_reorder`'s own doc: "a node strictly between
//!    them keeps its slot untouched") and letting analysis actually confirm it.
//!    hc.dll's drop of a middle SEGMENT is a C# defect (sillsdev/machine#619): hc.dll misses the
//!    reorder this port finds. PanGloss deliberately keeps the correct behaviour (divergence 127).
//!
//! Matched with `reverse(rule.dir)` over `Segment+Anchor` only (no boundaries), nondeterministic (C#:
//! shape nodes can be underspecified during analysis). On a match, `ana_union` bitwise-ORs the two
//! matched nodes' lanes onto each other (see its doc for why this equals C#'s `FeatureStruct.Union`
//! under this port's dense-lane representation) and resets both nodes' `char_def` identity to
//! `NO_CHAR_DEF` (mirroring `pg_rules::rewrite::syn_feature`'s identical, already-documented choice
//! for the same "a feature-changed node must stop being treated as a concrete, single-char-def-
//! identity node" reason).
//!
//! ## MPR/POS immunity
//! No subrule-level gating exists at all (see `pg_grammar_model::model::MetathesisRuleDef`'s doc) — every
//! `synthesize`/`analyze` call here always considers the rule applicable. Deliberately **not** pinned
//! by a dedicated test: the DTD's `<MetathesisRule>` has no `requiredMPRFeatures`/`excludedMPRFeatures`/
//! `requiredPartsOfSpeech` attribute at all, so there is no grammar any test could author that would
//! even attempt to gate one — this doc comment (and `MetathesisRuleDef`'s matching one) is the pin
//! instead, so a future "fix" adding an `MprSet`/POS parameter to `synthesize`/`analyze` here has to
//! first explain what XML would ever set it.

use pg_featstruct::flat_unifiable;
use pg_fst::{CompileNode, Direction, Fst, Segment, Transduce, ENTIRE_MATCH};
use pg_grammar_model::chardef::{CharDefId, CharDefKind, CharDefTable};
use pg_grammar_model::model::{
    Grammar, MetathesisRuleDef, PRuleId, Pattern, PatternNode, StratumId, TableId,
};
use pg_shape::{CdBits, CdSet, NodeKind, Shape};

use crate::bridge::{PatternBridge, StrRepMatcher};
use crate::rewrite::{dir_from_model, reverse, MutNode, MutShape};
use crate::trace::{FailureReason, TraceHandle, TraceSink};
use crate::word::Word;
use rustc_hash::FxHashSet as HashSet;

const LEFT_GROUP: &str = "L";
const RIGHT_GROUP: &str = "R";

// Pattern compilation.

/// A compiled metathesis pattern plus the traversal-relative anchor flags `match_candidates` must pass to `Transduce::anchored` (not simply the physical `anchor_start`/`anchor_end` `PatternBridge` reports).
struct CompiledSwitchPattern {
    fst: Fst,
    anchor_start: bool,
    anchor_end: bool,
    right_to_left: bool,
    /// Per non-anchor pattern node in physical order: whether it is a literal boundary marker.
    boundary_literal: Vec<bool>,
    /// Physical non-anchor indices of the left and right switch nodes.
    switches: (usize, usize),
}

impl CompiledSwitchPattern {
    /// Whether pattern node `i` is one of the two switches.
    fn is_switch(&self, i: usize) -> bool {
        i == self.switches.0 || i == self.switches.1
    }

    /// Whether pattern nodes `a` and `b` are the two switches, in either order.
    fn switch_pair_is(&self, a: usize, b: usize) -> bool {
        a != b
            && [a, b]
                .iter()
                .all(|&i| i == self.switches.0 || i == self.switches.1)
    }
}

/// Compile `pattern`, wrapping the compiled nodes at `left_idx`/`right_idx` in named capture groups so `match_candidates` can recover their matched spans; a `RightToLeft` pattern's nodes and anchors must be given to the compiler in physically-reversed order, since traversal index 0 is the physically last segment.
/// See docs/research/pg-rules-metathesis-design-notes.md for the verified direction-handling rationale.
fn compile_switch_pattern(
    g: &Grammar,
    table: TableId,
    pattern: &Pattern,
    left_idx: usize,
    right_idx: usize,
    dir: Direction,
    deterministic: bool,
) -> CompiledSwitchPattern {
    let bridge = PatternBridge::new(g)
        .with_table(table)
        .deterministic(deterministic)
        .strrep(true);
    let mut compiled = bridge
        .compile_pattern(pattern)
        .expect("metathesis pattern compiles");
    let switches = (left_idx, right_idx);
    let (mut left_idx, mut right_idx) = (left_idx, right_idx);
    let (anchor_start, anchor_end) = match dir {
        Direction::LeftToRight => (compiled.anchor_start, compiled.anchor_end),
        Direction::RightToLeft => {
            let nodes = &mut compiled.input.nodes;
            nodes.reverse();
            let last = nodes.len() - 1;
            left_idx = last - left_idx;
            right_idx = last - right_idx;
            (compiled.anchor_end, compiled.anchor_start)
        }
    };
    for (idx, name) in [(left_idx, LEFT_GROUP), (right_idx, RIGHT_GROUP)] {
        let child = std::mem::replace(
            &mut compiled.input.nodes[idx],
            CompileNode::Constraint(Vec::new()),
        );
        compiled.input.nodes[idx] = CompileNode::Group {
            name: name.to_string(),
            children: vec![child],
        };
    }
    let fst = compiled.input.compile_with_direction(dir);
    CompiledSwitchPattern {
        fst,
        anchor_start,
        anchor_end,
        right_to_left: dir == Direction::RightToLeft,
        boundary_literal: pattern
            .nodes
            .iter()
            .filter(|n| !matches!(n, PatternNode::Anchor(_)))
            .map(|n| is_boundary_node(g, table, n))
            .collect(),
        switches,
    }
}

/// Full-pattern-node-space index (`MetathesisRuleDef.left_switch`/`right_switch`'s own space, anchors included) → compiled index (anchors excluded); an anchor can only be the first or last element of `pattern.nodes`, so counting non-anchor nodes before `full_idx` is exact.
fn compiled_index(pattern: &Pattern, full_idx: u32) -> usize {
    non_anchor_count(&pattern.nodes[..full_idx as usize])
}

fn non_anchor_count(nodes: &[PatternNode]) -> usize {
    nodes
        .iter()
        .filter(|n| !matches!(n, PatternNode::Anchor(_)))
        .count()
}

/// Rebuild the search pattern analysis needs to recognize whatever `synthesis_reorder` actually produces, physical-position-first (matching `synthesis_reorder`'s real behavior, not C#'s tag-driven order); a middle node is dropped only if `is_boundary_node` says it can never appear in the analysis match sequence.
/// See docs/research/pg-rules-metathesis-design-notes.md for the full reordering rationale.
fn build_analysis_pattern(
    g: &Grammar,
    table: TableId,
    pattern: &Pattern,
    left_switch: u32,
    right_switch: u32,
) -> (Pattern, u32, u32) {
    let (first, last) = if left_switch < right_switch {
        (left_switch, right_switch)
    } else {
        (right_switch, left_switch)
    };
    let mut nodes: Vec<PatternNode> = pattern.nodes[..first as usize].to_vec();
    nodes.push(pattern.nodes[last as usize].clone());
    let left_full = (nodes.len() - 1) as u32;
    for mid in &pattern.nodes[(first as usize + 1)..(last as usize)] {
        if !is_boundary_node(g, table, mid) {
            nodes.push(mid.clone());
        }
    }
    nodes.push(pattern.nodes[first as usize].clone());
    let right_full = (nodes.len() - 1) as u32;
    nodes.extend(pattern.nodes[(last as usize + 1)..].iter().cloned());
    (Pattern { nodes }, left_full, right_full)
}

/// Whether `node` lowers to a `NodeKind::Boundary` shape node at segmentation time (only a literal `<Segment>`/`<BoundaryMarker>` resolving to a `CharDefKind::Boundary` char def); used by `build_analysis_pattern` to decide whether a middle node must be dropped or preserved.
fn is_boundary_node(g: &Grammar, table: TableId, node: &PatternNode) -> bool {
    match node {
        PatternNode::CharDef(id) => {
            g.char_tables[table.0 as usize].get(*id).kind() == CharDefKind::Boundary
        }
        _ => false,
    }
}

// Matching.

/// One accepted candidate: the two switch groups' matched (start,end) ranges in segment-index space (`ms.segs(...)`'s output space, not `ms.nodes` space -- see `seg_range_to_nodes`).
struct Candidate {
    entire: (usize, usize),
    left: (usize, usize),
    right: (usize, usize),
}

/// Every distinct match, direction-first ordered like `pg_rules::rewrite`'s own candidate list.
/// See `docs/research/pg-rules-metathesis-design-notes.md`.
fn match_candidates(pattern: &CompiledSwitchPattern, segs: &[Segment]) -> Vec<Candidate> {
    if segs.is_empty() {
        return Vec::new();
    }
    let fst = &pattern.fst;
    let results = Transduce::new(fst, segs)
        .anchored(pattern.anchor_start, pattern.anchor_end)
        .all_matches();
    let mut out: Vec<(usize, usize, usize, usize, usize, usize)> = results
        .iter()
        .filter_map(|r| {
            let (es, ee) = fst.get_offsets(ENTIRE_MATCH, &r.registers)?;
            let (ls, le) = fst.get_offsets(LEFT_GROUP, &r.registers)?;
            let (rs, re) = fst.get_offsets(RIGHT_GROUP, &r.registers)?;
            Some((
                es as usize,
                ee as usize,
                ls as usize,
                le as usize,
                rs as usize,
                re as usize,
            ))
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    if fst.direction() == Direction::RightToLeft {
        out.reverse();
    }
    out.into_iter()
        .map(|(es, ee, ls, le, rs, re)| Candidate {
            entire: (es, ee),
            left: (ls, le),
            right: (rs, re),
        })
        .collect()
}

/// A candidate's first node in the matcher's direction, as a sort key: the C# matcher tries start nodes in that order.
fn start_key(pattern: &CompiledSwitchPattern, cand: &Candidate) -> usize {
    if pattern.right_to_left {
        usize::MAX - cand.entire.1
    } else {
        cand.entire.0
    }
}

/// How far `cand` reaches in the matcher's direction, as a sort key that puts the furthest first.
fn reach_key(pattern: &CompiledSwitchPattern, cand: &Candidate) -> usize {
    if pattern.right_to_left {
        cand.entire.0
    } else {
        usize::MAX - cand.entire.1
    }
}

/// The `ms.nodes` index of the node that ends `cand` in the matcher's direction.
fn end_node(pattern: &CompiledSwitchPattern, node_of: &[usize], cand: &Candidate) -> usize {
    if pattern.right_to_left {
        node_of[cand.entire.0]
    } else {
        node_of[cand.entire.1 - 1]
    }
}

/// Whether `cand` starts strictly past the node `resume` names, in the matcher's direction; any candidate passes before the first match.
fn past_resume(
    pattern: &CompiledSwitchPattern,
    node_of: &[usize],
    cand: &Candidate,
    resume: Option<usize>,
) -> bool {
    let Some(last) = resume else {
        return true;
    };
    if pattern.right_to_left {
        node_of[cand.entire.1 - 1] < last
    } else {
        node_of[cand.entire.0] > last
    }
}

/// Translate a segment-index range (from a `Candidate`) to the `ms.nodes` indices it covers.
fn seg_range_to_nodes(node_of: &[usize], range: (usize, usize)) -> Vec<usize> {
    node_of[range.0..range.1].to_vec()
}

// Synthesis: physical reorder.

/// C# `SynthesisMetathesisRuleSpec.ApplyRhs`/`MoveNodesAfter`, ported literally rather than as a "swap the two ranges as blocks" shortcut, since a non-Segment node inside a captured range doesn't move but the loop's cursor still advances past it.
/// See docs/research/pg-rules-metathesis-design-notes.md for the full width->1 argument and the table-resolution rationale.
fn synthesis_reorder(
    ms: &mut MutShape,
    left: &[usize],
    right: &[usize],
    table: &CharDefTable,
) -> (usize, Vec<usize>) {
    // Machine 1ddef2bd `ApplyRhs` lines 103-109: the splice needs the later group first, so a rule whose `leftSwitch` names the earlier node has its groups swapped.
    let (left, right) = if left.iter().min() < right.iter().min() {
        (right, left)
    } else {
        (left, right)
    };
    let lo = *left
        .iter()
        .chain(right)
        .min()
        .expect("both ranges non-empty");
    let hi = *left
        .iter()
        .chain(right)
        .max()
        .expect("both ranges non-empty")
        + 1;
    let window: Vec<MutNode> = ms.nodes[lo..hi].to_vec();
    let loc = |abs: usize| abs - lo;
    let left_loc: Vec<usize> = left.iter().map(|&i| loc(i)).collect();
    let right_loc: Vec<usize> = right.iter().map(|&i| loc(i)).collect();

    let mut order: Vec<usize> = (0..window.len()).collect();

    // First: move the right switch's segments to just after the left switch's own last node.
    let left_end = *left_loc.last().expect("switch range non-empty");
    move_nodes_after(&mut order, &window, Some(left_end), &right_loc);

    // Second: move the left switch's segments to just after whatever originally preceded the right switch's start (`None` = insert at the very front).
    let right_start = *right_loc.first().expect("switch range non-empty");
    let before_right = right_start.checked_sub(1);
    move_nodes_after(&mut order, &window, before_right, &left_loc);

    let moved: HashSet<usize> = left_loc
        .iter()
        .chain(right_loc.iter())
        .copied()
        .filter(|&i| window[i].kind == NodeKind::Segment)
        .collect();
    let new_window: Vec<MutNode> = order
        .iter()
        .map(|&i| {
            let mut n = window[i].clone();
            if moved.contains(&i) {
                n.dirty = true;
                // Reset a relocated segment's `char_def` when re-interpreting it against the rule's own owning `table` no longer denotes a meaning-consistent entry (see docs/research/pg-rules-metathesis-design-notes.md for the single- vs multi-table argument this makes safe either way).
                let still_valid = n.char_def != pg_shape::NO_CHAR_DEF
                    && (n.char_def as usize) < table.len()
                    && flat_unifiable(&n.lanes, &table.get(CharDefId(n.char_def)).matching_lanes());
                if !still_valid {
                    n.char_def = pg_shape::NO_CHAR_DEF;
                    n.cd_set = pg_shape::CdSet::Unrestricted;
                }
            }
            n
        })
        .collect();
    ms.nodes.splice(lo..hi, new_window);
    (lo, order)
}

/// One `MoveNodesAfter` call: walks `range` one node at a time; a Segment-typed node is removed and reinserted immediately after `cur`'s current position, a non-Segment node is never moved, and `cur` advances to that node's identity either way.
/// See docs/research/pg-rules-metathesis-design-notes.md for why that "advance even when not moving" detail matters, and the degenerate self-adjacent-range fallback.
fn move_nodes_after(
    order: &mut Vec<usize>,
    window: &[MutNode],
    mut cur: Option<usize>,
    range: &[usize],
) {
    for &n in range {
        if window[n].kind == NodeKind::Segment {
            let np = order.iter().position(|&i| i == n);
            if let Some(np) = np {
                order.remove(np);
            }
            let insert_at = match cur {
                None => 0,
                Some(c) => order
                    .iter()
                    .position(|&i| i == c)
                    .map(|p| p + 1)
                    .unwrap_or(order.len()),
            };
            order.insert(insert_at.min(order.len()), n);
        }
        cur = Some(n);
    }
}

// Analysis: feature union.

/// One node's widened value: its lane bits and, on a featureless grammar, the spellings it stands for (`None` is unrestricted).
struct Widened {
    lanes: Vec<u64>,
    spellings: Option<Vec<u32>>,
}

/// C# `AnalysisMetathesisRuleSpec.ApplyRhs`: for each Segment-typed `(leftNode, rightNode)` pair, union each node's `FeatureStruct` into the other's (a plain bitwise OR over dense lanes, exact given this port's UNCONSTRAINED=u64::MAX representation) and mark both dirty; also resets both nodes' `char_def`, this port's own addition since C#'s `Union` has no analogous per-node identity to reset.
/// See docs/research/pg-rules-metathesis-design-notes.md for the full union-semantics and char_def-reset argument.
fn ana_union(ms: &mut MutShape, pairings: &[(Vec<usize>, Vec<usize>)], cd_count: Option<usize>) {
    // Every pairing reads the unwidened nodes, and a node several pairings reach gets the OR of their results.
    let mut widened: Vec<(usize, Widened)> = Vec::new();
    for (left, right) in pairings {
        for (&a, &b) in left.iter().zip(right) {
            if ms.nodes[a].kind != NodeKind::Segment || ms.nodes[b].kind != NodeKind::Segment {
                continue;
            }
            // A featureless grammar keeps each segment's spelling (`StrRep`); `FeatureStruct.Union` merges the two spelling sets, or drops the key when either side has none.
            let spellings = cd_count.and_then(|n| {
                let (sa, sb) = (
                    spelling_set(&ms.nodes[a], n)?,
                    spelling_set(&ms.nodes[b], n)?,
                );
                let mut all = sa;
                all.extend(sb);
                all.sort_unstable();
                all.dedup();
                Some(all)
            });
            let lanes: Vec<u64> = ms.nodes[a]
                .lanes
                .iter()
                .zip(&ms.nodes[b].lanes)
                .map(|(x, y)| x | y)
                .collect();
            for i in [a, b] {
                let value = Widened {
                    lanes: lanes.clone(),
                    spellings: spellings.clone(),
                };
                match widened.iter_mut().find(|(n, _)| *n == i) {
                    Some((_, prior)) => merge_widened(prior, value),
                    None => widened.push((i, value)),
                }
            }
        }
    }
    for (i, w) in widened {
        ms.nodes[i].lanes = w.lanes;
        ms.nodes[i].dirty = true;
        match &w.spellings {
            Some(all) if all.len() == 1 => {
                ms.nodes[i].char_def = all[0];
                ms.nodes[i].cd_set = CdSet::Unrestricted;
            }
            Some(all) => {
                ms.nodes[i].char_def = pg_shape::NO_CHAR_DEF;
                ms.nodes[i].cd_set = CdSet::Members(CdBits::from_ids(all.iter().copied()));
            }
            None => {
                ms.nodes[i].char_def = pg_shape::NO_CHAR_DEF;
                ms.nodes[i].cd_set = CdSet::Unrestricted;
            }
        }
    }
}

fn merge_widened(into: &mut Widened, other: Widened) {
    for (x, y) in into.lanes.iter_mut().zip(&other.lanes) {
        *x |= y;
    }
    into.spellings = match (into.spellings.take(), other.spellings) {
        (Some(mut a), Some(b)) => {
            a.extend(b);
            a.sort_unstable();
            a.dedup();
            Some(a)
        }
        _ => None,
    };
}

/// The spellings a featureless node stands for, or `None` when it is unrestricted.
fn spelling_set(node: &MutNode, cd_count: usize) -> Option<Vec<u32>> {
    if node.char_def != pg_shape::NO_CHAR_DEF {
        return Some(vec![node.char_def]);
    }
    match &node.cd_set {
        CdSet::Unrestricted => None,
        CdSet::Members(bits) => Some((0..cd_count as u32).filter(|&i| bits.contains(i)).collect()),
    }
}

// Public API (mirrors `pg_rules::rewrite::synthesize`/`analyze`'s signatures/return convention).

/// Apply `rule` forward to `input` (C# `SynthesisMetathesisRule.Apply`). Returns the rewritten shape
/// in a one-element vec if the rule applied, else empty. No MPR/POS gating exists for a metathesis
/// rule at all (see `MetathesisRuleDef`'s doc) — unlike `rewrite::synthesize_with_mpr`, there is no
/// `_with_mpr` sibling to call instead.
pub fn synthesize(g: &Grammar, rule: &MetathesisRuleDef, input: &Shape) -> Vec<Shape> {
    // Resolves `rule`'s own owning stratum's table rather than hardcoding `TableId(0)`.
    // See `docs/research/pg-rules-metathesis-design-notes.md`.
    let table_id = crate::cache::owning_table_for_metathesis_rule(g, rule).unwrap_or(TableId(0));
    let dir = dir_from_model(rule.dir);
    let left_idx = compiled_index(&rule.pattern, rule.left_switch);
    let right_idx = compiled_index(&rule.pattern, rule.right_switch);
    let compiled =
        compile_switch_pattern(g, table_id, &rule.pattern, left_idx, right_idx, dir, true);
    let pattern_len = non_anchor_count(&rule.pattern.nodes);
    // `table` is `synthesis_reorder`'s own per-node validity check's target -- see its doc.
    let table = &g.char_tables[table_id.0 as usize];
    synthesize_with_pattern(
        &compiled,
        pattern_len,
        input,
        table,
        StrRepMatcher::new(g, table),
    )
}

fn synthesize_with_pattern(
    pattern: &CompiledSwitchPattern,
    pattern_len: usize,
    input: &Shape,
    table: &CharDefTable,
    strrep: Option<StrRepMatcher>,
) -> Vec<Shape> {
    synthesize_with_permutation(pattern, pattern_len, input, table, strrep)
        .map(|(shape, _)| shape)
        .into_iter()
        .collect()
}

/// The rewritten shape and, for each of its nodes (anchors included), the index that node had in `input`; `None` when the rule did not apply.
fn synthesize_with_permutation(
    pattern: &CompiledSwitchPattern,
    pattern_len: usize,
    input: &Shape,
    table: &CharDefTable,
    strrep: Option<StrRepMatcher>,
) -> Option<(Shape, Vec<usize>)> {
    let mut ms = MutShape::from_shape_strrep(input, strrep);
    let mut origin: Vec<usize> = (0..ms.nodes.len()).collect();
    let mut applied = false;
    // Machine 1ddef2bd `IterativePhonologicalPatternRule.Apply` resumes past the node that ended the match, wherever the swap moved it, so a later match never starts inside an earlier one (#382).
    let mut resume: Option<usize> = None;
    loop {
        let (segs, node_of) = ms.segs(true);
        let mut acted = false;
        // Unlike analysis this needs no furthest-first sort: only boundaries are optional here, a skipped trailing boundary joins the right group, the move leaves boundaries in place, and no match starts on one.
        for cand in match_candidates(pattern, &segs) {
            if !past_resume(pattern, &node_of, &cand, resume) {
                continue;
            }
            let width = cand.entire.1 - cand.entire.0;
            // C# marks boundary nodes optional, so its matcher steps over any number between the switches: a wider span is that only when its non-optional nodes are exactly the pattern's non-boundary ones.
            let skips_optional = width > pattern_len
                && segs[cand.entire.0..cand.entire.1]
                    .iter()
                    .filter(|s| !s.optional)
                    .count()
                    == pattern_len - pattern.boundary_literal.iter().filter(|&&b| b).count();
            if width != pattern_len && !skips_optional {
                continue;
            }
            let (left_nodes, right_nodes) = if skips_optional {
                let span = seg_range_to_nodes(&node_of, cand.entire);
                let Some(groups) = switch_groups(&ms, pattern, &span) else {
                    continue;
                };
                groups
            } else {
                (
                    seg_range_to_nodes(&node_of, cand.left),
                    seg_range_to_nodes(&node_of, cand.right),
                )
            };
            if left_nodes
                .iter()
                .chain(&right_nodes)
                .any(|&n| !ms.nodes[n].optional && ms.nodes[n].dirty)
            {
                continue; // Modified=Clean: only the switch nodes are gated (see module doc).
            }
            let last = origin[end_node(pattern, &node_of, &cand)];
            let (lo, order) = synthesis_reorder(&mut ms, &left_nodes, &right_nodes, table);
            let window: Vec<usize> = order.iter().map(|&i| origin[lo + i]).collect();
            origin.splice(lo..lo + window.len(), window);
            applied = true;
            acted = true;
            resume = origin.iter().position(|&o| o == last);
            break;
        }
        if !acted {
            break;
        }
    }
    applied.then(|| (ms.to_shape(), origin))
}

/// The left and right switch groups as C# captures them. Machine 1ddef2bd `TraversalMethodBase.Advance` (lines 280-300) re-runs the arc's commands for each optional annotation it steps over, so a skipped boundary closes the group of the pattern node matched just before it in traversal order, whether that node is a switch or a context node; a literal boundary marker takes the first boundary it reaches. `None` when the span does not line up with the pattern node for node.
fn switch_groups(
    ms: &MutShape,
    pattern: &CompiledSwitchPattern,
    span: &[usize],
) -> Option<(Vec<usize>, Vec<usize>)> {
    let len = pattern.boundary_literal.len();
    let pattern_order: Vec<usize> = if pattern.right_to_left {
        (0..len).rev().collect()
    } else {
        (0..len).collect()
    };
    let nodes: Vec<usize> = if pattern.right_to_left {
        span.iter().rev().copied().collect()
    } else {
        span.to_vec()
    };
    let mut owner: Vec<Option<usize>> = vec![None; ms.nodes.len()];
    let (mut next, mut last) = (0, None);
    for n in nodes {
        let pending = pattern_order.get(next).copied();
        if ms.nodes[n].optional {
            match pending {
                Some(p) if pattern.boundary_literal[p] => {
                    owner[n] = Some(p);
                    last = Some(p);
                    next += 1;
                }
                // Right to left, a boundary between the two switches belongs to the switch matched after it, the physically earlier one: hc.dll hands it to the one matched before it, which drags the boundary ahead of the swapped segments (`aps+t` becomes `ap+ts`), and a fixed Machine keeps it between them (`apt+s`, sillsdev/machine#649, divergence 137).
                Some(p)
                    if pattern.right_to_left
                        && last.is_some_and(|l| pattern.switch_pair_is(l, p)) =>
                {
                    owner[n] = Some(p)
                }
                // Right to left, a boundary between the earlier switch and a context node before both switches joins no group: hc.dll gives it to the switch matched before it, so `a+st` under `a _ [s t]` swaps to `at+s`, and a fixed Machine leaves it ahead of the pair (`a+ts`, sillsdev/machine#649, divergence 137). The same holds for a boundary between the later switch and the middle context node (`s p + t`): a fixed Machine keeps it in place (`tp+s`, sillsdev/machine#649, #769).
                Some(p)
                    if pattern.right_to_left
                        && last.is_some_and(|l| pattern.is_switch(l))
                        && !pattern.is_switch(p) =>
                {
                    owner[n] = None
                }
                // Before the first pattern node nothing has been matched, so the node joins no group.
                _ => owner[n] = last,
            }
        } else {
            let p = pending.filter(|&p| !pattern.boundary_literal[p])?;
            owner[n] = Some(p);
            last = Some(p);
            next += 1;
        }
    }
    if next != len {
        return None;
    }
    let group = |p: usize| -> Vec<usize> {
        span.iter()
            .copied()
            .filter(|&n| owner[n] == Some(p))
            .collect()
    };
    let (left, right) = (group(pattern.switches.0), group(pattern.switches.1));
    (!left.is_empty() && !right.is_empty()).then_some((left, right))
}

// Phonological rule tracing (metathesis, synthesis side).
// See `docs/research/pg-rules-metathesis-design-notes.md`.

/// `synthesize`'s traced sibling — standalone (recompiles every call, like `synthesize` itself).
/// `pid` is a nominal trace-tree identity for fixtures with no grammar-resident prule table (mirrors
/// `pg_rules::rewrite::synthesize_with_mpr_traced`'s convention).
pub fn synthesize_traced(
    g: &Grammar,
    pid: PRuleId,
    rule: &MetathesisRuleDef,
    input: &Shape,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Shape> {
    let result = synthesize(g, rule, input);
    if trace.is_tracing() {
        report_metathesis_synth(trace, parent, pid, input, &result);
    }
    result
}

/// The `MetaCache`-aware sibling of `synthesize_traced` — the real per-word pipeline's traced
/// entry point (`crate::stratum::synthesize_stratum_traced`'s trailing prule application, the
/// `PhonRuleDef::Metathesis` arm). Takes the real `&Word` so the trace snapshot carries the word's
/// actual full state and `node_parent` can fall back to `input.trace`, exactly like
/// `pg_rules::rewrite::synthesize_with_mpr_cached_traced`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn synthesize_cached_traced(
    g: &Grammar,
    pid: PRuleId,
    rule: &MetathesisRuleDef,
    input: &Word,
    cache: &MetaCache,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Option<Word> {
    let pattern_len = non_anchor_count(&rule.pattern.nodes);
    let table = &g.char_tables[cache.table_id.0 as usize];
    let result =
        synthesize_with_permutation(&cache.syn, pattern_len, &input.shape, table, cache.strrep)
            .map(|(shape, origin)| {
                let mut out = input.clone();
                out.note_metathesis_spans(&origin, pid);
                out.reorder_morphs(&origin);
                out.shape = shape;
                out
            });
    if trace.is_tracing() {
        let node_parent = input.trace.unwrap_or(parent);
        match &result {
            Some(out_word) => {
                trace.phonological_rule_applied(node_parent, pid, -1, input, out_word);
            }
            None => {
                trace.phonological_rule_not_applied(
                    node_parent,
                    pid,
                    -1,
                    input,
                    FailureReason::Pattern,
                );
            }
        }
    }
    result
}

/// Shared readout for the two synthesis-traced functions above.
/// See `docs/research/pg-rules-metathesis-design-notes.md`.
fn report_metathesis_synth(
    trace: &dyn TraceSink,
    parent: TraceHandle,
    pid: PRuleId,
    input: &Shape,
    result: &[Shape],
) {
    match result.first() {
        Some(out_shape) => {
            let in_word = Word::new(input.clone(), StratumId(0));
            let snap = Word::new(out_shape.clone(), StratumId(0));
            trace.phonological_rule_applied(parent, pid, -1, &in_word, &snap);
        }
        None => {
            let snap = Word::new(input.clone(), StratumId(0));
            trace.phonological_rule_not_applied(parent, pid, -1, &snap, FailureReason::Pattern);
        }
    }
}

/// Un-apply `rule` to `input` (C# `AnalysisMetathesisRule.Apply`). Returns the un-applied shape in a
/// one-element vec if the rule un-applied, else empty.
pub fn analyze(g: &Grammar, rule: &MetathesisRuleDef, input: &Shape) -> Vec<Shape> {
    // Same owning-table resolution and fallback contract as `synthesize`, for the un-apply direction.
    let table_id = crate::cache::owning_table_for_metathesis_rule(g, rule).unwrap_or(TableId(0));
    let dir = reverse(dir_from_model(rule.dir));
    let (ana_pattern, left_idx_full, right_idx_full) = build_analysis_pattern(
        g,
        table_id,
        &rule.pattern,
        rule.left_switch,
        rule.right_switch,
    );
    let left_idx = compiled_index(&ana_pattern, left_idx_full);
    let right_idx = compiled_index(&ana_pattern, right_idx_full);
    let compiled =
        compile_switch_pattern(g, table_id, &ana_pattern, left_idx, right_idx, dir, false);
    let pattern_len = non_anchor_count(&ana_pattern.nodes);
    let table = &g.char_tables[table_id.0 as usize];
    analyze_with_pattern(
        &compiled,
        pattern_len,
        input,
        StrRepMatcher::new(g, table),
        table.len(),
    )
}

pub(crate) fn analyze_cached(
    _rule: &MetathesisRuleDef,
    input: &Shape,
    cache: &MetaCache,
) -> Vec<Shape> {
    analyze_with_pattern(
        &cache.ana,
        cache.ana_pattern_len,
        input,
        cache.strrep,
        cache.cd_count,
    )
}

/// The clean pairing first, then one per split of the skipped nodes between the switches (divergence 132: hc.dll keeps only a split).
fn skipped_node_pairings(
    ms: &MutShape,
    segs: &[Segment],
    node_of: &[usize],
    cand: &Candidate,
    left_nodes: &[usize],
    right_nodes: &[usize],
) -> Vec<(Vec<usize>, Vec<usize>)> {
    let consumed = |nodes: &[usize]| -> Vec<usize> {
        nodes
            .iter()
            .copied()
            .filter(|&n| !ms.nodes[n].optional)
            .collect()
    };
    let mut pairings = vec![(consumed(left_nodes), consumed(right_nodes))];
    let (first_range, second_range) = if cand.left.0 <= cand.right.0 {
        (cand.left, cand.right)
    } else {
        (cand.right, cand.left)
    };
    let (first, second) = if cand.left.0 <= cand.right.0 {
        (consumed(left_nodes), consumed(right_nodes))
    } else {
        (consumed(right_nodes), consumed(left_nodes))
    };
    // The optional nodes between the first group's last consumed segment and the second group's first.
    let last_of_first = (first_range.0..first_range.1)
        .rev()
        .find(|&i| !segs[i].optional);
    let first_of_second = (second_range.0..second_range.1).find(|&i| !segs[i].optional);
    if let (Some(from), Some(to)) = (last_of_first, first_of_second) {
        // A node between the switches that is not optional is a middle-context node; the optional nodes it skipped stay with it, as C# leaves them in the middle group, so only adjacent switches split.
        let adjacent = (from + 1..to).all(|i| segs[i].optional);
        let gap: Vec<usize> = if adjacent {
            (from + 1..to).map(|i| node_of[i]).collect()
        } else {
            Vec::new()
        };
        for i in 0..gap.len() {
            let mut front = first.clone();
            front.extend(&gap[..i]);
            let mut back = gap[i..].to_vec();
            back.extend(&second);
            pairings.push((front, back));
        }
    }
    pairings
}

fn analyze_with_pattern(
    pattern: &CompiledSwitchPattern,
    pattern_len: usize,
    input: &Shape,
    strrep: Option<StrRepMatcher>,
    cd_count: usize,
) -> Vec<Shape> {
    let mut ms = MutShape::from_shape_strrep(input, strrep);
    let mut applied = false;
    // The nodes strictly between the switches; the analysis pattern has already dropped a boundary there.
    let middle_nodes = pattern.switches.0.abs_diff(pattern.switches.1) - 1;
    // With a middle node, any node but the switches may match an optional segment a deletion restored (a context node as well as the middle node).
    let restorable = if middle_nodes > 0 { pattern_len - 2 } else { 0 };
    // Machine 1ddef2bd `IterativePhonologicalPatternRule.Apply`: after a match the matcher resumes at the node past the match's end in its direction, so a node the match covered, context included, is never scanned again.
    let mut resume: Option<usize> = None;
    loop {
        let (segs, node_of) = ms.segs(false);
        let cands = match_candidates(pattern, &segs);
        // The earliest start in the matcher's direction wins, as the C# matcher tries starts in order; at one start, Machine 1ddef2bd `Fst.ResultCompare` puts the match that reaches furthest first, so a span widened by skipped optional nodes beats the exact-width one (a51-155).
        let exact = cands
            .iter()
            .filter(|c| c.entire.1 - c.entire.0 == pattern_len)
            .map(|c| (c, false));
        let skipping = cands
            .iter()
            .filter(|c| {
                c.entire.1 - c.entire.0 > pattern_len && {
                    let consumed = segs[c.entire.0..c.entire.1]
                        .iter()
                        .filter(|s| !s.optional)
                        .count();
                    // A rule with a middle node also accepts a match that consumed fewer non-optional segments than the pattern has nodes, by at most the number of nodes that are not switches, because a context or middle node matched an optional segment a deletion restored (divergence 132, PanGloss #763, #786). This is a count test: it does not say which node matched it, and each switch still has to consume a non-optional segment of its own.
                    consumed == pattern_len
                        || (consumed + restorable >= pattern_len
                            && consumed < pattern_len
                            && [c.left, c.right]
                                .iter()
                                .all(|&(from, to)| segs[from..to].iter().any(|s| !s.optional)))
                }
            })
            .map(|c| (c, true));
        let mut ordered: Vec<(&Candidate, bool)> = exact.chain(skipping).collect();
        ordered.sort_by_key(|(c, _)| (start_key(pattern, c), reach_key(pattern, c)));
        let mut acted = false;
        for (cand, skip_optional) in ordered {
            if !past_resume(pattern, &node_of, cand, resume) {
                continue;
            }
            let left_nodes = seg_range_to_nodes(&node_of, cand.left);
            let right_nodes = seg_range_to_nodes(&node_of, cand.right);
            let pairings = if skip_optional {
                let mut all =
                    skipped_node_pairings(&ms, &segs, &node_of, cand, &left_nodes, &right_nodes);
                // With a middle node only the clean pairing is kept: splitting the skipped nodes would also split the ones the middle node matched. The clean pairing is exact to generation truth on `skipped-middle-context.xml` and no grammar is known to need a handover pairing for a middle-context rule (PanGloss #786), so it is not implemented.
                if middle_nodes > 0 {
                    all.truncate(1);
                }
                all
            } else {
                vec![(left_nodes, right_nodes)]
            };
            // The first pairing is the clean one, so a dirty node there rejects the candidate as it always did; a later pairing that touches a dirty node (a skipped node an earlier match widened) is dropped alone.
            if pairings[0]
                .0
                .iter()
                .chain(&pairings[0].1)
                .any(|&n| ms.nodes[n].dirty)
            {
                continue;
            }
            let pairings: Vec<_> = pairings
                .into_iter()
                .filter(|(l, r)| !l.iter().chain(r).any(|&n| ms.nodes[n].dirty))
                .collect();
            ana_union(&mut ms, &pairings, strrep.map(|_| cd_count));
            applied = true;
            acted = true;
            resume = Some(end_node(pattern, &node_of, cand));
            break;
        }
        if !acted {
            break;
        }
    }
    if applied {
        vec![ms.to_shape()]
    } else {
        Vec::new()
    }
}

// Phonological rule tracing (metathesis, analysis side).
// See `docs/research/pg-rules-metathesis-design-notes.md`.

/// `analyze`'s traced sibling — standalone (recompiles every call). `pid` is a nominal trace-tree
/// identity, matching every other standalone `_traced` function's convention in this crate.
pub fn analyze_traced(
    g: &Grammar,
    pid: PRuleId,
    rule: &MetathesisRuleDef,
    input: &Shape,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Shape> {
    let result = analyze(g, rule, input);
    if trace.is_tracing() {
        report_metathesis_analysis(trace, parent, pid, input, &result);
    }
    result
}

pub(crate) fn analyze_cached_traced(
    pid: PRuleId,
    rule: &MetathesisRuleDef,
    input: &Shape,
    cache: &MetaCache,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Shape> {
    let result = analyze_cached(rule, input, cache);
    if trace.is_tracing() {
        report_metathesis_analysis(trace, parent, pid, input, &result);
    }
    result
}

/// Shared readout for the two analysis-traced functions above; no `FailureReason` is ever attached, mirroring C# exactly.
fn report_metathesis_analysis(
    trace: &dyn TraceSink,
    parent: TraceHandle,
    pid: PRuleId,
    input: &Shape,
    result: &[Shape],
) {
    match result.first() {
        Some(out_shape) => {
            let snap = Word::new(out_shape.clone(), StratumId(0));
            trace.phonological_rule_unapplied(parent, pid, -1, &snap);
        }
        None => {
            let snap = Word::new(input.clone(), StratumId(0));
            trace.phonological_rule_not_unapplied(parent, pid, -1, &snap);
        }
    }
}

// Compile-once cache (`crate::cache::RuleCache`'s metathesis-rule slice).

/// Per-metathesis-rule precompiled matchers (`crate::cache::RuleCache`'s analog of
/// `rewrite::PruleCache` for this rule kind).
pub(crate) struct MetaCache {
    syn: CompiledSwitchPattern,
    ana: CompiledSwitchPattern,
    /// `non_anchor_count` of the rebuilt analysis pattern's nodes, cached because the rebuild is `&Grammar`-aware and `analyze_cached` has no `&Grammar` in scope.
    ana_pattern_len: usize,
    /// The rule's own owning table, already resolved once by `crate::cache::owning_table_for_prule`.
    /// See `docs/research/pg-rules-metathesis-design-notes.md`.
    table_id: TableId,
    /// Spelling matcher on a featureless grammar (`None` when the grammar has features), and the owning table's size.
    strrep: Option<StrRepMatcher>,
    cd_count: usize,
}

pub(crate) fn build_meta_cache(
    g: &Grammar,
    table_id: TableId,
    rule: &MetathesisRuleDef,
) -> MetaCache {
    let syn_dir = dir_from_model(rule.dir);
    let syn_left = compiled_index(&rule.pattern, rule.left_switch);
    let syn_right = compiled_index(&rule.pattern, rule.right_switch);
    let syn = compile_switch_pattern(
        g,
        table_id,
        &rule.pattern,
        syn_left,
        syn_right,
        syn_dir,
        true,
    );

    let ana_dir = reverse(syn_dir);
    let (ana_pattern, ana_left_full, ana_right_full) = build_analysis_pattern(
        g,
        table_id,
        &rule.pattern,
        rule.left_switch,
        rule.right_switch,
    );
    let ana_left = compiled_index(&ana_pattern, ana_left_full);
    let ana_right = compiled_index(&ana_pattern, ana_right_full);
    let ana_pattern_len = non_anchor_count(&ana_pattern.nodes);
    let ana = compile_switch_pattern(
        g,
        table_id,
        &ana_pattern,
        ana_left,
        ana_right,
        ana_dir,
        false,
    );

    MetaCache {
        syn,
        ana,
        ana_pattern_len,
        table_id,
        strrep: StrRepMatcher::new(g, &g.char_tables[table_id.0 as usize]),
        cd_count: g.char_tables[table_id.0 as usize].len(),
    }
}
