use super::analysis_syntactic::{record_syn_gate, synth_syn_fs};
use super::synthesis_process::synth_process_allomorph;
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
    let (segs, node_of) = segs_of(g, table, &word.shape, true);
    let mut output = Vec::new();
    // Indices already applied in this loop, recorded on each output morph before the producing index is added.
    let mut applied: Vec<u16> = Vec::new();
    let mut reached: u32 = 0;
    let recorded = word.current_recorded_allomorph();
    let last = recorded.and_then(|id| rule.allomorphs.iter().position(|a| a.id == id));
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if last.is_some_and(|last| i > last) {
            break;
        }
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
        // Recompiled per call, deliberately: see `synthesize`'s doc.
        let Ok((fst, names)) = compile_parts(g, table, &allo.lhs, "p", true) else {
            continue;
        };
        let matched = synth_process_allomorph(
            g,
            table,
            word,
            rule.morpheme,
            &rule.obligatory_features,
            (!clitic).then_some(rule.is_partial()),
            true,
            allo,
            &segs,
            &node_of,
            &new_syn,
            &fst,
            &names,
            &applied,
        );
        let is_match = matched.is_some();
        record_mrule_reach(
            mstats,
            i as u32,
            segs.len() as u64,
            u64::from(is_match),
            &mut reached,
        );
        if let Some(w) = matched {
            if recorded.is_none_or(|id| id == allo.id) {
                output.push(w);
            }
            applied.push(i as u16);
            // Disjunctive-allomorph break: stop after the first match unless this allomorph is environment/syn-constrained or free-fluctuates with the next one.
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

#[inline]
fn recorded_skip_enabled() -> bool {
    #[cfg(test)]
    {
        recorded_skip_probe::enabled()
    }
    #[cfg(not(test))]
    {
        true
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

    let recorded = word.current_recorded_allomorph();
    let last = recorded.and_then(|id| rule.allomorphs.iter().position(|a| a.id == id));
    // Output is only the recorded allomorph, so if it is absent or gated out the earlier ones only block; no run spends work, observed or not.
    let skippable = recorded.is_some()
        && recorded_skip_enabled()
        && last.is_none_or(|k| {
            let allo = &rule.allomorphs[k];
            mpr_gate_reason(g, &allo.required_mpr, &allo.excluded_mpr, &word.mpr, None).is_some()
        });
    let observed = !matches!(mode, TraceMode::Off) || mstats.is_some() || word.collect_partials();
    if skippable && !observed {
        #[cfg(test)]
        recorded_skip_probe::note_skip();
        return Vec::new();
    }
    // An observer still sees every event of the skipped runs, while the work total stays what the unobserved parse spends.
    let _suspended = skippable
        .then(pg_fst::work::active_budget)
        .flatten()
        .map(|budget| budget.suspend());
    let table = crate::cache::owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
    let (segs, node_of) = segs_of(g, table, &word.shape, true);
    let mut output = Vec::new();
    let mut applied: Vec<u16> = Vec::new();
    let mut reached: u32 = 0;
    for (i, allo) in rule.allomorphs.iter().enumerate() {
        if last.is_some_and(|last| i > last) {
            break;
        }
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
                    crate::partials::RejectingObject::Allomorph(allo.id),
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
        #[cfg(test)]
        recorded_skip_probe::note_fst_run();
        let _allo_time = mstats.map(|m| m.time_allomorph(i));
        let matched = synth_process_allomorph(
            g,
            table,
            word,
            rule.morpheme,
            &rule.obligatory_features,
            (!clitic).then_some(rule.is_partial()),
            true,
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
                if recorded.is_none_or(|id| id == allo.id) {
                    if mode.is_tree() {
                        w.trace =
                            Some(trace.morphological_rule_applied(parent, mrid, i as i32, &w));
                    }
                    output.push(w);
                } else if mode.is_tree() {
                    trace.morphological_rule_not_applied(
                        parent,
                        mrid,
                        i as i32,
                        word,
                        FailureReason::AllomorphNotApplicable,
                    );
                }
                applied.push(i as u16);
                // Disjunctive-allomorph break — see `synth_affix`'s twin site.
                let next_free_fluctuates = rule
                    .allomorphs
                    .get(i + 1)
                    .is_some_and(|next| free_fluctuates_with(g, allo, next));
                if !next_free_fluctuates
                    && allo.environments.is_empty()
                    && g.fs_interner.get(allo.required_syn_fs).is_empty()
                {
                    if let Some(blocked) = recorded.filter(|_| last.is_some_and(|k| k > i)) {
                        record_synthesis_allomorph_blocked(trace, parent, word, blocked, allo.id);
                    }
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
