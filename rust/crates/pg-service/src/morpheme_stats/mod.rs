//! Word-shape counts of texts (#1389): how often each stem class and each root occurs with each exact sequence of affixes.
//!
//! Every distinct word is parsed once, however often it occurs. A word with several distinct readings splits its type
//! over them in integer units of `1 / SPLIT_SCALE`. Words the grammar does not analyse add to no row; `totals` says how many
//! there were. Counts are integers, so the document is the same bytes at any thread count, and the counts of two sets of
//! texts add. The module holds no cache: a word is parsed, counted and forgotten.

mod count;
mod document;
mod em;
mod inventory;
pub mod live;
#[cfg(test)]
mod live_tests;
pub mod pack;
pub mod reading_rank;
pub mod recency;
mod shape;
#[cfg(test)]
mod shape_real_tests;
#[cfg(test)]
mod shape_tests;
#[cfg(test)]
mod tests;
mod training;

use std::collections::BTreeMap;

use pg_analyzer::Joining;
use unicode_normalization::UnicodeNormalization;

use crate::text_policy::segment::segment_words_with_policy;

pub use count::{Weighting, WeightingReport, DEFAULT_EM_ROUNDS, MAX_EM_ROUNDS};
pub use document::{MorphemeStats, Totals, SCHEMA, SCHEMA_VERSION, SPLIT_SCALE};
pub use live::{
    Coverage, CoverageState, DocumentCounts, Documents, LiveError, PartialReason, TextEdit,
};
pub use pack::{
    canonical_stats_sha256, canonical_word_counts_sha256, decode_pack_morpheme_stats,
    encode_pack_morpheme_stats, encode_pack_morpheme_stats_with_words, inventory_digest_of,
    load_pack_training_for_grammar, PackMorphemeStats, PackMorphemeStatsSource,
    TrainingCountsOrigin, TrainingCountsReport, TrainingCountsSource, TrainingCountsStatus,
    TrainingMismatch, PACK_STATS_SCHEMA, PACK_STATS_SCHEMA_VERSION, PACK_STATS_SCHEMA_VERSION_V2,
};
pub use recency::{
    idf_gate, idf_gate_from_counts, idf_gated_recency, IdfGateConfig, RecentWindow,
    DEFAULT_FULL_IC_NATS, DEFAULT_HALF_LIFE_TOKENS, DEFAULT_MIN_IC_NATS, DEFAULT_WINDOW_CAPACITY,
    MAX_WINDOW_CAPACITY,
};
pub use shape::{Shape, ShapeCounts, ShapeError, ShapeLexicon, ShapeReading, ShapeRoot};
pub use training::{
    blended_penalty, LiveShape, LoadError, Loaded, ShapeMapper, Training, MAX_INVENTORY,
};

use crate::Session;

/// The most distinct words one text may hold. A whole Bible has about 56,000; a text past the limit is refused.
pub const MAX_TYPES_PER_TEXT: usize = 2_000_000;

/// Why a count was refused or failed.
#[derive(Debug)]
pub enum CountError {
    /// A text has more distinct words than the limit; nothing is dropped, the count is refused.
    TooManyTypes { text: usize, limit: usize },
    /// A text could not be read, or is not UTF-8.
    Read { text: usize, error: std::io::Error },
    /// The grammar's inventory could not be built.
    Inventory(String),
    /// A count passed 2^64.
    Overflow(String),
}

