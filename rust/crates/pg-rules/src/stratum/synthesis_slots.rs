//! Synthesis of a template's slots: the guided and generic slot walks and the word set they fill.

use crate::cache::RuleCache;
use crate::morph;
use crate::morph::affixed_non_head::{rule_takes_affixed_non_head, slot_fills, template_admits};
use crate::morph::analysis_syntactic::compound_gate;
use crate::observations::{CutCause, Decision, Recorder};
use crate::stats::StatsCollector;
use crate::stratum::slot_optional;
use crate::stratum::{FinalTemplateSynthesisPolicy, RuleInvocationRole, WordBudget};
use crate::trace::{NoopSink, TemplateSlotOutcome, TemplateSlotStatus, TraceHandle, TraceSink};
use crate::word::key::WordKey;
use crate::word::Word;
use crate::word_set::WordSet;
use pg_grammar_model::model::{
    CompoundingRuleDef, Grammar, MRuleId, MorphRuleDef, StratumId, TemplateId,
};
use rustc_hash::FxHashMap as HashMap;
use std::cell::RefCell;

/// Mirrors C#'s `SynthesisAffixTemplateRule.Apply` + `ApplySlots`: slots applied bottom-up, a
/// non-optional slot that produced nothing terminating the path. The **ungated** walk — every slot
/// rule applies unconditionally, unlike production's `guided_template_apply`, which confirms the
/// analysis first. Independent of lexicon state, so usable standalone; `cap` is its work cap.
pub fn synthesize_template(g: &Grammar, tid: TemplateId, input: &Word, cap: usize) -> Vec<Word> {
    let tmpl = &g.templates[tid.0 as usize];
    let mut out = WordSet::default();
    let apply = |g: &Grammar, rid: MRuleId, w: &Word| {
        morph::synthesize_with_policy_and_role(
            g,
            w,
            &g.mrules[rid.0 as usize],
            FinalTemplateSynthesisPolicy::default(),
            RuleInvocationRole::TemplateSlot,
        )
    };
    // Builds its own budget with none armed, so this entry point stays cap-only.
    let budget = WordBudget::without_reserve(cap);
    let _work_scope = budget.enter();
    synth_slots_generic(
        g,
        tmpl,
        input,
        0,
        &mut out,
        &apply,
        &crate::trace::NoopSink,
        tid,
        TraceHandle::DUMMY,
        &budget,
        None,
        false,
    );
    out.into_vec()
}

/// What the pending affix rule made of one template input, held while that input's templates run.
#[derive(Default)]
pub(super) struct PendingRuleCell(RefCell<Option<(Vec<Word>, usize)>>);

impl PendingRuleCell {
    // A reuse charges the steps of the first run, so the work cap cuts where it did.
    fn apply(&self, run: impl FnOnce() -> Vec<Word>) -> Vec<Word> {
        if let Some((outs, units)) = &*self.0.borrow() {
            return match crate::replay::charge_stored(*units) {
                Ok(()) => outs.clone(),
                Err(_) => Vec::new(),
            };
        }
        let budget = pg_fst::work::active_budget();
        let used = || budget.as_ref().map_or(0, |b| b.used());
        let before = used();
        let outs = run();
        if !pg_fst::work::stopped() {
            *self.0.borrow_mut() = Some((outs.clone(), used() - before));
        }
        outs
    }
}

