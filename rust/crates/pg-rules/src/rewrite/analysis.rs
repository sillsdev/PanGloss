use super::analysis_narrowing::{
    ana_epenthesis, ana_epenthesis_target_lanes, ana_feature, ana_feature_target_lanes,
    ana_narrow_deletion, ana_narrow_general,
};
use super::deletion_star::{star_bound, StarBound, StarFacts};
use super::deletion_tail::DeletionTail;
use super::env::{compile_env_analysis, compile_lane_fst, compile_lane_fst_grouped, EnvFst};
use super::gating::{classify, del_reapps, reapply_deletion, Kind};
use super::joint_deletion::{joint_cached, joint_uncached};
use super::mut_shape::MutShape;
use super::prule_cache::PruleCache;
use super::site_filter::{self, Verdict};
use super::star_set::StarSets;
use super::{dir_of, reverse};
use crate::stats::PRuleStatsCtx;
use crate::trace::{TraceHandle, TraceSink};
use crate::word::Word;
use pg_fst::Fst;
use pg_grammar_model::chardef::CharDefTable;
use pg_grammar_model::model::{Grammar, PRuleId, RewriteRuleDef, StratumId, TableId};
use pg_shape::Shape;

/// Where a subrule's matchers come from: the grammar's cache, or a compile for this call.
#[derive(Clone, Copy)]
enum Matchers<'a> {
    /// The flag: whether a cached deletion tail test is used.
    Cached(&'a PruleCache, bool),
    Compile(TableId, Option<&'a StarFacts>),
}

/// The matchers one subrule is un-applied with.
struct Matcher<'a> {
    target: Option<&'a Fst>,
    names: Option<&'a [String]>,
    left: &'a Option<EnvFst>,
    right: &'a Option<EnvFst>,
    tail: Option<&'a DeletionTail>,
}

impl Matchers<'_> {
    /// The deletion star of subrule `i`, `None` with `prune` off.
    fn bound(
        self,
        g: &Grammar,
        table: &CharDefTable,
        rule: &RewriteRuleDef,
        i: usize,
        prune: bool,
    ) -> Option<StarBound> {
        match self {
            Matchers::Cached(pc, _) => pc.subrules[i].star.filter(|_| prune),
            Matchers::Compile(_, facts) => {
                star_bound(facts, g, table, rule, &rule.subrules[i], prune)
            }
        }
    }

    fn with<R>(
        self,
        g: &Grammar,
        table: &CharDefTable,
        rule: &RewriteRuleDef,
        i: usize,
        use_matcher: impl FnOnce(Matcher<'_>) -> R,
    ) -> R {
        match self {
            Matchers::Cached(pc, tails) => {
                let sc = &pc.subrules[i];
                use_matcher(Matcher {
                    target: sc.ana_target.as_ref(),
                    names: sc.ana_target_names.as_deref(),
                    left: &sc.ana_left,
                    right: &sc.ana_right,
                    tail: sc.tail.as_deref().filter(|_| tails),
                })
            }
            Matchers::Compile(table_id, _) => {
                let sr = &rule.subrules[i];
                let grouped = |lanes: Vec<_>| {
                    let (fst, names) =
                        compile_lane_fst_grouped(&lanes, reverse(dir_of(rule)), false);
                    (Some(fst), Some(names))
                };
                let (target, names) = match classify(rule, sr) {
                    Kind::Feature => grouped(ana_feature_target_lanes(g, table, rule, sr)),
                    Kind::Narrow if sr.rhs.nodes.is_empty() => (None, None),
                    Kind::Narrow => grouped(ana_epenthesis_target_lanes(g, table, sr)),
                    Kind::Epenthesis => {
                        let lanes = ana_epenthesis_target_lanes(g, table, sr);
                        let target = (!lanes.is_empty())
                            .then(|| compile_lane_fst(&lanes, reverse(dir_of(rule)), false));
                        (target, None)
                    }
                };
                use_matcher(Matcher {
                    target: target.as_ref(),
                    names: names.as_deref(),
                    left: &compile_env_analysis(g, table_id, sr.left_env.as_ref()),
                    right: &compile_env_analysis(g, table_id, sr.right_env.as_ref()),
                    tail: None,
                })
            }
        }
    }
}

