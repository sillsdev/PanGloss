use super::analysis_syntactic::{record_real_subsumption_gate, record_syn_gate, synth_syn_fs};
use super::synthesis_kernel::{
    breaks_after_allomorph, walk as walk_allomorphs, Mode, Outcome, Step, Walk,
};
use super::synthesis_process::AllomorphSite;
use super::transfer::{compile_parts, segs_of};
use super::{
    capture_mpr_failure, mpr_gate_reason, mpr_gate_reason_traced, record_mrule_invocation_end,
    record_mrule_none_residual, record_mrule_reach,
};
use crate::observations::{Decision, MprGateOwner};
use crate::stats::MRuleStatsCtx;
use crate::trace::{FailureReason, TraceHandle, TraceMode, TraceSink};
use crate::word::Word;
use pg_featstruct::FeatureStruct;
use pg_fst::Segment;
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
    if !real_fs.is_empty() && realizational_is_blocked(real_fs, &word.syn_fs) {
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
    let mut walk = RealizationalWalk {
        st: RealizationalState::new(g, word, rule, new_syn, table),
        mstats,
        cached: None,
        reached: 0,
    };
    finish(&mut walk, mstats)
}

/// The trace and cache a cached call carries; the uncached call has none.
struct CachedParts<'a> {
    cache: &'a crate::cache::RuleCache,
    trace: &'a dyn TraceSink,
    parent: TraceHandle,
    mrid: MRuleId,
    mode: TraceMode<'a>,
}

struct RealizationalState<'a> {
    g: &'a Grammar,
    word: &'a Word,
    rule: &'a RealizationalRuleDef,
    new_syn: FeatureStruct,
    table: TableId,
    segs: Vec<Segment>,
    node_of: Vec<usize>,
}

impl<'a> RealizationalState<'a> {
    fn new(
        g: &'a Grammar,
        word: &'a Word,
        rule: &'a RealizationalRuleDef,
        new_syn: FeatureStruct,
        table: TableId,
    ) -> Self {
        Self {
            g,
            word,
            rule,
            new_syn,
            table,
            segs: Vec::new(),
            node_of: Vec::new(),
        }
    }

    fn site(&self) -> AllomorphSite<'_> {
        AllomorphSite {
            g: self.g,
            table: self.table,
            word: self.word,
            morpheme: self.rule.morpheme,
            obligatory: &[],
            partial: None,
            apply_out_mpr: false,
            segs: &self.segs,
            node_of: &self.node_of,
            new_syn: &self.new_syn,
        }
    }
}

/// Both realizational callers: the uncached one has no `cached`.
struct RealizationalWalk<'a> {
    st: RealizationalState<'a>,
    mstats: Option<MRuleStatsCtx<'a>>,
    cached: Option<CachedParts<'a>>,
    reached: u32,
}

fn finish(walk: &mut RealizationalWalk<'_>, mstats: Option<MRuleStatsCtx<'_>>) -> Vec<Word> {
    // Realizational never reads the trail, so the recorded-allomorph exit cannot fire.
    match walk_allomorphs(walk, Mode::Realizational) {
        Outcome::Stopped | Outcome::Skipped => Vec::new(),
        Outcome::Ran(output) => {
            record_mrule_invocation_end(
                mstats,
                walk.reached,
                output.len() as u64,
                walk.st.segs.len() as u64,
            );
            output
        }
    }
}

impl Walk for RealizationalWalk<'_> {
    fn len(&self) -> usize {
        self.st.rule.allomorphs.len()
    }
    fn observed(&self) -> bool {
        // Never asked: this mode runs with no recorded allomorph, so the exit cannot fire. A mode that gains one must answer for its observers here.
        false
    }
    fn prepare(&mut self) {
        (self.st.segs, self.st.node_of) =
            segs_of(self.st.g, self.st.table, &self.st.word.shape, true);
    }
    fn step(&mut self, i: usize, applied: &[u16]) -> Step {
        let (g, word) = (self.st.g, self.st.word);
        let allo = &self.st.rule.allomorphs[i];
        let Some(c) = &self.cached else {
            if mpr_gate_reason(
                g,
                &allo.required_mpr,
                &allo.excluded_mpr,
                &word.mpr,
                self.mstats,
            )
            .is_some()
            {
                return Step::Skip;
            }
            let Ok((fst, names)) = compile_parts(g, self.st.table, &allo.lhs, "p", true) else {
                return Step::Skip;
            };
            let matched = self.st.site().synth(allo, &fst, &names, applied);
            self.reach(i, matched.is_some());
            return matched.map_or(Step::Miss, Step::Hit);
        };
        let (mode, trace, parent, mrid, cache) = (c.mode, c.trace, c.parent, c.mrid, c.cache);
        if let Some(reason) = mpr_gate_reason_traced(
            g,
            &allo.required_mpr,
            &allo.excluded_mpr,
            word,
            self.mstats,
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
                    &word.mpr,
                );
            }
            return Step::Skip;
        }
        let Some((fst, names)) = cache.allomorph(allo.id).synth_lhs.as_deref() else {
            return Step::Skip;
        };
        let allo_time = self.mstats.map(|m| m.time_allomorph(i));
        let matched = self.st.site().synth(allo, fst, names, applied);
        drop(allo_time);
        self.reach(i, matched.is_some());
        if let Some(w) = matched {
            return Step::Hit(w);
        }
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
                    table: self.st.table,
                    analysis: false,
                },
            );
        }
        Step::Miss
    }
    fn hit(&mut self, i: usize, word: &mut Word, _keep: bool) {
        word.applied_realizational_rules_mut()
            .push(self.st.rule.morpheme);
        if let Some(c) = self.cached.as_ref().filter(|c| c.mode.is_tree()) {
            word.trace = Some(
                c.trace
                    .morphological_rule_applied(c.parent, c.mrid, i as i32, word),
            );
        }
    }
    fn breaks_after(&self, i: usize) -> bool {
        breaks_after_allomorph(self.st.g, &self.st.rule.allomorphs, i)
    }
}

impl RealizationalWalk<'_> {
    fn reach(&mut self, i: usize, matched: bool) {
        record_mrule_reach(
            self.mstats,
            i as u32,
            self.st.segs.len() as u64,
            u64::from(matched),
            &mut self.reached,
        );
    }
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
    if !real_fs.is_empty() && realizational_is_blocked(real_fs, &word.syn_fs) {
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
    let mut walk = RealizationalWalk {
        st: RealizationalState::new(g, word, rule, new_syn, table),
        mstats,
        cached: Some(CachedParts {
            cache,
            trace,
            parent,
            mrid,
            mode,
        }),
        reached: 0,
    };
    finish(&mut walk, mstats)
}
