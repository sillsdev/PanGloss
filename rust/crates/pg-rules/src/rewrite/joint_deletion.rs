//! Joint un-application of a simultaneous deletion rule's one-segment deleting subrules (PanGloss #1135, fpc `xsub`).
//!
//! A simultaneous rule matches its input once, so every deleted copy was present when the others' environments were tested. The per-subrule passes test each subrule on the shape the previous one left, and a copy is put back only where its own environment already holds there. When two subrules each need the copy the other deletes (`a -> 0 / p _ a` with `a -> 0 / a _ k` on `paak`), neither fires on `pk`. This pass puts back an ordered run of two or more copies per gap and keeps it when every copy's own environment holds with the whole run present. One round, no fixpoint.
use super::agreement::{environment_bindings, Bindings};
use super::analysis_narrowing::{deletion_copies, own_copy_at};
use super::deletion_star::{env_meets_target, star_bound, StarBound, StarFacts};
use super::env::{compile_env_analysis, EnvFst};
use super::mut_shape::{MutNode, MutShape};
use super::prule_cache::SubruleCache;
use crate::bridge::pattern_var_occurrences;
use pg_grammar_model::chardef::CharDefTable;
use pg_grammar_model::model::{
    Grammar, Pattern, PatternNode, RewriteMode, RewriteRuleDef, RewriteSubruleDef, TableId,
};
use pg_shape::NodeKind;

/// One subrule of the joint pass: the subrule, its compiled analysis environments and its star bound.
pub(super) struct JointMember<'a> {
    pub(super) sr: &'a RewriteSubruleDef,
    pub(super) left: &'a Option<EnvFst>,
    pub(super) right: &'a Option<EnvFst>,
    pub(super) bound: Option<StarBound>,
}

/// The subrules (indices) that take part in the joint pass of `rule`, empty when it does not qualify. Derived from the rule alone, so a cache computes it once per rule at load.
///
/// A rule qualifies when it is simultaneous, deletes a single variable-free segment, has two or more deleting subrules, and some deleting subrule's nearest environment node can be a copy of the target (so a restored copy can be part of a sibling's environment).
pub(super) fn joint_members(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
) -> Vec<usize> {
    if rule.mode != RewriteMode::Simultaneous
        || rule.lhs.nodes.len() != 1
        || pattern_var_occurrences(&rule.lhs)
            .iter()
            .any(|v| !v.is_empty())
    {
        return Vec::new();
    }
    let members: Vec<usize> = rule
        .subrules
        .iter()
        .enumerate()
        .filter(|(_, sr)| sr.rhs.nodes.is_empty())
        .map(|(i, _)| i)
        .collect();
    let target = rule.lhs.nodes.first();
    let near = |env: &Option<Pattern>, from_end: bool| -> bool {
        let Some(p) = env else { return false };
        let seg = |n: &&PatternNode| match n {
            PatternNode::CharDef(cd) => {
                table.get(*cd).kind() == pg_grammar_model::chardef::CharDefKind::Segment
            }
            _ => true,
        };
        let node = if from_end {
            p.nodes.iter().rev().find(seg)
        } else {
            p.nodes.iter().find(seg)
        };
        node.is_some_and(|n| {
            matches!(n, PatternNode::Context(_) | PatternNode::CharDef(_))
                && env_meets_target(g, table, n, target)
        })
    };
    let feeds = members.iter().any(|&i| {
        let sr = &rule.subrules[i];
        near(&sr.left_env, true) || near(&sr.right_env, false)
    });
    if members.len() >= 2 && feeds {
        members
    } else {
        Vec::new()
    }
}

/// Every ordered selection of two or more of `n` members, as index lists.
fn selections(n: usize) -> Vec<Vec<usize>> {
    fn extend(n: usize, cur: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if cur.len() >= 2 {
            out.push(cur.clone());
        }
        for i in 0..n {
            if !cur.contains(&i) {
                cur.push(i);
                extend(n, cur, out);
                cur.pop();
            }
        }
    }
    let mut out = Vec::new();
    extend(n, &mut Vec::new(), &mut out);
    out
}

