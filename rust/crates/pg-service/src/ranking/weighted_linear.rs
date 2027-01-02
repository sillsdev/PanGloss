//! Default [`WeightedLinearScorer`] driven by `pangloss-suggest-weights/v1` (`default.toml`) and fixed stem weights.

use std::collections::HashMap;
use std::sync::Arc;

use pg_lexicon::StemShape;
use pg_parse::WordAnalysis;

use super::scorer::{
    CachedSuggestFeatures, CandidateOrigin, CandidateScorer, PredictFeatures, StemFeatures,
    StemScorer, SuggestFeatures, SuggestScore, SuggestSearchPolicy,
};
use super::SignalStore;
use crate::cost_table::UNIT;
use crate::ops::suggest::{ScoringBasis, SuggestWeightsUsed, Suggestion, SuggestionKind};
use crate::suggest_weights::SuggestWeights;

/// Weights of a `stems` `(stem, class)` row score, in nats, tuned on held-out roots.
pub(crate) struct StemWeights {
    /// Per morpheme in the reading: more affixes cost more.
    pub morpheme: f64,
    /// Per nat of class rarity, `-ln` of the class's share of the grammar's entries.
    pub class: f64,
    /// Per nat of `-ln P(stem)` under the model of the grammar's roots.
    pub shape: f64,
    /// Added when the whole word is the stem; negative favours a word that is itself a root.
    pub whole_word: f64,
    /// The roots at which the shape model counts half: its weight is scaled by `roots / (roots + this)`.
    pub shape_half_roots: f64,
    /// Added to the morpheme weight, times the square of the share of the shape model not yet earned, so a grammar with few roots orders by morpheme count first.
    pub few_roots_morpheme: f64,
    /// Per nat of `-ln P(affixes | class)` under loaded counts, at least 0 so that `lower_bound` and `order_row` stay sound with it left out.
    pub affix: f64,
    /// The order pairs are tried in under a cap (`order`): weight of the stem's whole cost under the root model.
    pub order_shape: f64,
    /// Weight of the stem's cost per character, so a long stem is not tried last only for its length.
    pub order_per_char: f64,
    /// Added when the whole word is the stem.
    pub order_whole_word: f64,
}

impl StemWeights {
    pub(crate) const FIXED: Self = Self {
        morpheme: 6.0,
        class: 0.5,
        shape: 2.0,
        whole_word: -2.5,
        shape_half_roots: 100.0,
        few_roots_morpheme: 100.0,
        affix: 0.0,
        order_shape: 0.5,
        order_per_char: 8.0,
        order_whole_word: -10.0,
    };

    /// The weights (#1401) when word-shape counts are loaded: the affixes' own odds take over part of the flat morpheme price.
    pub(crate) const COUNTED: Self = Self {
        morpheme: 4.5,
        class: 1.0,
        shape: 3.0,
        whole_word: -6.0,
        affix: 1.25,
        ..Self::FIXED
    };
}

/// Default versioned linear scorer driven by `default.toml` for `suggest`/`predict` and `StemWeights` for `stems`.
#[derive(Debug, Clone)]
pub struct WeightedLinearScorer {
    weights: Arc<SuggestWeights>,
    /// Optional override for `stems` live-document class blend weight; `None` reads `weights.frequency.document_weight`.
    stem_doc_weight_override: Option<f64>,
}

impl WeightedLinearScorer {
    /// Creates a scorer backed by `weights`.
    pub fn new(weights: Arc<SuggestWeights>) -> Self {
        Self {
            weights,
            stem_doc_weight_override: None,
        }
    }

    /// Creates a scorer backed by the built-in `weights/default.toml`.
    pub fn default_scorer() -> Self {
        Self::new(Arc::clone(SuggestWeights::default_weights()))
    }

