use super::analysis_syntactic::ana_syn_fs;
use super::dispatch_shape::Dispatched;
use super::duplicates::{covers, push_unless_covered};
use super::lanes::{
    cd_lanes, ctx_lanes, ctx_pins, group_name, input_part_name, part_name, to_fst, to_fst_lane,
};
use super::synthesis_process::{has_repeated_part_action_group, repeated_part_action_groups};
use super::transfer::{
    apply_ctx_to_nodes, compile_parts, freeze_out, generate_shape, segs_of, strip_boundaries,
};
use super::{
    merge_captures, optional_runs, record_analysis_reach, record_analysis_segs_of,
    record_interrupted_mrule_attempt, record_mrule_invocation_end, record_mrule_none_residual,
    record_mrule_reach, report_pattern_no_match,
};
use crate::bridge::{BridgeError, PatternBridge, StrRepMatcher};
use crate::observations::{Decision, Recorder};
use crate::shape_graph::{consult, Consult, ShapeGraph};
use crate::stats::MRuleStatsCtx;
use crate::trace::{FailureReason, TraceHandle, TraceSink};
use crate::word::Word;
use pg_featstruct::{flat_unifiable, FeatureStruct};
use pg_fst::{CompileInput, CompileNode, Direction, Fst, FstResult, Segment, StarMask, Transduce};
use pg_grammar_model::model::{
    AffixAllomorphDef, AffixProcessRuleDef, Grammar, MRuleId, NaturalClassKind, OutputAction,
    PartRef, Pattern, SimpleContext, TableId,
};
use pg_shape::{EffectiveCdSet, NodeKind, Shape, NO_CHAR_DEF};
use rustc_hash::FxHashMap as HashMap;
use rustc_hash::FxHashSet as HashSet;
use std::borrow::Cow;

#[allow(clippy::too_many_arguments)]
pub(super) fn ana_affix_cached_traced<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &AffixProcessRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let new_syn =
        ana_syn_fs(g, rule.required_syn_fs, rule.out_syn_fs, word, mstats).and_then(|syn| {
            crate::immutable_syn::narrow_syn_fs(syn, cache.rule_immutable_allo_syn(mrid))
        });
    let Some(new_syn) = new_syn else {
        trace.morphological_rule_not_unapplied(
            parent,
            mrid,
            -1,
            word,
            FailureReason::RequiredSyntacticFeatureStruct,
        );
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    if word.trail.is_empty() && word.non_heads().is_empty() && cache.rule_requires_right_seg(mrid) {
        trace.morphological_rule_not_unapplied(parent, mrid, -1, word, FailureReason::Environments);
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    // A trace reads every allomorph's events, so a stored row only sets the charge here.
    let run = match consult(
        graph,
        mrid,
        prune_disagreeing_copies,
        &word.shape,
        true,
        false,
    ) {
        Consult::Run(run) => run,
        Consult::Stopped => {
            record_interrupted_mrule_attempt(mstats, 0);
            return Vec::new();
        }
        Consult::Replay(_) => unreachable!("an observed application re-runs the match"),
    };
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            record_interrupted_mrule_attempt(mstats, reached);
            return Vec::new();
        }
        let Some((fst, lhs)) = cache.allomorph(allo.id).ana_lhs.as_deref() else {
            continue;
        };
        if cache.switches().edge_prefilter && lhs.edge_rejects(&segs) {
            record_mrule_reach(mstats, i as u32, 0, 0, &mut reached);
            trace.morphological_rule_not_unapplied(
                parent,
                mrid,
                i as i32,
                word,
                FailureReason::Pattern,
            );
            continue;
        }
        let before = output.len();
        let matches = {
            let _allo_time = mstats.map(|m| m.time_allomorph(i));
            ana_affix_allomorph(
                g,
                table,
                word,
                allo,
                lhs,
                fst,
                &segs,
                &node_of,
                &new_syn,
                prune_disagreeing_copies,
                None,
            )
        };
        for mut w in matches {
            w.trace = Some(trace.morphological_rule_unapplied(parent, mrid, i as i32, &w));
            output.push(w);
        }
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
        if output.len() == before {
            trace.morphological_rule_not_unapplied(
                parent,
                mrid,
                i as i32,
                word,
                FailureReason::Pattern,
            );
        }
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    run.finish(&mut output);
    output
}

/// The analysis LHS built from RHS actions, plus capture bookkeeping. `pub(crate)` so
/// `crate::cache::RuleCache` can store the compiled `(Fst, AnalysisLhs)` pair per allomorph/subrule.
pub(crate) struct AnalysisLhs {
    pub(super) nodes: Vec<CompileNode>,
    /// part name → number of capture groups generated for it.
    pub(super) captured: HashMap<String, usize>,
    /// part name -> (capture-group index, ctx) for a `ModifyFromInput`, underspecified on `GenerateShape`.
    pub(super) modify: HashMap<String, (usize, SimpleContext)>,
    /// Runs of adjacent plain copies folded into one capture group, keyed by their first part's name; see `merge_captures`.
    pub(super) merged: HashMap<String, MergedRun>,
    /// The capture groups whose pattern must consume a segment.
    pub(super) consuming: HashSet<String>,
}

/// Consecutive input parts captured by one group: `generate_shape` emits the group's nodes where the first part would go and nothing for the others.
pub(crate) struct MergedRun {
    pub(super) group: String,
    pub(super) parts: Vec<String>,
}

/// The material an affix inserts, as the analysis LHS requires it, with its position among the copied parts.
#[derive(Clone, Debug)]
pub(crate) struct InsertedMaterial {
    /// One constraint's lanes per inserted segment, in right-hand-side order.
    pub(crate) sequence: Vec<Vec<u64>>,
    /// How many of them come before the first copied part, and how many after the last.
    pub(crate) pre: usize,
    pub(crate) post: usize,
    /// Some insertion lies between copied parts, or there is no copied part at all.
    pub(crate) infix: bool,
}

impl AnalysisLhs {
    /// The segment positions `group` read, or `None` when it captured nothing. A group that must consume a segment yet closed with no width read the deletion star before it again, after another group (divergence 141); `get_offsets` gives that as an empty span, or as none at the end of the input.
    pub(super) fn read_span(
        &self,
        fst: &Fst,
        group: &str,
        result: &FstResult,
    ) -> Option<(i32, i32)> {
        let span = fst.get_offsets(group, &result.registers);
        if span.is_some_and(|(start, end)| start != end) || !self.consuming.contains(group) {
            return span;
        }
        let at = match span {
            Some((at, _)) => at,
            None => fst.empty_capture_offset(group, &result.registers)?,
        };
        if at > 0 {
            Some((at - 1, at))
        } else {
            span
        }
    }