/// Put back, at each gap, every ordered run of copies whose subrules' environments all hold with the whole run present, as optional nodes. Returns whether any run went in.
pub(super) fn ana_joint_deletion(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    members: &[JointMember<'_>],
    ms: &mut MutShape,
) -> bool {
    let optional: Vec<Vec<MutNode>> = members
        .iter()
        .map(|m| deletion_copies(g, table, rule, m.sr, m.bound))
        .collect();
    let choices = selections(members.len());
    let (_, node_of) = ms.segs(false);
    // Gap `gi` sits after `gi` segments; the copies go in before the first non-boundary node after the segment before it, as the per-subrule pass places them.
    let place = |ms: &MutShape, gi: usize| -> usize {
        let after = if gi == 0 { 0 } else { node_of[gi - 1] };
        (after + 1..ms.nodes.len())
            .find(|&j| ms.nodes[j].kind != NodeKind::Boundary)
            .unwrap_or(ms.nodes.len())
    };
    let mut found: Vec<(usize, Vec<usize>)> = Vec::new();
    for gi in 0..=node_of.len() {
        let at = place(ms, gi);
        for pick in &choices {
            if !pg_fst::work::consume() {
                return false;
            }
            if pick
                .iter()
                .all(|&m| own_copy_at(&ms.nodes, at, optional[m][0].restored_by, |_| true))
            {
                continue;
            }
            let run: Vec<MutNode> = pick
                .iter()
                .map(|&m| {
                    let mut n = optional[m][0].clone();
                    n.optional = false;
                    n.dirty = false;
                    n
                })
                .collect();
            ms.nodes.splice(at..at, run);
            let (segs, _) = ms.segs(false);
            let holds = pick.iter().enumerate().all(|(k, &m)| {
                environment_bindings(
                    g,
                    &segs,
                    gi + k,
                    gi + k + 1,
                    members[m].left,
                    members[m].right,
                    Bindings::default(),
                )
                .is_some()
            });
            ms.nodes.drain(at..at + pick.len());
            if holds {
                found.push((gi, pick.clone()));
            }
        }
    }
    // Apply descending so earlier insertions don't shift later gaps.
    let changed = !found.is_empty();
    for (gi, pick) in found.iter().rev() {
        let at = place(ms, *gi);
        let run: Vec<MutNode> = pick.iter().map(|&m| optional[m][0].clone()).collect();
        ms.nodes.splice(at..at, run);
    }
    changed
}

/// The joint pass for a rule `analyze` compiles per call.
pub(super) fn joint_uncached(
    g: &Grammar,
    table: &CharDefTable,
    table_id: TableId,
    rule: &RewriteRuleDef,
    facts: Option<&StarFacts>,
    prune: bool,
    ms: &mut MutShape,
) -> bool {
    let idx = joint_members(g, table, rule);
    if idx.is_empty() {
        return false;
    }
    let envs: Vec<(Option<EnvFst>, Option<EnvFst>)> = idx
        .iter()
        .map(|&i| {
            let sr = &rule.subrules[i];
            (
                compile_env_analysis(g, table_id, sr.left_env.as_ref()),
                compile_env_analysis(g, table_id, sr.right_env.as_ref()),
            )
        })
        .collect();
    let members: Vec<JointMember<'_>> = idx
        .iter()
        .zip(&envs)
        .map(|(&i, (left, right))| {
            let sr = &rule.subrules[i];
            JointMember {
                sr,
                left,
                right,
                bound: star_bound(facts, g, table, rule, sr, prune),
            }
        })
        .collect();
    ana_joint_deletion(g, table, rule, &members, ms)
}

/// The joint pass for a rule whose members and environments the cache holds.
pub(super) fn joint_cached(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    joint: &[usize],
    subrules: &[SubruleCache],
    prune: bool,
    ms: &mut MutShape,
) -> bool {
    if joint.is_empty() {
        return false;
    }
    let members: Vec<JointMember<'_>> = joint
        .iter()
        .map(|&i| JointMember {
            sr: &rule.subrules[i],
            left: &subrules[i].ana_left,
            right: &subrules[i].ana_right,
            bound: subrules[i].star.filter(|_| prune),
        })
        .collect();
    ana_joint_deletion(g, table, rule, &members, ms)
}
