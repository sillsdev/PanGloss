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

/// C# `AnalysisMetathesisRuleSpec.ApplyRhs`: for each Segment-typed `(leftNode, rightNode)` pair, union each node's `FeatureStruct` into the other's (a plain bitwise OR over dense lanes, exact given this port's UNCONSTRAINED=u64::MAX representation) and mark both dirty; also resets both nodes' `char_def`, this port's own addition since C#'s `Union` has no analogous per-node identity to reset.
/// See docs/research/pg-rules-metathesis-design-notes.md for the full union-semantics and char_def-reset argument.
fn ana_union(ms: &mut MutShape, pairs: &[(usize, usize)], cd_count: Option<usize>) {
    for &(a, b) in pairs {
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
        let w = ms.nodes[a].lanes.len();
        for f in 0..w {
            let combined = ms.nodes[a].lanes[f] | ms.nodes[b].lanes[f];
            ms.nodes[a].lanes[f] = combined;
            ms.nodes[b].lanes[f] = combined;
        }
        for i in [a, b] {
            ms.nodes[i].dirty = true;
            match &spellings {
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

/// Un-apply `rule` to `input` (C# `AnalysisMetathesisRule.Apply`) with PanGloss's pairing of the
/// switches. Returns the un-applied shape in a one-element vec if the rule un-applied, else empty.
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
        PairingWorld::Clean,
        None,
        None,
    )
    .main
    .into_iter()
    .collect()
}

/// Which pairing a word's metathesis analyses use. hc.dll pairs a skipped optional node with a
/// switch and PanGloss pairs only the switches (divergence 132); PanGloss
/// keeps the analyses of both and of nothing else. A word stays undivided until an analysis site
/// where the two pairings differ; there it splits, the word itself carrying on with the clean
/// pairing and the hc.dll pairing carrying on in separate shapes, so no analysis mixes the two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingWorld {
    /// No site has split the word yet: a site where the pairings differ splits it here.
    Undivided,
    /// PanGloss's pairing of the switches only.
    Clean,
    /// hc.dll's pairing, which hands a skipped optional node to a switch.
    HcDll,
}

/// The hc.dll-world shapes an analysis split off.
pub(crate) enum WorldSplit {
    /// No split: the word's own world covers every analysis.
    None,
    /// The whole hc.dll-world shape, which still has to run the rest of the cascade.
    World(Shape),
    /// The hc.dll-world paths no clean-world path covers, as shapes that are final for phonology.
    Residual(Vec<Shape>),
}

/// One analysis: the shape in the word's own world, and what the hc.dll world adds when the word split here.
pub(crate) struct MetaAnalysis {
    pub(crate) main: Option<Shape>,
    pub(crate) split: WorldSplit,
}

pub(crate) fn analyze_cached_worlds(
    input: &Shape,
    cache: &MetaCache,
    world: PairingWorld,
    surface: Option<&Shape>,
) -> MetaAnalysis {
    analyze_with_pattern(
        &cache.ana,
        cache.ana_pattern_len,
        input,
        cache.strrep,
        cache.cd_count,
        world,
        Some(&cache.plan),
        surface,
    )
}

/// The `(left, right)` node pairs one union reads.
type NodePairs = Vec<(usize, usize)>;

/// The node pairs a candidate's union reads: `(clean, hc.dll)`. PanGloss zips only the nodes the switches consumed. hc.dll zips its two captures, and the capture the matcher fills first also holds the optional nodes it skipped before the other switch: a right-to-left match puts them first in the later capture, so the earlier switch pairs with them, and a left-to-right match puts them last in the earlier capture, past every partner.
fn site_pairs(
    ms: &MutShape,
    node_of: &[usize],
    cand: &Candidate,
    skip_optional: bool,
    right_to_left: bool,
) -> (NodePairs, NodePairs) {
    let left = seg_range_to_nodes(node_of, cand.left);
    let right = seg_range_to_nodes(node_of, cand.right);
    if !skip_optional {
        let pairs: NodePairs = left.into_iter().zip(right).collect();
        return (pairs.clone(), pairs);
    }
    let consumed = |nodes: &[usize]| -> Vec<usize> {
        nodes
            .iter()
            .copied()
            .filter(|&n| !ms.nodes[n].optional)
            .collect()
    };
    let (left, right) = (consumed(&left), consumed(&right));
    let clean: NodePairs = left.iter().copied().zip(right.iter().copied()).collect();
    let (first_range, second_range, first, second) = if cand.left.0 <= cand.right.0 {
        (cand.left, cand.right, left, right)
    } else {
        (cand.right, cand.left, right, left)
    };
    let is_optional = |i: usize| ms.nodes[node_of[i]].optional;
    let last_of_first = (first_range.0..first_range.1)
        .rev()
        .find(|&i| !is_optional(i));
    let first_of_second = (second_range.0..second_range.1).find(|&i| !is_optional(i));
    let gap: Vec<usize> = match (last_of_first, first_of_second) {
        (Some(from), Some(to)) => (from + 1..to)
            .filter(|&i| is_optional(i))
            .map(|i| node_of[i])
            .collect(),
        _ => Vec::new(),
    };
    let (first_capture, second_capture) = if right_to_left {
        (first, gap.into_iter().chain(second).collect())
    } else {
        (first.into_iter().chain(gap).collect(), second)
    };
    let (left_capture, right_capture): (Vec<usize>, Vec<usize>) = if cand.left.0 <= cand.right.0 {
        (first_capture, second_capture)
    } else {
        (second_capture, first_capture)
    };
    let hc = left_capture.into_iter().zip(right_capture).collect();
    (clean, hc)
}

#[allow(clippy::too_many_arguments)]
fn analyze_with_pattern(
    pattern: &CompiledSwitchPattern,
    pattern_len: usize,
    input: &Shape,
    strrep: Option<StrRepMatcher>,
    cd_count: usize,
    world: PairingWorld,
    plan: Option<&SplitPlan>,
    surface: Option<&Shape>,
) -> MetaAnalysis {
    let start = MutShape::from_shape_strrep(input, strrep);
    let mut ms = start.clone();
    let mut applied = false;
    // The hc.dll pairs of every site, and whether any differs from the clean pairs.
    let mut hc_sites: Vec<NodePairs> = Vec::new();
    let mut differs = false;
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
                c.entire.1 - c.entire.0 > pattern_len
                    && segs[c.entire.0..c.entire.1]
                        .iter()
                        .filter(|s| !s.optional)
                        .count()
                        == pattern_len
            })
            .map(|c| (c, true));
        let mut ordered: Vec<(&Candidate, bool)> = exact.chain(skipping).collect();
        ordered.sort_by_key(|(c, _)| (start_key(pattern, c), reach_key(pattern, c)));
        let mut acted = false;
        for (cand, skip_optional) in ordered {
            if !past_resume(pattern, &node_of, cand, resume) {
                continue;
            }
            let (clean, hc) = site_pairs(&ms, &node_of, cand, skip_optional, pattern.right_to_left);
            // Only consumed nodes are gated (C# `Modified=Clean` on the switch nodes), so both worlds accept or reject a candidate alike; a later candidate lies past every earlier match, so both worlds also pick the same sites.
            if clean
                .iter()
                .any(|&(a, b)| ms.nodes[a].dirty || ms.nodes[b].dirty)
            {
                continue;
            }
            differs |= clean != hc;
            let pairs = if world == PairingWorld::HcDll {
                &hc
            } else {
                &clean
            };
            ana_union(&mut ms, pairs, strrep.map(|_| cd_count));
            hc_sites.push(hc);
            applied = true;
            acted = true;
            resume = Some(end_node(pattern, &node_of, cand));
            break;
        }
        if !acted {
            break;
        }
    }
    if !applied {
        return MetaAnalysis {
            main: None,
            split: WorldSplit::None,
        };
    }
    let split = match plan {
        Some(plan) if world == PairingWorld::Undivided && differs => {
            let mut hc_world = start;
            for pairs in &hc_sites {
                for _ in pairs {
                    if !pg_fst::work::consume() {
                        break;
                    }
                }
                ana_union(&mut hc_world, pairs, strrep.map(|_| cd_count));
            }
            if plan.residual {
                let counts = match (&plan.count, surface) {
                    (Some(count), Some(surface)) => count.surface_counts(surface),
                    _ => None,
                };
                WorldSplit::Residual(residual_pieces(
                    &ms,
                    &hc_world,
                    &plan.admit,
                    counts.as_ref().zip(plan.count.as_ref()),
                ))
            } else {
                WorldSplit::World(hc_world.to_shape())
            }
        }
        _ => WorldSplit::None,
    };
    MetaAnalysis {
        main: Some(ms.to_shape()),
        split,
    }
}