    /// Whether some constraint in `group`'s pattern unifies with `lanes`.
    pub(super) fn group_meets(&self, group: &str, lanes: &[u64]) -> bool {
        let Some(CompileNode::Group { children, .. }) = self
            .nodes
            .iter()
            .find(|n| matches!(n, CompileNode::Group { name, .. } if name == group))
        else {
            return false;
        };
        run_meets(children, lanes)
    }

    /// Whether `group`'s pattern matches `segs`, skipping optional segments; `repeat_stars` lets iterative optional segments be consumed any number of times.
    pub(super) fn group_matches_span(
        &self,
        group: &str,
        segs: &[Segment],
        repeat_stars: bool,
    ) -> bool {
        let Some(CompileNode::Group { children, .. }) = self
            .nodes
            .iter()
            .find(|n| matches!(n, CompileNode::Group { name, .. } if name == group))
        else {
            return false;
        };
        run_matches_span(children, segs, repeat_stars)
    }

    /// The inserted segments' constraints: the only top-level constraints, since copied and modified parts are capture groups.
    pub(crate) fn inserted_material(&self) -> InsertedMaterial {
        let is_part = |n: &CompileNode| !matches!(n, CompileNode::Constraint(_));
        let first = self.nodes.iter().position(is_part);
        let last = self.nodes.iter().rposition(is_part);
        let mut material = InsertedMaterial {
            sequence: Vec::new(),
            pre: 0,
            post: 0,
            infix: false,
        };
        for (i, node) in self.nodes.iter().enumerate() {
            let CompileNode::Constraint(lanes) = node else {
                continue;
            };
            material.sequence.push(lanes.clone());
            match (first, last) {
                (Some(f), _) if i < f => material.pre += 1,
                (_, Some(l)) if i > l => material.post += 1,
                _ => material.infix = true,
            }
        }
        material
    }

    /// Whether some path through the pattern takes two one-segment constraints in a row that both unify with `star`, so one deletion star must be read twice; a required unbounded run (a copied stem) counts as one reader, since the star may be all it has.
    pub(crate) fn star_repeats(&self, star: &[u64]) -> bool {
        star_repeats_in(&self.nodes, star, &mut false)
    }
}

/// `star_repeats` over `nodes`; `last` says whether a path may have just consumed a constraint that unifies with `star`, and is left as it stands after `nodes`.
fn star_repeats_in(nodes: &[CompileNode], star: &[u64], last: &mut bool) -> bool {
    for node in nodes {
        match node {
            CompileNode::Constraint(lanes) => {
                let ok = flat_unifiable(star, lanes);
                if ok && *last {
                    return true;
                }
                *last = ok;
            }
            CompileNode::Group { children, .. } | CompileNode::UnnamedGroup { children } => {
                if star_repeats_in(children, star, last) {
                    return true;
                }
            }
            CompileNode::AnyOf(rows) => {
                let ok = rows.iter().any(|lanes| flat_unifiable(star, lanes));
                if ok && *last {
                    return true;
                }
                *last = ok;
            }
            CompileNode::Alternation(alts) => {
                let before = *last;
                let mut after = false;
                for alt in alts {
                    let mut l = before;
                    if star_repeats_in(alt, star, &mut l) {
                        return true;
                    }
                    after |= l;
                }
                *last = after;
            }
            CompileNode::Quantifier {
                min,
                max: None,
                children,
            } => {
                // A required run may be the star alone, which the constraint beside it then reads again; what it leaves of a star it keeps (`transfer::absorb_stars`).
                if *min != 0 && !nullable(children) {
                    let meets = run_meets(children, star);
                    if meets && *last {
                        return true;
                    }
                    *last = meets;
                }
            }
            CompileNode::Quantifier {
                min,
                max: Some(max),
                children,
            } => {
                let before = *last;
                let mut end = before;
                // The state after one pass is the state after any number, so a third pass meets nothing a second did not.
                for _ in 0..(*max).min(2) {
                    if star_repeats_in(children, star, &mut end) {
                        return true;
                    }
                }
                *last = end || (*min == 0 && before);
            }
        }
    }
    false
}

/// Whether any constraint in `nodes` unifies with `star`.
fn run_meets(nodes: &[CompileNode], star: &[u64]) -> bool {
    nodes.iter().any(|node| match node {
        CompileNode::Constraint(lanes) => flat_unifiable(star, lanes),
        CompileNode::AnyOf(rows) => rows.iter().any(|lanes| flat_unifiable(star, lanes)),
        CompileNode::Group { children, .. }
        | CompileNode::UnnamedGroup { children }
        | CompileNode::Quantifier { children, .. } => run_meets(children, star),
        CompileNode::Alternation(alts) => alts.iter().any(|alt| run_meets(alt, star)),
    })
}

/// Exact Thompson NFA over `CompileNode` for checking whether a group matches a short segment slice without backtracking.
struct SpanNfa<'a> {
    eps: Vec<Vec<usize>>,
    edges: Vec<(usize, usize, &'a [u64])>,
}

impl<'a> SpanNfa<'a> {
    fn new_state(&mut self) -> usize {
        let id = self.eps.len();
        self.eps.push(Vec::new());
        id
    }

    fn eps(&mut self, from: usize, to: usize) {
        self.eps[from].push(to);
    }

    fn emit_seq(&mut self, mut cur: usize, nodes: &'a [CompileNode]) -> usize {
        for node in nodes {
            cur = self.emit_node(cur, node);
        }
        cur
    }