/// `synthesize_template`'s structure, but each rule goes through `guided_synth` and the caller's work budget is shared.
#[allow(clippy::too_many_arguments)]
pub(super) fn guided_template_apply(
    g: &Grammar,
    stratum: StratumId,
    tid: TemplateId,
    input: &Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    budget: &WordBudget,
    policy: FinalTemplateSynthesisPolicy,
    pending_cell: Option<&PendingRuleCell>,
) -> Vec<Word> {
    let tmpl = &g.templates[tid.0 as usize];
    let mut out = WordSet::default();
    let mut observed_input;
    let input = if let Some(recorder) = trace.mode().recorder() {
        observed_input = input.clone();
        observed_input.trace = recorder.advance(input.trace);
        &observed_input
    } else {
        input
    };
    let apply = |g: &Grammar, rid: MRuleId, w: &Word| {
        let run = || {
            guided_synth(
                g,
                stratum,
                rid,
                w,
                cache,
                stats,
                trace,
                parent,
                policy,
                RuleInvocationRole::TemplateSlot,
            )
        };
        match pending_cell {
            Some(cell) if std::ptr::eq(w, input) && is_pending_affix(g, rid, w) => cell.apply(run),
            _ => run(),
        }
    };
    if trace.is_tracing() {
        let node_parent = input.trace.unwrap_or(parent);
        trace.begin_apply_template(node_parent, tid, input);
    }
    synth_slots_generic(
        g,
        tmpl,
        input,
        0,
        &mut out,
        &apply,
        trace,
        tid,
        parent,
        budget,
        (trace.is_tracing() && trace.captures_details()).then(Vec::new),
        true,
    );
    out.into_vec()
}

/// Fires `EndApplyTemplate` against `w`'s own resolved cursor, if tracing is on at all.
pub(super) fn end_apply_template(
    trace: &dyn TraceSink,
    tid: TemplateId,
    w: &Word,
    parent: TraceHandle,
    applied: bool,
    slot_outcomes: Option<&[TemplateSlotOutcome]>,
) {
    if trace.is_tracing() {
        let node_parent = w.trace.unwrap_or(parent);
        if let Some(slot_outcomes) = slot_outcomes.filter(|_| trace.captures_details()) {
            trace.end_apply_template_with_slots(node_parent, tid, w, applied, slot_outcomes);
        } else {
            trace.end_apply_template(node_parent, tid, w, applied);
        }
    }
}

/// Record `w` as abandoned by the ceiling that stopped the search, so a cut path is never silent.
pub(super) fn cut_synthesis(trace: &dyn TraceSink, budget: &WordBudget, w: &Word) {
    if let (Some(recorder), Some(cause)) = (trace.mode().recorder(), budget.cut_cause()) {
        recorder.record_terminal(
            w,
            Decision::Cut {
                cause,
                stratum: w.stratum,
            },
        );
    }
}

