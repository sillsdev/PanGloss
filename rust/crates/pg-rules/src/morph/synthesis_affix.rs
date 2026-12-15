use super::analysis_syntactic::{record_syn_gate, synth_syn_fs};
use super::synthesis_kernel::{
    breaks_after_allomorph, walk as walk_allomorphs, Mode, Outcome, Recorded, Step, Walk,
};
use super::synthesis_process::AllomorphSite;
use super::transfer::{compile_parts, segs_of};
use super::{
    capture_mpr_failure, mpr_gate_reason, mpr_gate_reason_traced, record_mrule_invocation_end,
    record_mrule_none_residual, record_mrule_reach,
};
use crate::observations::{Decision, MprGateOwner};
use crate::stats::{MRuleStatsCtx, ObjectKind};
use crate::stratum::{FinalTemplateSynthesisPolicy, RuleInvocationRole};
use crate::trace::{FailureReason, TraceHandle, TraceMode, TraceSink};
use crate::word::Word;
use pg_featstruct::FeatureStruct;
use pg_fst::Segment;
use pg_grammar_model::model::{
    AffixAllomorphDef, AffixProcessRuleDef, AllomorphId, AllomorphOwner, Grammar, MRuleId, TableId,
};

/// C# `HashSet<AllomorphEnvironment>.SetEquals` — environment lists compared as sets (shared by
/// `constraints_equal` and `crate::validity`'s root-allomorph `ConstraintsEqual` port).
pub(crate) fn env_set_equal(
    a: &[pg_grammar_model::model::EnvironmentDef],
    b: &[pg_grammar_model::model::EnvironmentDef],
) -> bool {
    // `SetEquals`: structurally equal duplicates collapse, so compare membership both ways, not counts.
    a.iter().all(|x| b.contains(x)) && b.iter().all(|y| a.contains(y))
}

/// `Allomorph.ConstraintsEqual` as `AffixProcessAllomorph` overrides it: same environments as a
/// set, same required/excluded MPR sets, structurally identical LHS pattern list (order matters),
/// and a value-equal required syntactic FS.
pub fn constraints_equal(g: &Grammar, a: &AffixAllomorphDef, b: &AffixAllomorphDef) -> bool {
    env_set_equal(&a.environments, &b.environments)
        && a.required_mpr == b.required_mpr
        && a.excluded_mpr == b.excluded_mpr
        && a.lhs == b.lhs
        && g.fs_interner.get(a.required_syn_fs) == g.fs_interner.get(b.required_syn_fs)
}

/// `Allomorph.FreeFluctuatesWith`: callers always pass adjacent allomorphs, so C#'s index-range walk collapses to one `constraints_equal` check.
pub(super) fn free_fluctuates_with(
    g: &Grammar,
    cur: &AffixAllomorphDef,
    next: &AffixAllomorphDef,
) -> bool {
    constraints_equal(g, cur, next)
}

#[inline]
pub(super) fn ordinary_invocation(role: RuleInvocationRole) -> bool {
    role == RuleInvocationRole::Ordinary
}

#[inline]
pub(super) fn final_template_prohibits(
    template_gated: bool,
    word: &Word,
    rule_partial: bool,
    policy: FinalTemplateSynthesisPolicy,
) -> bool {
    template_gated
        && matches!(word.flags.is_last_applied_rule_final, Some(true))
        && (policy.always_enforce || (!word.flags.is_partial() && !rule_partial))
}

// Affix process — synthesis.

/// Resolves `word`'s root allomorph to its stem name; `None` for a missing root, no stem name, or a guessed root (conservative — this synthesis-time gate does not consult the guess's pattern).
fn root_stem_name(g: &Grammar, word: &Word) -> Option<pg_grammar_model::model::StemNameId> {
    let root_id = word.root_allomorph?;
    if root_id == AllomorphId::GUESSED {
        return None;
    }
    let AllomorphOwner::Root(le, idx) = g.allomorph_owners[root_id.0 as usize] else {
        return None;
    };
    g.entries[le.0 as usize].allomorphs[idx as usize].stem_name
}

