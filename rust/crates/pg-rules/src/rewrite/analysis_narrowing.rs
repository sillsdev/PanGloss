use super::agreement::{
    apply_variable_bindings, bind_or_check, environment_bindings, pattern_defaults_ok,
    resolve_bindings, rewrite_variable_bits, Bindings,
};
use super::deletion_star::StarBound;
use super::env::{
    all_spans, grouped_target_positions, left_env_match_for_binding, right_env_match_for_binding,
    width_matches, EnvFst,
};
use super::mut_shape::{
    count_class_identity, full_mask, new_seg_node, new_seg_node_dirty, node_full_lanes, node_pins,
    segment_class_members, with_class_identity, MutNode, MutShape,
};
use super::star_set::{Ends, Pass, StarSets};
use super::to_fst_lanes;
use crate::bridge::{pattern_var_occurrences, StrRepMatcher, VarOccur};
use pg_fst::{Direction, Fst, Segment, Transduce};
use pg_grammar_model::chardef::{CharDefId, CharDefTable};
use pg_grammar_model::featsys::FlatIndex;
use pg_grammar_model::model::{
    Grammar, PatternNode, RewriteMode, RewriteRuleDef, RewriteSubruleDef,
};
use pg_shape::{CdSet, NodeKind, NO_CHAR_DEF};
use rustc_hash::FxHashSet as HashSet;