    /// Returns a shared `'static` default scorer backed by `weights/default.toml`.
    #[cfg(test)]
    pub(crate) fn default_static() -> &'static Self {
        static DEFAULT: std::sync::OnceLock<WeightedLinearScorer> = std::sync::OnceLock::new();
        DEFAULT.get_or_init(Self::default_scorer)
    }

    /// Creates a scorer with an explicit `stems` document-blend weight override (used by tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn with_stem_document_weight(
        weights: Arc<SuggestWeights>,
        document_weight: f64,
    ) -> Self {
        Self {
            weights,
            stem_doc_weight_override: Some(document_weight),
        }
    }

    /// Returns the underlying `SuggestWeights`.
    pub fn weights(&self) -> &SuggestWeights {
        &self.weights
    }

    fn effective_stem_doc_weight(&self) -> f64 {
        self.stem_doc_weight_override
            .unwrap_or(self.weights.frequency.document_weight)
    }

    /// Re-scores a cached `suggest` candidate with TRNG `penalty_units` clamped to `max_cost` and `lm_penalty_units` added unclamped.
    #[cfg(feature = "morphlm")]
    pub(crate) fn rerank_cached_with_lm_penalty(
        &self,
        cached: &CachedSuggestFeatures<'_>,
        trng_penalty_units: u64,
        lm_penalty_units: u64,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let base = self.rerank_cached_with_penalty(cached, trng_penalty_units, signals);
        if lm_penalty_units == 0 || cached.kind == SuggestionKind::Script {
            return base;
        }
        SuggestScore {
            cost_units: base.cost_units.saturating_add(lm_penalty_units),
            base_cost_units: base.base_cost_units,
            penalty_units: base.penalty_units.saturating_add(lm_penalty_units),
            log_prob: base.log_prob,
        }
    }

    fn cached_surface_shift(
        &self,
        cached: &CachedSuggestFeatures<'_>,
        signals: &SignalStore<'_>,
        max_bonus: u64,
    ) -> u64 {
        if cached.kind == SuggestionKind::Script {
            max_bonus
        } else if !cached.from_grammar && cached.source.is_some() {
            self.vouched_surface_shift(
                cached.word,
                cached.kind,
                cached.edits,
                cached.base_cost_units,
                signals,
                max_bonus,
            )
        } else {
            let bonus = self.surface_word_bonus(cached.word, signals);
            max_bonus.saturating_sub(bonus)
        }
    }

    /// Re-scores a cached `suggest` candidate with an explicit `penalty_units` and identical clamping.
    #[cfg(feature = "morphlm")]
    pub(crate) fn rerank_cached_with_penalty(
        &self,
        cached: &CachedSuggestFeatures<'_>,
        penalty_units: u64,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let max_bonus = self.max_surface_word_bonus(signals);
        let shift = self.cached_surface_shift(cached, signals, max_bonus);
        if penalty_units == 0 && shift == 0 {
            return SuggestScore {
                cost_units: cached.base_cost_units,
                base_cost_units: cached.base_cost_units,
                penalty_units: 0,
                log_prob: None,
            };
        }
        let cost = self
            .weights
            .clamp_penalty(
                cached.base_cost_units,
                cached.kind,
                cached.edits,
                signals.max_cost_units(),
                cached.script_swapped,
                penalty_units,
            )
            .saturating_add(shift);
        SuggestScore {
            cost_units: cost,
            base_cost_units: cached.base_cost_units,
            penalty_units,
            log_prob: None,
        }
    }

    fn raw_word_shape_prob(
        &self,
        readings: &[WordAnalysis],
        signals: &SignalStore<'_>,
    ) -> Option<f64> {
        if readings.is_empty() {
            return None;
        }
        let (p_train, p_doc) = signals.word_probabilities(readings)?;
        let w = self.weights.frequency.document_weight;
        let p = match (p_train, p_doc) {
            (Some(pt), Some(pd)) => Some((1.0 - w) * pt + w * pd),
            (Some(pt), None) => Some(pt),
            (None, Some(pd)) => Some(pd),
            (None, None) => None,
        }?;
        (p > 0.0 && p.is_finite()).then_some(p)
    }

    /// Blended `TRNG` + document word-shape NLL (`-ln P(word)`) for Bayes context lift, independent of `units_per_nat`.
    #[cfg(feature = "morphlm")]
    pub(crate) fn word_shape_nll(
        &self,
        readings: &[WordAnalysis],
        signals: &SignalStore<'_>,
    ) -> Option<f64> {
        self.raw_word_shape_prob(readings, signals)
            .map(|p| (-p.ln()).max(0.0))
    }

    /// The word's probability under the word-shape counts, blended by the document weight; `None` without one.
    fn word_prior(&self, readings: &[WordAnalysis], signals: &SignalStore<'_>) -> Option<f64> {
        if !self.weights.counts_weigh() {
            return None;
        }
        self.raw_word_shape_prob(readings, signals)
    }

    fn frequency_penalty(&self, readings: &[WordAnalysis], signals: &SignalStore<'_>) -> u64 {
        self.penalty_of(self.word_prior(readings, signals))
    }

    fn penalty_of(&self, prior: Option<f64>) -> u64 {
        prior.map_or(0, |prob| {
            ((-prob.ln()).max(0.0) * self.weights.frequency.units_per_nat)
                .round()
                .min(f64::from(u32::MAX)) as u64
        })
    }

    /// True when static attested surface-word counts participate in scoring.
    pub(crate) fn uses_attested_word_counts(&self) -> bool {
        let w = self.weights.frequency.attested_word_weight;
        w.is_finite() && w > 0.0
    }

    /// True when open-document word-shape counts participate in scoring.
    pub(crate) fn uses_word_shape_document(&self) -> bool {
        self.weights.uses_word_shape_document()
    }

    /// True when raw open-document surface-word counts participate in scoring.
    pub(crate) fn uses_doc_word_counts(&self) -> bool {
        self.weights.uses_doc_word_counts()
    }

    /// True when bounded IDF-gated open-document recency participates in scoring.
    pub(crate) fn uses_doc_recency(&self) -> bool {
        self.weights.uses_doc_recency()
    }

    fn raw_surface_word_bonus(
        &self,
        attested_count: u32,
        doc_count: u32,
        gated_recency: f64,
    ) -> f64 {
        let mut bonus = 0.0;
        let attested_w = self.weights.frequency.attested_word_weight;
        if attested_w.is_finite() && attested_w > 0.0 && attested_count > 0 {
            // `ln(1 + ln(1 + count))` matches the Layer-1 `train_wf` compression.
            bonus += attested_w * f64::from(attested_count).ln_1p().ln_1p();
        }
        let doc_w = self.weights.frequency.doc_word_weight;
        if doc_w.is_finite() && doc_w > 0.0 && doc_count > 0 {
            bonus += doc_w * f64::from(doc_count).ln_1p();
        }
        let recency_w = self.weights.frequency.doc_recency_weight;
        if recency_w.is_finite()
            && recency_w > 0.0
            && gated_recency.is_finite()
            && gated_recency > 0.0
        {
            bonus += recency_w * gated_recency.clamp(0.0, 1.0);
        }
        bonus
    }

    fn surface_word_bonus(&self, word: &str, signals: &SignalStore<'_>) -> u64 {
        let attested_count = if self.uses_attested_word_counts() {
            signals.attested_word_count(word)
        } else {
            0
        };
        let doc_count = if self.uses_doc_word_counts() {
            signals.doc_word_count(word)
        } else {
            0
        };
        let gated_recency = if self.uses_doc_recency() {
            signals.doc_recency_score(word)
        } else {
            0.0
        };
        let raw_bonus = self.raw_surface_word_bonus(attested_count, doc_count, gated_recency);
        Self::bonus_to_units(raw_bonus)
    }

    fn doc_only_surface_word_bonus(&self, word: &str, signals: &SignalStore<'_>) -> u64 {
        let doc_count = if self.uses_doc_word_counts() {
            signals.doc_word_count(word)
        } else {
            0
        };
        let gated_recency = if self.uses_doc_recency() {
            signals.doc_recency_score(word)
        } else {
            0.0
        };
        Self::bonus_to_units(self.raw_surface_word_bonus(0, doc_count, gated_recency))
    }

    fn bonus_to_units(bonus: f64) -> u64 {
        if !bonus.is_finite() || bonus <= 0.0 {
            0
        } else {
            (bonus * UNIT as f64).round().min(f64::from(u32::MAX)) as u64
        }
    }

    // Vouched words earn doc-only bonus clamped to their scaled edit cost so 0-edit fixes stay dominant.
    fn vouched_surface_shift(
        &self,
        word: &str,
        kind: SuggestionKind,
        edits: u8,
        base_cost_units: u64,
        signals: &SignalStore<'_>,
        max_bonus: u64,
    ) -> u64 {
        if kind == SuggestionKind::Script || edits == 0 {
            return max_bonus;
        }
        let doc_bonus = self.doc_only_surface_word_bonus(word, signals);
        let cap = self
            .weights
            .vouched_edit_portion(kind, edits)
            .min(base_cost_units);
        max_bonus.saturating_sub(doc_bonus.min(cap))
    }

    /// Monotone `.ceil()` upper bound on [`Self::surface_word_bonus`] across `signals`; shifting grammar scores by `max_bonus - bonus` prevents `saturating_sub` collapse to `0`.
    pub(crate) fn max_surface_word_bonus(&self, signals: &SignalStore<'_>) -> u64 {
        let attested_count = if self.uses_attested_word_counts() {
            signals.max_attested_word_count()
        } else {
            0
        };
        let doc_count = if self.uses_doc_word_counts() {
            signals.max_doc_word_count()
        } else {
            0
        };
        let max_gated_recency = if self.uses_doc_recency()
            && signals.has_doc_recency()
            && signals.has_attested_word_counts()
        {
            1.0
        } else {
            0.0
        };
        let bonus = self.raw_surface_word_bonus(attested_count, doc_count, max_gated_recency);
        if !bonus.is_finite() || bonus <= 0.0 {
            0
        } else {
            (bonus * UNIT as f64).ceil().min(f64::from(u32::MAX)) as u64
        }
    }
}

