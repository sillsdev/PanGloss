use super::analysis_narrowing::{
    ana_epenthesis, ana_epenthesis_target_lanes, ana_feature, ana_feature_target_lanes,
    ana_narrow_deletion, ana_narrow_general,
};
use super::deletion_star::{star_bound, StarFacts};
use super::env::{compile_env_analysis, compile_lane_fst, compile_lane_fst_grouped};
use super::gating::{classify, del_reapps, reapply_deletion, Kind};
use super::joint_deletion::{joint_cached, joint_uncached};
use super::mut_shape::MutShape;
use super::{dir_of, reverse};
use crate::stats::PRuleStatsCtx;
use crate::trace::{TraceHandle, TraceSink};
use crate::word::Word;
use pg_grammar_model::model::{Grammar, PRuleId, RewriteRuleDef, StratumId, TableId};
use pg_shape::Shape;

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
    let star_facts = StarFacts::of(g);

    // A subrule's restored copy can be the context another subrule of the rule needs, so a rule that feeds itself runs its subrules again until a round adds nothing.
    let repeat = rule.subrules.len() > 1
        && rule.subrules.iter().any(|sr| {
            star_bound(star_facts.as_ref(), g, table, rule, sr, prune)
                .is_some_and(|b| b.feeds_itself)
        });
    loop {
        let mut again = false;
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
                        while ana_feature(
                            g, table, rule, sr, &mut ms, &target, &names, &left, &right,
                        ) {
                            any = true;
                        }
                        any
                    } else {
                        ana_feature(g, table, rule, sr, &mut ms, &target, &names, &left, &right)
                    }
                }
                Kind::Narrow => {
                    let bound = star_bound(star_facts.as_ref(), g, table, rule, sr, prune);
                    reapply_deletion(
                        del_reapps(g, bound),
                        bound.is_some_and(|b| b.feeds_itself),
                        || {
                            let left = compile_env_analysis(g, table_id, sr.left_env.as_ref());
                            let right = compile_env_analysis(g, table_id, sr.right_env.as_ref());
                            if sr.rhs.nodes.is_empty() {
                                ana_narrow_deletion(
                                    g, table, rule, sr, &mut ms, &left, &right, bound, None,
                                )
                            } else {
                                let lanes = ana_epenthesis_target_lanes(g, table, sr);
                                let (target, names) =
                                    compile_lane_fst_grouped(&lanes, reverse(dir_of(rule)), false);
                                ana_narrow_general(
                                    g, table, rule, sr, &mut ms, &target, &names, &left, &right,
                                )
                            }
                        },
                    )
                }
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
            again |= did && repeat && matches!(classify(rule, sr), Kind::Narrow);
        }
        if !again {
            break;
        }
    }

    applied |= joint_uncached(
        g,
        table,
        table_id,
        rule,
        star_facts.as_ref(),
        prune,
        &mut ms,
    );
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
#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_cached(
    g: &Grammar,
    pid: pg_grammar_model::model::PRuleId,
    rule: &RewriteRuleDef,
    input: &Shape,
    cache: &crate::cache::RuleCache,
    stats: Option<PRuleStatsCtx>,
    prune: bool,
    tails: bool,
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

    // A subrule's restored copy can be the context another subrule of the rule needs, so a rule that feeds itself runs its subrules again until a round adds nothing.
    let repeat = rule.subrules.len() > 1
        && prune
        && pc
            .subrules
            .iter()
            .any(|sc| sc.star.is_some_and(|b| b.feeds_itself));
    loop {
        let mut again = false;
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
                Kind::Narrow => {
                    let bound = sc.star.filter(|_| prune);
                    reapply_deletion(
                        del_reapps(g, bound),
                        bound.is_some_and(|b| b.feeds_itself),
                        || {
                            if sr.rhs.nodes.is_empty() {
                                ana_narrow_deletion(
                                    g,
                                    table,
                                    rule,
                                    sr,
                                    &mut ms,
                                    &sc.ana_left,
                                    &sc.ana_right,
                                    bound,
                                    sc.tail.as_deref().filter(|_| tails && bound.is_some()),
                                )
                            } else {
                                let names = sc.ana_target_names.as_deref().expect(
                                    "Narrow-general subrule always has compiled group names",
                                );
                                ana_narrow_general(
                                    g,
                                    table,
                                    rule,
                                    sr,
                                    &mut ms,
                                    sc.ana_target.as_ref().expect(
                                        "Narrow-general subrule always has a compiled ana target",
                                    ),
                                    names,
                                    &sc.ana_left,
                                    &sc.ana_right,
                                )
                            }
                        },
                    )
                }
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
            again |= did && repeat && matches!(classify(rule, sr), Kind::Narrow);
        }
        if !again {
            break;
        }
    }

    applied |= joint_cached(g, table, rule, &pc.joint, &pc.subrules, prune, &mut ms);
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
    let star_facts = StarFacts::of(g);

    // A subrule's restored copy can be the context another subrule of the rule needs, so a rule that feeds itself runs its subrules again until a round adds nothing.
    let repeat = rule.subrules.len() > 1
        && rule.subrules.iter().any(|sr| {
            star_bound(star_facts.as_ref(), g, table, rule, sr, prune)
                .is_some_and(|b| b.feeds_itself)
        });
    loop {
        let mut again = false;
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
                        while ana_feature(
                            g, table, rule, sr, &mut ms, &target, &names, &left, &right,
                        ) {
                            any = true;
                        }
                        any
                    } else {
                        ana_feature(g, table, rule, sr, &mut ms, &target, &names, &left, &right)
                    }
                }
                Kind::Narrow => {
                    let bound = star_bound(star_facts.as_ref(), g, table, rule, sr, prune);
                    reapply_deletion(
                        del_reapps(g, bound),
                        bound.is_some_and(|b| b.feeds_itself),
                        || {
                            let left = compile_env_analysis(g, table_id, sr.left_env.as_ref());
                            let right = compile_env_analysis(g, table_id, sr.right_env.as_ref());
                            if sr.rhs.nodes.is_empty() {
                                ana_narrow_deletion(
                                    g, table, rule, sr, &mut ms, &left, &right, bound, None,
                                )
                            } else {
                                let lanes = ana_epenthesis_target_lanes(g, table, sr);
                                let (target, names) =
                                    compile_lane_fst_grouped(&lanes, reverse(dir_of(rule)), false);
                                ana_narrow_general(
                                    g, table, rule, sr, &mut ms, &target, &names, &left, &right,
                                )
                            }
                        },
                    )
                }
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
            again |= did && repeat && matches!(classify(rule, sr), Kind::Narrow);
            let snap = Word::new(ms.to_shape(), StratumId(0));
            if did {
                trace.phonological_rule_unapplied(parent, pid, i as i32, &snap);
            } else {
                trace.phonological_rule_not_unapplied(parent, pid, i as i32, &snap);
            }
        }
        if !again {
            break;
        }
    }

    applied |= joint_uncached(
        g,
        table,
        table_id,
        rule,
        star_facts.as_ref(),
        prune,
        &mut ms,
    );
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
    tails: bool,
) -> Vec<Shape> {
    if !trace.is_tracing() {
        return analyze_cached(g, pid, rule, input, cache, stats, prune, tails);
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

    // A subrule's restored copy can be the context another subrule of the rule needs, so a rule that feeds itself runs its subrules again until a round adds nothing.
    let repeat = rule.subrules.len() > 1
        && prune
        && pc
            .subrules
            .iter()
            .any(|sc| sc.star.is_some_and(|b| b.feeds_itself));
    loop {
        let mut again = false;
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
                Kind::Narrow => {
                    let bound = sc.star.filter(|_| prune);
                    reapply_deletion(
                        del_reapps(g, bound),
                        bound.is_some_and(|b| b.feeds_itself),
                        || {
                            if sr.rhs.nodes.is_empty() {
                                ana_narrow_deletion(
                                    g,
                                    table,
                                    rule,
                                    sr,
                                    &mut ms,
                                    &sc.ana_left,
                                    &sc.ana_right,
                                    bound,
                                    sc.tail.as_deref().filter(|_| tails && bound.is_some()),
                                )
                            } else {
                                let names = sc.ana_target_names.as_deref().expect(
                                    "Narrow-general subrule always has compiled group names",
                                );
                                ana_narrow_general(
                                    g,
                                    table,
                                    rule,
                                    sr,
                                    &mut ms,
                                    sc.ana_target.as_ref().expect(
                                        "Narrow-general subrule always has a compiled ana target",
                                    ),
                                    names,
                                    &sc.ana_left,
                                    &sc.ana_right,
                                )
                            }
                        },
                    )
                }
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
            again |= did && repeat && matches!(classify(rule, sr), Kind::Narrow);
            let snap = Word::new(ms.to_shape(), StratumId(0));
            if did {
                trace.phonological_rule_unapplied(parent, pid, i as i32, &snap);
            } else {
                trace.phonological_rule_not_unapplied(parent, pid, i as i32, &snap);
            }
        }
        if !again {
            break;
        }
    }

    applied |= joint_cached(g, table, rule, &pc.joint, &pc.subrules, prune, &mut ms);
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
