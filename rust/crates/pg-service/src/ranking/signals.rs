//! Read-only signal views for candidate scoring across `suggest`, `stems`, and future `predict`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use pg_lexicon::{ClassSignature, StemShape};
use pg_parse::WordAnalysis;

use super::SurfaceWordCounts;
use crate::cost_table::{CostTable, UNIT};
use crate::held_word_lists::HeldWordLists;
use crate::morpheme_stats::{
    idf_gate_from_counts, Documents, IdfGateConfig, LiveShape, RecentWindow, ShapeMapper,
    ShapeReading, ShapeRoot, Training, DEFAULT_HALF_LIFE_TOKENS,
};
use crate::spelling_marks::SpellingMarks;

/// Optional extensibility hook for caller-supplied context signals (e.g. prefix-DFA transitions or n-gram priors).
pub trait ContextSignalSource: Send + Sync {
    /// Optional scalar feature/prior for `key` (for example a candidate word or context tuple).
    fn feature(&self, key: &str) -> Option<f64>;
}

/// Optional sequence/prefix context signals for future morphological word prediction and context-aware rankers.
#[derive(Clone, Default)]
pub struct ContextSignals<'a> {
    /// Preceding words in left-to-right context.
    pub left_context: &'a [&'a str],
    /// Active prefix being completed (if any).
    pub prefix: Option<&'a str>,
    /// Optional static map of candidate/context priors.
    pub priors: Option<&'a HashMap<String, f64>>,
    /// Optional dynamic signal provider.
    pub extra: Option<&'a dyn ContextSignalSource>,
    /// The sentence around the word being scored, for a context-aware language model.
    pub sentence_tokens: &'a [MorphLmToken<'a>],
    /// The slot of the word being scored in `sentence_tokens`.
    pub target_idx: Option<usize>,
}

/// One token of the sentence around the word being scored.
#[derive(Clone, Copy, Debug)]
pub struct MorphLmToken<'a> {
    /// Its parses; empty for a word that did not parse.
    pub readings: &'a [WordAnalysis],
    /// Whether it is punctuation.
    pub is_punct: bool,
}

impl std::fmt::Debug for ContextSignals<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContextSignals")
            .field("left_context", &self.left_context)
            .field("prefix", &self.prefix)
            .field("has_priors", &self.priors.is_some())
            .field("has_extra", &self.extra.is_some())
            .field("sentence_len", &self.sentence_tokens.len())
            .field("target_idx", &self.target_idx)
            .finish()
    }
}

/// Read-only view over statistical signals (corpus priors, live documents, cost tables, word lists, context) decoupled from `Session`.
#[derive(Clone)]
pub struct SignalStore<'a> {
    training: Option<&'a Training>,
    live_document: Option<&'a LiveShape>,
    attested_word_counts: Option<&'a SurfaceWordCounts>,
    doc_word_counts: Option<&'a SurfaceWordCounts>,
    doc_recency: Option<&'a RecentWindow>,
    documents: Option<&'a Documents>,
    doc_id: Option<&'a str>,
    turkish_surface_folding: bool,
    added_roots: Vec<u32>,
    cost_table: Option<&'a CostTable>,
    max_cost_units: Option<u64>,
    min_edit_units: u64,
    word_lists: Option<&'a HeldWordLists>,
    spelling_marks: Option<&'a SpellingMarks>,
    stem_shape: Option<Arc<StemShape>>,
    class_signatures: &'a [ClassSignature],
    doc_class_probs: Option<Cow<'a, HashMap<String, f64>>>,
    context: ContextSignals<'a>,
}