impl Default for WeightedLinearScorer {
    fn default() -> Self {
        Self::default_scorer()
    }
}

impl CandidateScorer for WeightedLinearScorer {
    fn weights_used(&self) -> SuggestWeightsUsed {
        self.weights.used()
    }

    fn uses_document(&self) -> bool {
        self.weights.uses_document()
    }

    fn uses_word_shape_signals(&self) -> bool {
        self.weights.counts_weigh()
    }

    fn stems_use_document_shape(&self) -> bool {
        self.weights.counts_weigh() && self.effective_stem_doc_weight() > 0.0
    }

    fn scoring_basis(&self, signals: &SignalStore<'_>) -> ScoringBasis {
        let shape = self.weights.counts_weigh();
        ScoringBasis {
            training_shape: shape && signals.has_training_shape(),
            word_counts: self.uses_attested_word_counts() && signals.has_attested_word_counts(),
            document_shape: shape && signals.has_document_shape(),
            document_words: (self.uses_doc_word_counts() && signals.has_doc_word_counts())
                || (self.uses_doc_recency()
                    && signals.has_doc_recency()
                    && signals.has_attested_word_counts()),
            morph_lm: false,
        }
    }

    fn wants_document_class_probabilities(&self) -> bool {
        self.effective_stem_doc_weight() > 0.0
    }

