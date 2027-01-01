//! Undoes one pure-deletion subrule: where the deleted segments can have stood, and which are put back there.
use super::deletion_star::{group_star_node, table_has_underspecified_segment, StarBound};
use super::deletion_tail::DeletionTail;
use super::star_set::{Ends, Pass, StarSets};
use crate::bridge::pattern_var_occurrences;
use crate::rewrite::agreement::{apply_variable_bindings, environment_bindings, Bindings};
use crate::rewrite::env::EnvFst;
use crate::rewrite::mut_shape::{
    count_class_identity, new_seg_node, with_class_identity, MutNode, MutShape,
};
use pg_fst::Segment;
use pg_grammar_model::chardef::CharDefTable;
use pg_grammar_model::model::{Grammar, RewriteRuleDef, RewriteSubruleDef};
use pg_shape::{CdSet, NodeKind};

/// The pruning that asks this runs only without star sets.
const PLAIN: Pass = Pass::Analysis(StarSets::OFF);

/// C# `RewriteRuleSpec.RedundantMatch` for the re-insertion at `gap`: the match holds only by skipping an optional neighbour, so the gap beyond it builds the same candidate; C# takes the left neighbour as the raw previous node; PanGloss cannot test a boundary there, so one before the gap skips the left test and prunes less.
pub(super) fn redundant_deletion_gap(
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
                Ends::whole(node + 1, node + 1),
                PLAIN,
                left,
                &None,
                Bindings::default(),
            )
        } else {
            environment_bindings(
                g,
                segs,
                Ends::whole(node, node),
                PLAIN,
                &None,
                right,
                Bindings::default(),
            )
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
    let left_binds = environment_bindings(
        g,
        segs,
        Ends::whole(gap, gap),
        PLAIN,
        left,
        &None,
        Bindings::default(),
    )
    .is_none_or(|b| !b.is_empty());
    !left_binds && fails_mandatory(segs, gap, false) && !fails_mandatory(segs, gap, true)
}

/// The optional copies deletion subrule `sr` puts back at a gap: one per LHS node, a star when the deletion can run, pinned to the spellings the target can enter its stratum with.
pub(super) fn deletion_copies(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    bound: Option<StarBound>,
) -> Vec<MutNode> {
    let star = bound.is_some();
    let run = bound.is_some_and(|b| b.run);
    let pin = bound
        .filter(|b| !b.group)
        .and_then(|b| b.ids)
        .map(|m| pg_shape::CdBits::from_ids((0..64u32).filter(|i| m >> i & 1 != 0)));
    rule.lhs
        .nodes
        .iter()
        .map(|n| with_class_identity(g, table, n, new_seg_node(g, table, n, true))) // re-inserted deleted segment is OPTIONAL
        .map(|mut n| {
            n.iterative = star && run; // a one-segment deletion re-inserts any number of copies
            n.restored_by = std::ptr::from_ref(sr) as usize;
            // The copy stands for a segment that entered the stratum with one of these spellings.
            if let Some(ids) = &pin {
                n.char_def = pg_shape::NO_CHAR_DEF;
                n.cd_set = CdSet::Members(ids.clone());
                n.pinned = true;
            }
            n
        })
        .collect()
}

