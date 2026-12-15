use super::analysis_syntactic::{record_real_subsumption_gate, record_syn_gate, synth_syn_fs};
use super::synthesis_affix::free_fluctuates_with;
use super::synthesis_process::synth_process_allomorph;
use super::transfer::{compile_parts, segs_of};
use super::{
    capture_mpr_failure, mpr_gate_reason, mpr_gate_reason_traced, record_mrule_invocation_end,
    record_mrule_none_residual, record_mrule_reach,
};
use crate::observations::{Decision, MprGateOwner};
use crate::stats::MRuleStatsCtx;
use crate::trace::{FailureReason, TraceHandle, TraceSink};
use crate::word::Word;
use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::{Grammar, MRuleId, RealizationalRuleDef, TableId};

/// C# `IsBlocked`: blocked iff every feature key `real_fs` declares is also present in `syn_fs` (recursing into complex values); no cycle guard needed since this FS model is a tree, never a DAG.
fn realizational_is_blocked(real_fs: &FeatureStruct, syn_fs: &FeatureStruct) -> bool {
    for (feat, rval) in real_fs.entries() {
        let Some(sval) = syn_fs.get(*feat) else {
            return false;
        };
        if let (
            pg_featstruct::FeatureValue::Complex(rfs),
            pg_featstruct::FeatureValue::Complex(sfs),
        ) = (rval, sval)
        {
            if !realizational_is_blocked(rfs, sfs) {
                return false;
            }
        }
    }
    true
}

/// C# `Apply`: cap this rule at one application, then check realizational features, blocking and required syntactic features.
pub(super) fn synth_realizational<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &RealizationalRuleDef,
    mstats: Option<MRuleStatsCtx>,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    if word.applied_realizational_rules().contains(&rule.morpheme) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let real_fs = g.fs_interner.get(rule.real_fs);
    let realizational_ok = pg_featstruct::subsumes(real_fs, &word.real_fs);
    record_real_subsumption_gate(g, mstats, rule.real_fs, realizational_ok);
    if !realizational_ok {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    if !real_fs.is_empty() && realizational_is_blocked(real_fs, word.syn_fs()) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let new_syn = synth_syn_fs(g, rule.required_syn_fs, rule.real_fs, word);
    record_syn_gate(g, mstats, rule.required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };

    // Resolved once per call — see `synth_affix`'s twin site.
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, true);
    let mut output = Vec::new();
    let mut applied: Vec<u16> = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if mpr_gate_reason(
            g,
            &allo.required_mpr,
            &allo.excluded_mpr,
            word.mpr(),
            mstats,
        )
        .is_some()
        {
            continue;
        }
        let Ok((fst, names)) = compile_parts(g, table, &allo.lhs, "p", true) else {
            continue;
        };
        let matched = synth_process_allomorph(
            g,
            table,
            word,
            rule.morpheme,
            &[],
            None,
            false,
            allo,
            &segs,
            &node_of,
            &new_syn,
            &fst,
            &names,
            &applied,
        );
        record_mrule_reach(
            mstats,
            i as u32,
            segs.len() as u64,
            u64::from(matched.is_some()),
            &mut reached,
        );
        if let Some(mut w) = matched {
            w.applied_realizational_rules_mut().push(rule.morpheme);
            output.push(w);
            applied.push(i as u16);
            let next_free_fluctuates = rule
                .allomorphs
                .get(i + 1)
                .is_some_and(|next| free_fluctuates_with(g, allo, next));
            if !next_free_fluctuates
                && allo.environments.is_empty()
                && g.fs_interner.get(allo.required_syn_fs).is_empty()
            {
                break;
            }
        }
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}

/// `RuleCache`-aware sibling of `synth_realizational`.
#[allow(clippy::too_many_arguments)]
pub(super) fn synth_realizational_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &RealizationalRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Word> {
    let mode = trace.mode();
    let mstats = if COLLECT_STATS { mstats } else { None };
    if word.applied_realizational_rules().contains(&rule.morpheme) {
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                parent,
                mrid,
                -1,
                word,
                FailureReason::MaxApplicationCount,
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let real_fs = g.fs_interner.get(rule.real_fs);
    let realizational_ok = pg_featstruct::subsumes(real_fs, &word.real_fs);
    record_real_subsumption_gate(g, mstats, rule.real_fs, realizational_ok);
    if !realizational_ok {
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    if !real_fs.is_empty() && realizational_is_blocked(real_fs, word.syn_fs()) {
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let new_syn = synth_syn_fs(g, rule.required_syn_fs, rule.real_fs, word);
    record_syn_gate(g, mstats, rule.required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                parent,
                mrid,
                -1,
                word,
                FailureReason::RequiredSyntacticFeatureStruct,
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };

    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, true);
    let mut output = Vec::new();
    let mut applied: Vec<u16> = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if let Some(reason) = mpr_gate_reason_traced(
            g,
            &allo.required_mpr,
            &allo.excluded_mpr,
            word,
            mstats,
            mode,
            MprGateOwner::Allomorph(allo.id),
        ) {
            if word.collect_partials() {
                crate::partials::record(
                    crate::partials::FailureKind::AffixGate,
                    crate::partials::RejectingObject::Rule(mrid),
                );
            }
            if mode.is_tree() {
                let event =
                    trace.morphological_rule_not_applied(parent, mrid, i as i32, word, reason);
                capture_mpr_failure(
                    trace,
                    event,
                    crate::trace::TraceObject::Allomorph(allo.id),
                    &allo.required_mpr,
                    &allo.excluded_mpr,
                    word.mpr(),
                );
            }
            continue;
        }
        let Some((fst, names)) = cache.allomorph(allo.id).synth_lhs.as_deref() else {
            continue;
        };
        let _allo_time = mstats.map(|m| m.time_allomorph(i));
        let matched = synth_process_allomorph(
            g,
            table,
            word,
            rule.morpheme,
            &[],
            None,
            false,
            allo,
            &segs,
            &node_of,
            &new_syn,
            fst,
            names,
            &applied,
        );
        drop(_allo_time);
        record_mrule_reach(
            mstats,
            i as u32,
            segs.len() as u64,
            u64::from(matched.is_some()),
            &mut reached,
        );
        match matched {
            Some(mut w) => {
                w.applied_realizational_rules_mut().push(rule.morpheme);
                if mode.is_tree() {
                    w.trace = Some(trace.morphological_rule_applied(parent, mrid, i as i32, &w));
                }
                output.push(w);
                applied.push(i as u16);
                let next_free_fluctuates = rule
                    .allomorphs
                    .get(i + 1)
                    .is_some_and(|next| free_fluctuates_with(g, allo, next));
                if !next_free_fluctuates
                    && allo.environments.is_empty()
                    && g.fs_interner.get(allo.required_syn_fs).is_empty()
                {
                    break;
                }
            }
            None => {
                if mode.is_tree() {
                    trace.morphological_rule_not_applied(
                        parent,
                        mrid,
                        i as i32,
                        word,
                        FailureReason::Pattern,
                    );
                } else if let Some(recorder) = mode.recorder() {
                    crate::observations::record_or_cut(
                        recorder,
                        word,
                        Decision::MorphPatternNoMatch {
                            allomorph: allo.id,
                            table,
                            analysis: false,
                        },
                    );
                }
            }
        }
    }
    record_mrule_invocation_end(mstats, reached, output.len() as u64, segs.len() as u64);
    output
}