/// The `ana_feature` target FST's per-node lanes (FST-facing `LHS ⊕ RHS` priority-union), factored out so cache construction compiles this target once rather than per call.
pub(super) fn ana_feature_target_lanes(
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
pub(super) fn ana_feature(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    ms: &mut MutShape,
    target: &Fst,
    names: &[String],
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
    sets: StarSets,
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
    // `read_position` also names the segment of a star read again, whose capture has no width.
    let recover_pos = |name: &str, regs: &[pg_fst::Register]| -> Option<usize> {
        super::env::read_position(target, name, regs, rtl).and_then(|p| usize::try_from(p).ok())
    };

    let mut applied = false;
    // A site rejected once stays rejected: one directional scan decides each site exactly once.
    let mut rejected: HashSet<usize> = HashSet::default();
    // With sets, candidates that start alike can differ in which star they read, so each is decided on its own.
    let mut rejected_rows: HashSet<Vec<usize>> = HashSet::default();
    // Sites that overlap through a shared node all hold in the surface shape this call started from, so a Simultaneous rule's earlier unapplication must not hide them.
    let surface_sites: HashSet<Vec<usize>> =
        if rule.mode == RewriteMode::Simultaneous && rule.lhs.nodes.len() > 1 {
            let (segs, node_of) = ms.segs(false);
            Transduce::new(target, &segs)
                .all_matches()
                .iter()
                .filter_map(|r| {
                    names
                        .iter()
                        .map(|name| recover_pos(name, &r.registers))
                        .collect::<Option<Vec<usize>>>()
                })
                .map(|starts| starts.iter().map(|&pos| node_of[pos]).collect::<Vec<_>>())
                .filter(|nodes| {
                    nodes
                        .iter()
                        .all(|&n| ms.nodes[n].from_input || !ms.nodes[n].dirty)
                })
                .collect()
        } else {
            HashSet::default()
        };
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
            if rejected.contains(&s) || rejected_rows.contains(&row_starts) {
                continue;
            }
            let mut reject = |s: usize| {
                if sets.on() {
                    rejected_rows.insert(row_starts.clone());
                } else {
                    rejected.insert(s);
                }
            };
            let target_nodes: Vec<usize> = row_starts.iter().map(|&pos| node_of[pos]).collect();
            let e = row_starts[row_starts.len() - 1] + 1;
            // A star stands for many segments, so a changed one is taken again as long as that adds something.
            if target_nodes
                .iter()
                .any(|&n| ms.nodes[n].dirty && !sets.holds(&ms.nodes[n]))
                && !surface_sites.contains(&target_nodes)
            {
                continue;
            }
            let ends = sets.around(&segs, s, e);
            let Some(left_match) = left_env_match_for_binding(left, &segs, ends.left) else {
                reject(s);
                continue;
            };
            let Some(right_match) = right_env_match_for_binding(right, &segs, ends.right) else {
                reject(s);
                continue;
            };
            // Alpha-variable agreement (C# threads `match.VariableBindings` through the analysis matcher and env matchers exactly as synthesis does); reject violating candidates.
            if resolve_bindings(
                g,
                ms,
                &node_of,
                &target_nodes,
                &segs,
                ends,
                &target_vars,
                left,
                &left_match,
                right,
                &right_match,
                Pass::Analysis(sets),
                false,
            )
            .is_none()
            {
                reject(s);
                continue;
            }
            // UseDefaults confirm, same as synthesis's analogous call, but against the analysis target's combined `LHS ⊕ RHS` lanes; see `pattern_defaults_ok`.
            if !pattern_defaults_ok(g, ms, &target_nodes, &target_lanes) {
                reject(s);
                continue;
            }
            if target_nodes.iter().enumerate().any(|(k, &node)| {
                output_classes[k].is_some_and(|m| !ms.nodes[node].admits_any_strrep(m))
            }) {
                reject(s);
                continue;
            }
            // A site sharing an unapplied node is re-taken only when it adds a lane bit or spelling; both only grow, so the scan ends.
            let reuse = target_nodes.iter().any(|&n| ms.nodes[n].dirty);
            // IsUnapplicationNonvacuous (C# `FeatureAnalysisRewriteRuleSpec.cs`): nonvacuous iff some changed feature's current value does not already superset the bits being OR'd in — i.e. the OR would actually add bits, not merely "isn't already fully unconstrained".
            let nonvacuous = target_nodes.iter().enumerate().any(|(k, &node)| {
                changed[k]
                    .iter()
                    .any(|&(f, neg)| ms.nodes[node].lanes[f] & neg != neg)
                    || (!reuse
                        && rhs_vars[k].iter().any(|occ| {
                            let mask = full_mask(g, occ.feature);
                            ms.nodes[node].lanes[occ.feature] & mask != mask
                        }))
                    || input_spellings[k].is_some_and(|spellings| {
                        spellings
                            .iter()
                            .any(|cd| !ms.nodes[node].contains_strrep(cd.0))
                    })
            });
            if !nonvacuous {
                reject(s);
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
                    ms.pass_changed |= previous != ms.nodes[node].lanes[f];
                }
                ms.mark(node);
                if let Some(spellings) = input_spellings[k] {
                    for cd in spellings {
                        ms.pass_changed |= !ms.nodes[node].contains_strrep(cd.0);
                        ms.nodes[node].add_strrep(g, table, cd.0);
                    }
                } else if ms.strrep.is_none() {
                    ms.pass_changed |= ms.nodes[node].char_def != pg_shape::NO_CHAR_DEF;
                    ms.nodes[node].char_def = pg_shape::NO_CHAR_DEF;
                    if !ms.nodes[node].pinned {
                        ms.pass_changed |= ms.nodes[node].cd_set != CdSet::Unrestricted;
                        ms.nodes[node].cd_set = CdSet::Unrestricted;
                    }
                }
            }
            rejected_rows.clear(); // what changed can be the context a segment in a star needs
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

/// The empty-RHS branch of C#'s narrowing analysis: match a single site node, then re-insert the LHS segments as **optional** after it; sites are collected against the un-mutated shape and applied descending. With `prune` (Machine's `RemoveRedundantDeletionUnapplications`) a one-subrule rule with a one-node LHS skips the sites [`redundant_deletion_gap`] finds redundant.
#[allow(clippy::too_many_arguments)]
pub(super) fn ana_narrow_deletion(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    ms: &mut MutShape,
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
    bound: Option<StarBound>,
    tail: Option<&super::deletion_tail::DeletionTail>,
    sets: StarSets,
) -> bool {
    debug_assert!(
        sr.rhs.nodes.is_empty(),
        "ana_narrow_deletion is the IsTargetEmpty branch only"
    );
    let group = bound.is_some_and(|b| b.group);
    let star = bound.is_some();
    let lhs_nodes = deletion_copies(g, table, rule, sr, bound);
    // A run-capable group deletion puts back one star over the group's segments.
    let lhs_nodes = if group {
        vec![super::deletion_star::group_star_node(table, &lhs_nodes)]
    } else {
        lhs_nodes
    };

    // Sites: gaps after each segment node where the (deleted) LHS could sit and both environments hold; insertion goes after the site node.
    let lhs_vars = pattern_var_occurrences(&rule.lhs);
    let (mut segs, node_of) = ms.segs(false);
    let mut sites: Vec<(usize, Bindings)> = Vec::new(); // shape node index after which to insert
    let join = sets.on() && lhs_nodes.iter().all(|n| n.kind == NodeKind::Segment);
    // A set takes every restored segment of a gap, so there is no redundant gap to prune.
    let prune = star && !group && !sets.on();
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
        if !(prune && redundant_deletion_gap(g, &mut segs, 0, false, left, right)) {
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
        // A place holds one star; a morphological rule matching it repeats it where it needs to (`star_segs`).
        if bound.is_some() && lhs_vars.iter().all(Vec::is_empty) {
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

/// Whether `nodes` already holds `leftovers` (or wider copies restored by `by`) in the single surface gap's restored run at `at`.
fn leftovers_present(
    g: &Grammar,
    nodes: &[MutNode],
    at: usize,
    by: usize,
    leftovers: &[MutNode],
) -> bool {
    let mine: Vec<&MutNode> = nodes[at..]
        .iter()
        .take_while(|n| {
            n.deleted || (n.kind == NodeKind::Segment && n.optional && n.restored_by != 0)
        })
        .filter(|n| !n.deleted && n.restored_by == by)
        .collect();
    !leftovers.is_empty()
        && mine.windows(leftovers.len()).any(|w| {
            w.iter()
                .zip(leftovers)
                .all(|(a, b)| narrow_node_covers(g, a, b))
        })
}

/// Whether `existing`'s spelling set holds every spelling `leftover` can match.
fn spelling_covers(existing: &MutNode, leftover: &MutNode) -> bool {
    match (existing.char_def, &existing.cd_set) {
        (NO_CHAR_DEF, CdSet::Unrestricted) => true,
        (NO_CHAR_DEF, CdSet::Members(eb)) => match (leftover.char_def, &leftover.cd_set) {
            (NO_CHAR_DEF, CdSet::Unrestricted) => false,
            (NO_CHAR_DEF, CdSet::Members(lb)) => lb.is_subset(eb),
            (cd, _) => eb.contains(cd),
        },
        (ec, _) => match (leftover.char_def, &leftover.cd_set) {
            (NO_CHAR_DEF, CdSet::Unrestricted) => false,
            (NO_CHAR_DEF, CdSet::Members(lb)) => lb.count() == 1 && lb.contains(ec),
            (lc, _) => ec == lc,
        },
    }
}

/// Whether `existing` already covers every value `leftover` accepts, so widening by another subrule does not trigger a repeat splice.
fn narrow_node_covers(g: &Grammar, existing: &MutNode, leftover: &MutNode) -> bool {
    existing.kind == leftover.kind
        && existing.optional == leftover.optional
        && existing.iterative == leftover.iterative
        && existing.pinned == leftover.pinned
        && existing.lanes.len() == leftover.lanes.len()
        && existing
            .lanes
            .iter()
            .zip(&leftover.lanes)
            .all(|(&e, &l)| e & l == l)
        && spelling_covers(existing, leftover)
        && (0..g.phon_features.len()).all(|f| {
            let mask = full_mask(g, f);
            let l = leftover.lanes[f];
            if l == mask {
                existing.is_explicit_full(f) == leftover.is_explicit_full(f)
            } else if existing.lanes[f] == mask && !existing.is_explicit_full(f) {
                g.phon_features
                    .default_bits(FlatIndex(f as u32))
                    .is_none_or(|d| d & l == l)
            } else {
                true
            }
        })
        && existing
            .unresolved_variables
            .iter()
            .all(|f| leftover.unresolved_variables.contains(f))
}

/// The non-empty-RHS branch zips LHS segments into captured RHS nodes, inserts LHS leftovers as Optional, and marks surplus RHS nodes Optional. Matches apply descending because index-based nodes do not survive insertion. Returns `true` only when `ms` actually changes.
#[allow(clippy::too_many_arguments)]
pub(super) fn ana_narrow_general(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    ms: &mut MutShape,
    target: &Fst,
    names: &[String],
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
    sets: StarSets,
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
        let ends = sets.around(&segs, s, e);
        let Some(left_match) = left_env_match_for_binding(left, &segs, ends.left) else {
            return;
        };
        let Some(right_match) = right_env_match_for_binding(right, &segs, ends.right) else {
            return;
        };
        let Some(bindings) = resolve_bindings(
            g,
            ms,
            &node_of,
            &target_nodes,
            &segs,
            ends,
            &rhs_vars,
            left,
            &left_match,
            right,
            &right_match,
            Pass::Analysis(sets),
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

    let sr_id = std::ptr::from_ref(sr) as usize;
    // Check leftover duplicates only on repeat calls so single-pass matches preserve C#'s exact shape.
    let prior_sr = ms.nodes.iter().any(|n| n.restored_by == sr_id);
    let mut applied = false;
    // Apply descending (by match start) so earlier splices don't shift not-yet-applied matches' node indices.
    for (_, _, target_nodes, bindings) in matches.into_iter().rev() {
        // Nodes restored inside this rule application are already pre-rule material, not subrule outputs to un-apply again.
        if target_nodes.iter().any(|&n| ms.nodes[n].restored_by != 0) {
            continue;
        }
        // Resolve RHS alpha-variable bindings onto the reconstructed LHS before unioning or inserting it.
        let mut resolved_lhs = lhs_template.clone();
        for (node, vars) in resolved_lhs.iter_mut().zip(&lhs_vars) {
            node.unresolved_variables = vars.iter().map(|occ| occ.feature as u32).collect();
            apply_variable_bindings(g, node, vars, &bindings, Pass::Analysis(sets));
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
                    applied |=
                        union_narrowing_node(g, table, &mut ms.nodes[target_node], &lhs_node);
                    continue;
                }
            }
            zipper = false;
            leftovers.push(lhs_node);
        }
        for target_node in target_segments {
            if !ms.nodes[target_node].optional {
                ms.nodes[target_node].optional = true;
                applied = true;
            }
        }
        let last = *target_nodes.last().unwrap();
        let insert_at = last + 1;
        if !leftovers.is_empty() {
            // What a star's segment came from goes back into the star; keep non-segment leftovers (e.g. boundaries) spliced.
            if sets.holds(&ms.nodes[last]) && leftovers.iter().all(|n| n.kind == NodeKind::Segment)
            {
                applied |= sets.restore(g, ms, insert_at, &leftovers);
            } else if !(prior_sr
                && leftovers_present(g, &ms.nodes, insert_at, sr_id, &leftovers))
            {
                for node in &mut leftovers {
                    node.restored_by = sr_id;
                }
                ms.nodes.splice(insert_at..insert_at, leftovers);
                applied = true;
            }
        }
    }
    applied
}

/// Unions a resolved LHS Segment into a captured RHS Segment: lane-wise OR, and StrRep union unless either side is unrestricted, as `FeatureStruct.Union` drops a missing key. Returns `true` only when `target` changes.
fn union_narrowing_node(
    g: &Grammar,
    table: &CharDefTable,
    target: &mut MutNode,
    lhs: &MutNode,
) -> bool {
    debug_assert_eq!(target.kind, NodeKind::Segment);
    debug_assert_eq!(lhs.kind, NodeKind::Segment);
    debug_assert_eq!(
        target.lanes.len(),
        lhs.lanes.len(),
        "narrowing union nodes must use the same feature-lane width"
    );
    let mut changed = false;
    let target_has_strrep =
        target.char_def != pg_shape::NO_CHAR_DEF || matches!(&target.cd_set, CdSet::Members(_));
    let lhs_has_strrep = lhs.char_def != pg_shape::NO_CHAR_DEF;

    for f in 0..target.lanes.len() {
        let mask = full_mask(g, f);
        let before = target.lanes[f];
        let lhs_present = lhs.lanes[f] != mask || lhs.is_explicit_full(f);
        let target_present = before != mask || target.is_explicit_full(f);
        target.lanes[f] |= lhs.lanes[f];
        changed |= target.lanes[f] != before;
        if f < g.phon_features.len() && target.lanes[f] == mask {
            if !lhs_present || !target_present {
                let len_before = target.generated_full.len();
                target
                    .generated_full
                    .retain(|&feature| feature as usize != f);
                changed |= target.generated_full.len() != len_before;
            } else if (before != mask || lhs.generated_full.contains(&(f as u32)))
                && !target.generated_full.contains(&(f as u32))
            {
                target.generated_full.push(f as u32);
                changed = true;
            }
        }
    }

    if target_has_strrep && lhs_has_strrep {
        let membership = pg_grammar_model::membership::width(&g.phon_features) - 1;
        let lane_before = target.lanes[membership];
        let strrep_changed = if target.char_def != pg_shape::NO_CHAR_DEF {
            true
        } else if let CdSet::Members(bits) = &target.cd_set {
            !bits.contains(lhs.char_def)
        } else {
            false
        };
        target.add_strrep(g, table, lhs.char_def);
        changed |= strrep_changed || target.lanes[membership] != lane_before;
    } else {
        let prev_char_def = target.char_def;
        let prev_unrestricted = matches!(&target.cd_set, CdSet::Unrestricted);
        target.char_def = pg_shape::NO_CHAR_DEF;
        if !target.pinned {
            target.cd_set = CdSet::Unrestricted;
        }
        changed |= prev_char_def != pg_shape::NO_CHAR_DEF || (!target.pinned && !prev_unrestricted);
    }
    changed
}

// Epenthesis (LHS empty).

/// The `ana_epenthesis` target FST's per-node lanes (RHS segment sequence, FST-facing), factored out for [`RuleCache`](crate::cache::RuleCache) to compile once; empty means a degenerate no-op subrule with no target at all.
pub(super) fn ana_epenthesis_target_lanes(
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
    sets: StarSets,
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
                Pass::Analysis(sets),
                bits == full_mask(g, occ.feature)
                    && !ms.nodes[node]
                        .generated_full
                        .contains(&(occ.feature as u32)),
            ) {
                return false;
            }
        }
    }
    let ends = sets.around(segs, s, e);
    let pass = Pass::Analysis(sets);
    environment_bindings(g, segs, ends, pass, left, right, bindings).is_some()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn ana_epenthesis(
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
    sets: StarSets,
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
                sets,
            ) {
                continue;
            }
            // WHY: Require at least one target node that is not already optional.
            if target_nodes.iter().all(|&n| ms.nodes[n].optional) {
                continue;
            }
            for &n in &target_nodes {
                ms.unapply_inserted(n);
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
                    sets,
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
                ms.unapply_inserted(n);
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
