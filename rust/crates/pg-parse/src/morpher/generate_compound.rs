//! Validation and seed replay for `WordAnalysis::compound_plan` (#905, #1662).

use std::collections::BTreeSet;

use super::generate::{
    queue_rule, resolve_morpheme, AnalysisStop, MorphemeOwner, Queueing, TracedWords,
};
use super::*;
use crate::{CompoundPlan, NonHeadPlan};

/// Checks every index, owner, and compounding-slot count in `plan` against `g` and `wa`.
pub fn validate_compound_plan(
    g: &Grammar,
    wa: &WordAnalysis,
    plan: &CompoundPlan,
) -> Result<(), &'static str> {
    if wa.morpheme_ids.is_empty()
        || wa.root_morpheme_index < 0
        || wa.root_morpheme_index as usize >= wa.morpheme_ids.len()
    {
        return Err("stored analysis has no valid root morpheme");
    }
    if plan.non_heads.is_empty() {
        return Err("compound plan has no non-heads");
    }
    for nh in &plan.non_heads {
        validate_non_head(g, nh)?;
    }
    let mut compounding_slots = 0usize;
    for slot in &plan.head_rules {
        match slot {
            None => compounding_slots += 1,
            Some(r) => {
                let Some(def) = usize::try_from(*r).ok().and_then(|i| g.mrules.get(i)) else {
                    return Err("compound plan references an out-of-range head rule");
                };
                if matches!(def, MorphRuleDef::Compounding(_)) {
                    compounding_slots += 1;
                }
            }
        }
    }
    if compounding_slots != plan.non_heads.len() {
        return Err("compound plan compounding-slot count does not match non-heads");
    }
    Ok(())
}

fn validate_non_head(g: &Grammar, nh: &NonHeadPlan) -> Result<(), &'static str> {
    let root_owner = usize::try_from(nh.root_allomorph_id)
        .ok()
        .and_then(|i| g.allomorph_owners.get(i));
    if !matches!(root_owner, Some(AllomorphOwner::Root(_, _))) {
        return Err("compound plan non-head root allomorph does not resolve to a lexical entry");
    }
    for step in &nh.rules {
        let rule = usize::try_from(step.rule_id)
            .ok()
            .and_then(|i| g.mrules.get(i));
        if !matches!(rule, Some(MorphRuleDef::AffixProcess(_))) {
            return Err("compound plan non-head rule is not an affix process rule");
        }
        if let Some(allo_id) = step.allomorph_id {
            let owner = usize::try_from(allo_id)
                .ok()
                .and_then(|i| g.allomorph_owners.get(i));
            if !matches!(owner, Some(AllomorphOwner::Affix(MRuleId(r), _)) if *r == step.rule_id) {
                return Err(
                    "compound plan non-head allomorph does not belong to its recorded rule",
                );
            }
        }
    }
    Ok(())
}

/// Picks the head root allomorph, preferring one not already claimed by a non-head.
fn pick_head_allomorph(
    g: &Grammar,
    wa: &WordAnalysis,
    plan: &CompoundPlan,
    root_morpheme: MorphemeId,
    root_entry: LexEntryId,
) -> Option<AllomorphId> {
    let matches: Vec<u32> = wa
        .morph_occurrences
        .iter()
        .filter(|o| o.morpheme_id == root_morpheme.0)
        .filter(|o| {
            usize::try_from(o.allomorph_id)
                .ok()
                .and_then(|i| g.allomorph_owners.get(i))
                .is_some_and(
                    |owner| matches!(owner, AllomorphOwner::Root(e, _) if *e == root_entry),
                )
        })
        .map(|o| o.allomorph_id)
        .collect();
    if matches.is_empty() {
        return None;
    }
    let mut unused = matches.clone();
    for nh in &plan.non_heads {
        if let Some(pos) = unused.iter().position(|&a| a == nh.root_allomorph_id) {
            unused.remove(pos);
        }
    }
    Some(AllomorphId(unused.first().copied().unwrap_or(matches[0])))
}

impl Morpher {
    fn populate_compound_seed(&self, seed: &mut Word, plan: &CompoundPlan) {
        let g = self.g.as_ref();
        for slot in &plan.head_rules {
            match slot {
                None => seed.morphological_rule_unapplied(false, None),
                Some(r) => match g.mrules[*r as usize] {
                    MorphRuleDef::Compounding(_) => {
                        seed.morphological_rule_unapplied(false, Some(MRuleId(*r)));
                    }
                    MorphRuleDef::AffixProcess(_) | MorphRuleDef::Realizational(_) => {
                        queue_rule(g, seed, MRuleId(*r), Queueing::Outermost);
                    }
                },
            }
        }
        for nh_plan in &plan.non_heads {
            let mut nh = self
                .build_allomorph_seed(AllomorphId(nh_plan.root_allomorph_id), FeatureStruct::EMPTY);
            for step in &nh_plan.rules {
                nh.trail.push(
                    Some(MRuleId(step.rule_id)),
                    step.allomorph_id.map(AllomorphId),
                );
            }
            nh.mrule_app_index = nh.trail.len() as i32 - 1;
            seed.non_head_unapplied(nh);
        }
    }

