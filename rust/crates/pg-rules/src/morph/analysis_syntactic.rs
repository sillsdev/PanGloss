use super::{ana_syn_gate_observed, record_inverse_syn_gate};
use crate::stats::{MRuleStatsCtx, ObjectKind};
use crate::word::Word;
use pg_featstruct::{is_unifiable, priority_union, unify, FeatureStruct};
use pg_grammar_model::model::Grammar;

/// C# synthesis gate: unify `required` with the word's syn FS, then priority-union `out`; `None` if the unify fails.
pub(super) fn synth_syn_fs(
    g: &Grammar,
    req: pg_featstruct::FsId,
    out: pg_featstruct::FsId,
    word: &Word,
) -> Option<FeatureStruct> {
    let req_fs = g.fs_interner.get(req);
    if !is_unifiable(req_fs, word.syn_fs()) {
        return None;
    }
    let unified = unify(req_fs, word.syn_fs())?;
    Some(priority_union(&unified, g.fs_interner.get(out)))
}

/// C# "Exact" analysis mode (`AnalysisSyntacticFeatureMerge.CanUnapply`/`MergeRequired`): the true inverse of `synth_syn_fs`, shared by affix-process and compounding analysis.
#[inline]
pub(crate) fn ana_syn_fs(
    g: &Grammar,
    req: pg_featstruct::FsId,
    out: pg_featstruct::FsId,
    word: &Word,
    mstats: Option<MRuleStatsCtx>,
) -> Option<FeatureStruct> {
    if let Some(ctx) = mstats {
        ana_syn_fs_observed(g, req, out, word, |passed| {
            record_inverse_syn_gate(g, req, out, ctx, passed);
        })
    } else {
        ana_syn_fs_observed(g, req, out, word, |_| {})
    }
}

// Keep the no-op specialization free of collector branches after inlining its caller.
#[inline(never)]
fn ana_syn_fs_observed(
    g: &Grammar,
    req: pg_featstruct::FsId,
    out: pg_featstruct::FsId,
    word: &Word,
    observe: impl FnOnce(bool),
) -> Option<FeatureStruct> {
    let req_fs = g.fs_interner.get(req);
    let out_fs = g.fs_interner.get(out);
    if !ana_syn_gate_observed(req_fs, out_fs, word, observe) {
        return None;
    }
    let stem = pg_featstruct::remove_paths(word.syn_fs(), out_fs);
    if req_fs.is_empty() {
        Some(stem)
    } else {
        // Cannot fail after the check-FS gate above passed; fall back to priority_union like C# does.
        Some(unify(&stem, req_fs).unwrap_or_else(|| priority_union(&stem, req_fs)))
    }
}

// MPR-group-aware gating lives on `Grammar` only: a flat overlap check here would invert C#'s AND semantics for 2+ ungrouped `required` members. The compounding prod-restriction gates are the deliberate exception, via `MprSet::compound_match`.

pub(crate) fn record_syn_gate(
    g: &Grammar,
    ctx: Option<MRuleStatsCtx>,
    fs: pg_featstruct::FsId,
    passed: bool,
) {
    if let Some(ctx) = ctx {
        if !g.fs_interner.get(fs).is_empty() {
            ctx.stats.record_gate(
                ObjectKind::MorphRule,
                ctx.id.0,
                crate::stats::GateFeature::Syntactic(fs.0),
                passed,
            );
        }
    }
}

pub(super) fn record_real_subsumption_gate(
    g: &Grammar,
    ctx: Option<MRuleStatsCtx>,
    fs: pg_featstruct::FsId,
    passed: bool,
) {
    if let Some(ctx) = ctx {
        if !g.fs_interner.get(fs).is_empty() {
            ctx.stats.record_gate(
                ObjectKind::MorphRule,
                ctx.id.0,
                crate::stats::GateFeature::RealizationalSubsumption(fs.0),
                passed,
            );
        }
    }
}

pub(super) fn compound_gate(
    ctx: Option<MRuleStatsCtx>,
    test: &pg_grammar_model::model::MprSet,
    have: &pg_grammar_model::model::MprSet,
) -> bool {
    let passed = test.compound_match(have);
    if let Some(ctx) = ctx {
        for id in test.iter() {
            ctx.stats.record_gate(
                ObjectKind::MorphRule,
                ctx.id.0,
                crate::stats::GateFeature::CompoundMpr(id.0),
                passed,
            );
        }
    }
    passed
}

pub(super) fn observed_syn_unifiable(
    g: &Grammar,
    ctx: Option<MRuleStatsCtx>,
    fs: pg_featstruct::FsId,
    have: &FeatureStruct,
) -> bool {
    let passed = is_unifiable(g.fs_interner.get(fs), have);
    record_syn_gate(g, ctx, fs, passed);
    passed
}
