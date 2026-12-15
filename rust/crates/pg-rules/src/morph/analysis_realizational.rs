use super::analysis_affix::{ana_allomorph_matches, build_ana_affix_lhs, AnalysisLhs};
use super::transfer::segs_of;
use super::{
    record_analysis_reach, record_analysis_segs_of, record_mrule_invocation_end,
    record_mrule_none_residual,
};
use crate::shape_graph::{consult, Consult, ShapeGraph};
use crate::stats::{MRuleStatsCtx, ObjectKind};
use crate::trace::{FailureReason, TraceHandle, TraceSink};
use crate::word::Word;
use pg_featstruct::{unify, FeatureStruct};
use pg_fst::{Fst, Segment};
use pg_grammar_model::model::{AffixAllomorphDef, Grammar, MRuleId, RealizationalRuleDef, TableId};

#[allow(clippy::too_many_arguments)]
pub(super) fn ana_realizational_cached_traced<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &RealizationalRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let Some(real_fs) = ana_real_fs(g, rule.real_fs, word, mstats) else {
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
    let run = match consult(graph, mrid, prune_disagreeing_copies, &word.shape, true) {
        Consult::Run(run) => run,
        Consult::Stopped => return Vec::new(),
        Consult::Replay(_) => unreachable!("an observed application re-runs the match"),
    };
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    // One scratch table per invocation: the rule's allomorphs share these segments and so repeat each constraint test.
    let mtab = (rule.allomorphs.len() > 1).then(|| cache.match_table(segs.len()));
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let Some((fst, lhs)) = cache.allomorph(allo.id).ana_lhs.as_deref() else {
            continue;
        };
        let before = output.len();
        let matches = {
            let _allo_time = mstats.map(|m| m.time_allomorph(i));
            ana_realizational_allomorph(
                g,
                table,
                word,
                allo,
                lhs,
                fst,
                &segs,
                &node_of,
                mtab.as_ref()
                    .map(|t| (t, &*cache.allomorph(allo.id).ana_constraint_ids)),
                &real_fs,
                prune_disagreeing_copies,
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

fn ana_real_fs(
    g: &Grammar,
    required: pg_featstruct::FsId,
    word: &Word,
    mstats: Option<MRuleStatsCtx>,
) -> Option<FeatureStruct> {
    let required_fs = g.fs_interner.get(required);
    let unified = unify(required_fs, &word.real_fs);
    if let Some(ctx) = mstats {
        if !required_fs.is_empty() {
            ctx.stats.record_gate(
                ObjectKind::MorphRule,
                ctx.id.0,
                crate::stats::GateFeature::RealizationalUnification(required.0),
                unified.is_some(),
            );
        }
    }
    unified
}

/// C# `Apply`: one rule-level gate (the realizational-FS unify), after which every allomorph's matches carry that same unified value; unlike `ana_affix`, no max-application or syn-FS gate exists here.
pub(super) fn ana_realizational<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &RealizationalRuleDef,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let Some(real_fs) = ana_real_fs(g, rule.real_fs, word, mstats) else {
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
        output.extend(ana_realizational_allomorph(
            g,
            table,
            word,
            allo,
            &lhs,
            &fst,
            &segs,
            &node_of,
            None,
            &real_fs,
            prune_disagreeing_copies,
        ));
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

/// `crate::cache::RuleCache`-aware sibling of `ana_realizational`.
#[allow(clippy::too_many_arguments)]
pub(super) fn ana_realizational_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    mrid: MRuleId,
    word: &Word,
    rule: &RealizationalRuleDef,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    prune_disagreeing_copies: bool,
    graph: Option<&ShapeGraph>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let Some(real_fs) = ana_real_fs(g, rule.real_fs, word, mstats) else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    let run = match consult(
        graph,
        mrid,
        prune_disagreeing_copies,
        &word.shape,
        mstats.is_some(),
    ) {
        Consult::Replay(row) => {
            return row.words(word, |w, _| w.real_fs = real_fs.clone());
        }
        Consult::Stopped => return Vec::new(),
        Consult::Run(run) => run,
    };
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, false);
    record_analysis_segs_of(mstats);
    // One scratch table per invocation: the rule's allomorphs share these segments and so repeat each constraint test.
    let mtab = (rule.allomorphs.len() > 1).then(|| cache.match_table(segs.len()));
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let Some((fst, lhs)) = cache.allomorph(allo.id).ana_lhs.as_deref() else {
            continue;
        };
        let before = output.len();
        // Tier-1: this allomorph's own self time, keyed apart from the rule's `ALLOMORPH_NONE` row (+1 matches `record_mrule_reach`'s convention).
        let _allo_time = mstats.map(|m| m.time_allomorph(i));
        output.extend(ana_realizational_allomorph(
            g,
            table,
            word,
            allo,
            lhs,
            fst,
            &segs,
            &node_of,
            mtab.as_ref()
                .map(|t| (t, &*cache.allomorph(allo.id).ana_constraint_ids)),
            &real_fs,
            prune_disagreeing_copies,
        ));
        drop(_allo_time);
        let n = (output.len() - before) as u64;
        record_analysis_reach(mstats, i as u32, segs.len() as u64, n, &mut reached);
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    run.finish(&mut output);
    output
}

/// Unlike `ana_affix_allomorph`, the syntactic FS is left untouched: C#'s realizational analysis never assigns it, only the realizational FS.
#[allow(clippy::too_many_arguments)]
fn ana_realizational_allomorph(
    g: &Grammar,
    table: TableId,
    word: &Word,
    allo: &AffixAllomorphDef,
    lhs: &AnalysisLhs,
    fst: &Fst,
    segs: &[Segment],
    node_of: &[usize],
    constraint_table: Option<(&pg_fst::MatchTable, &[u32])>,
    real_fs: &FeatureStruct,
    prune_disagreeing_copies: bool,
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
        constraint_table,
        |w| w.real_fs = real_fs.clone(),
        prune_disagreeing_copies,
        None,
    )
}
