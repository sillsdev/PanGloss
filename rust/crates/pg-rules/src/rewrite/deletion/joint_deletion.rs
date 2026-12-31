//! Joint un-application of a simultaneous deletion rule's one-segment deleting subrules (PanGloss #1135, fpc `xsub`).
//!
//! A simultaneous rule matches its input once, so every deleted copy was present when the others' environments were tested. The per-subrule passes test each subrule on the shape the previous one left, and a copy is put back only where its own environment already holds there. When two subrules each need the copy the other deletes (`a -> 0 / p _ a` with `a -> 0 / a _ k` on `paak`), neither fires on `pk`. This pass puts back an ordered run of two or more copies per gap and keeps it when every copy's own environment holds with the whole run present. One round, no fixpoint.
use super::deletion_star::{env_holds_target, star_bound, StarBound, StarFacts};
use super::deletion_unapply::{deletion_copies, own_copy_at};
use super::star_set::{Ends, Pass, StarSets};
use crate::bridge::pattern_var_occurrences;
use crate::rewrite::agreement::{environment_bindings, Bindings};
use crate::rewrite::env::{compile_env_analysis, EnvFst};
use crate::rewrite::mut_shape::{MutNode, MutShape};
use crate::rewrite::prule_cache::SubruleCache;
use pg_grammar_model::chardef::CharDefTable;
use pg_grammar_model::model::{
    Grammar, Pattern, PatternNode, RewriteMode, RewriteRuleDef, RewriteSubruleDef, TableId,
};
use pg_shape::NodeKind;

/// One subrule of the joint pass: the subrule, its compiled analysis environments and its star bound.
pub(in crate::rewrite) struct JointMember<'a> {
    pub(in crate::rewrite) idx: usize,
    pub(in crate::rewrite) sr: &'a RewriteSubruleDef,
    pub(in crate::rewrite) left: &'a Option<EnvFst>,
    pub(in crate::rewrite) right: &'a Option<EnvFst>,
    pub(in crate::rewrite) bound: Option<StarBound>,
}

/// The ordered pairs of subrules (indices into `rule.subrules`) that can stand side by side in a joint run, empty when the rule does not qualify. Derived from the rule alone, so a cache computes it once per rule at load.
///
/// A rule qualifies when it is simultaneous, deletes a single variable-free segment, and has two subrules with different environments that delete it, where `(s, t)` can stand side by side: the first environment node of `s` to its right and of `t` to its left, past boundaries, each hold for a copy of the target (or the side is open), and at least one of those sides asks for a copy. A node that only unifies with the target, as an underspecified class does, is not a copy's neighbour: such a rule takes the per-subrule passes alone.
pub(in crate::rewrite) fn joint_pairs(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
) -> Vec<(usize, usize)> {
    if rule.mode != RewriteMode::Simultaneous
        || rule.lhs.nodes.len() != 1
        || pattern_var_occurrences(&rule.lhs)
            .iter()
            .any(|v| !v.is_empty())
    {
        return Vec::new();
    }
    let target = &rule.lhs.nodes[0];
    let seg = |n: &&PatternNode| match n {
        PatternNode::CharDef(cd) => {
            table.get(*cd).kind() == pg_grammar_model::chardef::CharDefKind::Segment
        }
        _ => true,
    };
    // `None`: the side is open; `Some(true)`: its nearest node holds for a copy; `Some(false)`: it does not.
    let side = |env: &Option<Pattern>, from_end: bool| -> Option<bool> {
        let p = env.as_ref().filter(|p| !p.nodes.is_empty())?;
        let node = if from_end {
            p.nodes.iter().rev().find(seg)
        } else {
            p.nodes.iter().find(seg)
        };
        Some(node.is_some_and(|n| env_holds_target(g, table, n, target)))
    };
    // Subrules with the same environments add nothing: the first of them stands for all.
    let members: Vec<usize> = rule
        .subrules
        .iter()
        .enumerate()
        .filter(|(i, sr)| {
            sr.rhs.nodes.is_empty()
                && !rule.subrules[..*i].iter().any(|o| {
                    o.rhs.nodes.is_empty()
                        && o.left_env == sr.left_env
                        && o.right_env == sr.right_env
                })
        })
        .map(|(i, _)| i)
        .collect();
    let mut pairs = Vec::new();
    for &s in &members {
        for &t in &members {
            if s == t {
                continue;
            }
            let right = side(&rule.subrules[s].right_env, false);
            let left = side(&rule.subrules[t].left_env, true);
            if right != Some(false) && left != Some(false) && (right.is_some() || left.is_some()) {
                pairs.push((s, t));
            }
        }
    }
    pairs
}

/// Every ordered run of two or more subrules in which each neighbouring pair is one of `pairs`.
fn runs(pairs: &[(usize, usize)]) -> Vec<Vec<usize>> {
    fn extend(pairs: &[(usize, usize)], cur: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        let last = *cur.last().expect("a run starts with one subrule");
        for &(s, t) in pairs {
            if s == last && !cur.contains(&t) {
                cur.push(t);
                out.push(cur.clone());
                extend(pairs, cur, out);
                cur.pop();
            }
        }
    }
    let mut out = Vec::new();
    for &(s, _) in pairs {
        if !out.iter().any(|r: &Vec<usize>| r[0] == s) {
            extend(pairs, &mut vec![s], &mut out);
        }
    }
    out
}