pub(super) fn synth_affix<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &AffixProcessRuleDef,
    mstats: Option<MRuleStatsCtx>,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    // Gate order matches C#: template prohibitions, then `RequiredStemName`, then the syn-FS unify; independent gates, so order only picks which `FailureReason` is reported first. Both template checks are guarded on `!is_template_rule`, since a template's own slot rules are never subject to them.

    // PORT-CORRESPONDENCE: both gates carry `!IsTemplateRule && !GetIsCliticRule()` in `SynthesisAffixProcessRule`.
    let clitic = g.affix_rule_is_clitic(rule);
    let template_gated = ordinary_invocation(role) && !clitic;

    // After a *final* template, prohibit a non-partial rule.
    if final_template_prohibits(template_gated, word, rule.is_partial(), policy) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    // (b) After a *non-final* template, prohibit a partial rule unless the input is itself partial.
    if template_gated
        && matches!(word.flags.is_last_applied_rule_final, Some(false))
        && !word.flags.is_partial()
        && rule.is_partial()
    {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }

    // `requiredStemName` is a reference-equality gate on the WORD's root stem name, not the rule's allomorphs'; `None` on both sides passes.
    if rule.required_stem_name.is_some_and(|sn| {
        !crate::gates::observe(
            mstats.map(|c| c.stats),
            ObjectKind::MorphRule,
            mstats.map_or(0, |c| c.id.0),
            crate::stats::GateFeature::StemName(sn.0, false),
            Some(sn) == root_stem_name(g, word),
        )
    }) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }

    let new_syn = synth_syn_fs(g, rule.required_syn_fs, rule.out_syn_fs, word);
    record_syn_gate(g, mstats, rule.required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };

    // Resolved once per call against the rule's own owning stratum; the `TableId(0)` fallback fires only for a non-grammar-resident fixture.
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let mut walk = UncachedAffixWalk {
        st: AffixState::new(g, word, rule, clitic, new_syn, table),
        mstats,
        reached: 0,
    };
    let recorded = Recorded::of(g, word, &rule.allomorphs);
    match walk_allomorphs(&mut walk, Mode::Affix(recorded)) {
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

/// What both affix walks hold: the word, the rule and, once prepared, the word's segments.
struct AffixState<'a> {
    g: &'a Grammar,
    word: &'a Word,
    rule: &'a AffixProcessRuleDef,
    clitic: bool,
    new_syn: FeatureStruct,
    table: TableId,
    segs: Vec<Segment>,
    node_of: Vec<usize>,
}

impl<'a> AffixState<'a> {
    fn new(
        g: &'a Grammar,
        word: &'a Word,
        rule: &'a AffixProcessRuleDef,
        clitic: bool,
        new_syn: FeatureStruct,
        table: TableId,
    ) -> Self {
        Self {
            g,
            word,
            rule,
            clitic,
            new_syn,
            table,
            segs: Vec::new(),
            node_of: Vec::new(),
        }
    }

    fn prepare(&mut self) {
        (self.segs, self.node_of) = segs_of(self.g, self.table, &self.word.shape, true);
    }

    fn site(&self) -> AllomorphSite<'_> {
        AllomorphSite {
            g: self.g,
            table: self.table,
            word: self.word,
            morpheme: self.rule.morpheme,
            obligatory: &self.rule.obligatory_features,
            partial: (!self.clitic).then_some(self.rule.is_partial()),
            apply_out_mpr: true,
            segs: &self.segs,
            node_of: &self.node_of,
            new_syn: &self.new_syn,
        }
    }
}

struct UncachedAffixWalk<'a> {
    st: AffixState<'a>,
    mstats: Option<MRuleStatsCtx<'a>>,
    reached: u32,
}