/// Bottom-up template traversal sharing its caller's work allowance.
#[allow(clippy::too_many_arguments)]
pub(super) fn synth_slots_generic<F>(
    g: &Grammar,
    tmpl: &pg_grammar_model::model::AffixTemplateDef,
    input: &Word,
    index: usize,
    out: &mut WordSet,
    apply: &F,
    trace: &dyn TraceSink,
    tid: TemplateId,
    parent: TraceHandle,
    budget: &WordBudget,
    mut slot_outcomes: Option<Vec<TemplateSlotOutcome>>,
    guided: bool,
) where
    F: Fn(&Grammar, MRuleId, &Word) -> Vec<Word>,
{
    if budget.synthesis_over_budget() {
        cut_synthesis(trace, budget, input);
        return;
    }
    let guided_pending = guided.then(|| {
        usize::try_from(input.mrule_app_index)
            .ok()
            .and_then(|idx| input.trail.rule(idx))
    });
    let mut i = index;
    while i < tmpl.slots.len() {
        if !pg_fst::work::consume() {
            cut_synthesis(trace, budget, input);
            return;
        }
        let slot = &tmpl.slots[i];
        // The slot's non-disjunctive `RuleBatch`, in the synthesis direction.
        let recorder = trace.mode().recorder();
        let mut seen: HashMap<WordKey, ()> = HashMap::default();
        let mut observed = recorder.map(|recorder| (recorder, HashMap::default()));
        for &rid in &slot.rules {
            if let Some(pending) = guided_pending {
                let matches = match pending {
                    Some(Some(cur)) => rid == cur,
                    Some(None) => matches!(g.mrules[rid.0 as usize], MorphRuleDef::Compounding(_)),
                    None => false,
                };
                if !matches {
                    continue;
                }
            }
            if budget.synthesis_over_budget() {
                cut_synthesis(trace, budget, input);
                return;
            }
            for mut w in apply(g, rid, input) {
                if w.track_rules() {
                    if let Some(crate::extras::FiredRule::Morphological { slot, .. }) =
                        w.extras.fired_rules_mut().last_mut()
                    {
                        *slot = Some((tid, i as u16));
                    }
                }
                let key = w.dedup_key();
                if let Some((recorder, seen)) = &mut observed {
                    use std::collections::hash_map::Entry;
                    match seen.entry(key) {
                        Entry::Occupied(retained) => {
                            recorder.merged(&w, *retained.get(), false);
                            continue;
                        }
                        Entry::Vacant(vacant) => {
                            vacant.insert(w.trace);
                        }
                    }
                } else if seen.insert(key, ()).is_some() {
                    continue;
                }
                let mut applied_outcomes = slot_outcomes.clone();
                if let Some(outcomes) = &mut applied_outcomes {
                    outcomes.push(TemplateSlotOutcome {
                        slot_index: i,
                        status: TemplateSlotStatus::Applied,
                        selected_rule: Some(rid),
                    });
                }
                synth_slots_generic(
                    g,
                    tmpl,
                    &w,
                    i + 1,
                    out,
                    apply,
                    trace,
                    tid,
                    parent,
                    budget,
                    applied_outcomes,
                    guided,
                );
            }
        }
        if budget.search_stopped() {
            cut_synthesis(trace, budget, input);
            return;
        }
        if !slot_optional(slot) {
            if let Some(recorder) = trace.mode().recorder() {
                if budget.search_stopped() {
                    cut_synthesis(trace, budget, input);
                } else {
                    recorder.record_at(
                        input,
                        Decision::RequiredSlotUnfilled {
                            template: tid,
                            slot: i,
                            analysis: false,
                        },
                    );
                }
            }
            if let Some(outcomes) = &mut slot_outcomes {
                outcomes.push(TemplateSlotOutcome {
                    slot_index: i,
                    status: TemplateSlotStatus::RequiredUnfilled,
                    selected_rule: None,
                });
                outcomes.extend(
                    (i + 1..tmpl.slots.len()).map(|not_reached| TemplateSlotOutcome {
                        slot_index: not_reached,
                        status: TemplateSlotStatus::NotReached,
                        selected_rule: None,
                    }),
                );
                outcomes.sort_by_key(|outcome| outcome.slot_index);
            }
            end_apply_template(trace, tid, input, parent, false, slot_outcomes.as_deref());
            return;
        }
        if let Some(outcomes) = &mut slot_outcomes {
            outcomes.push(TemplateSlotOutcome {
                slot_index: i,
                status: TemplateSlotStatus::OptionalSkipped,
                selected_rule: None,
            });
        }
        if let Some(recorder) = trace.mode().recorder() {
            if budget.search_stopped() {
                cut_synthesis(trace, budget, input);
            } else {
                recorder.record_at(
                    input,
                    Decision::OptionalSlotSkipped {
                        template: tid,
                        slot: i,
                        analysis: false,
                    },
                );
            }
        }
        i += 1;
    }
    if let Some(outcomes) = &mut slot_outcomes {
        outcomes.sort_by_key(|outcome| outcome.slot_index);
    }
    end_apply_template(trace, tid, input, parent, true, slot_outcomes.as_deref());
    let (at, inserted) = out.insert_with(input.dedup_key(), || input.clone());
    if !inserted {
        if let Some(recorder) = trace.mode().recorder() {
            recorder.merged(input, out.get(at).trace, false);
        }
    }
}

