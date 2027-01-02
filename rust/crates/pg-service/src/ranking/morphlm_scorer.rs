//! `MorphLmScorer` (`CandidateScorer` adapter) and Phase-2 batch suggestion reranking (ADR 0038).

use std::sync::Arc;

use pg_parse::WordAnalysis;

use super::morphlm::MorphLmRuntime;
use super::morphlm_score::{
    apply_bayes_lift, median_of_sorted, MorphLmScoringConfig, MAX_LM_NATS, MAX_OOV_ROOT_NLL,
};
use super::scorer::{
    CachedSuggestFeatures, CandidateScorer, PredictFeatures, StemScorer, SuggestFeatures,
    SuggestScore, SuggestSearchPolicy,
};
use super::{SignalStore, WeightedLinearScorer};
use crate::cost_table::UNIT;
use crate::ops::suggest::{ScoringBasis, SuggestWeightsUsed, Suggestion};

pub(super) fn deadline_or_cancelled(bounds: &crate::bounds::Bounds) -> bool {
    matches!(
        bounds.stop_now(0),
        Some(crate::StopReason::Cancelled | crate::StopReason::Deadline)
    ) || bounds.remaining_time().is_some_and(|r| r.is_zero())
}

/// Reranks Phase-1 grammar suggestions with a single masked-context backbone pass (when context is set); returns `false` if skipped.
pub(crate) fn rerank_morphlm_suggestions(
    suggestions: &mut [Suggestion],
    readings_by_idx: &[&[WordAnalysis]],
    base: &WeightedLinearScorer,
    runtime: &MorphLmRuntime,
    lm_units_per_nat: f64,
    signals: &SignalStore<'_>,
    bounds: &crate::bounds::Bounds,
) -> bool {
    rerank_morphlm_suggestions_with_config(
        suggestions,
        readings_by_idx,
        base,
        runtime,
        lm_units_per_nat,
        MorphLmScoringConfig::default(),
        signals,
        bounds,
    )
}