    fn flat_edit_costs(&self) -> Option<[u64; 4]> {
        (!self.weights.edits_are_flat()).then_some(self.weights.edit)
    }

    fn cheapest_flat_edit(&self) -> u64 {
        self.weights.cheapest_flat_edit()
    }

    fn surface_prior_hint(&self, word: &str, signals: &SignalStore<'_>) -> f64 {
        let attested_count = if self.uses_attested_word_counts() {
            signals.attested_word_count(word)
        } else {
            0
        };
        let doc_count = if self.uses_doc_word_counts() {
            signals.doc_word_count(word)
        } else {
            0
        };
        let gated_recency = if self.uses_doc_recency() {
            signals.doc_recency_score(word)
        } else {
            0.0
        };
        let bonus = self.raw_surface_word_bonus(attested_count, doc_count, gated_recency);
        if !bonus.is_finite() || bonus <= 0.0 {
            0.0
        } else {
            (bonus * UNIT as f64).min(f64::from(u32::MAX))
        }
    }

    fn max_prior_bonus(&self, signals: &SignalStore<'_>) -> f64 {
        self.max_surface_word_bonus(signals) as f64
    }

    fn max_frequency_swing(&self, signals: &SignalStore<'_>) -> f64 {
        let max_bonus = self.max_prior_bonus(signals);
        if self.weights.counts_weigh() && signals.has_word_shape_counts() {
            let Some(max_cost) = signals.max_cost_units() else {
                return f64::INFINITY;
            };
            let max_penalty = self
                .weights
                .ceiling(SuggestionKind::Edit, 0, max_cost, false)
                .saturating_sub(self.weights.score(SuggestionKind::Edit, 0, 0, false))
                as f64;
            max_bonus + max_penalty
        } else {
            max_bonus
        }
    }

