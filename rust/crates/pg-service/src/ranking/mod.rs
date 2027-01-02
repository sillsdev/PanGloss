//! Modular candidate ranking seam (`CandidateScorer` & `SignalStore`) shared by `suggest`,
//! `stems`, and future morphological word prediction.
//!
//! Candidate generators (`ops/suggest.rs` edit-ball/costed pool, `ops/stems.rs` wildcard
//! parsing, future `predict` prefix-DFA) emit structural candidates and delegate statistical
//! scoring, early-stop bounds, and tie-breaking to a [`CandidateScorer`] reading from
//! [`SignalStore`].

#[cfg(feature = "morphlm")]
mod morphlm;
#[cfg(feature = "morphlm")]
mod morphlm_load;
#[cfg(feature = "morphlm")]
mod morphlm_score;
#[cfg(feature = "morphlm")]
mod morphlm_scorer;
mod scorer;
mod signals;
mod surface_word_counts;
mod weighted_linear;

#[cfg(all(test, feature = "morphlm"))]
mod morphlm_score_tests;
#[cfg(all(test, feature = "morphlm"))]
mod morphlm_tests;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::HashMap;

use pg_lexicon::SuppliedLexiconRuntime;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::bounds::Bounds;
use crate::cost_table::CostTable;
use crate::morpheme_stats::{LiveShape, RecentWindow, Training};
use crate::ops::suggest::SuggestGroup;
use crate::verdict::Status;
use crate::Session;

#[cfg(feature = "morphlm")]
pub use morphlm::{MorphLmRuntime, MorphLmVocab};
#[cfg(all(test, feature = "morphlm"))]
pub(crate) use morphlm_load::load_verified_morphlm;
#[cfg(feature = "morphlm")]
pub(crate) use morphlm_load::load_verified_morphlm_with_vocab;
#[cfg(feature = "morphlm")]
pub use morphlm_load::{morphlm_grammar_hash, morphlm_vocab_hash, verify_morphlm_bytes};
#[cfg(feature = "morphlm")]
pub use morphlm_score::MorphLmScoringConfig;
#[cfg(feature = "morphlm")]
pub(crate) use morphlm_scorer::rerank_morphlm_suggestions;
#[cfg(feature = "morphlm")]
pub(crate) use morphlm_scorer::rerank_morphlm_suggestions_with_config;
#[cfg(feature = "morphlm")]
pub use morphlm_scorer::MorphLmScorer;
pub(crate) use scorer::SettleAdapter;
pub use scorer::{
    CachedSuggestFeatures, CandidateOrigin, CandidateScorer, PredictFeatures, StemFeatures,
    StemScorer, SuggestFeatures, SuggestScore, SuggestSearchPolicy,
};
pub use signals::{ContextSignalSource, ContextSignals, MorphLmToken, SignalStore};
pub use surface_word_counts::SurfaceWordCounts;
pub(crate) use surface_word_counts::{fold_nfc, is_turkish_locale};
pub use weighted_linear::WeightedLinearScorer;

/// Load outcome for an optional `.pgpack` `MLM1` section (ADR 0038).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MorphLmStatus {
    Loaded,
    Mismatch,
    Ignored,
}

/// Structured non-fatal report describing whether a slot's `MLM1` weights loaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct MorphLmReport {
    pub status: MorphLmStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vocab_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl Session {
    /// Records the non-fatal load status of a slot's optional `.pgpack` `MLM1` section.
    pub(crate) fn set_morphlm_report_of(&self, slot_idx: usize, report: MorphLmReport) {
        let _ = self.grammars[slot_idx].morphlm_report.set(report);
    }

    /// Returns the load status of slot `slot_idx`'s optional `.pgpack` `MLM1` section, if any.
    pub fn morphlm_report_of(&self, slot_idx: usize) -> Option<&MorphLmReport> {
        self.grammars[slot_idx].morphlm_report.get()
    }
}

/// Effective LM penalty weight in edit `UNIT`s per nat, sanitizing non-finite or negative values to `0.0`.
#[cfg(feature = "morphlm")]
pub(crate) fn effective_lm_units_per_nat(override_value: Option<f64>) -> f64 {
    let raw = override_value.unwrap_or(DEFAULT_LM_UNITS_PER_NAT);
    if raw.is_finite() && raw > 0.0 {
        raw
    } else {
        0.0
    }
}