/// Reranks Phase-1 grammar suggestions with explicit `MorphLmScoringConfig` (affix heads, Bayes lift, entropy gate, temperature).
#[allow(clippy::too_many_arguments)]
pub(crate) fn rerank_morphlm_suggestions_with_config(
    suggestions: &mut [Suggestion],
    readings_by_idx: &[&[WordAnalysis]],
    base: &WeightedLinearScorer,
    runtime: &MorphLmRuntime,
    lm_units_per_nat: f64,
    scoring: MorphLmScoringConfig,
    signals: &SignalStore<'_>,
    bounds: &crate::bounds::Bounds,
) -> bool {
    if lm_units_per_nat <= 0.0
        || !lm_units_per_nat.is_finite()
        || suggestions.is_empty()
        || deadline_or_cancelled(bounds)
    {
        return false;
    }
    let scoring = scoring.sanitized();
    let eligible: Vec<usize> = suggestions
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| {
            // Include vouched-only candidates (not word splits) so they impute cohort median instead of 0.
            let is_vouched_only = !s.from_grammar && s.source.is_some();
            if s.from_override
                || s.kind == crate::ops::suggest::SuggestionKind::Script
                || (!s.from_grammar && !is_vouched_only)
            {
                return None;
            }
            Some(idx)
        })
        .collect();
    if eligible.is_empty() || deadline_or_cancelled(bounds) {
        return false;
    }
    let empty_readings: &[WordAnalysis] = &[];
    let reading_slices: Vec<&[WordAnalysis]> = eligible
        .iter()
        .map(|&idx| readings_by_idx.get(idx).copied().unwrap_or(empty_readings))
        .collect();
    let context = signals.context();
    let (nlls, g_ent) = match context.target_idx {
        Some(target) if target < context.sentence_tokens.len() => runtime
            .score_readings_batch_scored_ctx(
                context.sentence_tokens,
                target,
                &reading_slices,
                scoring,
                Some(bounds),
            ),
        _ => {
            let mut out = Vec::with_capacity(reading_slices.len());
            let mut g_sum = 0.0f64;
            let mut g_cnt = 0usize;
            for readings in &reading_slices {
                if deadline_or_cancelled(bounds) {
                    return false;
                }
                match runtime.score_readings_scored(readings, scoring) {
                    Some((nll, g)) => {
                        out.push(Some(nll));
                        g_sum += g;
                        g_cnt += 1;
                    }
                    None => out.push(None),
                }
            }
            let g = if g_cnt > 0 {
                g_sum / (g_cnt as f64)
            } else {
                1.0
            };
            (out, g)
        }
    };
    let use_bayes = scoring.bayes_lift_alpha > 0.0;
    let bg_nlls: Vec<Option<f64>> = if use_bayes {
        reading_slices
            .iter()
            .map(|r| base.word_shape_nll(r, signals))
            .collect()
    } else {
        vec![None; reading_slices.len()]
    };
    let bg_fallback = if use_bayes {
        let mut finite_bg: Vec<f64> = bg_nlls
            .iter()
            .filter_map(|opt| opt.filter(|v| v.is_finite()))
            .collect();
        finite_bg.sort_by(f64::total_cmp);
        median_of_sorted(&finite_bg).unwrap_or(0.0)
    } else {
        0.0
    };
    let lifted: Vec<Option<f64>> = nlls
        .iter()
        .zip(bg_nlls.iter())
        .map(|(nll, bg)| {
            nll.filter(|v| v.is_finite())
                .map(|v| apply_bayes_lift(v, *bg, scoring.bayes_lift_alpha, bg_fallback))
        })
        .collect();
    let mut finite_nlls: Vec<f64> = lifted
        .iter()
        .filter_map(|opt| opt.filter(|v| v.is_finite()))
        .collect();
    if finite_nlls.is_empty() {
        return false;
    }
    finite_nlls.sort_by(f64::total_cmp);
    let min_nll = finite_nlls[0];
    let fallback_nll = median_of_sorted(&finite_nlls).unwrap_or(MAX_OOV_ROOT_NLL);
    let eff_weight = lm_units_per_nat * g_ent.clamp(0.0, 1.0);
    for (idx, nll) in eligible.into_iter().zip(lifted) {
        let eff_nll = nll.filter(|v| v.is_finite()).unwrap_or(fallback_nll);
        // Subtract cohort min NLL so best-LM stays at 0 and edit-1 isn't pushed past edit2_offset.
        let delta_nll = (eff_nll - min_nll).clamp(0.0, MAX_LM_NATS);
        let lm_penalty = (delta_nll * eff_weight * (UNIT as f64))
            .round()
            .min(f64::from(u32::MAX)) as u64;
        if lm_penalty == 0 {
            continue;
        }
        let s = &mut suggestions[idx];
        let rescored = base.rerank_cached_with_lm_penalty(
            &CachedSuggestFeatures {
                word: &s.word,
                kind: s.kind,
                edits: s.edits,
                base_cost_units: s.base_cost_units,
                script_swapped: !s.changes.is_empty(),
                from_grammar: s.from_grammar,
                source: s.source,
                readings: readings_by_idx.get(idx).copied().unwrap_or(empty_readings),
            },
            s.penalty_units,
            lm_penalty,
            signals,
        );
        s.cost_units = rescored.cost_units;
        s.penalty_units = rescored.penalty_units;
    }
    base.sort_suggest(suggestions);
    true
}

/// `CandidateScorer` layering an optional `MorphLmRuntime` on `WeightedLinearScorer` (no-op at `lm_units_per_nat == 0.0`).
#[derive(Clone)]
pub struct MorphLmScorer {
    base: WeightedLinearScorer,
    runtime: Arc<MorphLmRuntime>,
    lm_units_per_nat: f64,
    scoring: MorphLmScoringConfig,
}

impl std::fmt::Debug for MorphLmScorer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MorphLmScorer")
            .field("base", &self.base)
            .field("runtime", &self.runtime)
            .field("lm_units_per_nat", &self.lm_units_per_nat)
            .field("scoring", &self.scoring)
            .finish()
    }
}

impl MorphLmScorer {
    /// Wraps `base` with `runtime` using default `lm_units_per_nat = 0.0` (zero score delta until configured).
    pub fn new(base: WeightedLinearScorer, runtime: Arc<MorphLmRuntime>) -> Self {
        Self {
            base,
            runtime,
            lm_units_per_nat: super::DEFAULT_LM_UNITS_PER_NAT,
            scoring: MorphLmScoringConfig::default(),
        }
    }