// Analysis: the hc.dll world's residual.

/// What lexical lookup and morphological analysis admit at a node, per char-def of the rule's table.
struct AdmitTable {
    /// Matching lanes of each Segment char-def; `None` for a boundary.
    lanes: Vec<Option<Vec<u64>>>,
    /// The Segment char-defs, the only ones a node can admit.
    segments: Vec<u32>,
    /// The table's unification closure, as the root trie reads it.
    closure: Option<Vec<CdBits>>,
    /// Per char-def, the other segments whose closure holds it: what a node spelled with it can admit besides itself.
    reach: Vec<Vec<u32>>,
    /// No authored phonological features: a node's spelling set limits it, as in the root trie.
    featureless: bool,
}

impl AdmitTable {
    fn build(g: &Grammar, table: &CharDefTable) -> AdmitTable {
        let lanes: Vec<Option<Vec<u64>>> = (0..table.len())
            .map(|i| {
                let cd = table.get(CharDefId(i as u32));
                (cd.kind() == CharDefKind::Segment).then(|| cd.matching_lanes())
            })
            .collect();
        let segments: Vec<u32> = (0..lanes.len() as u32)
            .filter(|&c| lanes[c as usize].is_some())
            .collect();
        let closure = table.unif_closure_rows().map(<[CdBits]>::to_vec);
        let reach = (0..lanes.len() as u32)
            .map(|cd| {
                segments
                    .iter()
                    .copied()
                    .filter(|&c| {
                        c != cd
                            && closure
                                .as_ref()
                                .is_some_and(|cl| cl[c as usize].contains(cd))
                    })
                    .collect()
            })
            .collect();
        AdmitTable {
            lanes,
            segments,
            closure,
            reach,
            featureless: g.phon_features.is_empty(),
        }
    }