pub(super) fn insert_synthesis_word(
    out: &mut WordSet,
    word: Word,
    recorder: Option<&dyn Recorder>,
) {
    if let Some(recorder) = recorder {
        let key = word.dedup_key();
        let mut pending = Some(word);
        let (at, _) = out.insert_with(key, || pending.take().expect("word awaiting insertion"));
        if let Some(discarded) = pending {
            recorder.merged(&discarded, out.get(at).trace, false);
        }
    } else {
        out.insert(word);
    }
}

/// Whether two of `templates` list the affix rule `w` expects next; with fewer, a cell would copy a result nothing reads.
pub(super) fn templates_share_pending_rule(
    g: &Grammar,
    templates: &[TemplateId],
    w: &Word,
) -> bool {
    let pending = usize::try_from(w.mrule_app_index)
        .ok()
        .and_then(|at| w.trail.rule(at))
        .flatten();
    let Some(rid) = pending.filter(|&rid| is_pending_affix(g, rid, w)) else {
        return false;
    };
    let lists = |tid: &&TemplateId| {
        let slots = &g.templates[tid.0 as usize].slots;
        slots.iter().any(|slot| slot.rules.contains(&rid))
    };
    templates.iter().filter(lists).nth(1).is_some()
}

/// Whether `rid` is the affix rule `w` expects next. A compounding rule is not: its non-head search keeps its own tables.
fn is_pending_affix(g: &Grammar, rid: MRuleId, w: &Word) -> bool {
    usize::try_from(w.mrule_app_index).is_ok_and(|at| w.trail.rule(at) == Some(Some(rid)))
        && !matches!(g.mrules[rid.0 as usize], MorphRuleDef::Compounding(_))
}

// Synthesis stratum rule.

/// Guided single-rule synthesis confirms the analysis: a rule re-applies only as the word's current expected unapplication; `MaxApplicationCount` is not enforced (needs a per-word count this port lacks).
#[allow(clippy::too_many_arguments)]
pub(super) fn guided_synth(
    g: &Grammar,
    stratum: StratumId,
    id: MRuleId,
    w: &Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    if w.mrule_app_index < 0 {
        return Vec::new();
    }
    let idx = w.mrule_app_index as usize;
    let Some(pending) = w.trail.rule(idx) else {
        return Vec::new();
    };
    let is_compound = matches!(&g.mrules[id.0 as usize], MorphRuleDef::Compounding(_));
    let applicable = match pending {
        Some(cur) => cur == id,
        None => is_compound,
    };
    if !applicable {
        return Vec::new();
    }
    let _morph_time = stats.map(|stats| {
        stats.time_enter(
            crate::stats::ObjectKind::MorphRule,
            stratum,
            id.0,
            crate::stats::ALLOMORPH_NONE,
            crate::stats::Direction::Synthesis,
        )
    });
    // The synthesis-direction counterpart of `Analyzer::apply_one_mrule`'s ctx: this invocation is the confirm-pass reapplication of `id`.
    let mstats = stats.map(|stats| crate::stats::MRuleStatsCtx {
        stats,
        stratum,
        id,
        direction: crate::stats::Direction::Synthesis,
    });
    // Threaded INTO `synthesize_cached_traced` rather than applied after: it fires applied/not-applied events at its own internal gates and sets each output's `.trace`.
    let node_parent = w.trace.unwrap_or(parent);
    // A compounding rule that sets an affixed-non-head option (#905) first replays the non-head's own trail, so the member has its affixes when the rule compounds it.
    let with_affixed_non_head = if is_compound {
        affixed_non_head_variants(g, stratum, id, w, cache, stats, trace, parent, policy)
    } else {
        None
    };
    let synthesize = |word: &Word| {
        morph::synthesize_cached_traced_with_policy_and_role(
            g,
            id,
            word,
            &g.mrules[id.0 as usize],
            cache,
            mstats,
            trace,
            node_parent,
            policy,
            role,
        )
    };
    let mut outs: Vec<Word> = match with_affixed_non_head {
        None => synthesize(w),
        Some(variants) => variants.iter().flat_map(synthesize).collect(),
    };
    if pg_fst::work::stopped() {
        if let (Some(recorder), Some(cause)) = (trace.mode().recorder(), CutCause::active()) {
            recorder.record_terminal(
                w,
                Decision::Cut {
                    cause,
                    stratum: w.stratum,
                },
            );
        }
        return Vec::new();
    }
    for o in &mut outs {
        // C# `Word.MorphologicalRuleApplied` steps the index only while a rule is pending. A blocking output is a fresh seed already at -1, and stepping it to -2 made `is_word_valid` drop it (sillsdev/PanGloss#423). The non-head index steps for every compounding rule, as in C#.
        if o.mrule_app_index >= 0 {
            o.mrule_app_index -= 1;
        }
        if is_compound {
            // The trail's slot for a compound stays unspecified, so the rule that consumed this member is recorded on the member. Two compounding rules that join the same shapes then stay two words. C# merges them here (Morpher.GenerateWords seeds a null rule, Word.MorphologicalRuleApplied never writes `_mruleApps`, `ValueEquals` leaves the syntactic features out), so its generate loses a word that its own ParseWord accepts; PanGloss keeps it (confirmed by running C# at the pinned Machine; #1142).
            if let Some(member) = usize::try_from(w.non_head_app_index)
                .ok()
                .and_then(|at| o.non_heads_mut().get_mut(at))
            {
                member.trail.push(Some(id), None);
            }
            o.non_head_app_index -= 1;
        }
        if let Some(recorder) = trace.mode().recorder() {
            o.trace = recorder.advance(w.trace);
        }
        if o.track_rules() {
            o.extras
                .fired_rules_mut()
                .push(crate::extras::FiredRule::Morphological {
                    rule: id,
                    slot: None,
                });
        }
    }
    outs
}