    pub(super) fn generate_compound_plan(
        &self,
        wa: &WordAnalysis,
        plan: &CompoundPlan,
        stop: &AnalysisStop,
        words: &mut BTreeSet<String>,
        cut: &mut Option<TracedStopReason>,
    ) {
        let g = self.g.as_ref();
        if validate_compound_plan(g, wa, plan).is_err() {
            return;
        }
        let root_idx = wa.root_morpheme_index as usize;
        let head_seeds: Vec<Word> = if let Some(root) = &wa.supplied_root {
            let Some(seed) = self.supplied_root_seed(root.to_data()) else {
                return;
            };
            vec![seed]
        } else {
            let root_morpheme = MorphemeId(wa.morpheme_ids[root_idx]);
            let Some(MorphemeOwner::Root(root_entry)) = resolve_morpheme(g, root_morpheme) else {
                return;
            };
            if let Some(allo) = pick_head_allomorph(g, wa, plan, root_morpheme, root_entry) {
                vec![self.build_allomorph_seed(allo, FeatureStruct::EMPTY)]
            } else {
                (0..g.entries[root_entry.0 as usize].allomorphs.len())
                    .map(|idx| self.build_root_seed(root_entry, idx, FeatureStruct::EMPTY))
                    .collect()
            }
        };
        for mut seed in head_seeds {
            if stop.reached().is_some() {
                return;
            }
            self.populate_compound_seed(&mut seed, plan);
            self.synthesize_until(seed, stop, words, cut);
        }
    }

    pub(super) fn generate_compound_plan_traced(
        &self,
        wa: &WordAnalysis,
        plan: &CompoundPlan,
        trace: &TreeTraceSink,
    ) -> Result<TracedSynthesisOutcome, String> {
        let g = self.g.as_ref();
        validate_compound_plan(g, wa, plan).map_err(str::to_string)?;
        let root_idx = wa.root_morpheme_index as usize;
        let mut seed = if let Some(root) = &wa.supplied_root {
            self.supplied_root_seed(root.to_data())
                .ok_or_else(|| "supplied root could not be segmented".to_string())?
        } else {
            let root_morpheme = MorphemeId(wa.morpheme_ids[root_idx]);
            let Some(MorphemeOwner::Root(root_entry)) = resolve_morpheme(g, root_morpheme) else {
                return Err("stored analysis root does not resolve to a lexical entry".to_string());
            };
            let Some(allo) = pick_head_allomorph(g, wa, plan, root_morpheme, root_entry) else {
                if wa
                    .morph_occurrences
                    .iter()
                    .any(|o| o.morpheme_id == root_morpheme.0)
                {
                    return Err(
                        "stored analysis root allomorph belongs to a different lexical entry"
                            .to_string(),
                    );
                }
                return Err("stored analysis has no root allomorph occurrence".to_string());
            };
            self.build_allomorph_seed(allo, FeatureStruct::EMPTY)
        };
        self.populate_compound_seed(&mut seed, plan);
        let root = if trace.is_tracing() {
            trace.generate_words()
        } else {
            TraceHandle::DUMMY
        };
        let budget = pg_rules::stratum::WordBudget::without_reserve(self.work_cap)
            .with_timeout(self.word_timeout);
        let _work_scope = budget.enter();
        let generated = self.synthesis_pipeline_traced(
            seed,
            trace,
            root,
            &budget,
            None,
            FinalTemplateSynthesisPolicy {
                always_enforce: self.always_enforce_final_templates,
            },
        );
        let mut found = TracedWords::new();
        let mut renderer_notes = BTreeSet::new();
        self.collect_valid_traced_surfaces(generated, trace, &mut found, &mut renderer_notes);
        let surfaces: BTreeSet<String> = found.into_values().flatten().collect();
        let incomplete_reason = if budget.capped() {
            Some("synthesis work cap reached")
        } else if budget.timed_out() {
            Some("synthesis timed out")
        } else {
            None
        };
        Ok(TracedSynthesisOutcome {
            surfaces: surfaces.into_iter().collect(),
            incomplete_reason,
            renderer_notes: renderer_notes.into_iter().collect(),
        })
    }
}