    fn suggest_policy(&self, signals: &SignalStore<'_>) -> SuggestSearchPolicy {
        let has_dynamic_signals = (self.weights.counts_weigh() && signals.has_word_shape_counts())
            || (self.uses_attested_word_counts() && signals.has_attested_word_counts())
            || (self.uses_doc_word_counts() && signals.has_doc_word_counts())
            || (self.uses_doc_recency()
                && signals.has_doc_recency()
                && signals.has_attested_word_counts());
        let min_edit = signals.min_edit_units();
        SuggestSearchPolicy {
            stages_strictly_ordered: !has_dynamic_signals
                && self.weights.stages_are_ordered(min_edit),
            has_dynamic_signals,
            stage_floors: self.weights.stage_floors(min_edit),
        }
    }

    fn score_suggest(
        &self,
        features: &SuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let max_bonus = self.max_surface_word_bonus(signals);
        if matches!(features.origin, CandidateOrigin::Vouched(_)) {
            let cost = self.weights.vouched(features.kind, features.edits);
            let shift = self.vouched_surface_shift(
                features.word,
                features.kind,
                features.edits,
                cost,
                signals,
                max_bonus,
            );
            return SuggestScore {
                cost_units: cost.saturating_add(shift),
                base_cost_units: cost,
                penalty_units: 0,
                log_prob: None,
            };
        }
        let base = self.weights.score(
            features.kind,
            features.edits,
            features.raw_edit_cost_units,
            features.script_swapped,
        );
        let prior = self.word_prior(features.readings, signals);
        let penalty = self.penalty_of(prior);
        let shift = if features.kind == SuggestionKind::Script {
            max_bonus
        } else {
            let bonus = self.surface_word_bonus(features.word, signals);
            max_bonus.saturating_sub(bonus)
        };
        let cost = self
            .weights
            .clamp_penalty(
                base,
                features.kind,
                features.edits,
                signals.max_cost_units(),
                features.script_swapped,
                penalty,
            )
            .saturating_add(shift);
        SuggestScore {
            cost_units: cost,
            base_cost_units: base,
            penalty_units: penalty,
            log_prob: prior.map(f64::ln),
        }
    }

    fn rescore_suggest_with_penalty(
        &self,
        features: &SuggestFeatures<'_>,
        penalty_units: u64,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let base = self.weights.score(
            features.kind,
            features.edits,
            features.raw_edit_cost_units,
            features.script_swapped,
        );
        let max_bonus = self.max_surface_word_bonus(signals);
        let shift = if features.kind == SuggestionKind::Script {
            max_bonus
        } else {
            let bonus = self.surface_word_bonus(features.word, signals);
            max_bonus.saturating_sub(bonus)
        };
        let cost = self
            .weights
            .clamp_penalty(
                base,
                features.kind,
                features.edits,
                signals.max_cost_units(),
                features.script_swapped,
                penalty_units,
            )
            .saturating_add(shift);
        SuggestScore {
            cost_units: cost,
            base_cost_units: base,
            penalty_units,
            log_prob: None,
        }
    }