    fn emit_node(&mut self, start: usize, node: &'a CompileNode) -> usize {
        match node {
            CompileNode::Constraint(lanes) => {
                let end = self.new_state();
                self.edges.push((start, end, lanes.as_slice()));
                end
            }
            CompileNode::Group { children, .. } | CompileNode::UnnamedGroup { children } => {
                self.emit_seq(start, children)
            }
            CompileNode::AnyOf(rows) => {
                let end = self.new_state();
                for lanes in rows {
                    self.edges.push((start, end, lanes.as_slice()));
                }
                end
            }
            CompileNode::Alternation(alts) => {
                let end = self.new_state();
                for alt in alts {
                    // Fresh entry state keeps a quantifier back-edge inside this branch from leaking into siblings.
                    let entry = self.new_state();
                    self.eps(start, entry);
                    let branch = self.emit_seq(entry, alt);
                    self.eps(branch, end);
                }
                end
            }
            CompileNode::Quantifier { min, max, children } => match max {
                None if *min == 0 => {
                    let loop_start = self.new_state();
                    let exit = self.new_state();
                    self.eps(start, loop_start);
                    self.eps(start, exit);
                    let body_end = self.emit_seq(loop_start, children);
                    self.eps(body_end, loop_start);
                    self.eps(body_end, exit);
                    exit
                }
                None => {
                    let mut cur = start;
                    let mut last_start = start;
                    for _ in 0..*min {
                        let entry = self.new_state();
                        self.eps(cur, entry);
                        last_start = entry;
                        cur = self.emit_seq(entry, children);
                    }
                    self.eps(cur, last_start);
                    cur
                }
                Some(max) => {
                    let mut cur = start;
                    for _ in 0..*min {
                        cur = self.emit_seq(cur, children);
                    }
                    if min < max {
                        let exit = self.new_state();
                        for _ in *min..*max {
                            self.eps(cur, exit);
                            cur = self.emit_seq(cur, children);
                        }
                        self.eps(cur, exit);
                        exit
                    } else {
                        cur
                    }
                }
            },
        }
    }

    fn eps_close(&self, states: &mut [bool], stack: &mut Vec<usize>) {
        stack.clear();
        for (i, &on) in states.iter().enumerate() {
            if on {
                stack.push(i);
            }
        }
        while let Some(s) = stack.pop() {
            for &next in &self.eps[s] {
                if !states[next] {
                    states[next] = true;
                    stack.push(next);
                }
            }
        }
    }

    fn step_into(&self, cur: &[bool], lanes: &[u64], next: &mut [bool]) {
        for &(from, to, pat) in &self.edges {
            if cur[from] && flat_unifiable(lanes, pat) {
                next[to] = true;
            }
        }
    }
}

/// Whether `nodes` matches `segs`, skipping optional segments; `repeat_stars` lets iterative optional segments match any number of times.
fn run_matches_span(nodes: &[CompileNode], segs: &[Segment], repeat_stars: bool) -> bool {
    let mut nfa = SpanNfa {
        eps: Vec::new(),
        edges: Vec::new(),
    };
    let start = nfa.new_state();
    let accept = nfa.emit_seq(start, nodes);
    let n = nfa.eps.len();
    let mut cur = vec![false; n];
    let mut next = vec![false; n];
    let mut more = vec![false; n];
    let mut stack = Vec::new();
    cur[start] = true;
    nfa.eps_close(&mut cur, &mut stack);
    for seg in segs {
        if seg.optional {
            next.copy_from_slice(&cur);
        } else {
            next.fill(false);
        }
        nfa.step_into(&cur, &seg.lanes, &mut next);
        nfa.eps_close(&mut next, &mut stack);
        if repeat_stars && seg.is_star() {
            loop {
                more.copy_from_slice(&next);
                nfa.step_into(&next, &seg.lanes, &mut more);
                nfa.eps_close(&mut more, &mut stack);
                if more == next {
                    break;
                }
                std::mem::swap(&mut next, &mut more);
            }
        }
        std::mem::swap(&mut cur, &mut next);
        if !cur.iter().any(|&on| on) {
            return false;
        }
    }
    cur[accept]
}

/// Whether `nodes` can match nothing.
fn nullable(nodes: &[CompileNode]) -> bool {
    nodes.iter().all(|node| match node {
        CompileNode::Constraint(_) | CompileNode::AnyOf(_) => false,
        CompileNode::Group { children, .. } | CompileNode::UnnamedGroup { children } => {
            nullable(children)
        }
        CompileNode::Alternation(alts) => alts.iter().any(|alt| nullable(alt)),
        CompileNode::Quantifier { min, children, .. } => *min == 0 || nullable(children),
    })
}

/// `segs` with a star left repeating only where `lhs` can read it twice in a row (`star_repeats`); `buf` holds the copy when one is needed.
pub(super) fn star_segs<'a>(
    segs: &'a [Segment],
    lhs: &AnalysisLhs,
    buf: &'a mut Vec<Segment>,
) -> &'a [Segment] {
    let Some(cleared) = cleared_stars(segs, lhs) else {
        return segs;
    };
    buf.extend(segs.iter().enumerate().map(|(i, s)| {
        let mut s = s.clone();
        s.iterative = s.iterative && !cleared.contains(i);
        s
    }));
    buf
}

/// The segments whose star `star_segs` would clear, as a set over `segs` (`None` when none): `star_repeats` runs only for a segment that carries a star, and once for a run of equal lanes.
pub(super) fn cleared_stars(segs: &[Segment], lhs: &AnalysisLhs) -> Option<StarMask> {
    let mut cleared: Option<StarMask> = None;
    let mut last: Option<(&[u64], bool)> = None;
    for (i, s) in segs.iter().enumerate() {
        if !s.iterative {
            continue;
        }
        let keep = match last {
            Some((lanes, keep)) if lanes == s.lanes.as_slice() => keep,
            _ => lhs.star_repeats(&s.lanes),
        };
        last = Some((&s.lanes, keep));
        if !keep {
            cleared
                .get_or_insert_with(|| StarMask::new(segs.len()))
                .insert(i);
        }
    }
    cleared
}

/// The analysis LHS of one affix allomorph without compiling its FST (the required-slot look-ahead reads only the inserted constraints).
pub(crate) fn build_analysis_lhs_for(
    g: &Grammar,
    table: TableId,
    allo: &AffixAllomorphDef,
) -> Result<AnalysisLhs, BridgeError> {
    let parts: Vec<(String, &Pattern)> = allo
        .lhs
        .iter()
        .enumerate()
        .map(|(i, p)| (format!("p{i}"), p))
        .collect();
    build_analysis_lhs(g, table, &parts, &allo.rhs, false)
}