impl Default for SignalStore<'_> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<'a> SignalStore<'a> {
    /// Constructs an empty signal view with `UNIT` as the default minimum edit cost.
    pub fn empty() -> Self {
        Self {
            training: None,
            live_document: None,
            attested_word_counts: None,
            doc_word_counts: None,
            doc_recency: None,
            documents: None,
            doc_id: None,
            turkish_surface_folding: false,
            added_roots: Vec::new(),
            cost_table: None,
            max_cost_units: None,
            min_edit_units: UNIT,
            word_lists: None,
            spelling_marks: None,
            stem_shape: None,
            class_signatures: &[],
            doc_class_probs: None,
            context: ContextSignals::default(),
        }
    }

    /// Returns a shared `'static` empty signal view.
    #[cfg(test)]
    pub(crate) fn empty_static() -> &'static SignalStore<'static> {
        static EMPTY: std::sync::OnceLock<SignalStore<'static>> = std::sync::OnceLock::new();
        EMPTY.get_or_init(SignalStore::empty)
    }

    /// Attaches static corpus morpheme/shape training priors.
    pub fn with_training(mut self, training: Option<&'a Training>) -> Self {
        self.training = training;
        self
    }

    /// Attaches live open-document word-shape counts.
    pub fn with_live_document(mut self, live: Option<&'a LiveShape>) -> Self {
        self.live_document = live;
        self
    }

    /// Attaches optional static attested surface-word counts for Layer-1 surface ranking.
    pub fn with_attested_word_counts(mut self, counts: Option<&'a SurfaceWordCounts>) -> Self {
        self.attested_word_counts = counts;
        self
    }

    /// Attaches optional raw open-document surface-word counts (requiring no parsing).
    pub fn with_doc_word_counts(mut self, counts: Option<&'a SurfaceWordCounts>) -> Self {
        self.doc_word_counts = counts;
        self
    }

    /// Attaches open documents for bounded per-document recency scoring.
    pub fn with_documents(mut self, documents: Option<&'a Documents>) -> Self {
        self.documents = documents;
        self
    }

    /// Attaches a cloned document recency window snapshot (lock-free during search).
    pub fn with_doc_recency(mut self, recency: Option<&'a RecentWindow>) -> Self {
        self.doc_recency = recency;
        self
    }

    /// Scopes document recency scoring to one open document id (`None` uses `max_recent_word_score`).
    pub fn with_document_id(mut self, doc_id: Option<&'a str>) -> Self {
        self.doc_id = doc_id;
        self
    }

    /// Enables Turkish `İ -> i` / `I -> ı` folding for surface-word lookups on this store (default `false`).
    pub fn with_turkish_surface_folding(mut self, turkish: bool) -> Self {
        self.turkish_surface_folding = turkish;
        self
    }

    /// Attaches active added-stem counts per dense class id for the current lexicon revision.
    pub fn with_added_roots(mut self, added_roots: Vec<u32>) -> Self {
        self.added_roots = added_roots;
        self
    }

    /// Attaches an optional compiled keyboard cost table.
    pub(crate) fn with_cost_table(mut self, cost_table: Option<&'a CostTable>) -> Self {
        self.cost_table = cost_table;
        self
    }

    /// Attaches the request's `maxCost` ceiling in `UNIT`s.
    pub fn with_max_cost_units(mut self, max_cost_units: Option<u64>) -> Self {
        self.max_cost_units = max_cost_units;
        self
    }

    /// Sets the cheapest single edit cost in `UNIT`s for stage-floor estimation.
    pub fn with_min_edit_units(mut self, min_edit_units: u64) -> Self {
        self.min_edit_units = min_edit_units;
        self
    }

    /// Attaches user accepted/ignored word lists.
    pub fn with_word_lists(mut self, word_lists: Option<&'a HeldWordLists>) -> Self {
        self.word_lists = word_lists;
        self
    }

    /// Attaches FieldWorks spelling marks.
    pub fn with_spelling_marks(mut self, spelling_marks: Option<&'a SpellingMarks>) -> Self {
        self.spelling_marks = spelling_marks;
        self
    }

    /// Attaches the lexicon's root-shape model for `stems`.
    pub fn with_stem_shape(mut self, stem_shape: Option<Arc<StemShape>>) -> Self {
        self.stem_shape = stem_shape;
        self
    }

    /// Attaches the grammar's stem-class signatures and entry counts for `stems`.
    pub fn with_class_signatures(mut self, class_signatures: &'a [ClassSignature]) -> Self {
        self.class_signatures = class_signatures;
        self
    }

    /// Attaches optional live open-document class probabilities for `stems`.
    pub fn with_doc_class_probs(mut self, probs: Option<Cow<'a, HashMap<String, f64>>>) -> Self {
        self.doc_class_probs = probs;
        self
    }

    /// Attaches optional sequence/prefix context signals for prediction and context-aware scorers.
    pub fn with_context(mut self, context: ContextSignals<'a>) -> Self {
        self.context = context;
        self
    }

    /// Static corpus training priors, if loaded.
    pub fn training(&self) -> Option<&'a Training> {
        self.training
    }

    /// Live open-document word-shape counts, if active.
    pub fn live_document(&self) -> Option<&'a LiveShape> {
        self.live_document
    }

    /// Shared grammar-to-shape mapper from either training or the live document.
    pub fn shape_mapper(&self) -> Option<&'a ShapeMapper> {
        self.training
            .map(Training::mapper)
            .or_else(|| self.live_document.map(LiveShape::mapper))
    }

    /// Active added stems per dense class id.
    pub fn added_roots(&self) -> &[u32] {
        &self.added_roots
    }

    /// True when at least one word-shape count model (`Training` or `LiveShape`) is available.
    pub fn has_word_shape_counts(&self) -> bool {
        self.training.is_some() || self.live_document.is_some()
    }

    /// `-ln P(affixes | class)` of a new stem's reading under the training and open-document counts, blended by `document_weight`; `None` without counts.
    pub(crate) fn stem_affix_surprise(
        &self,
        class_key: &str,
        morpheme_ids: &[u32],
        document_weight: f64,
    ) -> Option<f64> {
        let mapper = self.shape_mapper()?;
        let class = mapper.added_class_id(class_key);
        let affixes = mapper.affixes_of(morpheme_ids);
        let root = ShapeRoot::Added { class };
        let p_train = self
            .training
            .map(|t| t.shape().p_affixes(class, root, &affixes));
        let p_doc = self
            .live_document
            .map(|d| d.shape().p_affixes(class, root, &affixes));
        let w = document_weight.clamp(0.0, 1.0);
        let p = match (p_train, p_doc) {
            (Some(train), Some(doc)) => (1.0 - w) * train + w * doc,
            (Some(train), None) => train,
            (None, Some(doc)) => doc,
            (None, None) => return None,
        };
        Some((-p.clamp(f64::MIN_POSITIVE, 1.0).ln()).max(0.0))
    }

    /// True when word-shape training counts are attached.
    pub fn has_training_shape(&self) -> bool {
        self.training.is_some()
    }

    /// True when open-document word-shape counts are attached.
    pub fn has_document_shape(&self) -> bool {
        self.live_document.is_some()
    }

    /// True when a non-empty static attested surface-word count table is attached.
    pub fn has_attested_word_counts(&self) -> bool {
        self.attested_word_counts.is_some_and(|c| !c.is_empty())
    }

    /// True when a non-empty raw open-document surface-word count table is attached.
    pub fn has_doc_word_counts(&self) -> bool {
        self.doc_word_counts.is_some_and(|c| !c.is_empty())
    }

    /// True when open documents or a recency snapshot have a non-empty recency window.
    pub fn has_doc_recency(&self) -> bool {
        if self.doc_recency.is_some_and(|w| !w.is_empty()) {
            return true;
        }
        let Some(docs) = self.documents else {
            return false;
        };
        match self.doc_id {
            Some(id) => docs.has_recent_words(id),
            None => docs.any_has_recent_words(),
        }
    }

    /// Returns the bounded raw recency score in `[0.0, 1.0]` for `word` (`0.0` when absent or unattached).
    pub fn raw_recent_word_score(&self, word: &str) -> f64 {
        let from_snapshot = self
            .doc_recency
            .map_or(0.0, |w| w.raw_recency(word, DEFAULT_HALF_LIFE_TOKENS));
        let from_docs = match (self.documents, self.doc_id) {
            (Some(docs), Some(id)) => docs.recent_word_score(id, word),
            (Some(docs), None) => docs.max_recent_word_score(word),
            (None, _) => 0.0,
        };
        from_snapshot.max(from_docs)
    }

    /// Returns the IDF-gated recency score in `[0.0, 1.0]` using `idf_gate_from_counts` (fails closed at `0.0` without corpus totals).
    pub fn doc_recency_score(&self, word: &str) -> f64 {
        let raw = self.raw_recent_word_score(word);
        if !raw.is_finite() || raw <= 0.0 {
            return 0.0;
        }
        let (trng_count, trng_total) = match self.attested_word_counts {
            Some(counts) => (
                u64::from(counts.get_folded(word, self.turkish_surface_folding)),
                counts.total_count(),
            ),
            None => (0, 0),
        };
        let gate = idf_gate_from_counts(trng_count, trng_total, false, IdfGateConfig::default());
        raw.clamp(0.0, 1.0) * gate
    }

    /// Returns the static attested surface-word count for `word` (`0` when absent or unattached).
    pub fn attested_word_count(&self, word: &str) -> u32 {
        self.attested_word_count_folded(word, self.turkish_surface_folding)
    }

    /// Returns the raw open-document surface-word count for `word` (`0` when absent or unattached).
    pub fn doc_word_count(&self, word: &str) -> u32 {
        self.doc_word_count_folded(word, self.turkish_surface_folding)
    }

    /// Returns the static attested surface-word count with explicit Turkish case-folding control.
    pub fn attested_word_count_folded(&self, word: &str, turkish: bool) -> u32 {
        self.attested_word_counts
            .map_or(0, |counts| counts.get_folded(word, turkish))
    }

    /// Returns the raw open-document surface-word count with explicit Turkish case-folding control.
    pub fn doc_word_count_folded(&self, word: &str, turkish: bool) -> u32 {
        self.doc_word_counts
            .map_or(0, |counts| counts.get_folded(word, turkish))
    }

    /// Returns up to `limit` static attested `(word, count)` prefix matches.
    pub fn attested_prefix_matches(
        &self,
        prefix: &str,
        turkish: bool,
        limit: usize,
    ) -> Vec<(String, u32)> {
        self.attested_word_counts.map_or_else(Vec::new, |counts| {
            counts.prefix_matches(prefix, turkish, limit)
        })
    }

    /// Returns up to `limit` static attested `(word, count, edits)` edit-1 prefix matches (exact first).
    pub fn attested_prefix_matches_edit1(
        &self,
        prefix: &str,
        turkish: bool,
        limit: usize,
    ) -> Vec<(String, u32, u8)> {
        self.attested_word_counts.map_or_else(Vec::new, |counts| {
            counts.prefix_matches_edit1(prefix, turkish, limit)
        })
    }

    /// Returns up to `limit` open-document `(word, count)` prefix matches.
    pub fn doc_prefix_matches(
        &self,
        prefix: &str,
        turkish: bool,
        limit: usize,
    ) -> Vec<(String, u32)> {
        self.doc_word_counts.map_or_else(Vec::new, |counts| {
            counts.prefix_matches(prefix, turkish, limit)
        })
    }

    /// Returns up to `limit` open-document `(word, count, edits)` edit-1 prefix matches (exact first).
    pub fn doc_prefix_matches_edit1(
        &self,
        prefix: &str,
        turkish: bool,
        limit: usize,
    ) -> Vec<(String, u32, u8)> {
        self.doc_word_counts.map_or_else(Vec::new, |counts| {
            counts.prefix_matches_edit1(prefix, turkish, limit)
        })
    }

    /// Returns the maximum static attested surface-word count (`0` when empty or unattached).
    pub fn max_attested_word_count(&self) -> u32 {
        self.attested_word_counts
            .map_or(0, SurfaceWordCounts::max_count)
    }

    /// Returns the maximum raw open-document surface-word count (`0` when empty or unattached).
    pub fn max_doc_word_count(&self) -> u32 {
        self.doc_word_counts.map_or(0, SurfaceWordCounts::max_count)
    }

    /// Computes `(p_train, p_doc)` across non-guessed readings, or `None` when no reading maps into the shape inventory.
    pub fn word_probabilities<'r>(
        &self,
        readings: impl IntoIterator<Item = &'r WordAnalysis>,
    ) -> Option<(Option<f64>, Option<f64>)> {
        let mapper = self.shape_mapper()?;
        let owned: Vec<(Vec<ShapeRoot>, Vec<u32>)> = readings
            .into_iter()
            .filter(|analysis| !analysis.guessed)
            .filter_map(|analysis| mapper.reading_of(analysis))
            .collect();
        if owned.is_empty() {
            return None;
        }
        let shape_readings = || {
            owned
                .iter()
                .map(|(roots, affixes)| ShapeReading { roots, affixes })
        };
        let p_train = self.training.and_then(|t| {
            t.shape()
                .word_probability(shape_readings(), &self.added_roots)
        });
        let p_doc = self.live_document.and_then(|d| {
            d.shape()
                .word_probability(shape_readings(), &self.added_roots)
        });
        Some((p_train, p_doc))
    }

    /// Compiled keyboard cost table, if the request supplied one.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn cost_table(&self) -> Option<&'a CostTable> {
        self.cost_table
    }

    /// Request `maxCost` ceiling in `UNIT`s, if set.
    pub fn max_cost_units(&self) -> Option<u64> {
        self.max_cost_units
    }

    /// Cheapest single edit cost in `UNIT`s.
    pub fn min_edit_units(&self) -> u64 {
        self.min_edit_units
    }

    /// Held user word lists, if available.
    pub fn word_lists(&self) -> Option<&'a HeldWordLists> {
        self.word_lists
    }

    /// Held FieldWorks spelling marks, if available.
    pub fn spelling_marks(&self) -> Option<&'a SpellingMarks> {
        self.spelling_marks
    }

    /// Lexicon root-shape model for `stems`.
    pub fn stem_shape(&self) -> Option<&Arc<StemShape>> {
        self.stem_shape.as_ref()
    }

    /// Grammar stem-class signatures and entry counts for `stems`.
    pub fn class_signatures(&self) -> &'a [ClassSignature] {
        self.class_signatures
    }

    /// Live open-document per-class probabilities for `stems`, if active.
    pub fn doc_class_probs(&self) -> Option<&HashMap<String, f64>> {
        self.doc_class_probs.as_deref()
    }

    /// Live open-document probability for `class_id`, if available.
    pub fn doc_class_probability(&self, class_id: &str) -> Option<f64> {
        self.doc_class_probs
            .as_deref()
            .and_then(|probs| probs.get(class_id).copied())
    }

    /// Optional sequence/prefix context signals.
    pub fn context(&self) -> &ContextSignals<'a> {
        &self.context
    }
}