    /// Sets the LM penalty weight in edit `UNIT`s per nat of negative log-likelihood.
    pub fn with_lm_units_per_nat(mut self, lm_units_per_nat: f64) -> Self {
        self.lm_units_per_nat = if lm_units_per_nat.is_finite() && lm_units_per_nat > 0.0 {
            lm_units_per_nat
        } else {
            0.0
        };
        self
    }

    /// Sets sanitized `MorphLmScoringConfig` (affix heads, Bayes lift, entropy gate, temperature).
    pub fn with_scoring_config(mut self, scoring: MorphLmScoringConfig) -> Self {
        self.scoring = scoring.sanitized();
        self
    }

    /// Returns the active sanitized `MorphLmScoringConfig`.
    pub fn scoring_config(&self) -> MorphLmScoringConfig {
        self.scoring
    }

    /// Returns the underlying `WeightedLinearScorer`.
    pub fn base(&self) -> &WeightedLinearScorer {
        &self.base
    }

    /// Returns the attached `MorphLmRuntime`.
    pub fn runtime(&self) -> &Arc<MorphLmRuntime> {
        &self.runtime
    }

    fn max_lm_penalty_swing(&self) -> f64 {
        if self.lm_units_per_nat > 0.0 && self.lm_units_per_nat.is_finite() {
            let max_nats = self.scoring.single_candidate_max_nats();
            (max_nats * self.lm_units_per_nat * (UNIT as f64))
                .ceil()
                .min(f64::from(u32::MAX))
        } else {
            0.0
        }
    }

    // No cohort here: `g_ent` is context-only (`pos_logits`), and lift shifts by `alpha * MAX_LM_NATS` to stay monotonic.
    fn lm_penalty_units(&self, readings: &[WordAnalysis], signals: &SignalStore<'_>) -> u64 {
        if self.lm_units_per_nat <= 0.0 || readings.is_empty() {
            return 0;
        }
        let context = signals.context();
        let scored = match context.target_idx {
            Some(target) if target < context.sentence_tokens.len() => self
                .runtime
                .score_readings_ctx_scored(context.sentence_tokens, target, readings, self.scoring),
            _ => self.runtime.score_readings_scored(readings, self.scoring),
        };
        let Some((nll, g_ent)) = scored else {
            return 0;
        };
        let shifted = if self.scoring.bayes_lift_alpha > 0.0 {
            let bg = self.base.word_shape_nll(readings, signals);
            let lifted = apply_bayes_lift(nll, bg, self.scoring.bayes_lift_alpha, 0.0);
            lifted + self.scoring.bayes_lift_alpha * MAX_LM_NATS
        } else {
            nll
        };
        let max_nats = self.scoring.single_candidate_max_nats();
        let eff_weight = self.lm_units_per_nat * g_ent.clamp(0.0, 1.0);
        (shifted.clamp(0.0, max_nats) * eff_weight * (UNIT as f64))
            .round()
            .min(f64::from(u32::MAX)) as u64
    }
}

impl CandidateScorer for MorphLmScorer {
    fn weights_used(&self) -> SuggestWeightsUsed {
        self.base.weights_used()
    }

    fn uses_document(&self) -> bool {
        self.base.uses_document()
    }

    fn uses_word_shape_signals(&self) -> bool {
        self.base.uses_word_shape_signals() || self.lm_units_per_nat > 0.0
    }

    fn needs_readings(&self) -> bool {
        self.lm_units_per_nat > 0.0
    }

    fn wants_document_class_probabilities(&self) -> bool {
        self.base.wants_document_class_probabilities()
    }

    fn flat_edit_costs(&self) -> Option<[u64; 4]> {
        self.base.flat_edit_costs()
    }

    fn cheapest_flat_edit(&self) -> u64 {
        self.base.cheapest_flat_edit()
    }

    fn surface_prior_hint(&self, word: &str, signals: &SignalStore<'_>) -> f64 {
        self.base.surface_prior_hint(word, signals)
    }

    fn max_prior_bonus(&self, signals: &SignalStore<'_>) -> f64 {
        self.base.max_prior_bonus(signals)
    }