    fn rerank_cached_suggest(
        &self,
        cached: &CachedSuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let max_bonus = self.max_surface_word_bonus(signals);
        let prior = self.word_prior(cached.readings, signals);
        let log_prob = prior.map(f64::ln);
        let shift = self.cached_surface_shift(cached, signals, max_bonus);
        if !cached.from_grammar || cached.kind == SuggestionKind::Script {
            return SuggestScore {
                cost_units: cached.base_cost_units.saturating_add(shift),
                base_cost_units: cached.base_cost_units,
                penalty_units: 0,
                log_prob: log_prob.filter(|_| cached.from_grammar),
            };
        }
        let penalty = self.penalty_of(prior);
        if penalty == 0 && shift == 0 {
            return SuggestScore {
                cost_units: cached.base_cost_units,
                base_cost_units: cached.base_cost_units,
                penalty_units: 0,
                log_prob,
            };
        }
        let cost = self
            .weights
            .clamp_penalty(
                cached.base_cost_units,
                cached.kind,
                cached.edits,
                signals.max_cost_units(),
                cached.script_swapped,
                penalty,
            )
            .saturating_add(shift);
        SuggestScore {
            cost_units: cost,
            base_cost_units: cached.base_cost_units,
            penalty_units: penalty,
            log_prob,
        }
    }

    fn sort_suggest(&self, suggestions: &mut [Suggestion]) {
        // Tie-break grammar and word splits ahead of vouched-only user-list entries.
        suggestions.sort_by_key(|s| {
            (
                !s.from_override,
                s.cost_units,
                !s.from_grammar && s.source.is_some(),
            )
        });
    }

    fn prepare_stems<'a>(&'a self, signals: &'a SignalStore<'a>) -> Box<dyn StemScorer + 'a> {
        Box::new(LinearStemScorer::from_signals(
            signals,
            self.effective_stem_doc_weight(),
            self.weights.counts_weigh(),
        ))
    }

    fn score_predict(&self, features: &PredictFeatures<'_>, signals: &SignalStore<'_>) -> u64 {
        let penalty = self.frequency_penalty(features.readings, signals);
        let context_penalty = signals
            .context()
            .priors
            .and_then(|priors| priors.get(features.word).copied())
            .or_else(|| {
                signals
                    .context()
                    .extra
                    .and_then(|extra| extra.feature(features.word))
            })
            .map_or(0, |prob| {
                ((-prob.clamp(1e-12, 1.0).ln()).max(0.0) * self.weights.frequency.units_per_nat)
                    .round()
                    .min(f64::from(u32::MAX)) as u64
            });
        let bonus = self.surface_word_bonus(features.word, signals);
        features
            .model_cost_units
            .saturating_add(penalty)
            .saturating_add(context_penalty)
            .saturating_sub(bonus)
    }
}

/// Linear stem scorer under [`StemWeights`] with optional live-document class blending.
pub(crate) struct LinearStemScorer<'a> {
    /// The counts an affix surprise is read from, when any are loaded and weigh.
    counts: Option<&'a SignalStore<'a>>,
    document_weight: f64,
    weights: StemWeights,
    shape: Option<Arc<StemShape>>,
    class_cost: HashMap<String, f64>,
    morpheme: f64,
    shape_weight: f64,
    class_floor: f64,
}

