//! Stratum synthesis: the morphological rules and templates a stratum applies to a word, and the checks that decide whether a word still owes the stratum a rule.

use super::synthesis_slots::{cut_synthesis, guided_template_apply, PendingRuleCell};
use super::synthesis_slots::{guided_synth, insert_synthesis_word, templates_share_pending_rule};
use crate::cache::RuleCache;
use crate::cascade::Cascade;
use crate::observations::{Decision, Recorder, TemplateClause};
use crate::stats::StatsCollector;
use crate::stratum::{FinalTemplateSynthesisPolicy, RuleInvocationRole, WordBudget};
use crate::trace::{TraceHandle, TraceSink};
use crate::word::Word;
use crate::word_set::WordSet;
use pg_featstruct::{is_unifiable, subsumes, subtract};
use pg_grammar_model::model::{
    AllomorphId, AllomorphOwner, Grammar, MRuleId, MorphRuleDef, MorphRuleOrder, StratumId,
};

/// The ascending indices in `rules` that `guided_synth` could confirm `w` with: the trail's pending rule, or any compounding rule for an unspecified slot.
pub(super) fn trail_positions(g: &Grammar, rules: &[MRuleId], w: &Word) -> Vec<usize> {
    let Some(pending) = usize::try_from(w.mrule_app_index)
        .ok()
        .and_then(|idx| w.trail.rule(idx))
    else {
        return Vec::new();
    };
    rules
        .iter()
        .enumerate()
        .filter(|&(_, &id)| match pending {
            Some(cur) => cur == id,
            None => matches!(g.mrules[id.0 as usize], MorphRuleDef::Compounding(_)),
        })
        .map(|(i, _)| i)
        .collect()
}

/// The stratum whose `mrules` list or affix-template slots contain `id`; a linear scan is fine since only a few final candidates use it.
pub(super) fn owning_stratum(g: &Grammar, id: MRuleId) -> Option<StratumId> {
    for (si, sd) in g.strata.iter().enumerate() {
        if sd.mrules.contains(&id) {
            return Some(StratumId(si as u8));
        }
        for &tid in &sd.templates {
            if !pg_fst::work::consume() {
                return None;
            }
            for slot in &g.templates[tid.0 as usize].slots {
                if slot.rules.contains(&id) {
                    return Some(StratumId(si as u8));
                }
            }
        }
    }
    None
}

/// The word still has a pending unapplied rule belonging to `stratum`, so it left without finishing; a null pending slot's stratum comes from the pending non-head unless a later stratum holds a compounding rule that may consume it.
pub(super) fn has_remaining_rules_from_stratum(g: &Grammar, w: &Word, stratum: StratumId) -> bool {
    if w.mrule_app_index < 0 {
        return false;
    }
    let idx = w.mrule_app_index as usize;
    match w.trail.rule(idx) {
        Some(Some(cur)) => owning_stratum(g, cur) == Some(stratum),
        Some(None) => {
            w.current_non_head().map(|nh| nh.stratum) == Some(stratum)
                && !has_later_compounding_rule(g, stratum)
        }
        None => false,
    }
}