pub(super) fn build_analysis_lhs(
    g: &Grammar,
    table: TableId,
    lhs_parts: &[(String, &Pattern)],
    rhs: &[OutputAction],
    merge_adjacent_copies: bool,
) -> Result<AnalysisLhs, BridgeError> {
    // Same `StrRep` identity lane as `compile_parts`; inputs come from `segs_of` either way.
    let bridge = PatternBridge::new(g)
        .with_table(table)
        .deterministic(false)
        .id_lane(true);
    let id_width = crate::bridge::id_lane_width(g, table);
    // Featureless only: C# gives a segment a `StrRep` only when it has no features, and a featured node lacking one unifies with any literal.
    let wide_strrep = id_width
        .is_none()
        .then(|| StrRepMatcher::new(g, &g.char_tables[table.0 as usize]))
        .flatten();
    let lookup: HashMap<&str, &Pattern> = lhs_parts.iter().map(|(n, p)| (n.as_str(), *p)).collect();
    let mut lhs = AnalysisLhs {
        nodes: Vec::new(),
        captured: HashMap::default(),
        modify: HashMap::default(),
        merged: HashMap::default(),
        consuming: HashSet::default(),
    };
    let runs = if merge_adjacent_copies {
        merge_captures::runs(g, table, lhs_parts, rhs)
    } else {
        Vec::new()
    };
    let mut action_index = 0;
    while action_index < rhs.len() {
        let action = &rhs[action_index];
        if let Some(run) = runs.iter().find(|r| r.start == action_index) {
            let mut children = Vec::new();
            let mut parts = Vec::new();
            for action in &rhs[run.start..run.start + run.len] {
                let OutputAction::Copy(pr) = action else {
                    unreachable!("a merged run holds only plain copies")
                };
                let name = part_name(pr);
                let part = strip_boundaries(g, table, lookup[name.as_str()]);
                children.extend(bridge.compile_pattern(&part)?.input.nodes);
                parts.push(name);
            }
            let group = group_name(&parts[0], 0);
            lhs.nodes.push(CompileNode::Group {
                name: group.clone(),
                children,
            });
            lhs.captured.insert(parts[0].clone(), 1);
            lhs.merged
                .insert(parts[0].clone(), MergedRun { group, parts });
            action_index += run.len;
            continue;
        }
        action_index += 1;
        match action {
            OutputAction::Copy(pr) => {
                let name = part_name(pr);
                let part = strip_boundaries(g, table, lookup[name.as_str()]);
                let children = bridge.compile_pattern(&part)?.input.nodes;
                let count = *lhs.captured.get(&name).unwrap_or(&0);
                lhs.nodes.push(CompileNode::Group {
                    name: group_name(&name, count),
                    children,
                });
                lhs.captured.insert(name, count + 1);
            }
            OutputAction::Modify(pr, ctx) => {
                let name = part_name(pr);
                let part = strip_boundaries(g, table, lookup[name.as_str()]);
                let mut children = bridge.compile_pattern(&part)?.input.nodes;
                let mut pins: Vec<(usize, u64)> = ctx_pins(g, table, ctx)
                    .into_iter()
                    .map(|(f, b)| (f, to_fst_lane(g, f, b)))
                    .collect();
                // The matched nodes are the modification's output: they carry the context's identity, not the input class's.
                if let Some(w) = id_width {
                    let bits = match &g.natural_classes[ctx.nat_class.0 as usize].kind {
                        NaturalClassKind::Segments(segs) => {
                            segs.iter().fold(0u64, |acc, cd| acc | (1u64 << cd.0))
                        }
                        _ => u64::MAX,
                    };
                    pins.push((w, bits));
                }
                apply_ctx_to_nodes(&mut children, &pins);
                let count = *lhs.captured.get(&name).unwrap_or(&0);
                lhs.nodes.push(CompileNode::Group {
                    name: group_name(&name, count),
                    children,
                });
                lhs.modify.insert(name.clone(), (count, ctx.clone()));
                lhs.captured.insert(name, count + 1);
            }
            OutputAction::InsertSegments {
                table: shape_table,
                shape,
            } => {
                // Identity bits index the inserted shape's own table, so they constrain only when it is the matched one.
                let wide_strrep = wide_strrep.filter(|_| *shape_table == table);
                for (_, kind, char_def, _) in shape.shape.interior() {
                    if kind == NodeKind::Segment {
                        let mut lanes = to_fst(g, &cd_lanes(g, table, char_def));
                        if char_def != NO_CHAR_DEF
                            && StrRepMatcher::new(g, &g.char_tables[table.0 as usize]).is_some()
                        {
                            if let Some(w) = id_width {
                                crate::bridge::push_id_lane(&mut lanes, w, 1u64 << char_def);
                            } else if let Some(strrep) = wide_strrep {
                                strrep.constrain(&mut lanes, char_def);
                            }
                        } else if char_def != NO_CHAR_DEF && !g.phon_features.is_empty() {
                            // A featured grammar matches by features, except that a pinned deletion copy takes only a segment spelled as one of its pinned spellings (`segs_of`).
                            if let Some(w) = id_width {
                                lanes.resize(w + 1, crate::bridge::UNCONSTRAINED);
                                lanes.push(1u64 << char_def);
                            }
                        }
                        lhs.nodes.push(CompileNode::Constraint(lanes));
                    }
                }
            }
            OutputAction::InsertContext(ctx) => {
                // Known residual: this is an FST match constraint, not an output node, so there is no shape for a `cd_set`; the id lane below closes it for narrow tables, but wider tables still over-match on lane-union alone.
                let mut lanes = to_fst(g, &ctx_lanes(g, table, ctx));
                if let Some(w) = id_width {
                    if let NaturalClassKind::Segments(segs) =
                        &g.natural_classes[ctx.nat_class.0 as usize].kind
                    {
                        let bits = segs.iter().fold(0u64, |acc, cd| acc | (1u64 << cd.0));
                        crate::bridge::push_id_lane(&mut lanes, w, bits);
                    }
                }
                lhs.nodes.push(CompileNode::Constraint(lanes));
            }
        }
    }
    for node in &lhs.nodes {
        if let CompileNode::Group { name, children } = node {
            if !nullable(children) {
                lhs.consuming.insert(name.clone());
            }
        }
    }
    Ok(lhs)
}