impl Walk for UncachedAffixWalk<'_> {
    fn len(&self) -> usize {
        self.st.rule.allomorphs.len()
    }
    fn observed(&self) -> bool {
        self.mstats.is_some() || self.st.word.collect_partials()
    }
    fn prepare(&mut self) {
        self.st.prepare();
    }
    fn step(&mut self, i: usize, applied: &[u16]) -> Step {
        let allo = &self.st.rule.allomorphs[i];
        let gate = mpr_gate_reason(
            self.st.g,
            &allo.required_mpr,
            &allo.excluded_mpr,
            &self.st.word.mpr,
            self.mstats,
        );
        if gate.is_some() {
            return Step::Skip;
        }
        // Recompiled per call, deliberately: see `synthesize`'s doc.
        let Ok((fst, names)) = compile_parts(self.st.g, self.st.table, &allo.lhs, "p", true) else {
            return Step::Skip;
        };
        let matched = self.st.site().synth(allo, &fst, &names, applied);
        record_mrule_reach(
            self.mstats,
            i as u32,
            self.st.segs.len() as u64,
            u64::from(matched.is_some()),
            &mut self.reached,
        );
        matched.map_or(Step::Miss, Step::Hit)
    }
    fn hit(&mut self, _i: usize, _word: &mut Word, _keep: bool) {}
    fn breaks_after(&self, i: usize) -> bool {
        breaks_after_allomorph(self.st.g, &self.st.rule.allomorphs, i)
    }
}

/// Test-only switch and counters for the recorded-allomorph skip, so a test can run the same call with the skip off and on and count the FST runs it saves.
#[cfg(test)]
pub(super) mod recorded_skip_probe {
    use std::cell::Cell;
    thread_local! {
        static DISABLED: Cell<bool> = const { Cell::new(false) };
        static SKIPPED: Cell<u64> = const { Cell::new(0) };
        static FST_RUNS: Cell<u64> = const { Cell::new(0) };
    }
    pub(in crate::morph) fn enabled() -> bool {
        !DISABLED.with(Cell::get)
    }
    pub(in crate::morph) fn set_enabled(on: bool) {
        DISABLED.with(|d| d.set(!on));
    }
    pub(in crate::morph) fn note_skip() {
        SKIPPED.with(|c| c.set(c.get() + 1));
    }
    pub(in crate::morph) fn note_fst_run() {
        FST_RUNS.with(|c| c.set(c.get() + 1));
    }
    /// Zero both counters and return `(skipped calls, FST runs)` as they stood.
    pub(in crate::morph) fn take() -> (u64, u64) {
        (
            SKIPPED.with(|c| c.replace(0)),
            FST_RUNS.with(|c| c.replace(0)),
        )
    }
}