impl std::fmt::Display for CountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyTypes { text, limit } => write!(
                f,
                "text {} has more than {limit} distinct words, the most one text may hold; split it into several texts",
                text + 1
            ),
            Self::Read { text, error } => write!(f, "text {}: {error}", text + 1),
            Self::Inventory(message) | Self::Overflow(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for CountError {}

/// Counts the morphemes and groups of `texts`, each read line by line as a separate text, on `threads` threads.
/// Words are the word-forming runs of the session's own writing system, in NFC. Memory is the words of each text
/// with their counts, at most [`MAX_TYPES_PER_TEXT`] a text, never the text itself.
pub fn count_texts<R: std::io::BufRead>(
    session: &Session,
    texts: impl IntoIterator<Item = R>,
    threads: usize,
) -> Result<MorphemeStats, CountError> {
    count_texts_weighted(session, texts, threads, Weighting::Uniform).map(|(stats, _)| stats)
}

/// As [`count_texts`], with `weighting` choosing how an ambiguous word's units divide over its readings; `Weighting::Em` also returns what its rounds did.
pub fn count_texts_weighted<R: std::io::BufRead>(
    session: &Session,
    texts: impl IntoIterator<Item = R>,
    threads: usize,
    weighting: Weighting,
) -> Result<(MorphemeStats, Option<WeightingReport>), CountError> {
    count_texts_limited(session, texts, threads, MAX_TYPES_PER_TEXT, weighting)
}

fn count_texts_limited<R: std::io::BufRead>(
    session: &Session,
    texts: impl IntoIterator<Item = R>,
    threads: usize,
    limit: usize,
    weighting: Weighting,
) -> Result<(MorphemeStats, Option<WeightingReport>), CountError> {
    let inventory = inventory::Inventory::of(session.grammar()).map_err(CountError::Inventory)?;
    let (_, profile) = session
        .segmentation_profile(None)
        .map_err(|error| CountError::Inventory(error.message))?;
    let policy = session.text_policy();
    let mut words: BTreeMap<String, count::Occurrences> = BTreeMap::new();
    let mut count = 0u64;
    for (index, mut text) in texts.into_iter().enumerate() {
        count += 1;
        let mut here: BTreeMap<String, u64> = BTreeMap::new();
        let mut line = String::new();
        loop {
            line.clear();
            match text.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) => return Err(CountError::Read { text: index, error }),
            }
            for occurrence in
                segment_words_with_policy(&line, profile, Joining::Joiners, &policy.effective)
            {
                let word: String = occurrence.text.nfc().collect();
                if here.len() >= limit && !here.contains_key(&word) {
                    return Err(CountError::TooManyTypes { text: index, limit });
                }
                *here.entry(word).or_default() += 1;
            }
        }
        for (word, tokens) in here {
            words.entry(word).or_default().push((index, tokens));
        }
    }
    count::count_words(session, &inventory, &words, count, threads, weighting)
}

pub(super) fn to_nfc(word: &str) -> std::borrow::Cow<'_, str> {
    if unicode_normalization::is_nfc(word) {
        word.into()
    } else {
        word.nfc().collect::<String>().into()
    }
}

pub(super) fn segment_nfc(
    text: &str,
    profile: &pg_analyzer::SegmentationProfile,
    policy: &crate::text_policy::EffectiveTextPolicy,
) -> Vec<String> {
    segment_words_with_policy(text, profile, Joining::Joiners, policy)
        .into_iter()
        .map(|occ| occ.text.nfc().collect())
        .collect()
}

/// Memory and document caps for live session document counting (#1339).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentStatsLimits {
    /// Maximum tracked bytes across all open documents in a session (`0` disables live counting).
    pub max_bytes: usize,
    /// Maximum number of concurrently open documents in a session (`0` disables live counting).
    pub max_docs: usize,
}

impl DocumentStatsLimits {
    /// Default byte limit for the current target (`8 MiB` native, `4 MiB` wasm32).
    #[cfg(target_arch = "wasm32")]
    pub const DEFAULT_MAX_BYTES: usize = 4 * 1024 * 1024;
    /// Default byte limit for the current target (`8 MiB` native, `4 MiB` wasm32).
    #[cfg(not(target_arch = "wasm32"))]
    pub const DEFAULT_MAX_BYTES: usize = 8 * 1024 * 1024;
    /// Default maximum number of concurrently open documents in a session.
    pub const DEFAULT_MAX_DOCS: usize = 8;

    /// Constructs explicit live document counting limits (`0` for either disables counting).
    pub const fn new(max_bytes: usize, max_docs: usize) -> Self {
        Self {
            max_bytes,
            max_docs,
        }
    }

    /// Disables live document counting (every open request is refused with `documents_full`).
    pub const fn disabled() -> Self {
        Self {
            max_bytes: 0,
            max_docs: 0,
        }
    }

    /// Returns a copy with `max_bytes` overridden.
    pub const fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// Returns a copy with `max_docs` overridden.
    pub const fn with_max_docs(mut self, max_docs: usize) -> Self {
        self.max_docs = max_docs;
        self
    }

    /// True when either cap is zero so no live document can be opened.
    pub const fn is_disabled(&self) -> bool {
        self.max_bytes == 0 || self.max_docs == 0
    }
}

impl Default for DocumentStatsLimits {
    fn default() -> Self {
        Self {
            max_bytes: Self::DEFAULT_MAX_BYTES,
            max_docs: Self::DEFAULT_MAX_DOCS,
        }
    }
}