/// Build the analysis LHS and its compiled FST for one affix allomorph — C#'s
/// `AnalysisMorphologicalTransform` applied to `allo.rhs`. A pure function of grammar-static data,
/// so `crate::cache::RuleCache::build` calls it once per allomorph; the uncached `ana_affix` calls
/// it per application for standalone fixtures that have no grammar-resident index.
pub(crate) fn build_ana_affix_lhs(
    g: &Grammar,
    table: TableId,
    allo: &AffixAllomorphDef,
) -> Result<(Fst, AnalysisLhs), BridgeError> {
    let parts: Vec<(String, &Pattern)> = allo
        .lhs
        .iter()
        .enumerate()
        .map(|(i, p)| (format!("p{i}"), p))
        .collect();
    let lhs = build_analysis_lhs(g, table, &parts, &allo.rhs, true)?;
    let fst = CompileInput::new(lhs.nodes.clone())
        .deterministic(false)
        .compile_with_direction(Direction::LeftToRight);
    Ok((fst, lhs))
}

pub(super) fn ana_affix<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &AffixProcessRuleDef,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let new_syn = ana_syn_fs(g, rule.required_syn_fs, rule.out_syn_fs, word, mstats);
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    // Resolved once per call — see `synth_affix`'s twin site.
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let Ok((fst, lhs)) = build_ana_affix_lhs(g, table, allo) else {
            continue;
        };
        let before = output.len();
        output.extend(ana_affix_allomorph(
            g,
            table,
            word,
            allo,
            &lhs,
            &fst,
            &segs,
            &node_of,
            &new_syn,
            prune_disagreeing_copies,
            None,
        ));
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

/// The gates an analysis attempt passes before it looks at the shape's segments: the feature structure the outputs take, or `None` when the rule cannot unapply from `word`.
#[allow(clippy::too_many_arguments)]
pub(super) fn admit_affix_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &AffixProcessRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    is_non_head: bool,
) -> Option<FeatureStruct> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let new_syn =
        ana_syn_fs(g, rule.required_syn_fs, rule.out_syn_fs, word, mstats).and_then(|syn| {
            // Compounding discards a non-head's `syn_fs` and checks allomorph features on the head's `syn_fs` (`synthesis_compound.rs:567`, `validity.rs:1194`).
            if is_non_head {
                Some(syn)
            } else {
                crate::immutable_syn::narrow_syn_fs(syn, cache.rule_immutable_allo_syn(mrid))
            }
        });
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return None;
    };
    if !is_non_head
        && word.trail.is_empty()
        && word.non_heads().is_empty()
        && cache.rule_requires_right_seg(mrid)
    {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return None;
    }
    Some(new_syn)
}

/// `crate::cache::RuleCache`-aware sibling of `ana_affix`.
#[allow(clippy::too_many_arguments)]
pub(super) fn ana_affix_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &AffixProcessRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
    recorder: Option<&dyn Recorder>,
    graph: Option<&ShapeGraph>,
    is_non_head: bool,
    exclude_checked: bool,
) -> Vec<Word> {
    if !exclude_checked && crate::exclude_anywhere::reject_rule(cache, g, word, rule, recorder) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let Some(new_syn) =
        admit_affix_cached::<COLLECT_STATS>(g, mrid, word, rule, cache, mstats, is_non_head)
    else {
        return Vec::new();
    };
    match_affix_cached::<COLLECT_STATS>(
        g,
        mrid,
        word,
        rule,
        cache,
        mstats,
        prune_disagreeing_copies,
        recorder,
        graph,
        new_syn,
        None,
    )
}

/// The matching half of [`ana_affix_cached`], for a rule [`admit_affix_cached`] let through; `dispatched` carries what the dispatcher already built and tested.
#[allow(clippy::too_many_arguments)]
pub(super) fn match_affix_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &AffixProcessRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
    recorder: Option<&dyn Recorder>,
    graph: Option<&ShapeGraph>,
    new_syn: FeatureStruct,
    dispatched: Option<Dispatched<'_>>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let saturated = recorder.is_some_and(Recorder::is_saturated);
    let active_recorder = recorder.filter(|_| !saturated);
    let observed = active_recorder.is_some() || mstats.is_some();
    let ex = cache
        .exclude_anywhere_for(word.stratum)
        .filter(|e| e.any_allomorph_violated(g, &word.trail, rule));
    let run = match consult(
        graph,
        mrid,
        prune_disagreeing_copies,
        &word.shape,
        observed,
        active_recorder.is_some(),
    ) {
        Consult::Replay(row) => {
            if saturated {
                if let Some(r) = recorder {
                    r.note_skipped_replay();
                }
            }
            let mut words = row.words(word, |w, allomorph| {
                w.syn_fs = new_syn.clone();
                w.analysis_allomorph = allomorph;
            });
            if let Some(ex) = ex {
                ex.retain_allowed(g, &word.trail, &mut words);
            }
            return words;
        }
        Consult::Stopped => {
            record_interrupted_mrule_attempt(mstats, 0);
            return Vec::new();
        }
        Consult::Run(run) => run,
    };
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segments, built) = match dispatched {
        Some(d) => d.shape.segments(g, table, &word.shape),
        None => (Cow::Owned(segs_of(g, table, &word.shape, false)), true),
    };
    if built {
        record_analysis_segs_of(mstats);
    }
    let (segs, node_of) = (&segments.0, &segments.1);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if ex.is_some_and(|e| e.skip_allomorph(g, word, allo.id, active_recorder)) {
            if let Some(r) = recorder.filter(|_| saturated) {
                r.note_skipped_replay();
            }
            continue;
        }
        if !pg_fst::work::consume() {
            record_interrupted_mrule_attempt(mstats, reached);
            return Vec::new();
        }
        let Some((fst, lhs)) = cache.allomorph(allo.id).ana_lhs.as_deref() else {
            continue;
        };
        if cache.switches().edge_prefilter
            && Dispatched::edge_refused(dispatched, i, || lhs.edge_rejects(segs))
        {
            record_mrule_reach(mstats, i as u32, 0, 0, &mut reached);
            if let Some(recorder) = recorder {
                report_pattern_no_match(recorder, word, allo.id, table);
            }
            continue;
        }
        let before = output.len();
        // Tier-1: this allomorph's own self time, keyed apart from the rule's `ALLOMORPH_NONE` row (+1 matches `record_mrule_reach`'s convention).
        let _allo_time = mstats.map(|m| m.time_allomorph(i));
        output.extend(ana_affix_allomorph(
            g,
            table,
            word,
            allo,
            lhs,
            fst,
            segs,
            node_of,
            &new_syn,
            prune_disagreeing_copies,
            recorder,
        ));
        drop(_allo_time);
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    if ex.is_none() {
        run.finish(&mut output);
    }
    output
}

