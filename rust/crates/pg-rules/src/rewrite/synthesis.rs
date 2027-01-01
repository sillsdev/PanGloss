use super::agreement::{
    apply_variable_bindings, environment_bindings, pattern_defaults_ok, resolve_bindings,
    synthesis_constraint_matches, Bindings,
};
use super::deletion::{Ends, Pass};
use super::env::{
    compile_env, left_env_match_for_binding, ordered_spans, right_env_match_for_binding,
    width_matches, EnvFst,
};
use super::gating::{classify, subrule_gate_reason, Kind};
use super::mut_shape::{
    full_mask, new_seg_node_dirty, node_full_lanes, node_pins, segment_full_markers, MutNode,
    MutShape,
};
use super::prule_cache::PruleCache;
use super::site_filter::{self, Verdict};
use super::{dir_of, lhs_fst};
use crate::bridge::{pattern_var_occurrences, VarOccur};
use crate::observations::{Decision, Recorder};
use crate::stats::PRuleStatsCtx;
use crate::trace::{FailureReason, TraceHandle, TraceSink};
use crate::word::Word;
use pg_featstruct::FeatureStruct;
use pg_fst::{Direction, Fst, Segment};
use pg_grammar_model::chardef::CharDefTable;
use pg_grammar_model::model::{
    Grammar, MprSet, PRuleId, RewriteMode, RewriteRuleDef, StratumId, TableId,
};
use pg_shape::{NodeKind, Shape};

// C# selects the first matching subrule at each target.
pub(super) struct SynthesisSite {
    pub(super) nodes: Vec<usize>,
    pub(super) subrule: usize,
    pub(super) prepared: usize,
    pub(super) bindings: Bindings,
}

pub(super) struct PreparedSynthesisSubrule {
    pub(super) index: usize,
    pub(super) kind: Kind,
    pub(super) rhs_vars: Vec<Vec<VarOccur>>,
    pub(super) rhs_pins: Vec<Vec<(usize, u64)>>,
    pub(super) rhs_nodes: Vec<MutNode>,
}