/// Returns a deterministic cache-key digest of loaded `MLM1` models and `lm_units_per_nat` (`0` when absent).
pub(crate) fn morphlm_cache_key(session: &Session, lm_units_per_nat: Option<f64>) -> u64 {
    #[cfg(feature = "morphlm")]
    {
        use std::hash::{Hash, Hasher};
        let weight = effective_lm_units_per_nat(lm_units_per_nat);
        let mut found = false;
        let mut h = std::hash::DefaultHasher::new();
        for slot_idx in 0..session.grammar_count() {
            if let Some(rt) = session.morphlm_of(slot_idx) {
                found = true;
                slot_idx.hash(&mut h);
                rt.model().grammar_hash().hash(&mut h);
                rt.model().vocab_hash().hash(&mut h);
                weight.to_bits().hash(&mut h);
            }
        }
        if found {
            return h.finish();
        }
    }
    #[cfg(not(feature = "morphlm"))]
    let _ = (session, lm_units_per_nat);
    0
}

/// Default LM penalty weight in edit `UNIT`s per nat (0.0 until calibrated weights are configured).
#[cfg(feature = "morphlm")]
pub(crate) const DEFAULT_LM_UNITS_PER_NAT: f64 = 0.0;

/// Runs `f` with `MorphLmScorer` when slot `slot_idx` holds a verified `MLM1` model, else `scorer`.
pub(crate) fn with_slot_scorer<R>(
    session: &Session,
    slot_idx: usize,
    scorer: WeightedLinearScorer,
    f: impl FnOnce(&dyn CandidateScorer) -> R,
) -> R {
    with_slot_scorer_with_lm(session, slot_idx, scorer, None, f)
}

/// Runs `f` with `MorphLmScorer` (using `lm_units_per_nat` when given) if slot `slot_idx` holds a verified `MLM1` model.
pub(crate) fn with_slot_scorer_with_lm<R>(
    session: &Session,
    slot_idx: usize,
    scorer: WeightedLinearScorer,
    lm_units_per_nat: Option<f64>,
    f: impl FnOnce(&dyn CandidateScorer) -> R,
) -> R {
    #[cfg(feature = "morphlm")]
    {
        with_slot_scorer_with_lm_config(
            session,
            slot_idx,
            scorer,
            lm_units_per_nat,
            MorphLmScoringConfig::default(),
            f,
        )
    }
    #[cfg(not(feature = "morphlm"))]
    {
        let _ = (session, slot_idx, lm_units_per_nat);
        f(&scorer)
    }
}

/// Runs `f` with `MorphLmScorer` configured with `scoring` when slot `slot_idx` holds a verified `MLM1` model.
#[cfg(feature = "morphlm")]
pub(crate) fn with_slot_scorer_with_lm_config<R>(
    session: &Session,
    slot_idx: usize,
    scorer: WeightedLinearScorer,
    lm_units_per_nat: Option<f64>,
    scoring: MorphLmScoringConfig,
    f: impl FnOnce(&dyn CandidateScorer) -> R,
) -> R {
    if let Some(runtime) = session.morphlm_of(slot_idx) {
        let weight = effective_lm_units_per_nat(lm_units_per_nat);
        let lm_scorer = MorphLmScorer::new(scorer, std::sync::Arc::clone(runtime))
            .with_lm_units_per_nat(weight)
            .with_scoring_config(scoring);
        return f(&lm_scorer);
    }
    f(&scorer)
}

/// Builds a read-only [`SignalStore`] for one `suggest` grammar slot from `session`, `bounds`,
/// and request-level cost/count inputs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn suggest_signals<'a>(
    session: &'a Session,
    slot_idx: usize,
    bounds: &'a Bounds,
    training: Option<&'a Training>,
    live_document: Option<&'a LiveShape>,
    attested_word_counts: Option<&'a SurfaceWordCounts>,
    doc_word_counts: Option<&'a SurfaceWordCounts>,
    doc_recency: Option<&'a RecentWindow>,
    cost_table: Option<&'a CostTable>,
    max_cost_units: Option<u64>,
    min_edit_units: u64,
) -> SignalStore<'a> {
    let added_roots = training
        .map(Training::mapper)
        .or_else(|| live_document.map(LiveShape::mapper))
        .map_or_else(Vec::new, |mapper| mapper.added_roots_of(session, slot_idx));
    let turkish = is_turkish_locale(None, session.check_language_of(slot_idx));
    SignalStore::empty()
        .with_training(training)
        .with_live_document(live_document)
        .with_attested_word_counts(attested_word_counts)
        .with_doc_word_counts(doc_word_counts)
        .with_doc_recency(doc_recency)
        .with_turkish_surface_folding(turkish)
        .with_added_roots(added_roots)
        .with_cost_table(cost_table)
        .with_max_cost_units(max_cost_units)
        .with_min_edit_units(min_edit_units)
        .with_word_lists(Some(bounds.lists()))
        .with_spelling_marks(Some(bounds.marks()))
}