/// Can two segment nodes stand for the same character? A concrete node is one character definition; a class-derived node is the set it was born with, or any character when unrestricted. Mirrors `StrRep` unification, which is a non-empty intersection of spelling sets.
fn identities_may_agree(left: EffectiveCdSet<'_>, right: EffectiveCdSet<'_>) -> bool {
    match (left, right) {
        (EffectiveCdSet::Singleton(id), other) | (other, EffectiveCdSet::Singleton(id)) => {
            other.contains(id)
        }
        (EffectiveCdSet::Unrestricted, _) | (_, EffectiveCdSet::Unrestricted) => true,
        (EffectiveCdSet::Members(a), EffectiveCdSet::Members(b)) => a.intersect(b).count() > 0,
    }
}

/// True when two copies of an unmodified part differ in length or fail to unify; unsure cases keep the match. `compare_characters` is true only for a grammar with no phonological features: C# then keeps the segment spelling (`StrRep`) on every segment node, so `FeatureStruct.IsUnifiable` in `CanAlign` compares characters, while with features only feature lanes are compared. C# decides per segment (HCLoader.cs:2723-2742 gives `StrRep` to featureless phonemes even when features are declared) and PanGloss per grammar, so a mixed grammar is not pruned on spelling: wasted work only, never a lost parse.
#[allow(clippy::too_many_arguments)]
fn copy_agreement_refuses_match(
    compare_characters: bool,
    shape: &Shape,
    node_of: &[usize],
    lhs: &AnalysisLhs,
    fst: &Fst,
    result: &FstResult,
    rhs: &[OutputAction],
    repeated_parts: &HashMap<u16, Vec<usize>>,
) -> bool {
    for (&part, occurrences) in repeated_parts {
        // A modified copy can legitimately differ, so its part is undecidable.
        if occurrences.iter().any(|&rhs_idx| {
            !matches!(&rhs[rhs_idx], OutputAction::Copy(PartRef::Input(index)) if *index == part)
        }) {
            continue;
        }

        let name = format!("p{part}");
        let mut copies: Vec<Vec<usize>> = Vec::with_capacity(occurrences.len());
        let mut undecidable = false;
        let mut ranges: Vec<Option<(usize, usize)>> = Vec::with_capacity(occurrences.len());
        for capture_idx in 0..occurrences.len() {
            match copy_node_range(lhs, fst, &name, capture_idx, result, shape, node_of) {
                Ok(range) => ranges.push(range),
                Err(()) => {
                    undecidable = true;
                    break;
                }
            }
        }
        if !undecidable {
            // An empty group the matcher left unplaced sits against its neighbour in the output; the same is true of no optional node in the word, where nothing can be absorbed.
            for k in 0..ranges.len() {
                if ranges[k].is_some() {
                    continue;
                }
                let after_previous = k > 0 && occurrences[k - 1] + 1 == occurrences[k];
                let before_next = k + 1 < ranges.len() && occurrences[k] + 1 == occurrences[k + 1];
                ranges[k] = match (after_previous, before_next) {
                    (true, _) if ranges[k - 1].is_some() => ranges[k - 1].map(|(_, hi)| (hi, hi)),
                    (_, true) if ranges[k + 1].is_some() => ranges[k + 1].map(|(lo, _)| (lo, lo)),
                    _ if (0..shape.len()).all(|n| !shape.flags(n).is_optional()) => Some((0, 0)),
                    _ => {
                        undecidable = true;
                        break;
                    }
                };
            }
        }
        if !undecidable {
            for range in ranges.iter().flatten() {
                match copy_with_boundary_optionals(shape, *range) {
                    Some(nodes) => copies.push(nodes),
                    None => {
                        undecidable = true;
                        break;
                    }
                }
            }
        }
        if undecidable {
            continue;
        }

        let agree = |a: usize, b: usize| {
            flat_unifiable(shape.node_lanes(a), shape.node_lanes(b))
                && (!compare_characters
                    || identities_may_agree(shape.node_cd_set(a), shape.node_cd_set(b)))
        };
        for left in 0..copies.len() {
            for right in (left + 1)..copies.len() {
                if !copies_can_align(shape, &copies[left], &copies[right], &agree) {
                    return true;
                }
            }
        }
    }
    false
}

/// The shape nodes a capture covers, as the half-open node interval `[lo, hi)`; an empty capture is the empty interval at its position. `Ok(None)` is an empty capture the matcher left no position for; `Err` is a capture that cannot be read.
fn copy_node_range(
    lhs: &AnalysisLhs,
    fst: &Fst,
    name: &str,
    capture_idx: usize,
    result: &FstResult,
    shape: &Shape,
    node_of: &[usize],
) -> Result<Option<(usize, usize)>, ()> {
    let group = group_name(name, capture_idx);
    let at = match lhs.read_span(fst, &group, result) {
        Some((start, end)) if start < end => {
            if start < 0 || end as usize > node_of.len() {
                return Err(());
            }
            let first = node_of[start as usize];
            let last = node_of[end as usize - 1];
            if last >= shape.len() {
                return Err(());
            }
            return Ok(Some((first, last + 1)));
        }
        Some((start, end)) if start == end && !lhs.consuming.contains(&group) => start,
        Some(_) => return Err(()),
        // An empty capture: both register halves hold the same offset when the group was entered.
        None => match fst.empty_capture_offset(&group, &result.registers) {
            Some(at) => at,
            None => return Ok(None),
        },
    };
    if at < 0 || at as usize > node_of.len() {
        return Err(());
    }
    let at = at as usize;
    let node = if at == node_of.len() {
        node_of.last().map_or(shape.len(), |&n| n + 1)
    } else {
        node_of[at]
    };
    Ok(Some((node, node)))
}

