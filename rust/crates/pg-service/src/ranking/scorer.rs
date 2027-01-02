//! Pluggable [`CandidateScorer`] trait and typed candidate feature inputs.

use pg_parse::{SettleRank, WordAnalysis};
use unicode_normalization::UnicodeNormalization;

use super::SignalStore;
use crate::cost_table::UNIT;
use crate::ops::suggest::{ScoringBasis, SuggestWeightsUsed, Suggestion, SuggestionKind};
use crate::Source;

/// Origin of a spelling or prediction candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateOrigin {
    /// Verified by the grammar's parser.
    Grammar,
    /// Vouched for by a user word list or FieldWorks spelling mark.
    Vouched(Source),
    /// Proposed by a Hunspell dictionary pack.
    Dictionary,
    /// Proposed by a prefix-DFA or sequence word predictor.
    Predicted,
}

/// Typed feature input for scoring a `suggest` candidate.
#[derive(Debug, Clone, Copy)]
pub struct SuggestFeatures<'a> {
    /// Candidate surface form in NFC.
    pub word: &'a str,
    /// Kind of correction (`Script`, `Case`, `Diacritic`, `Edit`).
    pub kind: SuggestionKind,
    /// Edit distance over base letters (`0` for `Script`, `Case`, `Diacritic`).
    pub edits: u8,
    /// Unscaled edit cost sum in `UNIT`s (from `CostTable` or flat `[edit]` prices; `0` for variants/vouched).
    pub raw_edit_cost_units: u64,
    /// Whether the candidate was derived from a script-swapped form of the query word.
    pub script_swapped: bool,
    /// Candidate provenance (`Grammar`, `Vouched`, `Dictionary`, `Predicted`).
    pub origin: CandidateOrigin,
    /// Verified grammar readings (empty for vouched or unverified candidates).
    pub readings: &'a [WordAnalysis],
}

/// Typed feature input for re-ranking a cached `suggest` suggestion when training/document signals change.
#[derive(Debug, Clone, Copy)]
pub struct CachedSuggestFeatures<'a> {
    /// Candidate surface form in NFC.
    pub word: &'a str,
    /// Kind of correction.
    pub kind: SuggestionKind,
    /// Edit distance over base letters.
    pub edits: u8,
    /// Cached unpenalized base score in `UNIT`s.
    pub base_cost_units: u64,
    /// Whether the candidate was derived from a script-swapped form of the query word.
    pub script_swapped: bool,
    /// Whether the suggestion came from the grammar (rather than a vouched list or word split).
    pub from_grammar: bool,
    /// Optional vouched provenance (`Wordlist` / `Fieldworks`); `None` for grammar and word splits.
    pub source: Option<Source>,
    /// Verified grammar readings for the cached candidate.
    pub readings: &'a [WordAnalysis],
}

/// Score breakdown returned by [`CandidateScorer::score_suggest`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SuggestScore {
    /// Final score in `UNIT`s (lower ranks first).
    pub cost_units: u64,
    /// Base structural/edit score before statistical frequency/context adjustments.
    pub base_cost_units: u64,
    /// Statistical penalty/adjustment in `UNIT`s (stored in `Suggestion::penalty_units`).
    pub penalty_units: u64,
    /// `ln` of the word's probability under the word-shape counts, when they gave one.
    pub log_prob: Option<f64>,
}

/// Early-stop and stage-ordering policy reported by a scorer for `suggest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuggestSearchPolicy {
    /// True when static stage ordering guarantees an earlier stage always outranks later stages.
    pub stages_strictly_ordered: bool,
    /// True when per-candidate dynamic signals (such as corpus/document counts) can shift scores.
    pub has_dynamic_signals: bool,
    /// Minimum achievable score in `UNIT`s for `[variants, edit-1, edit-2]` before dynamic penalties.
    pub stage_floors: [u64; 3],
}

/// Typed feature input for scoring a `(stem, class)` candidate in `stems`.
#[derive(Debug, Clone, Copy)]
pub struct StemFeatures<'a> {
    /// Full unknown word being analyzed (NFC).
    pub word: &'a str,
    /// Candidate stem text (NFC).
    pub stem: &'a str,
    /// Candidate stem class signature id (for example `"sig_..."`).
    pub class_id: &'a str,
    /// Number of morphemes in the reading (or lower-bound floor during wildcard search).
    pub morphemes: usize,
    /// The reading's grammar morpheme ids in surface order; empty while the search has no reading yet.
    pub morpheme_ids: &'a [u32],
    /// True when `stem == word` (whole word as stem).
    pub is_whole_word: bool,
}