/// Un-apply the subrules of `rule` to `ms` in rounds, telling `observe` each subrule run (in a later round, each that did), and return whether any did.
#[allow(clippy::too_many_arguments)]
fn unapply_subrules(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    ms: &mut MutShape,
    prune: bool,
    sets: StarSets,
    matchers: Matchers<'_>,
    mut observe: impl FnMut(usize, bool, &MutShape),
) -> bool {
    let mut applied = false;
    let multi = rule.subrules.len() >= 2;
    // One subrule's target or environment can need what a later one puts back, so while a round adds something another round runs, with `pg_fst::work::consume()` as the backstop.
    let mut later_rounds = 0;
    let mut prev_last_changed: Option<usize> = None;
    let mut changed = if multi {
        vec![false; rule.subrules.len()]
    } else {
        Vec::new()
    };
    'rounds: loop {
        let mut added = false;
        let mut last_changed: Option<usize> = None;
        for (i, sr) in rule.subrules.iter().enumerate() {
            // Nothing changed after `prev_last_changed` in the previous round or so far in this one, so the tail sees the same shape it just declined.
            if later_rounds > 0 && !added && prev_last_changed.is_some_and(|last| i > last) {
                break;
            }
            let kind = classify(rule, sr);
            // In later rounds, Feature, non-empty Narrow (bounded by #1736's nonvacuity/restored_by guards), and self-feeding star deletions may re-run after changing the shape; non-star deletions and epentheses never do (#1741).
            let mut bound = None;
            if later_rounds > 0 && changed[i] {
                match kind {
                    Kind::Feature => {}
                    Kind::Narrow if !sr.rhs.nodes.is_empty() => {}
                    Kind::Narrow => {
                        bound = matchers.bound(g, table, rule, i, prune);
                        if !bound.is_some_and(|b| b.feeds_itself) {
                            continue;
                        }
                    }
                    Kind::Epenthesis => continue,
                }
            }
            if !pg_fst::work::consume() {
                break 'rounds;
            }
            let did = matchers.with(g, table, rule, i, |m| {
                let (left, right) = (m.left, m.right);
                // `sr.self_opaquing` (Feature/Epenthesis only, always false for Narrow) gates a repeat-until-fixpoint loop, matching C#'s repeat-until-no-change.
                match kind {
                    Kind::Feature => {
                        let target = m
                            .target
                            .expect("Feature subrule always has a compiled ana target");
                        let names = m
                            .names
                            .expect("Feature subrule always has compiled ana target group names");
                        let mut pass = || {
                            ana_feature(g, table, rule, sr, ms, target, names, left, right, sets)
                        };
                        if sr.self_opaquing {
                            let mut any = false;
                            while pass() {
                                any = true;
                            }
                            any
                        } else {
                            pass()
                        }
                    }
                    Kind::Narrow => {
                        let bound = bound.or_else(|| matchers.bound(g, table, rule, i, prune));
                        reapply_deletion(
                            del_reapps(g, bound),
                            bound.is_some_and(|b| b.feeds_itself),
                            || {
                                if sr.rhs.nodes.is_empty() {
                                    let tail = m.tail.filter(|_| bound.is_some());
                                    ana_narrow_deletion(
                                        g, table, rule, sr, ms, left, right, bound, tail, sets,
                                    )
                                } else {
                                    let names = m.names.expect(
                                        "Narrow-general subrule always has compiled group names",
                                    );
                                    let target = m.target.expect(
                                        "Narrow-general subrule always has a compiled ana target",
                                    );
                                    ana_narrow_general(
                                        g, table, rule, sr, ms, target, names, left, right, sets,
                                    )
                                }
                            },
                        )
                    }
                    Kind::Epenthesis => {
                        let mut pass = || {
                            ana_epenthesis(
                                g,
                                table,
                                sr,
                                ms,
                                m.target,
                                sr.rhs.nodes.len(),
                                left,
                                right,
                                rule.mode,
                                reverse(dir_of(rule)),
                                sets,
                            )
                        };
                        if sr.self_opaquing {
                            let mut any = false;
                            while pass() {
                                any = true;
                            }
                            any
                        } else {
                            pass()
                        }
                    }
                }
            });
            if did {
                applied = true;
                added = true;
                last_changed = Some(i);
                if multi {
                    changed[i] = true;
                }
            }
            if did || later_rounds == 0 {
                observe(i, did, ms);
            }
        }
        if !added || !multi {
            break;
        }
        prev_last_changed = last_changed;
        later_rounds += 1;
    }
    applied
}