/// A copy as the segment nodes C# `TryGetSegmentCopies` would see under any partition of the optional nodes next to its boundaries: the nodes of `[lo, hi)` plus the unbroken runs of optional nodes just before `lo` and just after `hi`, since the capture enumeration may have given those to the neighbouring copy (divergence 049). `None` when an optional node that is not a segment lies in that span, which C# never reports as disagreeing.
fn copy_with_boundary_optionals(shape: &Shape, (lo, hi): (usize, usize)) -> Option<Vec<usize>> {
    let mut start = lo;
    while start > 1 && shape.flags(start - 1).is_optional() {
        start -= 1;
    }
    let mut end = hi;
    while end + 1 < shape.len() && shape.flags(end).is_optional() {
        end += 1;
    }
    let mut nodes = Vec::with_capacity(end - start);
    for node in start..end {
        if shape.kind(node) == NodeKind::Segment {
            nodes.push(node);
        } else if shape.flags(node).is_optional() {
            return None;
        }
    }
    Some(nodes)
}

/// C# `CanAlign`: without optional nodes the copies must have equal length and agree position by position; with them an optional node is passed over, or absorbs a node of the other copy and stays available.
fn copies_can_align(
    shape: &Shape,
    first: &[usize],
    second: &[usize],
    agree: &impl Fn(usize, usize) -> bool,
) -> bool {
    let optional = |n: usize| shape.flags(n).is_optional();
    if !first.iter().chain(second).any(|&n| optional(n)) {
        return first.len() == second.len() && first.iter().zip(second).all(|(&a, &b)| agree(a, b));
    }
    let mut reachable = vec![vec![false; second.len() + 1]; first.len() + 1];
    reachable[0][0] = true;
    for i in 0..=first.len() {
        for j in 0..=second.len() {
            if !reachable[i][j] {
                continue;
            }
            let first_optional = i < first.len() && optional(first[i]);
            let second_optional = j < second.len() && optional(second[j]);
            if first_optional {
                reachable[i + 1][j] = true;
            }
            if second_optional {
                reachable[i][j + 1] = true;
            }
            if i < first.len() && j < second.len() && agree(first[i], second[j]) {
                reachable[i + 1][j + 1] = true;
                if first_optional {
                    reachable[i][j + 1] = true;
                }
                if second_optional {
                    reachable[i + 1][j] = true;
                }
            }
        }
    }
    reachable[first.len()][second.len()]
}