/// For a compounding rule that lets its non-head carry affixes (#905, divergence 143) and a word whose current non-head still has unapplied rules: one copy of `w` per way the non-head's trail re-applies, each with the finished non-head in place. `None` leaves `w` to the ordinary path: the rule sets neither option, or its non-head is a bare root.
#[allow(clippy::too_many_arguments)]
fn affixed_non_head_variants(
    g: &Grammar,
    stratum: StratumId,
    id: MRuleId,
    w: &Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
) -> Option<Vec<Word>> {
    let MorphRuleDef::Compounding(rule) = &g.mrules[id.0 as usize] else {
        return None;
    };
    if !rule_takes_affixed_non_head(rule) {
        return rule.require_affixed_non_head.then(Vec::new);
    }
    let Some(nh) = w.current_non_head() else {
        return rule.require_affixed_non_head.then(Vec::new);
    };
    if nh.mrule_app_index < 0 {
        return rule.require_affixed_non_head.then(Vec::new);
    }
    let at = w.non_head_app_index as usize;
    let mut member = nh.clone();
    member.set_track_rules(w.track_rules());
    let finished = finished_members(
        g, stratum, rule, member, cache, stats, trace, parent, policy,
    );
    Some(
        finished
            .into_iter()
            .map(|member| {
                let mut with = w.clone();
                record_member_rules(g, stratum, &member, &mut with);
                with.non_heads_mut()[at] = member;
                with
            })
            .collect(),
    )
}