/// The per-subrule data `apply_synthesis_site` reads, shared by the site loop and the block application.
pub(super) fn prepare_synthesis_subrule(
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

pub(super) struct RewriteGateObserver<'a> {
    pub(super) recorder: &'a dyn Recorder,
    pub(super) rule: PRuleId,
    pub(super) word: &'a Word,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn synthesize_sites(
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
                        let segment =
                            Segment::new(pg_fst::SegmentLanes::from_slice(&ms.nodes[node].lanes))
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
                    environment_bindings(
                        g,
                        &segs,
                        Ends::whole(s, e),
                        Pass::Synthesis,
                        left,
                        right,
                        Bindings::default(),
                    )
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
                        Ends::whole(s, e),
                        &lhs_vars,
                        left,
                        &lm,
                        right,
                        &rm,
                        Pass::Synthesis,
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
                if target.is_none() && rule.mode == RewriteMode::Iterative {
                    let rhs_len = rule.subrules[site.subrule].rhs.nodes.len();
                    if rhs_len == 0
                        || (ms.nodes.len().saturating_add(rhs_len) > 256
                            && ms
                                .nodes
                                .iter()
                                .filter(|n| !n.deleted)
                                .count()
                                .saturating_add(rhs_len)
                                > 256)
                    {
                        break;
                    }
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

pub(super) fn apply_synthesis_site(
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
            // Each output pairs with the node its own focus position matched; a probe-deleted node inside the span takes none (sillsdev/machine#691).
            for (k, &node) in site.nodes.iter().enumerate() {
                for &(f, bits) in &prepared.rhs_pins[k] {
                    ms.nodes[node]
                        .unresolved_variables
                        .retain(|&feature| feature as usize != f);
                    ms.nodes[node].lanes[f] = bits;
                    ms.nodes[node]
                        .generated_full
                        .retain(|&feature| feature as usize != f);
                }
                apply_variable_bindings(
                    g,
                    &mut ms.nodes[node],
                    &rhs_vars[k],
                    &site.bindings,
                    Pass::Synthesis,
                );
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
                apply_variable_bindings(g, node, vars, &site.bindings, Pass::Synthesis);
            }
            let replaced_key = ms.nodes[first].input_key;
            for node in &mut inserted {
                node.replaced_key = replaced_key;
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
                && (ms
                    .nodes
                    .iter()
                    .filter(|n| !n.deleted)
                    .count()
                    .saturating_add(sr.rhs.nodes.len())
                    > 256
                    || sr.rhs.nodes.is_empty())
            {
                return None;
            }
            let mut inserted = prepared.rhs_nodes.clone();
            for (node, vars) in inserted.iter_mut().zip(rhs_vars) {
                apply_variable_bindings(g, node, vars, &site.bindings, Pass::Synthesis);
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

pub(super) fn synthesis_envs(pc: &PruleCache) -> Vec<(&Option<EnvFst>, &Option<EnvFst>)> {
    pc.subrules
        .iter()
        .map(|sc| (&sc.syn_left, &sc.syn_right))
        .collect()
}

fn shape_for_outcomes(ms: &MutShape, outcomes: &[SubruleOutcome], input: &Shape) -> Vec<Shape> {
    rewrite_for_outcomes(ms, outcomes, input, false)
        .map(|rewritten| rewritten.shape)
        .into_iter()
        .collect()
}

/// A synthesis rewrite that applied: its shape, and where each input node went when the rule deleted or inserted one.
pub(crate) struct SynthesisRewrite {
    pub(crate) shape: Shape,
    /// `MutShape::anchor_keys` of the result: where each kept node sat in the input. `None` when no node was deleted or inserted.
    pub(crate) anchor_keys: Option<Vec<u32>>,
    /// `MutShape::span_keys` of the result when span tracking was requested and `anchor_keys` is `Some`.
    pub(crate) span_keys: Option<Vec<u32>>,
}

fn rewrite_for_outcomes(
    ms: &MutShape,
    outcomes: &[SubruleOutcome],
    input: &Shape,
    track_spans: bool,
) -> Option<SynthesisRewrite> {
    outcomes
        .iter()
        .any(|o| matches!(o, SubruleOutcome::Applied))
        .then(|| {
            let anchor_keys = ms.anchor_keys(input.len().saturating_sub(2));
            let span_keys = (track_spans && anchor_keys.is_some()).then(|| ms.span_keys());
            SynthesisRewrite {
                shape: ms.to_shape(),
                anchor_keys,
                span_keys,
            }
        })
}

// Public API.

/// Apply `rule` forward to `input`: the rewritten shape in a one-element vec if it applied, empty
/// otherwise. A thin wrapper passing empty MPR and syntactic FS, so every subrule gate is vacuously
/// satisfied. The real pipeline gates through `synthesize_with_mpr_cached_stats`.
pub fn synthesize(g: &Grammar, rule: &RewriteRuleDef, input: &Shape) -> Vec<Shape> {
    synthesize_with_mpr(g, rule, input, &FeatureStruct::EMPTY, &MprSet::EMPTY)
}

/// `synthesize` gated by the word's real syntactic FS and MPR set, recompiling matchers per call.
pub(super) fn synthesize_with_mpr(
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
        true,
        None,
        None,
    );
    shape_for_outcomes(&ms, &outcomes, input)
}

#[cfg(test)]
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
    synthesize_with_mpr_cached_stats_impl(g, pid, rule, input, syn_fs, mpr, cache, stats, false)
}

#[allow(clippy::too_many_arguments)]
fn synthesize_with_mpr_cached_stats_impl(
    g: &Grammar,
    pid: PRuleId,
    rule: &RewriteRuleDef,
    input: &Shape,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
    cache: &crate::cache::RuleCache,
    stats: Option<PRuleStatsCtx>,
    track_spans: bool,
) -> Option<SynthesisRewrite> {
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let table = &g.char_tables[table_id.0 as usize];
    let pc = cache.prule_rewrite(pid);
    let verdict = site_filter::verdict(
        cache.switches().site_filter,
        g,
        table_id,
        pc.syn_sites.as_ref(),
        input,
        true,
    );
    if verdict == Verdict::Skip {
        // The gate exclusions are still counted.
        if stats.is_some() {
            for sr in &rule.subrules {
                subrule_gate_reason(g, sr, syn_fs, mpr, stats, None);
            }
        }
        return None;
    }
    let mut ms = MutShape::for_rewrite(g, table, input);
    let outcomes = synthesize_sites(
        g,
        table,
        rule,
        &mut ms,
        pc.syn_target.as_ref(),
        &synthesis_envs(pc),
        syn_fs,
        mpr,
        true,
        stats,
        None,
    );
    let result = rewrite_for_outcomes(&ms, &outcomes, input, track_spans);
    site_filter::confirm(verdict, result.is_some(), pid, input);
    result
}

// C# `SynthesisRewriteRule.Apply` traces post-hoc from a per-subrule-index side channel (gate-failure reason, or success) rather than inline; readout reports the FIRST successful index and stops, mirroring the same gate order `subrule_applicable` checks.

/// One subrule's outcome, corresponding to C#'s `CurrentRuleResults[i]` side channel.
#[derive(Clone, Copy)]
pub(super) enum SubruleOutcome {
    Applied,
    NotApplied(FailureReason),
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
        true,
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
        return synthesize_with_mpr_cached_stats_impl(
            g,
            pid,
            rule,
            &input.shape,
            &input.syn_fs,
            &input.mpr,
            cache,
            stats,
            input.track_spans(),
        );
    }
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let table = &g.char_tables[table_id.0 as usize];
    let pc = cache.prule_rewrite(pid);
    let verdict = site_filter::verdict(
        cache.switches().site_filter,
        g,
        table_id,
        pc.syn_sites.as_ref(),
        &input.shape,
        true,
    );
    let _free = site_filter::suspend_if_skipped(verdict);
    let mut ms = MutShape::for_rewrite(g, table, &input.shape);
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
        true,
        stats,
        observation.as_ref(),
    );
    let result = rewrite_for_outcomes(&ms, &outcomes, &input.shape, input.track_spans());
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