/// One allomorph's analysis-side match, `GenerateShape`, and dedup; `carry` writes whichever feature structure the rule kind propagates, and the dedup scope resets per allomorph, never shared across the rule.
#[allow(clippy::too_many_arguments)]
pub(super) fn ana_allomorph_matches(
    g: &Grammar,
    table: TableId,
    word: &Word,
    allo: &AffixAllomorphDef,
    lhs: &AnalysisLhs,
    fst: &Fst,
    segs: &[Segment],
    node_of: &[usize],
    carry: impl Fn(&mut Word),
    prune_disagreeing_copies: bool,
    recorder: Option<&dyn Recorder>,
) -> Vec<Word> {
    // Named once, and only for an allomorph that matches at all: most never do.
    let mut parts: Option<Vec<(std::borrow::Cow<'static, str>, &Pattern)>> = None;
    let mut allo_out: Vec<Word> = Vec::new();
    let check_repeated_parts =
        prune_disagreeing_copies && has_repeated_part_action_group(&allo.rhs);
    // Grouped on the first match only: an allomorph whose FST never matches never needs them.
    let mut repeated_parts: Option<HashMap<u16, Vec<usize>>> = None;
    // Featureless grammar: no static unifiability closure (see `CharDefTable::unif_closure`), so character identity decides.
    let compare_characters = g.char_tables[table.0 as usize]
        .unif_closure_rows()
        .is_none();
    // Stars `star_segs` would clear are read as cleared in place (no copy), for the acceptance pass and the traversal alike; a rejection proves the traversal would find nothing, so the run plan is skipped too.
    let cleared = cleared_stars(segs, lhs);
    let mut transduce = Transduce::new(fst, segs).anchored(true, true);
    if let Some(cleared) = &cleared {
        transduce = transduce.clearing_stars(cleared);
    }
    let (accepts, pass_work) = transduce.may_accept();
    let mut paid = true;
    for _ in 0..pass_work {
        if !pg_fst::work::consume() {
            paid = false;
            break;
        }
    }
    let matches = if paid && accepts {
        if let Some(plan) =
            optional_runs::plan(g, table, (&word.shape, segs, node_of), allo, lhs, fst)
        {
            transduce = transduce.interchangeable_runs(plan.run_end, plan.arc_ok);
        }
        transduce.all_matches()
    } else {
        Vec::new()
    };
    if let Some(recorder) = recorder {
        if matches.is_empty() {
            crate::observations::record_or_cut(
                recorder,
                word,
                Decision::MorphPatternNoMatch {
                    allomorph: allo.id,
                    table,
                    analysis: true,
                },
            );
        }
    }
    for result in matches {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if check_repeated_parts {
            let groups =
                repeated_parts.get_or_insert_with(|| repeated_part_action_groups(&allo.rhs));
            if copy_agreement_refuses_match(
                compare_characters,
                &word.shape,
                node_of,
                lhs,
                fst,
                &result,
                &allo.rhs,
                groups,
            ) {
                continue;
            }
        }
        let parts = parts.get_or_insert_with(|| {
            allo.lhs
                .iter()
                .enumerate()
                .map(|(i, p)| (input_part_name('p', i), p))
                .collect()
        });
        let out = generate_shape(
            g,
            table,
            parts,
            lhs,
            fst,
            &result,
            segs,
            node_of,
            &word.shape,
        );
        let mut w = word.clone();
        w.shape = freeze_out(g, &out);
        carry(&mut w);
        push_remove_duplicates(&mut allo_out, w);
    }
    allo_out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn ana_affix_allomorph(
    g: &Grammar,
    table: TableId,
    word: &Word,
    allo: &AffixAllomorphDef,
    lhs: &AnalysisLhs,
    fst: &Fst,
    segs: &[Segment],
    node_of: &[usize],
    new_syn: &FeatureStruct,
    prune_disagreeing_copies: bool,
    recorder: Option<&dyn Recorder>,
) -> Vec<Word> {
    ana_allomorph_matches(
        g,
        table,
        word,
        allo,
        lhs,
        fst,
        segs,
        node_of,
        |w| {
            w.syn_fs = new_syn.clone();
            w.analysis_allomorph = Some(allo.id);
        },
        prune_disagreeing_copies,
        recorder,
    )
}

// Realizational affix process — analysis.

/// C# `RemoveDuplicates` for one affix allomorph (`super::duplicates`).
pub(super) fn push_remove_duplicates(out: &mut Vec<Word>, w: Word) {
    // `web_time::Instant`, since std's `Instant` panics on wasm32-unknown-unknown, which this crate is built for.
    let start = web_time::Instant::now();
    let out_len = out.len();
    push_unless_covered(out, w, |kept, dropped| covers(&kept.shape, &dropped.shape));
    dedup_profile::record(start.elapsed().as_nanos(), out_len);
}

// Measures `push_remove_duplicates`'s own cost separately from pg-fst's `Transduce` dedup, since both are linear scans that can explode on Optional-flooded shapes and only a split measurement says which dominates.
pub mod dedup_profile {
    use std::cell::Cell;

    thread_local! {
        static CALLS: Cell<u64> = const { Cell::new(0) };
        static NANOS: Cell<u128> = const { Cell::new(0) };
        static MAX_OUT_LEN: Cell<usize> = const { Cell::new(0) };
        static TOTAL_OUT_LEN: Cell<u64> = const { Cell::new(0) };
    }

    pub(super) fn record(elapsed_nanos: u128, out_len_before: usize) {
        CALLS.with(|c| c.set(c.get() + 1));
        NANOS.with(|c| c.set(c.get() + elapsed_nanos));
        MAX_OUT_LEN.with(|c| c.set(c.get().max(out_len_before)));
        TOTAL_OUT_LEN.with(|c| c.set(c.get() + out_len_before as u64));
    }

    /// (calls, total_ns, max_out_len_seen, total_out_len_seen) -- snapshot only, never reset.
    pub fn snapshot() -> (u64, u128, usize, u64) {
        (
            CALLS.with(|c| c.get()),
            NANOS.with(|c| c.get()),
            MAX_OUT_LEN.with(|c| c.get()),
            TOTAL_OUT_LEN.with(|c| c.get()),
        )
    }

    /// Clear profiling counters on this thread before measuring another word.
    pub fn reset() {
        CALLS.with(|c| c.set(0));
        NANOS.with(|c| c.set(0));
        MAX_OUT_LEN.with(|c| c.set(0));
        TOTAL_OUT_LEN.with(|c| c.set(0));
    }
}

// Compounding — synthesis.

/// One allomorph's precompiled matchers. Root allomorphs never populate these — only an
/// `AffixAllomorphDef` has an LHS and RHS to compile.
pub(crate) struct AllomorphLhsCache {
    pub(crate) synth_lhs: Option<(Fst, Vec<String>)>,
    pub(crate) ana_lhs: Option<(Fst, AnalysisLhs)>,
}

/// Build the LHS/RHS half of one affix allomorph's cache entry; the caller pairs it with the
/// environment-gate half. `table` must be the allomorph's own owning table — compiling against a
/// `TableId(0)` default here leaves the allomorph's pattern table-blind even when the environment
/// half is correct.
pub(crate) fn build_allomorph_lhs_cache(
    g: &Grammar,
    table: TableId,
    allo: &AffixAllomorphDef,
) -> AllomorphLhsCache {
    AllomorphLhsCache {
        synth_lhs: compile_parts(g, table, &allo.lhs, "p", true).ok(),
        ana_lhs: build_ana_affix_lhs(g, table, allo).ok(),
    }
}

#[cfg(test)]
mod span_match_tests {
    use super::run_matches_span;
    use pg_fst::{CompileNode, Segment};

    fn lit(bit: u64) -> CompileNode {
        CompileNode::Constraint(vec![bit])
    }

    fn plus(node: CompileNode) -> CompileNode {
        CompileNode::Quantifier {
            min: 1,
            max: None,
            children: vec![node],
        }
    }

    fn star(bit: u64) -> Segment {
        Segment::optional(vec![bit]).with_iterative(true)
    }

    #[test]
    fn span_nfa_matches_with_and_without_star_repetition() {
        let (t, p, a) = (0b001, 0b010, 0b100);
        let t_star = star(t);
        let p_star = star(p);
        let a_star = star(a);
        let p_plain = Segment::new(vec![p]);

        let t_plus_p_plus = vec![plus(lit(t)), plus(lit(p))];
        assert!(!run_matches_span(
            &t_plus_p_plus,
            std::slice::from_ref(&p_star),
            false
        ));
        assert!(run_matches_span(
            &t_plus_p_plus,
            &[t_star.clone(), p_star.clone()],
            true
        ));
        assert!(run_matches_span(
            &t_plus_p_plus,
            &[t_star.clone(), p_star.clone(), a_star],
            true
        ));

        let t_p_p = vec![lit(t), lit(p), lit(p)];
        assert!(!run_matches_span(
            &t_p_p,
            &[t_star.clone(), p_star.clone()],
            false
        ));
        assert!(run_matches_span(
            &t_p_p,
            &[t_star.clone(), p_star.clone()],
            true
        ));

        let alt_then_p = vec![
            CompileNode::Alternation(vec![vec![lit(t)], vec![lit(p)]]),
            lit(p),
        ];
        assert!(!run_matches_span(
            &alt_then_p,
            std::slice::from_ref(&p_star),
            false
        ));
        assert!(run_matches_span(
            &alt_then_p,
            &[t_star.clone(), p_star.clone()],
            true
        ));

        let t_plain = Segment::new(vec![t]);
        let t_plus_or_p = vec![CompileNode::Alternation(vec![
            vec![plus(lit(t))],
            vec![lit(p)],
        ])];
        assert!(!run_matches_span(
            &t_plus_or_p,
            &[t_plain, p_plain.clone()],
            true
        ));
        assert!(run_matches_span(
            &t_plus_or_p,
            &[t_star.clone(), p_star.clone()],
            true
        ));

        let t_plus_p = vec![plus(lit(t)), lit(p)];
        assert!(!run_matches_span(
            &t_plus_p,
            std::slice::from_ref(&p_plain),
            false
        ));
        assert!(run_matches_span(&t_plus_p, &[t_star, p_plain], true));

        assert!(run_matches_span(&[plus(lit(p))], &[p_star], false));

        // A set star's lanes are the union of its members, so only repeating it can spell two of them in turn.
        let set_star = star(t | p);
        let t_then_p = vec![lit(t), lit(p)];
        assert!(!run_matches_span(
            &t_then_p,
            std::slice::from_ref(&set_star),
            false
        ));
        assert!(run_matches_span(&t_then_p, &[set_star], true));
    }
}