    /// Whether a segment `c` of a root or affix can sit at `node`: the root trie's arc test, read from the node's side. One work step.
    fn admits(&self, node: &MutNode, c: u32) -> bool {
        let _ = pg_fst::work::consume();
        let Some(lanes) = &self.lanes[c as usize] else {
            return false;
        };
        if !flat_unifiable(&node.lanes, lanes) {
            return false;
        }
        let near = |set: &CdBits| {
            set.contains(c)
                || self
                    .closure
                    .as_ref()
                    .is_some_and(|cl| cl[c as usize].intersect(set).count() > 0)
        };
        if node.char_def != pg_shape::NO_CHAR_DEF {
            return node.char_def == c
                || self
                    .closure
                    .as_ref()
                    .is_some_and(|cl| cl[c as usize].contains(node.char_def));
        }
        match (&node.cd_set, self.featureless) {
            (CdSet::Members(set), true) => near(set),
            _ => true,
        }
    }

    /// The segments `node` admits, testing only those it can reach: a spelled node reaches its own segment and the closure's.
    fn admitted(&self, node: &MutNode) -> Vec<u32> {
        if node.char_def != pg_shape::NO_CHAR_DEF {
            let Some(reach) = self.reach.get(node.char_def as usize) else {
                return Vec::new();
            };
            return std::iter::once(node.char_def)
                .chain(reach.iter().copied())
                .filter(|&c| self.admits(node, c))
                .collect();
        }
        self.segments
            .iter()
            .copied()
            .filter(|&c| self.admits(node, c))
            .collect()
    }
}