/// Builds a read-only [`SignalStore`] for one `stems` request from the slot's lexicon, its
/// training and open-document counts, and optional live open-document class probabilities.
pub(crate) fn stems_signals<'a>(
    lexicon: &'a SuppliedLexiconRuntime,
    doc_probs: Option<&'a HashMap<String, f64>>,
    training: Option<&'a Training>,
    live_document: Option<&'a LiveShape>,
) -> SignalStore<'a> {
    SignalStore::empty()
        .with_training(training)
        .with_live_document(live_document)
        .with_stem_shape(Some(lexicon.stem_shape()))
        .with_class_signatures(lexicon.catalog().signatures())
        .with_doc_class_probs(doc_probs.map(Cow::Borrowed))
}

/// Re-scores and sorts a cached grammar `SuggestGroup` using `scorer` and `signals`.
#[cfg(test)]
pub(crate) fn rerank_suggest_group(
    session: &Session,
    slot_idx: usize,
    group: &mut SuggestGroup,
    bounds: &Bounds,
    scorer: &dyn CandidateScorer,
    signals: &SignalStore<'_>,
) {
    rerank_suggest_group_with_verdicts(session, slot_idx, group, bounds, scorer, signals, None);
}

/// Re-scores and sorts a cached grammar `SuggestGroup`, caching parsed grammar verdicts when `verdict_cache` is supplied.
pub(crate) fn rerank_suggest_group_with_verdicts(
    session: &Session,
    slot_idx: usize,
    group: &mut SuggestGroup,
    bounds: &Bounds,
    scorer: &dyn CandidateScorer,
    signals: &SignalStore<'_>,
    mut verdict_cache: Option<&mut HashMap<String, std::sync::Arc<crate::verdict::WordVerdict>>>,
) {
    let policy = scorer.suggest_policy(signals);
    let need_readings = (scorer.uses_word_shape_signals() && signals.has_word_shape_counts())
        || scorer.needs_readings();
    if policy.has_dynamic_signals {
        for suggestion in &mut group.suggestions {
            if suggestion.from_override {
                suggestion.penalty_units = 0;
                suggestion.cost_units = 0;
                suggestion.log_prob = None;
                continue;
            }
            if !suggestion.from_grammar
                && suggestion.source.is_none()
                && crate::ops::suggest::split::rerank_cached_split(
                    session,
                    slot_idx,
                    group.language.as_deref(),
                    suggestion,
                    bounds,
                    scorer,
                    signals,
                )
            {
                continue;
            }
            let check_readings = need_readings && suggestion.from_grammar;
            let verdict = if check_readings {
                if let Some(cached) = verdict_cache
                    .as_deref()
                    .and_then(|m| m.get(&suggestion.word))
                {
                    Some(std::sync::Arc::clone(cached))
                } else {
                    let nfd: String = suggestion.word.nfd().collect();
                    let v = session.check_word_bounded_of(slot_idx, &nfd, bounds);
                    if let Some(m) = verdict_cache.as_deref_mut() {
                        m.insert(suggestion.word.clone(), std::sync::Arc::clone(&v));
                    }
                    Some(v)
                }
            } else {
                None
            };
            let readings = match verdict.as_deref() {
                Some(v) if v.status == Status::Accepted => v.structured.as_slice(),
                _ => &[],
            };
            let score = scorer.rerank_cached_suggest(
                &CachedSuggestFeatures {
                    word: &suggestion.word,
                    kind: suggestion.kind,
                    edits: suggestion.edits,
                    base_cost_units: suggestion.base_cost_units,
                    script_swapped: !suggestion.changes.is_empty(),
                    from_grammar: suggestion.from_grammar,
                    source: suggestion.source,
                    readings,
                },
                signals,
            );
            suggestion.penalty_units = score.penalty_units;
            suggestion.cost_units = score.cost_units;
            suggestion.log_prob = score.log_prob;
        }
    }
    scorer.sort_suggest(&mut group.suggestions);
}
