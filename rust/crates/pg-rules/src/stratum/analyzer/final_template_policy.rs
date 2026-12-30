//! The final-template policy as the analyzer applies it: which templates a word may enter and what state a rule application leaves.

use super::StratumAnalyzer;
use crate::observations::{Decision, TemplateClause};
use crate::stratum::slot_optional;
use crate::stratum::{RuleInvocationRole, RuleRef};
use crate::word::{FinalTemplateState, Word};
use pg_featstruct::is_unifiable;
use pg_grammar_model::model::TemplateId;

#[inline]
pub(super) fn analysis_state_after_mrule(
    role: RuleInvocationRole,
    is_realizational: bool,
) -> FinalTemplateState {
    match (role, is_realizational) {
        (_, true) | (RuleInvocationRole::TemplateSlot, false) => FinalTemplateState::None,
        (RuleInvocationRole::Ordinary, false) => FinalTemplateState::NonTemplate,
    }
}

impl StratumAnalyzer<'_, '_, '_, '_, '_, '_> {
    pub(super) fn partial_lookahead(&self) -> &crate::partial_lookahead::PartialRuleLookAhead {
        match self.cache {
            Some(cache) => cache.partial_lookahead(),
            None => self
                .fallback_partial_lookahead
                .get_or_init(|| crate::partial_lookahead::PartialRuleLookAhead::build(self.g)),
        }
    }

    /// True when `input` owes a partial rule that neither this stratum nor any synthesis-earlier stratum can unapply.
    pub(super) fn owes_impossible_partial(&self, input: &Word) -> bool {
        input.flags.needs_partial()
            && !self
                .partial_lookahead()
                .may_unapply(self.g, self.stratum_id, &input.shape)
    }

    /// True when a final template follows a non-template rule under `owe_partial`.
    pub(super) fn is_after_non_template(&self, tid: TemplateId, input: &Word) -> bool {
        self.policy.owe_partial
            && self.g.templates[tid.0 as usize].is_final
            && input.flags.final_template_state == crate::word::FinalTemplateState::NonTemplate
    }

    /// under `refine`, no partial rule of the stratum can still be undone from this word, so it is not partial when the rule after a final template runs in synthesis.
    pub(super) fn refine_applies(&self, input: &Word) -> bool {
        if !self.policy.refine {
            return false;
        }
        let reach = self.policy.partial_pos_reach;
        let reachable = match input.syn_fs.get(self.g.syn_features.pos) {
            Some(pg_featstruct::FeatureValue::Symbolic(bits)) => bits.0 & reach != 0,
            _ => reach != 0,
        };
        !reachable
    }

    /// Name the template this path did not enter, so a route the grammar offers but the word cannot take is never silent.
    pub(super) fn record_template_ineligible(
        &self,
        tid: TemplateId,
        input: &Word,
        clause: TemplateClause,
    ) {
        if let Some(recorder) = self.trace_mode.recorder() {
            recorder.record_at(
                input,
                Decision::TemplateIneligible {
                    template: tid,
                    clause,
                    analysis: true,
                },
            );
        }
    }

    /// The template's admission gates in `AnalysisAffixTemplateRule.Apply` order, recording their stats.
    pub(super) fn template_admits(&self, tid: TemplateId, input: &Word) -> bool {
        if !self.rule_admitted(RuleRef::Template(tid)) {
            return false;
        }
        let tmpl = &self.g.templates[tid.0 as usize];
        // A required slot whose rules are all excluded leaves the template no path to an output; tracing keeps the walk for its events.
        if !self.trace_mode.is_tree()
            && tmpl
                .slots
                .iter()
                .any(|slot| !slot_optional(slot) && self.slot_fully_excluded(slot))
        {
            return false;
        }
        // In mixed strata, reject final templates before required-FS admission and slot walking.
        let owed_impossible = self.policy.owe_partial
            && input.flags.final_template_state == crate::word::FinalTemplateState::NonTemplate
            && tmpl.is_final
            && !self
                .partial_lookahead()
                .may_unapply(self.g, self.stratum_id, &input.shape);
        if (self.policy.enforce || self.refine_applies(input) || owed_impossible)
            && input.flags.final_template_state == crate::word::FinalTemplateState::NonTemplate
            && tmpl.is_final
        {
            if let Some(stats) = self.stats {
                stats.record_final_template_skipped(
                    self.stratum_id,
                    crate::stats::Direction::Analysis,
                );
            }
            self.record_template_ineligible(tid, input, TemplateClause::FinalPolicy);
            return false;
        }
        if let Some(stats) = self.stats {
            stats.record_template_entry(self.stratum_id, crate::stats::Direction::Analysis);
        }
        let req = self.g.fs_interner.get(tmpl.required_syn_fs);
        if !is_unifiable(&input.syn_fs, req) {
            self.record_template_ineligible(tid, input, TemplateClause::Syntactic);
            return false;
        }
        if let Some(stats) = self.stats {
            stats.record_template_admitted(self.stratum_id, crate::stats::Direction::Analysis);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stratum::FinalTemplateAnalysisPolicy;

    #[test]
    fn policy_defaults_to_pruning_off() {
        let policy = FinalTemplateAnalysisPolicy::default();
        assert!(!policy.enforce);
        assert!(!policy.all_templates_final);
    }

    #[test]
    fn analysis_state_uses_the_actual_invocation_role() {
        assert_eq!(
            analysis_state_after_mrule(RuleInvocationRole::Ordinary, false),
            FinalTemplateState::NonTemplate
        );
        assert_eq!(
            analysis_state_after_mrule(RuleInvocationRole::TemplateSlot, false),
            FinalTemplateState::None
        );
    }

    #[test]
    fn realizational_rules_clear_the_analysis_state_in_either_role() {
        assert_eq!(
            analysis_state_after_mrule(RuleInvocationRole::Ordinary, true),
            FinalTemplateState::None
        );
        assert_eq!(
            analysis_state_after_mrule(RuleInvocationRole::TemplateSlot, true),
            FinalTemplateState::None
        );
    }
}