    fn max_frequency_swing(&self, signals: &SignalStore<'_>) -> f64 {
        let base_swing = self.base.max_frequency_swing(signals);
        let lm_swing = self.max_lm_penalty_swing();
        if lm_swing == 0.0 {
            base_swing
        } else {
            base_swing + lm_swing
        }
    }

    fn suggest_policy(&self, signals: &SignalStore<'_>) -> SuggestSearchPolicy {
        let mut policy = self.base.suggest_policy(signals);
        if self.lm_units_per_nat > 0.0 {
            policy.has_dynamic_signals = true;
            policy.stages_strictly_ordered = false;
        }
        policy
    }

    fn score_suggest(
        &self,
        features: &SuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let base_score = self.base.score_suggest(features, signals);
        if matches!(features.origin, super::CandidateOrigin::Vouched(_))
            || features.kind == crate::ops::suggest::SuggestionKind::Script
        {
            return base_score;
        }
        let lm_penalty = self.lm_penalty_units(features.readings, signals);
        if lm_penalty == 0 {
            return base_score;
        }
        SuggestScore {
            cost_units: base_score.cost_units.saturating_add(lm_penalty),
            base_cost_units: base_score.base_cost_units,
            penalty_units: base_score.penalty_units.saturating_add(lm_penalty),
            log_prob: base_score.log_prob,
        }
    }

    fn rescore_suggest_with_penalty(
        &self,
        features: &SuggestFeatures<'_>,
        penalty_units: u64,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        if self.lm_units_per_nat > 0.0
            && !matches!(features.origin, super::CandidateOrigin::Vouched(_))
            && features.kind != crate::ops::suggest::SuggestionKind::Script
            && !features.readings.is_empty()
        {
            // Separate LM from TRNG so TRNG stays clamped by maxCost while LM remains unclamped.
            let lm_penalty = self.lm_penalty_units(features.readings, signals);
            let trng_penalty = penalty_units.saturating_sub(lm_penalty);
            let base = self
                .base
                .rescore_suggest_with_penalty(features, trng_penalty, signals);
            return SuggestScore {
                cost_units: base.cost_units.saturating_add(lm_penalty),
                base_cost_units: base.base_cost_units,
                penalty_units: base.penalty_units.saturating_add(lm_penalty),
                log_prob: base.log_prob,
            };
        }
        self.base
            .rescore_suggest_with_penalty(features, penalty_units, signals)
    }

    fn rerank_cached_suggest(
        &self,
        cached: &CachedSuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let base_score = self.base.rerank_cached_suggest(cached, signals);
        if !cached.from_grammar || cached.kind == crate::ops::suggest::SuggestionKind::Script {
            return base_score;
        }
        let lm_penalty = self.lm_penalty_units(cached.readings, signals);
        if lm_penalty == 0 {
            return base_score;
        }
        SuggestScore {
            cost_units: base_score.cost_units.saturating_add(lm_penalty),
            base_cost_units: base_score.base_cost_units,
            penalty_units: base_score.penalty_units.saturating_add(lm_penalty),
            log_prob: base_score.log_prob,
        }
    }

    fn sort_suggest(&self, suggestions: &mut [Suggestion]) {
        self.base.sort_suggest(suggestions);
    }

    fn sort_costed_edit1(&self, suggestions: &mut [Suggestion]) {
        self.base.sort_costed_edit1(suggestions);
    }

    fn scoring_basis(&self, signals: &SignalStore<'_>) -> ScoringBasis {
        ScoringBasis {
            morph_lm: self.lm_units_per_nat > 0.0,
            ..self.base.scoring_basis(signals)
        }
    }

    fn stems_use_document_shape(&self) -> bool {
        self.base.stems_use_document_shape()
    }

    fn prepare_stems<'a>(&'a self, signals: &'a SignalStore<'a>) -> Box<dyn StemScorer + 'a> {
        self.base.prepare_stems(signals)
    }

    fn score_predict(&self, features: &PredictFeatures<'_>, signals: &SignalStore<'_>) -> u64 {
        let base_cost = self.base.score_predict(features, signals);
        base_cost.saturating_add(self.lm_penalty_units(features.readings, signals))
    }
}