/// Segment counts every confirmed analysis keeps. A char-def that no rewrite rule of the stratum can match on either side is never inserted, deleted or changed by phonology (metathesis only moves segments); when morphology only inserts spelled segments and copies input, the confirmed underlying form holds it exactly as often as the surface word, one per node of the path.
struct CountPlan {
    /// Per char-def: no phonological rule can create, delete or change it.
    stable: Vec<bool>,
}

impl CountPlan {
    /// How often each stable char-def occurs in the surface word; `None` when a surface node is not one concrete char-def.
    fn surface_counts(&self, surface: &Shape) -> Option<Vec<u32>> {
        let mut counts = vec![0u32; self.stable.len()];
        for i in 0..surface.len() {
            if surface.kind(i) != NodeKind::Segment {
                continue;
            }
            let cd = surface.char_def(i);
            if cd == pg_shape::NO_CHAR_DEF || surface.flags(i).is_optional() {
                return None;
            }
            counts[cd as usize] += 1;
        }
        Some(counts)
    }
}

/// What a split may assume about the rest of the analysis, decided once from the grammar.
pub(crate) struct SplitPlan {
    /// The rule is its stratum's last analysis rule and no lower stratum has phonological rules, so the shapes it returns meet only morphological analysis and lexical lookup, which follow each path on its own.
    residual: bool,
    admit: AdmitTable,
    /// Present when stable-segment counts may also prune the residual.
    count: Option<CountPlan>,
}

/// A residual node's allowed segments, and whether a path may skip it.
struct Slot {
    node: usize,
    allowed: Vec<u32>,
    optional: bool,
}

/// The hc.dll-world paths that no clean-world path covers. A path through `hc_world` takes a segment (or a skip) at every node; it is a clean-world path exactly when, at every node whose value differs between the worlds, the clean node admits it too. Piece `t` keeps the first `t` such nodes clean-compatible and makes node `t` deviate, so the pieces cover every residual path, and each piece lies inside `hc_world`, so it adds no analysis hc.dll lacks. With `counts`, a segment is dropped where the stable counts cannot fit it.
fn residual_pieces(
    clean: &MutShape,
    hc_world: &MutShape,
    admit: &AdmitTable,
    counts: Option<(&Vec<u32>, &CountPlan)>,
) -> Vec<Shape> {
    let live = |i: usize| hc_world.nodes[i].kind == NodeKind::Segment && !hc_world.nodes[i].deleted;
    let differing: Vec<usize> = (0..hc_world.nodes.len())
        .filter(|&i| {
            live(i)
                && (hc_world.nodes[i].lanes != clean.nodes[i].lanes
                    || hc_world.nodes[i].char_def != clean.nodes[i].char_def
                    || hc_world.nodes[i].cd_set != clean.nodes[i].cd_set)
        })
        .collect();
    // What each node admits in the hc.dll world, read once: every node when counts prune, else only the differing ones.
    let hc_sets: Vec<Vec<u32>> = (0..hc_world.nodes.len())
        .map(|i| {
            if live(i) && (counts.is_some() || differing.contains(&i)) {
                admit.admitted(&hc_world.nodes[i])
            } else {
                Vec::new()
            }
        })
        .collect();
    let clean_sets: Vec<Vec<u32>> = differing
        .iter()
        .map(|&i| admit.admitted(&clean.nodes[i]))
        .collect();
    let mut pieces = Vec::new();
    for t in 0..differing.len() {
        let mut slots: Vec<Slot> = Vec::with_capacity(differing.len());
        for (s, &node) in differing.iter().enumerate() {
            let optional = hc_world.nodes[node].optional;
            let hc_set = &hc_sets[node];
            let (allowed, optional) = match s.cmp(&t) {
                std::cmp::Ordering::Less => (
                    hc_set
                        .iter()
                        .copied()
                        .filter(|c| clean_sets[s].contains(c))
                        .collect(),
                    optional,
                ),
                std::cmp::Ordering::Equal => (
                    hc_set
                        .iter()
                        .copied()
                        .filter(|c| !clean_sets[s].contains(c))
                        .collect(),
                    false,
                ),
                std::cmp::Ordering::Greater => (hc_set.clone(), optional),
            };
            slots.push(Slot {
                node,
                allowed,
                optional,
            });
        }
        if let Some((surface, plan)) = counts {
            if !fit_counts(hc_world, &hc_sets, &mut slots, surface, plan) {
                continue;
            }
        }
        if slots.iter().any(|s| s.allowed.is_empty() && !s.optional) {
            continue;
        }
        pieces.push(build_piece(hc_world, &slots, admit));
    }
    pieces
}