/// `RuleCache`-aware sibling of `synth_affix`: every early return reports its own `FailureReason` at index `-1`, matching C#'s rule-level gates.
#[allow(clippy::too_many_arguments)]
pub(super) fn synth_affix_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &AffixProcessRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    let mode = trace.mode();
    let mstats = if COLLECT_STATS { mstats } else { None };
    macro_rules! not_applied {
        ($reason:expr) => {{
            if word.collect_partials() {
                crate::partials::record(
                    crate::partials::FailureKind::AffixGate,
                    crate::partials::RejectingObject::Rule(mrid),
                );
            }
            let reason = $reason;
            match mode {
                TraceMode::Tree => {
                    trace.morphological_rule_not_applied(parent, mrid, -1, word, reason);
                }
                TraceMode::Observe(recorder) => {
                    let after_final = match reason {
                        FailureReason::NonPartialRuleProhibitedAfterFinalTemplate => Some(true),
                        FailureReason::NonPartialRuleRequiredAfterNonFinalTemplate => Some(false),
                        _ => None,
                    };
                    if let Some(after_final) = after_final {
                        recorder.record_at(
                            word,
                            Decision::FinalTemplatePolicy {
                                rule: mrid,
                                after_final,
                            },
                        );
                    }
                }
                TraceMode::Off => {}
            }
            record_mrule_none_residual(mstats, word.shape.len() as u64);
            return Vec::new();
        }};
    }
    // Gate order and `!is_template_rule` guards mirror `synth_affix`; order matters only because the first failing gate is the reported reason.

    let clitic = g.affix_rule_is_clitic(rule);
    let template_gated = ordinary_invocation(role) && !clitic;

    // Final-template prohibition.
    if final_template_prohibits(template_gated, word, rule.is_partial(), policy) {
        not_applied!(FailureReason::NonPartialRuleProhibitedAfterFinalTemplate);
    }
    // (b) Non-final-template prohibition.
    if template_gated
        && matches!(word.flags.is_last_applied_rule_final, Some(false))
        && !word.flags.is_partial()
        && rule.is_partial()
    {
        not_applied!(FailureReason::NonPartialRuleRequiredAfterNonFinalTemplate);
    }

    if rule.required_stem_name.is_some_and(|sn| {
        !crate::gates::observe(
            mstats.map(|c| c.stats),
            ObjectKind::MorphRule,
            mstats.map_or(0, |c| c.id.0),
            crate::stats::GateFeature::StemName(sn.0, false),
            Some(sn) == root_stem_name(g, word),
        )
    }) {
        not_applied!(FailureReason::RequiredStemName);
    }

    let new_syn = synth_syn_fs(g, rule.required_syn_fs, rule.out_syn_fs, word);
    record_syn_gate(g, mstats, rule.required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        not_applied!(FailureReason::RequiredSyntacticFeatureStruct);
    };

    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let mut walk = CachedAffixWalk {
        st: AffixState::new(g, word, rule, clitic, new_syn, table),
        cache,
        mstats,
        trace,
        parent,
        mrid,
        mode,
        reached: 0,
    };
    let recorded = Recorded::of(g, word, &rule.allomorphs);
    match walk_allomorphs(&mut walk, Mode::Affix(recorded)) {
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

struct CachedAffixWalk<'a> {
    st: AffixState<'a>,
    cache: &'a crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx<'a>>,
    trace: &'a dyn TraceSink,
    parent: TraceHandle,
    mrid: MRuleId,
    mode: TraceMode<'a>,
    reached: u32,
}

impl Walk for CachedAffixWalk<'_> {
    fn len(&self) -> usize {
        self.st.rule.allomorphs.len()
    }
    fn observed(&self) -> bool {
        !matches!(self.mode, TraceMode::Off)
            || self.mstats.is_some()
            || self.st.word.collect_partials()
    }
    fn prepare(&mut self) {
        self.st.prepare();
    }
    fn step(&mut self, i: usize, applied: &[u16]) -> Step {
        let (g, word, mode, trace) = (self.st.g, self.st.word, self.mode, self.trace);
        let allo = &self.st.rule.allomorphs[i];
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
                    crate::partials::RejectingObject::Allomorph(allo.id),
                );
            }
            if mode.is_tree() {
                let event = trace.morphological_rule_not_applied(
                    self.parent,
                    self.mrid,
                    i as i32,
                    word,
                    reason,
                );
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
        let Some((fst, names)) = self.cache.allomorph(allo.id).synth_lhs.as_deref() else {
            return Step::Skip;
        };
        let allo_time = self.mstats.map(|m| m.time_allomorph(i));
        let matched = self.st.site().synth(allo, fst, names, applied);
        drop(allo_time);
        record_mrule_reach(
            self.mstats,
            i as u32,
            self.st.segs.len() as u64,
            u64::from(matched.is_some()),
            &mut self.reached,
        );
        if let Some(w) = matched {
            return Step::Hit(w);
        }
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                self.parent,
                self.mrid,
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
    fn hit(&mut self, i: usize, word: &mut Word, keep: bool) {
        if !self.mode.is_tree() {
            return;
        }
        if keep {
            word.trace =
                Some(
                    self.trace
                        .morphological_rule_applied(self.parent, self.mrid, i as i32, word),
                );
        } else {
            self.trace.morphological_rule_not_applied(
                self.parent,
                self.mrid,
                i as i32,
                self.st.word,
                FailureReason::AllomorphNotApplicable,
            );
        }
    }
    fn breaks_after(&self, i: usize) -> bool {
        breaks_after_allomorph(self.st.g, &self.st.rule.allomorphs, i)
    }
    fn blocked(&self, blocked: AllomorphId, blocker: usize) {
        let blocker = self.st.rule.allomorphs[blocker].id;
        record_synthesis_allomorph_blocked(self.trace, self.parent, self.st.word, blocked, blocker);
    }
}