fn has_later_compounding_rule(g: &Grammar, stratum: StratumId) -> bool {
    g.strata.iter().skip(stratum.0 as usize + 1).any(|sd| {
        sd.mrules
            .iter()
            .any(|id| matches!(g.mrules[id.0 as usize], MorphRuleDef::Compounding(_)))
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn synth_apply_mrules(
    g: &Grammar,
    stratum: StratumId,
    sd: &pg_grammar_model::model::StratumDef,
    admitted: Option<&[bool]>,
    input: &Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    budget: &WordBudget,
    policy: FinalTemplateSynthesisPolicy,
) -> Vec<Word> {
    if budget.synthesis_over_budget() {
        cut_synthesis(trace, budget, input);
        return Vec::new();
    }
    let key = |w: &Word| w.dedup_key();
    // A selector-excluded rule never matches a trail; only a compounding rule can match an unspecified slot, so it stays.
    let rules: Vec<MRuleId> = sd
        .mrules
        .iter()
        .copied()
        .filter(|id| {
            admitted.is_none_or(|a| {
                a[id.0 as usize] || matches!(g.mrules[id.0 as usize], MorphRuleDef::Compounding(_))
            })
        })
        .collect();
    let apply_rule = |i: usize, w: &Word| -> Vec<Word> {
        if budget.synthesis_over_budget() {
            cut_synthesis(trace, budget, w);
            return Vec::new();
        }
        guided_synth(
            g,
            stratum,
            rules[i],
            w,
            cache,
            stats,
            trace,
            parent,
            policy,
            RuleInvocationRole::Ordinary,
        )
    };
    let casc = Cascade::new(true, usize::MAX).with_rule_work_owner(
        stats,
        stratum,
        &rules,
        crate::stats::Direction::Synthesis,
    );
    let n = rules.len();
    // Only the rule the trail expects next can confirm a word, so only its position is attempted.
    let positions = |w: &Word| trail_positions(g, &rules, w);
    // Synthesis mrules are in declaration order — no reverse, unlike analysis.
    let cascade_out = match sd.mrule_order {
        MorphRuleOrder::Linear => casc.linear_at(input.clone(), &positions, &apply_rule, &key),
        MorphRuleOrder::Unordered => casc.combination_at(
            n,
            input.clone(),
            &positions,
            &|_, _, _| (),
            &|i, w, &()| apply_rule(i, w),
            &key,
        ),
    };
    let mut result = Vec::new();
    let _cascade_memory = cascade_out.memory;
    for w in cascade_out.words {
        if !pg_fst::work::consume() {
            cut_synthesis(trace, budget, &w);
            return Vec::new();
        }
        // A final word yields directly; otherwise run templates on it.
        if w.flags.is_last_applied_rule_final == Some(true) {
            result.push(w);
        } else {
            result.extend(synth_apply_templates(
                g, stratum, sd, admitted, &w, cache, stats, trace, parent, budget, policy,
            ));
        }
    }
    result
}

/// Whether `word`'s root *entry* (distinct from `Word::flags.is_partial`) is flagged partial; the guessed-root arm is load-bearing since indexing `allomorph_owners` with the guessed sentinel panics.
pub(super) fn root_is_partial(g: &Grammar, word: &Word) -> bool {
    match word.root_allomorph {
        Some(allo) if allo == AllomorphId::GUESSED => match word.root_runtime() {
            Some(crate::word::RuntimeRoot::Guessed(gr)) => {
                g.entries[gr.pattern_entry.0 as usize].is_partial()
            }
            Some(crate::word::RuntimeRoot::Supplied(_)) | None => false,
        },
        Some(allo) => match g.allomorph_owners[allo.0 as usize] {
            AllomorphOwner::Root(le, _) => g.entries[le.0 as usize].is_partial(),
            AllomorphOwner::Affix(..) => false,
        },
        None => false,
    }
}

/// Walks the root's family (if any) in document order for the most specific applicable relative, swapping in against `best`'s CURRENT (possibly already-swapped) FS, never the original `input`; a guessed root returns unchanged, faithfully (C#'s fabrication never sets a family either).
pub(super) fn choose_inflectional_stem(
    g: &Grammar,
    input: &Word,
    recorder: Option<&dyn Recorder>,
) -> Word {
    let Some(root_id) = input.root_allomorph else {
        return input.clone();
    };
    if root_id == AllomorphId::GUESSED {
        return input.clone();
    }
    let AllomorphOwner::Root(le, _) = g.allomorph_owners[root_id.0 as usize] else {
        return input.clone();
    };
    let Some(family) = g.entries[le.0 as usize].family else {
        return input.clone();
    };
    if input.real_fs.is_empty() {
        return input.clone();
    }

    let mut best = input.clone();
    for &rel in &g.families[family.0 as usize].entries {
        if rel == le {
            continue;
        }
        let rel_entry = &g.entries[rel.0 as usize];
        if g.morphemes[rel_entry.morpheme.0 as usize].stratum != input.stratum {
            continue;
        }
        let rel_syn = g.fs_interner.get(rel_entry.syn_fs);
        if !is_unifiable(&input.real_fs, rel_syn) || !subsumes(&best.syn_fs, rel_syn) {
            continue;
        }
        let remainder = subtract(rel_syn, &best.syn_fs);
        if !remainder.is_empty() && is_unifiable(&input.real_fs, &remainder) {
            let parent = best.trace;
            best = crate::morph::seed_from_entry(g, rel, input.real_fs.clone());
            best.set_collect_partials(input.collect_partials());
            best.set_track_rules(input.track_rules());
            if let Some(recorder) = recorder {
                best.trace = recorder.advance(parent);
            }
        }
    }
    best
}

#[allow(clippy::too_many_arguments)]
pub(super) fn synth_apply_templates(
    g: &Grammar,
    stratum: StratumId,
    sd: &pg_grammar_model::model::StratumDef,
    admitted: Option<&[bool]>,
    input: &Word,
    cache: &RuleCache,
    stats: Option<&StatsCollector>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    budget: &WordBudget,
    policy: FinalTemplateSynthesisPolicy,
) -> Vec<Word> {
    if budget.synthesis_over_budget() {
        cut_synthesis(trace, budget, input);
        return Vec::new();
    }
    // The realizational/syntactic unifiability check returns early BEFORE `choose_inflectional_stem` runs, against the word as handed in.
    if !is_unifiable(&input.real_fs, &input.syn_fs) {
        return Vec::new();
    }
    // Shadowed so every use below reads the POST-swap word.
    let recorder = trace.mode().recorder();
    let input = choose_inflectional_stem(g, input, recorder);
    let input = &input;
    let in_key = input.dedup_key();
    let mut out = WordSet::default();
    // The root does not change across templates, so this check is hoisted out of the loop.
    let root_partial = root_is_partial(g, input);
    let mut applicable = false;
    let mut unique_applicable = None;
    // An observer or a statistics run sees every application, so neither shares one.
    let pending_cell = (!trace.is_tracing()
        && recorder.is_none()
        && stats.is_none()
        && templates_share_pending_rule(g, &sd.templates, input))
    .then(PendingRuleCell::default);
    for &tid in &sd.templates {
        if !pg_fst::work::consume() {
            cut_synthesis(trace, budget, input);
            return Vec::new();
        }
        let tmpl = &g.templates[tid.0 as usize];
        let req = g.fs_interner.get(tmpl.required_syn_fs);
        let syntactic_eligible = is_unifiable(&input.syn_fs, req);
        if !syntactic_eligible || root_partial {
            if let Some(recorder) = recorder {
                recorder.record_at(
                    input,
                    Decision::TemplateIneligible {
                        template: tid,
                        clause: if syntactic_eligible {
                            TemplateClause::PartialRoot
                        } else {
                            TemplateClause::Syntactic
                        },
                        analysis: false,
                    },
                );
            }
            continue;
        }
        unique_applicable = if applicable { None } else { Some(tid) };
        applicable = true;
        for w in guided_template_apply(
            g,
            stratum,
            tid,
            input,
            cache,
            stats,
            trace,
            parent,
            budget,
            policy,
            pending_cell.as_ref(),
        ) {
            let final_flag = w.flags.is_partial() || tmpl.is_final;
            let mut w = w;
            w.flags.is_last_applied_rule_final = Some(final_flag);
            insert_synthesis_word(&mut out, w, recorder);
        }
    }
    // No template output: pass the input through UNLESS it is non-partial AND some template was applicable, else a templateless stratum would skip the mrule recursion below entirely.
    if out.is_empty() {
        if input.flags.is_partial() || !applicable {
            let mut w = input.clone();
            // PORT-CORRESPONDENCE: `SynthesisAffixTemplatesRule.Apply` closes the passthrough only when some template was applicable.
            if applicable {
                w.flags.is_last_applied_rule_final = Some(true);
            }
            out.insert(w);
        } else {
            match trace.mode() {
                crate::trace::TraceMode::Tree => {
                    let node_parent = input.trace.unwrap_or(parent);
                    trace.applicable_templates_not_applied(
                        node_parent,
                        stratum,
                        input,
                        unique_applicable,
                    );
                }
                crate::trace::TraceMode::Observe(recorder) if !budget.search_stopped() => {
                    recorder.record_at(
                        input,
                        Decision::ApplicableTemplatesNotApplied {
                            stratum,
                            template: unique_applicable,
                        },
                    );
                }
                crate::trace::TraceMode::Observe(_) => cut_synthesis(trace, budget, input),
                _ => {}
            }
        }
    }

    match sd.mrule_order {
        MorphRuleOrder::Linear => {}
        MorphRuleOrder::Unordered => {
            // For each changed template output, including the passthrough above when present, also run the mrules on it.
            let templated: Vec<Word> = out.iter().cloned().collect();
            for t in templated {
                if !pg_fst::work::consume() {
                    cut_synthesis(trace, budget, &t);
                    return Vec::new();
                }
                if t.dedup_key() != in_key {
                    for m in synth_apply_mrules(
                        g, stratum, sd, admitted, &t, cache, stats, trace, parent, budget, policy,
                    ) {
                        insert_synthesis_word(&mut out, m, recorder);
                    }
                }
            }
        }
    }

    out.into_vec()
}