/// Fit the piece to the surface counts: a path holds each stable segment exactly as often as the surface word, so a slot loses a stable segment whose count the forced nodes already fill, and when only as many nodes can take a segment as the surface holds, each of them must take it. False when no path fits.
fn fit_counts(
    hc_world: &MutShape,
    hc_sets: &[Vec<u32>],
    slots: &mut Vec<Slot>,
    surface: &[u32],
    plan: &CountPlan,
) -> bool {
    let live: Vec<usize> = (0..hc_world.nodes.len())
        .filter(|&i| hc_world.nodes[i].kind == NodeKind::Segment && !hc_world.nodes[i].deleted)
        .collect();
    let stable = |c: u32| plan.stable[c as usize];
    // How a node counts: (forced to one stable segment, stable segments it may take).
    let tally = |set: &[u32], optional: bool| -> (Option<u32>, Vec<u32>) {
        let forced = match (set, optional) {
            ([c], false) if stable(*c) => Some(*c),
            _ => None,
        };
        (forced, set.iter().copied().filter(|&c| stable(c)).collect())
    };
    loop {
        // The nodes no slot narrows, read once per slot set.
        let mut base_spent = vec![0u32; surface.len()];
        let mut base_possible = vec![0u32; surface.len()];
        let mut fixed: Vec<usize> = Vec::new();
        for &i in &live {
            if slots.iter().any(|s| s.node == i) {
                continue;
            }
            let _ = pg_fst::work::consume();
            let (forced, may) = tally(&hc_sets[i], hc_world.nodes[i].optional);
            if let Some(c) = forced {
                base_spent[c as usize] += 1;
            }
            for c in may {
                base_possible[c as usize] += 1;
            }
            if forced.is_none() && hc_sets[i].iter().any(|&c| stable(c)) {
                fixed.push(i);
            }
        }
        let mut grown = false;
        loop {
            let mut spent = base_spent.clone();
            let mut possible = base_possible.clone();
            let mut forced: Vec<Option<u32>> = Vec::with_capacity(slots.len());
            for slot in slots.iter() {
                let _ = pg_fst::work::consume();
                let (f, may) = tally(&slot.allowed, slot.optional);
                if let Some(c) = f {
                    spent[c as usize] += 1;
                }
                for c in may {
                    possible[c as usize] += 1;
                }
                forced.push(f);
            }
            if (0..surface.len() as u32).any(|c| {
                stable(c)
                    && (spent[c as usize] > surface[c as usize]
                        || possible[c as usize] < surface[c as usize])
            }) {
                return false;
            }
            let mut changed = false;
            for (slot, own) in slots.iter_mut().zip(&forced) {
                let before = slot.allowed.len();
                slot.allowed.retain(|&c| {
                    !stable(c) || *own == Some(c) || spent[c as usize] < surface[c as usize]
                });
                changed |= slot.allowed.len() != before;
            }
            let full: Vec<u32> = (0..surface.len() as u32)
                .filter(|&c| {
                    stable(c)
                        && surface[c as usize] > 0
                        && possible[c as usize] == surface[c as usize]
                })
                .collect();
            for &c in &full {
                for slot in slots.iter_mut() {
                    if slot.allowed.contains(&c) && (slot.allowed.len() > 1 || slot.optional) {
                        slot.allowed = vec![c];
                        slot.optional = false;
                        changed = true;
                    }
                }
                for &i in &fixed {
                    if hc_sets[i].contains(&c) && !slots.iter().any(|s| s.node == i) {
                        slots.push(Slot {
                            node: i,
                            allowed: vec![c],
                            optional: false,
                        });
                        grown = true;
                    }
                }
            }
            if grown {
                break;
            }
            if !changed {
                return true;
            }
        }
    }
}