/// Name the stop where the disjunctive break skipped the analysed allomorph `blocked` in favour of the earlier `blocker`.
fn record_synthesis_allomorph_blocked(
    trace: &dyn TraceSink,
    parent: TraceHandle,
    word: &Word,
    blocked: AllomorphId,
    blocker: AllomorphId,
) {
    match trace.mode() {
        TraceMode::Tree => {
            let event = trace.failed(parent, word, FailureReason::DisjunctiveAllomorph);
            if trace.captures_failure_context() {
                trace.set_failed_allomorph(event, blocked);
                trace.set_failure_context(
                    event,
                    crate::trace::FailureContext {
                        required: None,
                        actual: None,
                        environment: None,
                        evidence: Some(crate::trace::RejectionEvidence::AllomorphBlocked {
                            blocked,
                            blocker,
                        }),
                    },
                );
            }
        }
        TraceMode::Observe(recorder) => recorder.record_at(
            word,
            Decision::AllomorphBlockedAtSynthesis { blocked, blocker },
        ),
        TraceMode::Off => {}
    }
}

// Realizational affix process — synthesis.

#[cfg(test)]
mod env_set_equal_tests {
    use super::env_set_equal;
    use pg_grammar_model::model::{
        EnvironmentDef, EnvironmentSource, NatClassId, Pattern, PatternNode, SimpleContext,
    };

    fn env(nat_class: u32, guid: &str) -> EnvironmentDef {
        let right = Pattern {
            nodes: vec![PatternNode::Context(SimpleContext {
                nat_class: NatClassId(nat_class),
                vars: Vec::new(),
            })],
        };
        let mut e = EnvironmentDef::new(true, None, Some(right));
        e.source = Some(EnvironmentSource {
            id: None,
            guid: Some(guid.to_string()),
            text: None,
        });
        e
    }

    /// C# `Allomorph._environments` is a `HashSet` compared with `SetEquals` (Allomorph.cs:14,102): a structurally equal duplicate under another guid collapses into one member.
    #[test]
    fn environment_lists_compare_as_sets_not_multisets() {
        let u = env(1, "u");
        let u_again = env(1, "u-prime");
        let q = env(2, "q");
        // Root allomorph A = {U, U', Q}, sibling S = {U}: not equal while Q is present.
        assert!(!env_set_equal(
            &[u.clone(), u_again.clone(), q.clone()],
            std::slice::from_ref(&u)
        ));
        // Deleting Q leaves A = {U, U'} against S = {U}: equal as sets.
        assert!(env_set_equal(
            &[u.clone(), u_again.clone()],
            std::slice::from_ref(&u)
        ));
        assert!(env_set_equal(
            std::slice::from_ref(&u),
            &[u.clone(), u_again.clone()]
        ));
        // Equal lengths but different multiplicities are still set-equal.
        assert!(env_set_equal(
            &[u.clone(), u_again.clone(), q.clone()],
            &[u.clone(), q.clone(), q.clone()]
        ));
        // A member missing on either side is unequal.
        assert!(!env_set_equal(
            &[u.clone(), u_again.clone()],
            &[u.clone(), q.clone()]
        ));
        assert!(env_set_equal(&[], &[]));
        assert!(!env_set_equal(&[], std::slice::from_ref(&u)));
    }
}