/// The ways `member`, an affixed non-head with its rules still to re-apply, comes out finished as a non-head of `rule`.
#[allow(clippy::too_many_arguments)]
fn finished_members(
    g: &Grammar,
    stratum: StratumId,
    rule: &CompoundingRuleDef,
    member: Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
) -> Vec<Word> {
    let mut seen = rustc_hash::FxHashSet::default();
    let mut finished = Vec::new();
    let mut current = vec![member];
    while !current.is_empty() {
        let mut next = Vec::new();
        for member in current {
            if member.mrule_app_index < 0 {
                // The rule's non-head productivity restriction is tested on the finished member, as its required part of speech is in synthesis.
                if !compound_gate(None, &rule.non_head_prod_restrictions_mpr, &member.mpr) {
                    continue;
                }
                if seen.insert(member.dedup_key()) {
                    finished.push(member);
                }
                continue;
            }
            if !pg_fst::work::consume() {
                return Vec::new();
            }
            let Some(Some(rid)) = member.trail.rule(member.mrule_app_index as usize) else {
                continue;
            };
            let role = match &g.mrules[rid.0 as usize] {
                MorphRuleDef::AffixProcess(def) if def.is_template_rule => {
                    RuleInvocationRole::TemplateSlot
                }
                _ => RuleInvocationRole::Ordinary,
            };
            // Entering a template: as on a word, ONE template must take the rules and also have its required syntactic features (its part of speech) unify with the word as it stands, or the candidate does not apply.
            if role == RuleInvocationRole::TemplateSlot {
                let entering = usize::try_from(member.mrule_app_index + 1)
                    .ok()
                    .and_then(|i| member.trail.rule(i))
                    .flatten()
                    .is_none_or(|prev| {
                        !matches!(
                            &g.mrules[prev.0 as usize],
                            MorphRuleDef::AffixProcess(def) if def.is_template_rule
                        )
                    });
                if entering && !template_admits(g, stratum, &member) {
                    continue;
                }
            }
            next.extend(guided_synth(
                g, stratum, rid, &member, cache, stats, trace, parent, policy, role,
            ));
        }
        current = next;
    }
    finished
}

/// Whether synthesis can finish `member` as a non-head of `rule`. The replay reads nothing but the member, so one that fails here fails in every word it is put in; the more permissive final-template policy is asked, so nothing the word's own policy lets through is refused.
pub(crate) fn member_can_finish(
    g: &Grammar,
    stratum: StratumId,
    rule: &CompoundingRuleDef,
    member: &Word,
    cache: &RuleCache,
) -> bool {
    let policy = FinalTemplateSynthesisPolicy::default();
    let none = TraceHandle::DUMMY;
    finished_members(
        g,
        stratum,
        rule,
        member.clone(),
        cache,
        None,
        &NoopSink,
        none,
        policy,
    )
    .iter()
    .any(|member| {
        let required = g.fs_interner.get(rule.non_head_required_syn_fs);
        pg_featstruct::is_unifiable(required, &member.syn_fs)
    })
}

/// Appends the rules the finished non-head `member` re-applied, with the template slot each filled, to the word taking it in: they fired before the compound rule does.
fn record_member_rules(g: &Grammar, stratum: StratumId, member: &Word, into: &mut Word) {
    if !into.track_rules() {
        return;
    }
    let mut fired = member.fired_rules().to_vec();
    let rules: Vec<MRuleId> = fired
        .iter()
        .filter_map(|f| match f {
            crate::extras::FiredRule::Morphological { rule, .. } => Some(*rule),
            crate::extras::FiredRule::Phonological { .. } => None,
        })
        .collect();
    if let Some((tid, fills)) = slot_fills(g, stratum, member, &rules) {
        let slots = fired.iter_mut().filter_map(|f| match f {
            crate::extras::FiredRule::Morphological { slot, .. } => Some(slot),
            crate::extras::FiredRule::Phonological { .. } => None,
        });
        for (slot, fill) in slots.zip(fills) {
            *slot = fill.map(|at| (tid, at));
        }
    }
    into.extras.fired_rules_mut().extend(fired);
}

#[cfg(test)]
mod pending_rule_cell_tests {
    use super::PendingRuleCell;
    use pg_fst::work::WorkBudget;

    #[test]
    fn a_reuse_runs_nothing_and_charges_the_first_run_again() {
        let budget = WorkBudget::new(100);
        let _scope = budget.enter();
        let cell = PendingRuleCell::default();
        let mut runs = 0;
        for _ in 0..3 {
            cell.apply(|| {
                runs += 1;
                assert!(pg_fst::work::consume());
                assert!(pg_fst::work::consume());
                Vec::new()
            });
        }
        assert_eq!((runs, budget.used()), (1, 6));
    }
}