/// The empty-RHS branch of C#'s narrowing analysis: match a single site node, then re-insert the LHS segments as **optional** after it; sites are collected against the un-mutated shape and applied descending. With `prune_flag` (Machine's `RemoveRedundantDeletionUnapplications`) a one-segment rule skips the sites `redundant_deletion_gap` finds redundant, and a multi-segment rule does the same when it is not a group star, the table has no underspecified segment, and the rule is either provably single-copy (`multi_once`) or a single variable-free pure-deletion subrule.
#[allow(clippy::too_many_arguments)]
pub(in crate::rewrite) fn unapply_deletion(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    ms: &mut MutShape,
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
    bound: Option<StarBound>,
    tail: Option<&DeletionTail>,
    sets: StarSets,
    prune_flag: bool,
) -> bool {
    debug_assert!(
        sr.rhs.nodes.is_empty(),
        "unapply_deletion is the IsTargetEmpty branch only"
    );
    let tail = tail.filter(|_| bound.is_some_and(|b| !b.group));
    let group_star = bound.is_some_and(|b| b.group && b.run);
    let multi_once = bound.is_some_and(|b| b.group && !b.run);
    let star = bound.is_some();
    let single_seg = rule.lhs.nodes.len() == 1;
    let lhs_nodes = deletion_copies(g, table, rule, sr, bound);
    // A run-capable group deletion puts back one star over the group's segments.
    let lhs_nodes = if group_star {
        vec![group_star_node(table, &lhs_nodes)]
    } else {
        lhs_nodes
    };

    // Sites: gaps after each segment node where the (deleted) LHS could sit and both environments hold; insertion goes after the site node.
    let lhs_vars = pattern_var_occurrences(&rule.lhs);
    let lhs_vars_empty = lhs_vars.iter().all(Vec::is_empty);
    let (mut segs, node_of) = ms.segs(false);
    let mut sites: Vec<(usize, Bindings)> = Vec::new(); // shape node index after which to insert
    let join = sets.on() && lhs_nodes.iter().all(|n| n.kind == NodeKind::Segment);
    let all_deleting = rule.subrules.iter().all(|s| s.rhs.nodes.is_empty());
    // A set takes every restored segment of a gap, so there is no redundant gap to prune.
    let prune = !sets.on()
        && !group_star
        && if single_seg {
            star
        } else {
            prune_flag
                && !table_has_underspecified_segment(g, table)
                && (multi_once || (rule.subrules.len() == 1 && all_deleting && lhs_vars_empty))
        };
    // Whether a live boundary node lies strictly between shape nodes `a` and `b`.
    let boundary_between = |a: usize, b: usize| {
        ms.nodes[a + 1..b]
            .iter()
            .any(|n| !n.deleted && n.kind == NodeKind::Boundary)
    };

    // The word-initial gap is a real site: C#'s substitute pattern matches the left anchor (node 0, here) and inserts right after it; without this a word-initial deletion can't be re-inserted.
    if let Some(bindings) = environment_bindings(
        g,
        &segs,
        Ends::whole(0, 0),
        Pass::Analysis(sets),
        left,
        right,
        Bindings::default(),
    ) {
        if !(prune
            && (single_seg || bindings.is_empty())
            && redundant_deletion_gap(g, &mut segs, 0, false, left, right))
        {
            sites.push((0, bindings));
        }
    }
    for (site, &node) in node_of.iter().enumerate() {
        if !pg_fst::work::consume() {
            return false;
        }
        let left_end = site + 1; // context up to and including the site node
        if let Some(bindings) = environment_bindings(
            g,
            &segs,
            sets.after(&segs, site),
            Pass::Analysis(sets),
            left,
            right,
            Bindings::default(),
        ) {
            if prune && (single_seg || bindings.is_empty()) {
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
    let fits = tail.map(|t| t.fits(table, &ms.nodes));
    for (site_node, bindings) in sites.iter().rev() {
        let mut inserted = lhs_nodes.clone();
        // Inside a star, what the star holds can follow the restored segment too.
        let inside = sets.holds(&ms.nodes[*site_node]);
        if let Some(ids) = fits.as_ref().map(|f| &f[site_node + usize::from(!inside)]) {
            if ids.count() == 0 {
                continue;
            }
            inserted[0].char_def = pg_shape::NO_CHAR_DEF;
            inserted[0].cd_set = CdSet::Members(ids.clone());
            inserted[0].pinned = !g.phon_features.is_empty();
        }
        for (node, vars) in inserted.iter_mut().zip(&lhs_vars) {
            node.unresolved_variables = vars.iter().map(|occ| occ.feature as u32).collect();
            apply_variable_bindings(g, node, vars, bindings, Pass::Analysis(sets));
        }
        // Machine 1ddef2bd `RewriteRuleSpec.MatchSubrule` runs this analysis right to left and inserts after the matched node's raw `Prev`, so the node lands just before the next segment or anchor, past any boundary (v12-072).
        let at = (site_node + 1..ms.nodes.len())
            .find(|&j| ms.nodes[j].kind != NodeKind::Boundary)
            .unwrap_or(ms.nodes.len());
        if join {
            changed |= sets.restore(g, ms, at, &inserted);
            continue;
        }
        // A place holds one star (or one plain optional group for `multi_once`, which never truncates to one node); a morphological rule matching a star repeats it where it needs to (`star_segs`).
        if !multi_once {
            if bound.is_some() && lhs_vars_empty {
                if star_run(&ms.nodes, at, &inserted[0]) > 0 {
                    continue;
                }
                inserted.truncate(1);
            } else if bound.is_some()
                && inserted.len() == 1
                && restored_next_to(&ms.nodes, at, &inserted[0])
            {
                continue;
            }
        }
        ms.nodes.splice(at..at, inserted);
        changed = true;
    }
    changed
}

/// How many stars equal to `star` sit side by side across the insertion point `at`.
fn star_run(nodes: &[MutNode], at: usize, star: &MutNode) -> usize {
    if !star.iterative {
        // A deletion that cannot run deletes at most one copy per subrule at a place, so a plain copy counts only against one this subrule restored there.
        let mut s = star.clone();
        s.iterative = true;
        let like = |n: &MutNode| {
            let mut m = n.clone();
            m.iterative = true;
            !n.iterative && same_star(&m, &s)
        };
        return usize::from(own_copy_at(nodes, at, star.restored_by, like));
    }
    if own_copy_at(nodes, at, star.restored_by, |n| n.iterative) {
        return 1;
    }
    let before = nodes[..at]
        .iter()
        .rev()
        .take_while(|n| same_star(n, star))
        .count();
    let after = nodes[at..]
        .iter()
        .take_while(|n| same_star(n, star))
        .count();
    before + after
}

/// Whether this subrule already restored a copy like `copy` at the place `at` names, whatever its variable bindings; one copy per subrule (a star when the deletion can run) is all a place needs, so a deletion that feeds itself stops once every place holds one.
fn restored_next_to(nodes: &[MutNode], at: usize, copy: &MutNode) -> bool {
    let like = |n: &MutNode| {
        n.iterative == copy.iterative && n.char_def == copy.char_def && n.cd_set == copy.cd_set
    };
    own_copy_at(nodes, at, copy.restored_by, like)
}

/// Whether the copies this rule application restored around `at` (one place of its input) hold one that subrule `by` restored and `like` accepts.
pub(super) fn own_copy_at(
    nodes: &[MutNode],
    at: usize,
    by: usize,
    like: impl Fn(&MutNode) -> bool,
) -> bool {
    let restored = |n: &&MutNode| {
        n.deleted || (n.kind == NodeKind::Segment && n.optional && n.restored_by != 0)
    };
    let mine = |n: &MutNode| !n.deleted && n.restored_by == by && like(n);
    nodes[..at].iter().rev().take_while(restored).any(mine)
        || nodes[at..].iter().take_while(restored).any(mine)
}

/// Whether `a` is the same Kleene star as `b`: both optional and iterative segments with the same spelling and features.
pub(super) fn same_star(a: &MutNode, b: &MutNode) -> bool {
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