/// One piece as a shape: each slot narrowed to its allowed segments, and an empty optional slot dropped. On a featured grammar the narrowed lanes may still admit a segment the slot lost; that path is an hc.dll-world path all the same, so it costs work and adds no analysis hc.dll lacks.
fn build_piece(hc_world: &MutShape, slots: &[Slot], admit: &AdmitTable) -> Shape {
    let mut piece = hc_world.clone();
    let mut drop: Vec<usize> = Vec::new();
    for slot in slots {
        let _ = pg_fst::work::consume();
        if slot.allowed.is_empty() {
            drop.push(slot.node);
            continue;
        }
        piece.nodes[slot.node] = narrowed(
            &hc_world.nodes[slot.node],
            &slot.allowed,
            admit,
            slot.optional,
        );
    }
    drop.sort_unstable();
    for node in drop.into_iter().rev() {
        piece.nodes.remove(node);
    }
    piece.to_shape()
}

/// `node` limited to `set`: its lanes meet the union of the set's lanes, so it admits nothing `node` did not.
fn narrowed(node: &MutNode, set: &[u32], admit: &AdmitTable, optional: bool) -> MutNode {
    let mut out = node.clone();
    out.optional = optional;
    let mut union: Option<Vec<u64>> = None;
    for &c in set {
        if let Some(lanes) = &admit.lanes[c as usize] {
            union = Some(match union {
                None => lanes.clone(),
                Some(u) => u.iter().zip(lanes).map(|(a, b)| a | b).collect(),
            });
        }
    }
    if let Some(union) = union {
        for (l, u) in out.lanes.iter_mut().zip(&union) {
            *l &= u;
        }
    }
    if admit.featureless {
        if let [c] = set {
            out.char_def = *c;
            out.cd_set = CdSet::Unrestricted;
        } else {
            out.char_def = pg_shape::NO_CHAR_DEF;
            out.cd_set = CdSet::Members(CdBits::from_ids(set.iter().copied()));
        }
    }
    out
}

/// Build the split plan for the rule `pid` of `g`.
fn build_split_plan(g: &Grammar, table_id: TableId, pid: Option<PRuleId>) -> SplitPlan {
    let table = &g.char_tables[table_id.0 as usize];
    let admit = AdmitTable::build(g, table);
    let owner = pid.and_then(|pid| g.strata.iter().position(|s| s.prules.contains(&pid)));
    let residual = match (pid, owner) {
        (Some(pid), Some(s)) => {
            g.strata[s].prules.first() == Some(&pid)
                && g.strata[..s].iter().all(|lower| lower.prules.is_empty())
        }
        _ => false,
    };
    let count = owner
        .filter(|&s| residual && s + 1 == g.strata.len())
        .and_then(|s| count_plan(g, table_id, s));
    SplitPlan {
        residual,
        admit,
        count,
    }
}