/// The one body of every entry point: the subrules, the joint deletion pass and the rule's statistics.
#[allow(clippy::too_many_arguments)]
fn unapply_rule(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    input: &Shape,
    stats: Option<PRuleStatsCtx>,
    prune: bool,
    sets: StarSets,
    matchers: Matchers<'_>,
    observe: impl FnMut(usize, bool, &MutShape),
) -> Vec<Shape> {
    if let Some(ctx) = stats {
        ctx.stats
            .record_prule_attempt(ctx.stratum, ctx.id, ctx.direction, input.len() as u64);
    }
    let mut ms = MutShape::for_rewrite(g, table, input);
    let mut applied = unapply_subrules(g, table, rule, &mut ms, prune, sets, matchers, observe);
    applied |= match matchers {
        Matchers::Cached(pc, _) => joint_cached(
            g,
            table,
            rule,
            &pc.joint,
            &pc.subrules,
            prune,
            &mut ms,
            sets,
        ),
        Matchers::Compile(table_id, star_facts) => {
            joint_uncached(g, table, table_id, rule, star_facts, prune, &mut ms)
        }
    };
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

/// The trace event one subrule's run reports.
fn trace_subrule(
    trace: &dyn TraceSink,
    parent: TraceHandle,
    pid: PRuleId,
) -> impl FnMut(usize, bool, &MutShape) + '_ {
    move |i, did, ms| {
        let snap = Word::new(ms.to_shape(), StratumId(0));
        if did {
            trace.phonological_rule_unapplied(parent, pid, i as i32, &snap);
        } else {
            trace.phonological_rule_not_unapplied(parent, pid, i as i32, &snap);
        }
    }
}

/// Un-apply `rule` to `input` (C# `AnalysisRewriteRule.Apply`). Returns the un-applied shape in a
/// one-element vec if any subrule un-applied, else an empty vec.
///
/// Recompiles on every call — see `synthesize_with_mpr`'s doc for why (standalone test fixtures
/// with no grammar-resident index). The real pipeline calls `analyze_cached_traced`.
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
    let table_id = TableId(0);
    let star_facts = StarFacts::of(g);
    unapply_rule(
        g,
        &g.char_tables[table_id.0 as usize],
        rule,
        input,
        stats,
        prune,
        StarSets::OFF,
        Matchers::Compile(table_id, star_facts.as_ref()),
        |_, _, _| {},
    )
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
    // Owning-table resolution: see `synthesize_with_mpr_cached`.
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let star_facts = StarFacts::of(g);
    unapply_rule(
        g,
        &g.char_tables[table_id.0 as usize],
        rule,
        input,
        stats,
        prune,
        StarSets::OFF,
        Matchers::Compile(table_id, star_facts.as_ref()),
        trace_subrule(trace, parent, pid),
    )
}

/// The cache-aware sibling of `analyze_traced`, called by the analysis stratum driver's prule
/// sweep. An untracing sink skips the observer and returns early when the site filter skips.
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
    // Owning-table resolution: see `synthesize_with_mpr_cached`.
    let table_id = crate::cache::owning_table_for_prule(g, pid).unwrap_or(TableId(0));
    let pc = cache.prule_rewrite(pid);
    let tracing = trace.is_tracing();
    let verdict = site_filter::verdict(
        cache.site_filter(),
        g,
        table_id,
        pc.ana_sites.as_ref(),
        input,
        false,
    );
    if verdict == Verdict::Skip && !tracing {
        if let Some(ctx) = stats {
            ctx.stats
                .record_prule_attempt(ctx.stratum, ctx.id, ctx.direction, input.len() as u64);
            ctx.stats
                .record_prule_outcome(ctx.stratum, ctx.id, ctx.direction, 0);
        }
        return Vec::new();
    }
    let _free = site_filter::suspend_if_skipped(verdict);
    let result = unapply_rule(
        g,
        &g.char_tables[table_id.0 as usize],
        rule,
        input,
        stats,
        prune,
        cache.star_sets(tails),
        Matchers::Cached(pc, tails),
        |i, did, ms| {
            if tracing {
                trace_subrule(trace, parent, pid)(i, did, ms);
            }
        },
    );
    site_filter::confirm(verdict, !result.is_empty(), pid, input);
    result
}

// Feature-change (LHS.count == RHS.count).
