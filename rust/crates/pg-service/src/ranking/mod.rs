//! Modular candidate ranking seam (`CandidateScorer` & `SignalStore`) shared by `suggest`,
//! `stems`, and future morphological word prediction.
//!
//! Candidate generators (`ops/suggest.rs` edit-ball/costed pool, `ops/stems.rs` wildcard
//! parsing, future `predict` prefix-DFA) emit structural candidates and delegate statistical
//! scoring, early-stop bounds, and tie-breaking to a [`CandidateScorer`] reading from
//! [`SignalStore`].

mod scorer;
mod signals;
mod surface_word_counts;
mod weighted_linear;

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::HashMap;

use pg_lexicon::SuppliedLexiconRuntime;
use unicode_normalization::UnicodeNormalization;

use crate::bounds::Bounds;
use crate::cost_table::CostTable;
use crate::morpheme_stats::{LiveShape, Training};
use crate::ops::suggest::SuggestGroup;
use crate::verdict::Status;
use crate::Session;

pub(crate) use scorer::SettleAdapter;
pub use scorer::{
    CachedSuggestFeatures, CandidateOrigin, CandidateScorer, PredictFeatures, StemFeatures,
    StemScorer, SuggestFeatures, SuggestScore, SuggestSearchPolicy,
};
pub use signals::{ContextSignalSource, ContextSignals, SignalStore};
pub use surface_word_counts::SurfaceWordCounts;
pub(crate) use surface_word_counts::{fold_nfc, is_turkish_locale};
pub use weighted_linear::WeightedLinearScorer;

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
        .with_turkish_surface_folding(turkish)
        .with_added_roots(added_roots)
        .with_cost_table(cost_table)
        .with_max_cost_units(max_cost_units)
        .with_min_edit_units(min_edit_units)
        .with_word_lists(Some(bounds.lists()))
        .with_spelling_marks(Some(bounds.marks()))
}

/// Builds a read-only [`SignalStore`] for one `stems` request from the slot's lexicon and
/// optional live open-document class probabilities.
pub(crate) fn stems_signals<'a>(
    lexicon: &'a SuppliedLexiconRuntime,
    doc_probs: Option<&'a HashMap<String, f64>>,
) -> SignalStore<'a> {
    SignalStore::empty()
        .with_stem_shape(Some(lexicon.stem_shape()))
        .with_class_signatures(lexicon.catalog().signatures())
        .with_doc_class_probs(doc_probs.map(Cow::Borrowed))
}

/// Re-scores and sorts a cached grammar `SuggestGroup` using `scorer` and `signals`.
pub(crate) fn rerank_suggest_group(
    session: &Session,
    slot_idx: usize,
    group: &mut SuggestGroup,
    bounds: &Bounds,
    scorer: &dyn CandidateScorer,
    signals: &SignalStore<'_>,
) {
    let policy = scorer.suggest_policy(signals);
    let need_readings = scorer.uses_word_shape_signals() && signals.has_word_shape_counts();
    if policy.has_dynamic_signals {
        for suggestion in &mut group.suggestions {
            if suggestion.from_override {
                suggestion.penalty_units = 0;
                suggestion.cost_units = 0;
                continue;
            }
            let check_readings = need_readings
                && suggestion.from_grammar
                && suggestion.kind != crate::ops::suggest::SuggestionKind::Script;
            let verdict = check_readings.then(|| {
                let nfd: String = suggestion.word.nfd().collect();
                session.check_word_bounded_of(slot_idx, &nfd, bounds)
            });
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
                    readings,
                },
                signals,
            );
            suggestion.penalty_units = score.penalty_units;
            suggestion.cost_units = score.cost_units;
        }
    }
    scorer.sort_suggest(&mut group.suggestions);
}