/// The stable char-defs of stratum `s`, or `None` when the grammar breaks a premise of the count argument.
fn count_plan(g: &Grammar, table_id: TableId, s: usize) -> Option<CountPlan> {
    let table = &g.char_tables[table_id.0 as usize];
    // Each spelling is one character no other char-def shares, so the surface word has one segmentation and `is_match` cannot pair a segment with another's spelling.
    let mut seen: HashSet<char> = HashSet::default();
    for i in 0..table.len() {
        for rep in table.get(CharDefId(i as u32)).representations_nfd() {
            let mut chars = rep.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                return None;
            };
            if !seen.insert(ch) {
                return None;
            }
        }
    }
    // Morphology only inserts spelled segments and copies input, so every node of a path is one segment of the underlying form.
    let simple = |rhs: &[pg_grammar_model::model::OutputAction]| {
        rhs.iter().all(|a| {
            matches!(
                a,
                pg_grammar_model::model::OutputAction::Copy(_)
                    | pg_grammar_model::model::OutputAction::InsertSegments { .. }
            )
        })
    };
    for rule in &g.mrules {
        let ok = match rule {
            pg_grammar_model::model::MorphRuleDef::AffixProcess(r) => {
                r.allomorphs.iter().all(|a| simple(&a.rhs))
            }
            pg_grammar_model::model::MorphRuleDef::Realizational(r) => {
                r.allomorphs.iter().all(|a| simple(&a.rhs))
            }
            pg_grammar_model::model::MorphRuleDef::Compounding(r) => {
                r.subrules.iter().all(|sr| simple(&sr.rhs))
            }
        };
        if !ok {
            return None;
        }
    }
    let mut stable: Vec<bool> = (0..table.len())
        .map(|i| table.get(CharDefId(i as u32)).kind() == CharDefKind::Segment)
        .collect();
    for &pid in &g.strata[s].prules {
        let pg_grammar_model::model::PhonRuleDef::Rewrite(r) = &g.prules[pid.0 as usize] else {
            continue;
        };
        let patterns = std::iter::once(&r.lhs).chain(r.subrules.iter().map(|sr| &sr.rhs));
        for pattern in patterns {
            for node in &pattern.nodes {
                if !unstable_from(g, table_id, node, &mut stable) {
                    return None;
                }
            }
        }
    }
    Some(CountPlan { stable })
}

/// Mark unstable every char-def `node` could match; false for a node this analysis does not read.
fn unstable_from(g: &Grammar, table_id: TableId, node: &PatternNode, stable: &mut [bool]) -> bool {
    let table = &g.char_tables[table_id.0 as usize];
    let mut mark = |cd: CharDefId| {
        let lanes = table.get(cd).literal_constraint_lanes();
        let closure = table.unifiable_cds(cd);
        for (c, flag) in stable.iter_mut().enumerate() {
            let other = table.get(CharDefId(c as u32));
            if c == cd.0 as usize
                || closure.is_some_and(|cl| cl.contains(c as u32))
                || (!g.phon_features.is_empty()
                    && other.kind() == CharDefKind::Segment
                    && flat_unifiable(&other.matching_lanes(), &lanes))
            {
                *flag = false;
            }
        }
    };
    match node {
        PatternNode::CharDef(cd) => {
            mark(*cd);
            true
        }
        PatternNode::Segments { table: t, shape } if *t == table_id => {
            for i in 0..shape.shape.len() {
                let cd = shape.shape.char_def(i);
                if cd == pg_shape::NO_CHAR_DEF {
                    return false;
                }
                mark(CharDefId(cd));
            }
            true
        }
        PatternNode::Anchor(_) => true,
        PatternNode::Quantifier { children, .. } => children
            .iter()
            .all(|child| unstable_from(g, table_id, child, stable)),
        _ => false,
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
    input: &Shape,
    cache: &MetaCache,
    world: PairingWorld,
    surface: Option<&Shape>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> MetaAnalysis {
    let result = analyze_cached_worlds(input, cache, world, surface);
    if trace.is_tracing() {
        let shown: Vec<Shape> = result.main.iter().cloned().collect();
        report_metathesis_analysis(trace, parent, pid, input, &shown);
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
    plan: SplitPlan,
}

pub(crate) fn build_meta_cache(
    g: &Grammar,
    table_id: TableId,
    rule: &MetathesisRuleDef,
    pid: Option<PRuleId>,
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
        plan: build_split_plan(g, table_id, pid),
    }
}