impl<'a> LinearStemScorer<'a> {
    fn from_signals(
        signals: &'a SignalStore<'a>,
        document_weight: f64,
        counts_weigh: bool,
    ) -> Self {
        let counts = (counts_weigh && signals.has_word_shape_counts()).then_some(signals);
        let w = if counts.is_some() {
            StemWeights::COUNTED
        } else {
            StemWeights::FIXED
        };
        let shape = signals.stem_shape().cloned();
        let signatures = signals.class_signatures();
        let total: f64 = signatures.iter().map(|s| s.entry_count as f64).sum();
        let spread = 0.5 * signatures.len() as f64;
        let doc_weight = document_weight.clamp(0.0, 1.0);
        let doc_probs = signals.doc_class_probs();
        let class_cost: HashMap<String, f64> = signatures
            .iter()
            .map(|s| {
                let p_base = (s.entry_count as f64 + 0.5) / (total + spread);
                let p = match doc_probs
                    .and_then(|probs| probs.get(s.id.as_str()).copied())
                    .filter(|_| doc_weight > 0.0)
                {
                    Some(p_doc) => (1.0 - doc_weight) * p_base + doc_weight * p_doc,
                    None => p_base,
                };
                (s.id.as_str().to_string(), -p.ln())
            })
            .collect();
        let class_floor = class_cost.values().copied().fold(f64::INFINITY, f64::min);
        let roots = shape.as_ref().map_or(0.0, |s| s.roots() as f64);
        let earned = roots / (roots + w.shape_half_roots);
        Self {
            counts,
            document_weight: doc_weight,
            shape,
            class_cost,
            morpheme: w.morpheme + w.few_roots_morpheme * (1.0 - earned).powi(2),
            shape_weight: w.shape * earned,
            class_floor: if class_floor.is_finite() {
                class_floor
            } else {
                0.0
            },
            weights: w,
        }
    }
}

impl StemScorer for LinearStemScorer<'_> {
    fn score_row(&self, features: &StemFeatures<'_>) -> f64 {
        let class = self
            .class_cost
            .get(features.class_id)
            .copied()
            .expect("every wildcard class is a class of the catalog");
        let whole = if features.is_whole_word {
            self.weights.whole_word
        } else {
            0.0
        };
        let shape_cost = self.shape.as_ref().map_or(0.0, |s| s.cost(features.stem));
        let affixes = self
            .counts
            .and_then(|counts| {
                counts.stem_affix_surprise(
                    features.class_id,
                    features.morpheme_ids,
                    self.document_weight,
                )
            })
            .map_or(0.0, |surprise| self.weights.affix * surprise);
        self.morpheme * features.morphemes as f64
            + self.weights.class * class
            + self.shape_weight * shape_cost
            + whole
            + affixes
    }

    fn order_row(&self, features: &StemFeatures<'_>) -> f64 {
        let w = &self.weights;
        let class = self
            .class_cost
            .get(features.class_id)
            .copied()
            .expect("every wildcard class is a class of the catalog");
        let cost = self.shape.as_ref().map_or(0.0, |s| s.cost(features.stem));
        let per_char = cost / features.stem.chars().count().max(1) as f64;
        let whole = if features.is_whole_word {
            w.order_whole_word
        } else {
            0.0
        };
        self.morpheme * features.morphemes as f64
            + w.class * class
            + self.shape_weight * (w.order_shape * cost + w.order_per_char * per_char)
            + whole
    }

    fn order_bound(&self, floor_morphemes: usize) -> f64 {
        let w = &self.weights;
        let min = self.shape.as_ref().map_or(0.0, |s| s.min_symbol_cost());
        self.morpheme * floor_morphemes as f64
            + w.class * self.class_floor
            + self.shape_weight * (w.order_shape * 2.0 * min + w.order_per_char * min)
            + if floor_morphemes <= 1 {
                w.order_whole_word
            } else {
                0.0
            }
    }

    fn lower_bound(&self, floor_morphemes: usize) -> f64 {
        let w = &self.weights;
        let min = self.shape.as_ref().map_or(0.0, |s| s.min_symbol_cost());
        self.morpheme * floor_morphemes as f64
            + w.class * self.class_floor
            + self.shape_weight * 2.0 * min
            + w.whole_word.min(0.0)
    }
}