/// Typed feature input for scoring a morphological word-prediction candidate (prefix completion / next-word).
#[derive(Debug, Clone, Copy)]
pub struct PredictFeatures<'a> {
    /// Candidate surface form (NFC).
    pub word: &'a str,
    /// Prefix being completed.
    pub prefix: &'a str,
    /// Verified or predicted grammar readings for the candidate.
    pub readings: &'a [WordAnalysis],
    /// Structural/transition cost from the prefix-DFA or language model in `UNIT`s.
    pub model_cost_units: u64,
}

/// Per-request stem scorer created by [`CandidateScorer::prepare_stems`].
pub trait StemScorer: Sync {
    /// Scores one `(stem, class)` row (stem in NFC). Lower scores rank first.
    fn score_row(&self, features: &StemFeatures<'_>) -> f64;

    /// Trial order for a wildcard `(stem, class)` pair with morpheme floor `features.morphemes`.
    fn order_row(&self, features: &StemFeatures<'_>) -> f64;

    /// Lower bound on `order_row` for any analysis word with at least `floor_morphemes` morphemes.
    fn order_bound(&self, floor_morphemes: usize) -> f64;

    /// Lower bound on `score_row` for any reading with at least `floor_morphemes` morphemes.
    fn lower_bound(&self, floor_morphemes: usize) -> f64;

    /// Deterministic comparator for `(score, class_id, stem_nfc)` stem rows.
    fn cmp_rows(&self, a: (f64, &str, &str), b: (f64, &str, &str)) -> std::cmp::Ordering {
        a.0.total_cmp(&b.0).then(a.1.cmp(b.1)).then(a.2.cmp(b.2))
    }
}

/// Bridges a [`StemScorer`] to [`pg_parse::SettleRank`] for one NFC search word.
pub(crate) struct SettleAdapter<'a> {
    scorer: &'a dyn StemScorer,
    word_nfc: String,
}

impl<'a> SettleAdapter<'a> {
    /// Creates an adapter normalizing `word` to NFC once for all stem evaluations of this word.
    pub(crate) fn new(scorer: &'a dyn StemScorer, word: &str) -> Self {
        Self {
            scorer,
            word_nfc: word.nfc().collect(),
        }
    }

    /// Scores one finalized `(stem_nfc, class_id)` reading.
    pub(crate) fn score_row(&self, stem_nfc: &str, class_id: &str, morpheme_ids: &[u32]) -> f64 {
        self.scorer.score_row(&StemFeatures {
            word: &self.word_nfc,
            stem: stem_nfc,
            class_id,
            morphemes: morpheme_ids.len(),
            morpheme_ids,
            is_whole_word: stem_nfc == self.word_nfc,
        })
    }
}

impl SettleRank for SettleAdapter<'_> {
    fn score(&self, stem: &str, realization_id: &str, morpheme_ids: &[u32]) -> f64 {
        let class_id = realization_id
            .rsplit_once(':')
            .map_or(realization_id, |(_, class)| class);
        let stem_nfc: String = stem.nfc().collect();
        self.score_row(&stem_nfc, class_id, morpheme_ids)
    }

    fn order(&self, stem: &str, realization_id: &str, floor: usize) -> f64 {
        let class_id = realization_id
            .rsplit_once(':')
            .map_or(realization_id, |(_, class)| class);
        let stem_nfc: String = stem.nfc().collect();
        self.scorer.order_row(&StemFeatures {
            word: &self.word_nfc,
            stem: &stem_nfc,
            class_id,
            morphemes: floor,
            morpheme_ids: &[],
            is_whole_word: stem_nfc == self.word_nfc,
        })
    }

    fn order_bound(&self, floor: usize) -> f64 {
        self.scorer.order_bound(floor)
    }

    fn lower_bound(&self, floor: usize) -> f64 {
        self.scorer.lower_bound(floor)
    }
}

/// Pluggable statistical candidate scorer and tie-breaker for `suggest`, `stems`, and future `predict`.
pub trait CandidateScorer: Send + Sync {
    /// Metadata describing the active weights/scorer configuration reported in `suggest` replies.
    fn weights_used(&self) -> SuggestWeightsUsed;