/// Put back, at each gap, every ordered run of copies whose subrules' environments all hold with the whole run present, as optional nodes. Returns whether any run went in.
pub(in crate::rewrite) fn ana_joint_deletion(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    pairs: &[(usize, usize)],
    members: &[JointMember<'_>],
    ms: &mut MutShape,
    sets: StarSets,
) -> bool {
    let optional: Vec<Vec<MutNode>> = members
        .iter()
        .map(|m| deletion_copies(g, table, rule, m.sr, m.bound))
        .collect();
    let pos = |i: usize| {
        members
            .iter()
            .position(|m| m.idx == i)
            .expect("a pair names a member")
    };
    let choices: Vec<Vec<usize>> = runs(pairs)
        .into_iter()
        .map(|r| r.into_iter().map(pos).collect())
        .collect();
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
            // With sets the gap's one star takes every run, so a run already there can still add to it.
            if !sets.on()
                && pick
                    .iter()
                    .all(|&m| own_copy_at(&ms.nodes, at, optional[m][0].restored_by, |_| true))
            {
                continue;
            }
            let mut run: Vec<MutNode> = pick
                .iter()
                .map(|&m| {
                    let mut n = optional[m][0].clone();
                    n.optional = false;
                    n.dirty = false;
                    n
                })
                .collect();
            // The run can stand between two parts of what the gap's star holds, so the star is put on both sides.
            let star = node_of
                .get(gi)
                .map(|&i| &ms.nodes[i])
                .filter(|n| sets.holds(n));
            let lead = usize::from(star.is_some());
            if let Some(star) = star {
                run.insert(0, star.clone());
            }
            let gi_run = gi + lead;
            ms.nodes.splice(at..at, run);
            let (segs, _) = ms.segs(false);
            let holds = pick.iter().enumerate().all(|(k, &m)| {
                environment_bindings(
                    g,
                    &segs,
                    Ends::whole(gi_run + k, gi_run + k + 1),
                    Pass::Analysis(sets),
                    members[m].left,
                    members[m].right,
                    Bindings::default(),
                )
                .is_some()
            });
            ms.nodes.drain(at..at + pick.len() + lead);
            if holds {
                found.push((gi, pick.clone()));
            }
        }
    }
    // Apply descending so earlier insertions don't shift later gaps.
    let mut changed = !sets.on() && !found.is_empty();
    for (gi, pick) in found.iter().rev() {
        let at = place(ms, *gi);
        let run: Vec<MutNode> = pick.iter().map(|&m| optional[m][0].clone()).collect();
        if sets.on() {
            changed |= sets.restore(g, ms, at, &run);
            continue;
        }
        ms.nodes.splice(at..at, run);
    }
    changed
}

/// The joint pass for a rule `analyze` compiles per call.
pub(in crate::rewrite) fn joint_uncached(
    g: &Grammar,
    table: &CharDefTable,
    table_id: TableId,
    rule: &RewriteRuleDef,
    facts: Option<&StarFacts>,
    prune: bool,
    ms: &mut MutShape,
) -> bool {
    let pairs = joint_pairs(g, table, rule);
    if pairs.is_empty() {
        return false;
    }
    let idx = pair_members(&pairs);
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
                idx: i,
                sr,
                left,
                right,
                bound: star_bound(facts, g, table, rule, sr, prune),
            }
        })
        .collect();
    ana_joint_deletion(g, table, rule, &pairs, &members, ms, StarSets::OFF)
}

/// The joint pass for a rule whose members and environments the cache holds.
#[allow(clippy::too_many_arguments)]
pub(in crate::rewrite) fn joint_cached(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    pairs: &[(usize, usize)],
    subrules: &[SubruleCache],
    prune: bool,
    ms: &mut MutShape,
    sets: StarSets,
) -> bool {
    if pairs.is_empty() {
        return false;
    }
    let members: Vec<JointMember<'_>> = pair_members(pairs)
        .into_iter()
        .map(|i| JointMember {
            idx: i,
            sr: &rule.subrules[i],
            left: &subrules[i].ana_left,
            right: &subrules[i].ana_right,
            bound: subrules[i].star.filter(|_| prune),
        })
        .collect();
    ana_joint_deletion(g, table, rule, pairs, &members, ms, sets)
}

/// The subrules (indices, ascending) that `pairs` names.
fn pair_members(pairs: &[(usize, usize)]) -> Vec<usize> {
    let mut idx: Vec<usize> = pairs.iter().flat_map(|&(s, t)| [s, t]).collect();
    idx.sort_unstable();
    idx.dedup();
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs_of(case: &'static str, cell: Option<&'static str>) -> Vec<Vec<(usize, usize)>> {
        let grammar = match cell {
            Some(suffix) => pg_conformance_fixtures::SuiteCell {
                case,
                suffix,
                letters: &[],
            }
            .load_grammar(),
            None => pg_conformance_fixtures::require_fixture("edge-cases", case).load_grammar(),
        };
        let table = &grammar.char_tables[0];
        grammar
            .prules
            .iter()
            .filter_map(|p| match p {
                pg_grammar_model::model::PhonRuleDef::Rewrite(r) => {
                    Some(joint_pairs(&grammar, table, r))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_underspecified_syncope_rule_does_not_qualify() {
        let all = pairs_of("syncope-redup-optional-vowel-lattice", None);
        assert!(!all.is_empty() && all.iter().all(Vec::is_empty), "{all:?}");
    }

    #[test]
    fn the_xsub_rule_qualifies_in_the_order_its_contexts_allow() {
        let all = pairs_of("convergent-deletion-optional-reduplication", Some("xsub"));
        assert!(all.iter().any(|p| p == &[(0, 1)]), "{all:?}");
    }
}