    /// Whether this scorer reads live open-document counts when scoring `suggest` candidates.
    fn uses_document(&self) -> bool {
        false
    }

    /// Whether this scorer reads word-shape training/document counts when scoring `suggest` candidates.
    fn uses_word_shape_signals(&self) -> bool {
        true
    }

    /// Whether `stems` gives an open document's word-shape counts any weight.
    fn stems_use_document_shape(&self) -> bool {
        self.uses_document()
    }

    /// Which counts and models this scorer reads from `signals`.
    fn scoring_basis(&self, signals: &SignalStore<'_>) -> ScoringBasis {
        let shape = self.uses_word_shape_signals();
        ScoringBasis {
            training_shape: shape && signals.has_training_shape(),
            document_shape: shape && signals.has_document_shape(),
            ..ScoringBasis::default()
        }
    }

    /// Whether cached `suggest` reranking requires verified grammar readings even without word-shape counts.
    fn needs_readings(&self) -> bool {
        false
    }

    /// Whether `stems` should compute live open-document class probabilities for this scorer.
    fn wants_document_class_probabilities(&self) -> bool {
        false
    }

    /// Flat `[sub, ins, del, trans]` edit prices in `UNIT`s when no `costTable` is active; `None` when every edit costs `1.0` (`UNIT`).
    fn flat_edit_costs(&self) -> Option<[u64; 4]> {
        None
    }

    /// Cheapest single flat edit cost in `UNIT`s.
    fn cheapest_flat_edit(&self) -> u64 {
        UNIT
    }

    /// Prior hint for an NFC unverified surface form in `UNIT`s (higher ranks earlier; `0.0` when absent).
    fn surface_prior_hint(&self, word: &str, signals: &SignalStore<'_>) -> f64 {
        let _ = (word, signals);
        0.0
    }

    /// Sound upper bound in `UNIT`s on the bonus shift represented by `surface_prior_hint` (`f64::INFINITY` when unbounded).
    fn max_prior_bonus(&self, signals: &SignalStore<'_>) -> f64 {
        let _ = signals;
        f64::INFINITY
    }

    /// Sound upper bound in `UNIT`s on the score delta between best bonus and worst penalty for active dynamic priors (`f64::INFINITY` when unbounded).
    fn max_frequency_swing(&self, signals: &SignalStore<'_>) -> f64 {
        let _ = signals;
        f64::INFINITY
    }

    /// Early-stop and stage-ordering policy for `suggest` under `signals`.
    fn suggest_policy(&self, signals: &SignalStore<'_>) -> SuggestSearchPolicy {
        let _ = signals;
        SuggestSearchPolicy {
            stages_strictly_ordered: false,
            has_dynamic_signals: true,
            stage_floors: [0, 0, 0],
        }
    }

    /// Scores one `suggest` candidate.
    fn score_suggest(
        &self,
        features: &SuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore;

    /// Re-scores a `suggest` candidate whose `raw_edit_cost_units` was lowered while preserving `penalty_units`.
    fn rescore_suggest_with_penalty(
        &self,
        features: &SuggestFeatures<'_>,
        penalty_units: u64,
        signals: &SignalStore<'_>,
    ) -> SuggestScore;

    /// Re-scores a cached `suggest` candidate when training/document signals are re-applied.
    fn rerank_cached_suggest(
        &self,
        cached: &CachedSuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore;

    /// Orders finalized `suggest` candidates (stable sort keeping Tier-0 overrides first and search tie-break order on ties).
    fn sort_suggest(&self, suggestions: &mut [Suggestion]) {
        suggestions.sort_by_key(|s| (!s.from_override, s.cost_units));
    }

    /// Orders settled costed edit-1 `suggest` candidates (by score, then NFD word tie-break).
    fn sort_costed_edit1(&self, suggestions: &mut [Suggestion]) {
        suggestions.sort_by_key(|s| (s.cost_units, s.word.nfd().collect::<String>()));
    }

    /// Builds a per-request stem scorer for `stems`.
    fn prepare_stems<'a>(&'a self, signals: &'a SignalStore<'a>) -> Box<dyn StemScorer + 'a>;

    /// Scores a morphological word-prediction candidate (prefix completion / next-word).
    fn score_predict(&self, features: &PredictFeatures<'_>, signals: &SignalStore<'_>) -> u64 {
        let _ = signals;
        features.model_cost_units
    }
}
