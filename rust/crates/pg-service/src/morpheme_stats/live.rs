//! Live per-document word-shape counters (#1339), updated incrementally from word verdicts.

use pg_analyzer::rewrite::lowercase_for_locale;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use pg_analyzer::Joining;
use pg_lexicon::Revision;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use super::count::{extract_readings, shares, ReadingShape};
use super::document::{MorphemeStats, Totals};
use super::inventory::Inventory;
use super::shape::{Shape, ShapeCounts};
use super::training::LiveShape;
use crate::ranking::SurfaceWordCounts;
use crate::text_policy::segment::segment_words_with_policy;
use crate::text_policy::EffectiveTextPolicy;
use crate::{Bounds, CancelToken, Session, StopReason};

/// Fixed per-entry overhead in [`DocumentCounts::words`] (`HashMap` bucket + `Box<str>` heap header).
const WORD_ENTRY_OVERHEAD: usize = 64;
/// Fixed per-document overhead in [`Documents`] (`DocumentCounts` fields + map entry).
const DOC_OVERHEAD: usize = 256;
/// Heap overhead for one boxed [`ParsedData`] payload (struct size + allocator header).
const PARSED_BOX_OVERHEAD: usize = std::mem::size_of::<ParsedData>() + 16;
/// Allocator header overhead for one non-empty `Box<[T]>` slice.
const SLICE_HEADER_OVERHEAD: usize = 16;

/// Memory and document caps for live session document counting (#1339).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

/// One text replacement in a document edit request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEdit<'a> {
    pub removed: &'a str,
    pub added: &'a str,
}

/// Whether live document counts cover every word in the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum CoverageState {
    Complete,
    Partial,
}

/// Why a document's live counts are partial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum PartialReason {
    Pending,
    Recount,
    Cap,
}

/// Explicit coverage report for a live document's counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub state: CoverageState,
    pub reason: Option<PartialReason>,
    pub tokens: u64,
    pub types: u64,
    pub checked_types: u64,
    pub pending_types: u64,
    pub uncounted_types: u64,
    pub unparsed_types: u64,
    pub incomplete_types: u64,
    pub revision: Revision,
}

/// Typed errors returned by live document counting operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveError {
    /// Removing a word that has fewer occurrences than requested (host text diverged).
    DocumentDrift { doc_id: String, word: String },
    /// Opening a new document would exceed `max_docs` or `max_bytes`.
    DocumentsFull {
        max_docs: usize,
        max_bytes: usize,
        open_docs: usize,
        used_bytes: usize,
    },
    /// Operation named a document id that is not open.
    UnknownDocument { doc_id: String },
    /// Document id is already open under a different grammar slot in this session.
    WrongGrammar { doc_id: String, owner_slot: usize },
    /// The grammar could not build its inventory or segmentation profile.
    Inventory(String),
    /// A counter overflowed its integer bound.
    Overflow(String),
    /// Subtracting counts would underflow below zero.
    Underflow(String),
}

impl std::fmt::Display for LiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DocumentDrift { doc_id, word } => write!(
                f,
                "document {doc_id:?} drifted: cannot remove word {word:?} with no remaining occurrences"
            ),
            Self::DocumentsFull {
                max_docs,
                max_bytes,
                open_docs,
                used_bytes,
            } => write!(
                f,
                "cannot open document: {open_docs}/{max_docs} documents open, {used_bytes}/{max_bytes} bytes used"
            ),
            Self::UnknownDocument { doc_id } => write!(f, "unknown document {doc_id:?}"),
            Self::WrongGrammar { doc_id, owner_slot } => write!(
                f,
                "document {doc_id:?} is already open in grammar slot {owner_slot}"
            ),
            Self::Inventory(msg) | Self::Overflow(msg) | Self::Underflow(msg) => {
                f.write_str(msg)
            }
        }
    }
}

impl std::error::Error for LiveError {}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SingleContrib {
    class: u32,
    /// `u32::MAX` denotes an Added stem (`None`).
    root: u32,
    units: u32,
    affix_len: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedData {
    compound_units: u32,
    singles: Box<[SingleContrib]>,
    affixes: Box<[u32]>,
}

impl ParsedData {
    fn from_readings(readings: &[ReadingShape]) -> Self {
        let mut compound_units: u32 = 0;
        let mut singles = Vec::new();
        let mut affixes = Vec::new();
        for (shape, share) in readings.iter().zip(shares(readings.len())) {
            let share_u32 = u32::try_from(share).expect("SPLIT_SCALE fits in u32");
            match shape {
                ReadingShape::Empty => {}
                ReadingShape::Single {
                    class,
                    root,
                    affixes: seq,
                } => {
                    let affix_len = u32::try_from(seq.len()).expect("affix count fits in u32");
                    affixes.extend_from_slice(seq);
                    singles.push(SingleContrib {
                        class: *class,
                        root: root.unwrap_or(u32::MAX),
                        units: share_u32,
                        affix_len,
                    });
                }
                ReadingShape::Compound { .. } => {
                    compound_units += share_u32;
                }
            }
        }
        Self {
            compound_units,
            singles: singles.into_boxed_slice(),
            affixes: affixes.into_boxed_slice(),
        }
    }

    fn single_shapes(&self) -> impl Iterator<Item = (u32, Option<u32>, &[u32], u64)> + '_ {
        let mut offset = 0usize;
        self.singles.iter().map(move |s| {
            let len = s.affix_len as usize;
            let seq = &self.affixes[offset..offset + len];
            offset += len;
            let root = (s.root != u32::MAX).then_some(s.root);
            (s.class, root, seq, u64::from(s.units))
        })
    }

    fn credit_to(&self, shape: &mut ShapeCounts) {
        for (class, root, seq, units) in self.single_shapes() {
            shape.add_single(class, root, seq, units);
        }
        if self.compound_units > 0 {
            shape.add_compound(u64::from(self.compound_units));
        }
    }

    fn uncredit_from(&self, shape: &mut ShapeCounts) -> Result<(), LiveError> {
        shape
            .sub_readings(self.single_shapes(), u64::from(self.compound_units))
            .map_err(|e| LiveError::Underflow(e.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Record {
    Pending,
    Unparsed,
    Incomplete,
    Parsed(Box<ParsedData>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    occurrences: u32,
    record: Record,
}

fn record_bytes(record: &Record) -> usize {
    match record {
        Record::Pending | Record::Unparsed | Record::Incomplete => 0,
        Record::Parsed(data) => {
            let singles_bytes = if data.singles.is_empty() {
                0
            } else {
                SLICE_HEADER_OVERHEAD + data.singles.len() * std::mem::size_of::<SingleContrib>()
            };
            let affixes_bytes = if data.affixes.is_empty() {
                0
            } else {
                SLICE_HEADER_OVERHEAD + data.affixes.len() * std::mem::size_of::<u32>()
            };
            PARSED_BOX_OVERHEAD + singles_bytes + affixes_bytes
        }
    }
}

fn entry_bytes(word: &str, record: &Record) -> usize {
    WORD_ENTRY_OVERHEAD + word.len() + record_bytes(record)
}

fn doc_base_bytes(doc_id: &str) -> usize {
    DOC_OVERHEAD + doc_id.len()
}

/// Live word-shape counts for one open document.
#[derive(Debug, Clone)]
pub struct DocumentCounts {
    slot_idx: usize,
    id_len: usize,
    generation: u64,
    words: HashMap<Box<str>, Entry>,
    words_bytes: usize,
    word_version: u64,
    shape_version: u64,
    cached_word_counts: Option<(u64, Arc<SurfaceWordCounts>)>,
    shape: ShapeCounts,
    totals: Totals,
    revision: Revision,
    pending_types: u64,
    recount: bool,
    uncounted_types: u64,
    uncounted_tokens: u64,
}

impl DocumentCounts {
    fn new(doc_id: &str, slot_idx: usize, generation: u64, revision: Revision) -> Self {
        Self {
            slot_idx,
            id_len: doc_id.len(),
            generation,
            words: HashMap::new(),
            words_bytes: 0,
            word_version: 0,
            shape_version: 0,
            cached_word_counts: None,
            shape: ShapeCounts::new(),
            totals: Totals::default(),
            revision,
            pending_types: 0,
            recount: false,
            uncounted_types: 0,
            uncounted_tokens: 0,
        }
    }

    fn bump_word_version(&mut self) {
        self.word_version = self.word_version.wrapping_add(1);
        self.cached_word_counts = None;
    }

    fn bump_shape_version(&mut self) {
        self.shape_version = self.shape_version.wrapping_add(1);
    }

    /// Lazily builds and caches the NFC surface-word count snapshot for the current `word_version` (`None` when empty).
    pub(super) fn word_counts_snapshot(&mut self) -> Option<Arc<SurfaceWordCounts>> {
        if self.words.is_empty() {
            self.cached_word_counts = None;
            return None;
        }
        if let Some((version, cached)) = &self.cached_word_counts {
            if *version == self.word_version {
                return Some(Arc::clone(cached));
            }
        }
        let built = Arc::new(SurfaceWordCounts::from_entries(
            self.words.iter().map(|(w, e)| (w.as_ref(), e.occurrences)),
        ));
        self.cached_word_counts = Some((self.word_version, Arc::clone(&built)));
        Some(built)
    }

    /// Monotonic version incremented only when `words` surface-word occurrences change (never on parsing steps).
    #[cfg(test)]
    pub(crate) fn word_version(&self) -> u64 {
        self.word_version
    }

    /// True when the lazy [`SurfaceWordCounts`] snapshot is currently materialized.
    #[cfg(test)]
    pub(crate) fn has_cached_word_counts(&self) -> bool {
        self.cached_word_counts.is_some()
    }

    /// Tracked upper-bound memory bytes held for this document.
    pub fn bytes(&self) -> usize {
        DOC_OVERHEAD + self.id_len + self.words_bytes + self.shape.tracked_bytes()
    }

    /// Totals of counted words in this document.
    pub fn totals(&self) -> Totals {
        self.totals
    }

    /// Number of distinct counted NFC words currently held.
    pub fn word_count(&self) -> usize {
        self.words.len()
    }

    /// Recorded occurrences of `word` (NFC-normalized), or 0 if absent/uncounted.
    pub fn occurrences(&self, word: &str) -> u32 {
        let nfc = to_nfc(word);
        self.words.get(nfc.as_ref()).map_or(0, |e| e.occurrences)
    }

    /// Number of distinct words refused at the byte cap.
    pub fn uncounted_types(&self) -> u64 {
        self.uncounted_types
    }

    /// Number of token occurrences refused at the byte cap.
    pub fn uncounted_tokens(&self) -> u64 {
        self.uncounted_tokens
    }

    /// Returns the rounded whole-unit count of parsed readings for dense lexical `root` in this document (`0` when unparsed or absent).
    pub fn doc_root_count(&self, root: u32) -> u32 {
        let units = self
            .shape
            .root_totals()
            .find_map(|(r, u)| (r == root).then_some(u))
            .unwrap_or(0);
        if units == 0 {
            return 0;
        }
        let scale = super::document::SPLIT_SCALE;
        ((units + scale / 2) / scale).min(u64::from(u32::MAX)) as u32
    }

    /// Underlying sparse v2 shape-count tables.
    pub fn shape(&self) -> &ShapeCounts {
        &self.shape
    }

    /// Lexicon revision at which the non-pending records were computed.
    pub fn revision(&self) -> &Revision {
        &self.revision
    }

    /// Coverage summary for this document.
    pub fn coverage(&self) -> Coverage {
        let reason = if self.uncounted_types > 0 {
            Some(PartialReason::Cap)
        } else if self.recount && self.pending_types > 0 {
            Some(PartialReason::Recount)
        } else if self.pending_types > 0 {
            Some(PartialReason::Pending)
        } else {
            None
        };
        let state = if reason.is_some() {
            CoverageState::Partial
        } else {
            CoverageState::Complete
        };
        Coverage {
            state,
            reason,
            tokens: self.totals.tokens + self.uncounted_tokens,
            types: self.totals.types + self.uncounted_types,
            checked_types: self.totals.parsed_types
                + self.totals.unparsed_types
                + self.totals.incomplete_types,
            pending_types: self.pending_types,
            uncounted_types: self.uncounted_types,
            unparsed_types: self.totals.unparsed_types,
            incomplete_types: self.totals.incomplete_types,
            revision: self.revision.clone(),
        }
    }

    /// Exports a `pangloss.morpheme-stats/2` snapshot matching [`super::count_texts`] on the counted words.
    pub(super) fn to_morpheme_stats(&self, inventory: &Inventory) -> MorphemeStats {
        let shape = &inventory.shape;
        MorphemeStats::from_counts(
            inventory.digest.clone(),
            1,
            self.totals,
            &self.shape,
            (&shape.classes, &shape.affixes, &shape.roots),
        )
    }

    fn reset_to_revision(&mut self, revision: Revision) {
        if !self.words.is_empty() {
            self.bump_word_version();
        } else {
            self.cached_word_counts = None;
        }
        self.words.clear();
        self.words.shrink_to_fit();
        self.words_bytes = 0;
        self.shape = ShapeCounts::new();
        self.bump_shape_version();
        self.totals = Totals::default();
        self.revision = revision;
        self.pending_types = 0;
        self.recount = false;
        self.uncounted_types = 0;
        self.uncounted_tokens = 0;
    }

    fn invalidate_for_revision(&mut self, revision: Revision) {
        if self.revision == revision {
            return;
        }
        self.shape = ShapeCounts::new();
        self.bump_shape_version();
        self.totals.parsed_types = 0;
        self.totals.unparsed_types = 0;
        self.totals.incomplete_types = 0;
        let mut new_words_bytes = 0usize;
        for (word, entry) in &mut self.words {
            entry.record = Record::Pending;
            new_words_bytes += entry_bytes(word, &Record::Pending);
        }
        self.words_bytes = new_words_bytes;
        self.pending_types = self.words.len() as u64;
        self.recount = self.pending_types > 0;
        self.revision = revision;
    }

    fn add_existing(&mut self, word: &str, count: u32) -> Result<bool, LiveError> {
        let Some(entry) = self.words.get_mut(word) else {
            return Ok(false);
        };
        entry.occurrences = entry
            .occurrences
            .checked_add(count)
            .ok_or_else(|| LiveError::Overflow(format!("word {word:?} occurrences overflowed")))?;
        self.totals.tokens += u64::from(count);
        if count > 0 {
            self.bump_word_version();
        }
        Ok(true)
    }

    fn remove_occurrences(&mut self, word: &str, count: u32) -> Result<(), LiveError> {
        let Some(entry) = self.words.get_mut(word) else {
            return Err(LiveError::Underflow(format!(
                "word {word:?} missing during removal"
            )));
        };
        if count < entry.occurrences {
            entry.occurrences -= count;
            self.totals.tokens -= u64::from(count);
            if count > 0 {
                self.bump_word_version();
            }
            return Ok(());
        }
        let removed = self.words.remove(word).expect("word existed");
        self.words_bytes -= entry_bytes(word, &removed.record);
        self.totals.tokens -= u64::from(removed.occurrences);
        self.totals.types -= 1;
        self.bump_word_version();
        match removed.record {
            Record::Pending => {
                self.pending_types -= 1;
                if self.pending_types == 0 {
                    self.recount = false;
                }
            }
            Record::Unparsed => self.totals.unparsed_types -= 1,
            Record::Incomplete => self.totals.incomplete_types -= 1,
            Record::Parsed(data) => {
                self.totals.parsed_types -= 1;
                data.uncredit_from(&mut self.shape)?;
                self.bump_shape_version();
            }
        }
        if self.words.is_empty() {
            self.words.shrink_to_fit();
        }
        Ok(())
    }

    fn insert_new_within_cap(
        &mut self,
        word: String,
        count: u32,
        record: Record,
        other_docs_bytes: usize,
        max_bytes: usize,
    ) {
        let entry_cost = entry_bytes(&word, &record);
        let shape_cost = match &record {
            Record::Parsed(data) => self
                .shape
                .additional_bytes(data.single_shapes().map(|(c, r, s, _)| (c, r, s))),
            _ => 0,
        };
        if other_docs_bytes
            .saturating_add(self.bytes())
            .saturating_add(entry_cost)
            .saturating_add(shape_cost)
            > max_bytes
        {
            self.uncounted_types += 1;
            self.uncounted_tokens += u64::from(count);
            return;
        }
        match &record {
            Record::Pending => self.pending_types += 1,
            Record::Unparsed => self.totals.unparsed_types += 1,
            Record::Incomplete => self.totals.incomplete_types += 1,
            Record::Parsed(data) => {
                self.totals.parsed_types += 1;
                data.credit_to(&mut self.shape);
                self.bump_shape_version();
            }
        }
        self.totals.types += 1;
        self.totals.tokens += u64::from(count);
        self.words_bytes += entry_cost;
        self.words.insert(
            word.into_boxed_str(),
            Entry {
                occurrences: count,
                record,
            },
        );
        self.bump_word_version();
    }

    fn resolve_pending_within_cap(
        &mut self,
        word: &str,
        record: Record,
        other_docs_bytes: usize,
        max_bytes: usize,
    ) {
        let extra_entry = record_bytes(&record);
        let shape_cost = match &record {
            Record::Parsed(data) => self
                .shape
                .additional_bytes(data.single_shapes().map(|(c, r, s, _)| (c, r, s))),
            _ => 0,
        };
        if other_docs_bytes
            .saturating_add(self.bytes())
            .saturating_add(extra_entry)
            .saturating_add(shape_cost)
            > max_bytes
        {
            let removed = self.words.remove(word).expect("pending word existed");
            self.words_bytes -= entry_bytes(word, &removed.record);
            self.totals.types -= 1;
            self.totals.tokens -= u64::from(removed.occurrences);
            self.pending_types -= 1;
            self.uncounted_types += 1;
            self.uncounted_tokens += u64::from(removed.occurrences);
            self.bump_word_version();
            if self.pending_types == 0 {
                self.recount = false;
            }
            if self.words.is_empty() {
                self.words.shrink_to_fit();
            }
            return;
        }
        self.pending_types -= 1;
        if self.pending_types == 0 {
            self.recount = false;
        }
        match &record {
            Record::Pending => {
                self.pending_types += 1;
            }
            Record::Unparsed => self.totals.unparsed_types += 1,
            Record::Incomplete => self.totals.incomplete_types += 1,
            Record::Parsed(data) => {
                self.totals.parsed_types += 1;
                data.credit_to(&mut self.shape);
                self.bump_shape_version();
            }
        }
        self.words_bytes += extra_entry;
        let entry = self.words.get_mut(word).expect("pending word existed");
        entry.record = record;
    }
}

/// Ranking snapshot read from an open document for one `suggest` or `predict` request.
pub(crate) struct RankSnapshot {
    pub(crate) slot_idx: usize,
    pub(crate) coverage: CoverageState,
    pub(crate) generation: u64,
    pub(crate) word_version: u64,
    pub(crate) shape_version: u64,
    pub(crate) live_shape: Option<LiveShape>,
    pub(crate) word_counts: Option<Arc<SurfaceWordCounts>>,
    pub(crate) has_parsed: bool,
}

/// Per-session container of live counted documents under a shared memory and document cap.
pub struct Documents {
    limits: DocumentStatsLimits,
    next_doc_generation: u64,
    docs: BTreeMap<String, DocumentCounts>,
    bytes: usize,
    inventories: HashMap<usize, Result<Arc<Inventory>, String>>,
}

impl std::fmt::Debug for Documents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Documents")
            .field("limits", &self.limits)
            .field("doc_count", &self.docs.len())
            .field("bytes", &self.bytes)
            .finish()
    }
}

impl Default for Documents {
    fn default() -> Self {
        Self::new(DocumentStatsLimits::default())
    }
}

impl Documents {
    /// Creates an empty live document table with `limits`.
    pub fn new(limits: DocumentStatsLimits) -> Self {
        Self {
            limits,
            next_doc_generation: 1,
            docs: BTreeMap::new(),
            bytes: 0,
            inventories: HashMap::new(),
        }
    }

    fn alloc_generation(&mut self) -> u64 {
        let gen = self.next_doc_generation;
        self.next_doc_generation = self.next_doc_generation.wrapping_add(1).max(1);
        gen
    }

    pub fn limits(&self) -> DocumentStatsLimits {
        self.limits
    }

    /// Total tracked bytes across all open documents.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Number of currently open documents.
    pub fn doc_count(&self) -> usize {
        self.docs.len()
    }

    pub fn get(&self, doc_id: &str) -> Option<&DocumentCounts> {
        self.docs.get(doc_id)
    }

    /// Grammar slot owning an open `doc_id`, if any.
    pub(crate) fn owner_of(&self, doc_id: &str) -> Option<usize> {
        self.docs.get(doc_id).map(|d| d.slot_idx)
    }

    /// `(slot_idx, generation, word_version, shape_version)` for an open `doc_id` without materializing snapshots.
    pub(crate) fn doc_state(&self, doc_id: &str) -> Option<(usize, u64, u64, u64)> {
        self.docs
            .get(doc_id)
            .map(|d| (d.slot_idx, d.generation, d.word_version, d.shape_version))
    }

    fn check_owner(&self, doc_id: &str, slot_idx: usize) -> Result<(), LiveError> {
        if let Some(doc) = self.docs.get(doc_id) {
            if doc.slot_idx != slot_idx {
                return Err(LiveError::WrongGrammar {
                    doc_id: doc_id.to_string(),
                    owner_slot: doc.slot_idx,
                });
            }
        }
        Ok(())
    }

    fn inventory(
        &mut self,
        session: &Session,
        slot_idx: usize,
    ) -> Result<Arc<Inventory>, LiveError> {
        let res = self
            .inventories
            .entry(slot_idx)
            .or_insert_with(|| Inventory::of(session.grammar_of(slot_idx)).map(Arc::new));
        match res {
            Ok(inv) => Ok(Arc::clone(inv)),
            Err(msg) => Err(LiveError::Inventory(msg.clone())),
        }
    }

    fn ensure_can_open(&self, doc_id: &str, slot_idx: usize) -> Result<(), LiveError> {
        self.check_owner(doc_id, slot_idx)?;
        if self.docs.contains_key(doc_id) {
            return Ok(());
        }
        let needed = doc_base_bytes(doc_id);
        if self.docs.len() >= self.limits.max_docs
            || self.bytes.saturating_add(needed) > self.limits.max_bytes
        {
            return Err(LiveError::DocumentsFull {
                max_docs: self.limits.max_docs,
                max_bytes: self.limits.max_bytes,
                open_docs: self.docs.len(),
                used_bytes: self.bytes,
            });
        }
        Ok(())
    }

    /// Opens `doc_id` if not already open, returning its counts.
    pub fn open(&mut self, doc_id: &str, session: &Session) -> Result<&DocumentCounts, LiveError> {
        let _ = self.inventory(session, 0)?;
        if !self.docs.contains_key(doc_id) {
            self.ensure_can_open(doc_id, 0)?;
            let gen = self.alloc_generation();
            let doc = DocumentCounts::new(doc_id, 0, gen, session.lexicon_revision_of(0));
            self.bytes += doc.bytes();
            self.docs.insert(doc_id.to_string(), doc);
        }
        Ok(self.docs.get(doc_id).expect("doc inserted"))
    }

    /// Closes `doc_id` and frees its tracked bytes; returns `true` if it was open.
    pub fn close(&mut self, doc_id: &str) -> bool {
        let Some(doc) = self.docs.remove(doc_id) else {
            return false;
        };
        self.bytes -= doc.bytes();
        true
    }

    /// Returns the coverage report of an open document.
    pub fn coverage(&self, doc_id: &str) -> Result<Coverage, LiveError> {
        self.docs
            .get(doc_id)
            .map(DocumentCounts::coverage)
            .ok_or_else(|| LiveError::UnknownDocument {
                doc_id: doc_id.to_string(),
            })
    }

    /// Produces a v2 `MorphemeStats` document matching [`super::count_texts`] for `doc_id`'s counted words.
    pub fn snapshot(
        &mut self,
        doc_id: &str,
        session: &Session,
    ) -> Result<MorphemeStats, LiveError> {
        self.snapshot_for(doc_id, session, 0)
    }

    pub(crate) fn snapshot_for(
        &mut self,
        doc_id: &str,
        session: &Session,
        slot_idx: usize,
    ) -> Result<MorphemeStats, LiveError> {
        self.check_owner(doc_id, slot_idx)?;
        if !self.docs.contains_key(doc_id) {
            return Err(LiveError::UnknownDocument {
                doc_id: doc_id.to_string(),
            });
        }
        let inventory = self.inventory(session, slot_idx)?;
        let doc = self.docs.get(doc_id).expect("doc existed");
        Ok(doc.to_morpheme_stats(&inventory))
    }

    /// Reads an open document's coverage state (`Partial` if its revision lags behind the session) and optionally builds a compiled v2 `LiveShape` (when parsed tokens exist) and/or a cached `SurfaceWordCounts` snapshot (works even when `maxChecks: 0`).
    pub(crate) fn rank_snapshot(
        &mut self,
        doc_id: &str,
        session: &Session,
        want_word_shape: bool,
        want_word_counts: bool,
    ) -> Result<RankSnapshot, LiveError> {
        let current_rev = session.lexicon_revision_of(
            self.docs
                .get(doc_id)
                .ok_or_else(|| LiveError::UnknownDocument {
                    doc_id: doc_id.to_string(),
                })?
                .slot_idx,
        );
        let doc = self
            .docs
            .get_mut(doc_id)
            .ok_or_else(|| LiveError::UnknownDocument {
                doc_id: doc_id.to_string(),
            })?;
        let slot_idx = doc.slot_idx;
        let generation = doc.generation;
        let word_version = doc.word_version;
        let shape_version = doc.shape_version;
        let coverage =
            if doc.revision() != &current_rev || doc.coverage().state == CoverageState::Partial {
                CoverageState::Partial
            } else {
                CoverageState::Complete
            };
        let word_counts = if want_word_counts {
            doc.word_counts_snapshot()
        } else {
            None
        };
        let has_parsed = doc.shape.single_readings() > 0 || doc.shape.compound_readings() > 0;
        if !want_word_shape || !has_parsed {
            return Ok(RankSnapshot {
                slot_idx,
                coverage,
                generation,
                word_version,
                shape_version,
                live_shape: None,
                word_counts,
                has_parsed,
            });
        }
        let inventory = self.inventory(session, slot_idx)?;
        let doc = self.docs.get(doc_id).expect("doc existed");
        let shape = Shape::new(&doc.shape, inventory.shape.lexicon.clone())
            .map_err(|e| LiveError::Inventory(e.to_string()))?;
        Ok(RankSnapshot {
            slot_idx,
            coverage,
            generation,
            word_version,
            shape_version,
            live_shape: Some(LiveShape::new(&inventory.shape, shape)),
            word_counts,
            has_parsed,
        })
    }

    /// Validates `doc_id` and optionally returns per-class probabilities `P_doc(class)` when the document has parsed tokens.
    pub(crate) fn class_probabilities(
        &mut self,
        doc_id: &str,
        session: &Session,
        slot_idx: usize,
        build_probs: bool,
    ) -> Result<Option<HashMap<String, f64>>, LiveError> {
        self.check_owner(doc_id, slot_idx)?;
        let doc = self
            .docs
            .get(doc_id)
            .ok_or_else(|| LiveError::UnknownDocument {
                doc_id: doc_id.to_string(),
            })?;
        let has_parsed = doc.shape.single_readings() > 0 || doc.shape.compound_readings() > 0;
        if !build_probs || !has_parsed {
            return Ok(None);
        }
        let inventory = self.inventory(session, slot_idx)?;
        let doc = self.docs.get(doc_id).expect("doc existed");
        let shape = Shape::new(&doc.shape, inventory.shape.lexicon.clone())
            .map_err(|e| LiveError::Inventory(e.to_string()))?;
        let probs = inventory
            .shape
            .class_ids
            .iter()
            .map(|(key, &class_id)| (key.clone(), shape.p_class(class_id)))
            .collect();
        Ok(Some(probs))
    }

    /// Applies exact word-level removed/added deltas to `doc_id`, checking all added words synchronously.
    pub fn apply_word_deltas(
        &mut self,
        doc_id: &str,
        session: &Session,
        removed: &[&str],
        added: &[&str],
    ) -> Result<Coverage, LiveError> {
        let cancel = CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);
        self.apply_word_deltas_bounded(doc_id, session, removed, added, usize::MAX, &bounds)
    }

    /// Applies word-level removed/added deltas, checking up to `max_checks` new distinct words under `bounds`.
    pub fn apply_word_deltas_bounded(
        &mut self,
        doc_id: &str,
        session: &Session,
        removed: &[&str],
        added: &[&str],
        max_checks: usize,
        bounds: &Bounds,
    ) -> Result<Coverage, LiveError> {
        let rem: Vec<String> = removed.iter().map(|w| to_nfc(w).into_owned()).collect();
        let add: Vec<String> = added.iter().map(|w| to_nfc(w).into_owned()).collect();
        self.apply_word_edit_batches(doc_id, session, 0, [(rem, add)], max_checks, bounds)
            .map(|(coverage, _)| coverage)
    }

    /// Segments `edits` using the session's segmentation profile and applies them atomically.
    pub fn apply_text_edits(
        &mut self,
        doc_id: &str,
        session: &Session,
        edits: &[TextEdit<'_>],
    ) -> Result<Coverage, LiveError> {
        let cancel = CancelToken::new();
        let bounds = Bounds::unbounded(&cancel).with_text_policy(session.text_policy());
        self.apply_text_edits_bounded(doc_id, session, edits, usize::MAX, &bounds)
    }

    /// Bounded variant of [`Self::apply_text_edits`].
    pub fn apply_text_edits_bounded(
        &mut self,
        doc_id: &str,
        session: &Session,
        edits: &[TextEdit<'_>],
        max_checks: usize,
        bounds: &Bounds,
    ) -> Result<Coverage, LiveError> {
        self.apply_text_edits_bounded_with_stop_for(doc_id, session, 0, edits, max_checks, bounds)
            .map(|(coverage, _)| coverage)
    }

    pub(crate) fn apply_text_edits_bounded_with_stop_for(
        &mut self,
        doc_id: &str,
        session: &Session,
        slot_idx: usize,
        edits: &[TextEdit<'_>],
        max_checks: usize,
        bounds: &Bounds,
    ) -> Result<(Coverage, Option<StopReason>), LiveError> {
        self.check_owner(doc_id, slot_idx)?;
        let (_, profile) = session
            .segmentation_profile_of(slot_idx, None)
            .map_err(|e| LiveError::Inventory(e.message))?;
        let policy = bounds.text_policy_or_session_of(session, slot_idx);
        let batches: Vec<(Vec<String>, Vec<String>)> = edits
            .iter()
            .map(|e| {
                let rem = segment_nfc(e.removed, profile, &policy.effective);
                let add = segment_nfc(e.added, profile, &policy.effective);
                (rem, add)
            })
            .collect();
        self.apply_word_edit_batches(doc_id, session, slot_idx, batches, max_checks, bounds)
    }

    /// Replaces `doc_id`'s entire contents with `text`, checking all words synchronously.
    pub fn replace_text(
        &mut self,
        doc_id: &str,
        session: &Session,
        text: &str,
    ) -> Result<Coverage, LiveError> {
        let cancel = CancelToken::new();
        let bounds = Bounds::unbounded(&cancel).with_text_policy(session.text_policy());
        self.replace_text_bounded(doc_id, session, text, usize::MAX, &bounds)
    }

    /// Replaces `doc_id`'s entire contents with `text`, checking up to `max_checks` words under `bounds`.
    pub fn replace_text_bounded(
        &mut self,
        doc_id: &str,
        session: &Session,
        text: &str,
        max_checks: usize,
        bounds: &Bounds,
    ) -> Result<Coverage, LiveError> {
        self.replace_text_bounded_with_stop_for(doc_id, session, 0, text, max_checks, bounds)
            .map(|(coverage, _)| coverage)
    }

    pub(crate) fn replace_text_bounded_with_stop_for(
        &mut self,
        doc_id: &str,
        session: &Session,
        slot_idx: usize,
        text: &str,
        max_checks: usize,
        bounds: &Bounds,
    ) -> Result<(Coverage, Option<StopReason>), LiveError> {
        self.ensure_can_open(doc_id, slot_idx)?;
        let inventory = self.inventory(session, slot_idx)?;
        let (_, profile) = session
            .segmentation_profile_of(slot_idx, None)
            .map_err(|e| LiveError::Inventory(e.message))?;
        let words = segment_nfc(
            text,
            profile,
            &bounds
                .text_policy_or_session_of(session, slot_idx)
                .effective,
        );
        let mut added: BTreeMap<String, u32> = BTreeMap::new();
        for w in words {
            let entry = added.entry(w).or_default();
            *entry = entry
                .checked_add(1)
                .ok_or_else(|| LiveError::Overflow("word occurrences overflowed".into()))?;
        }
        let rev = session.lexicon_revision_of(slot_idx);
        let mut doc = match self.docs.remove(doc_id) {
            Some(mut existing) => {
                self.bytes -= existing.bytes();
                existing.reset_to_revision(rev);
                existing
            }
            None => {
                let gen = self.alloc_generation();
                DocumentCounts::new(doc_id, slot_idx, gen, rev)
            }
        };
        let other_docs_bytes = self.bytes;
        let stop_reason = self.apply_additions(
            &mut doc,
            session,
            slot_idx,
            &inventory,
            added,
            other_docs_bytes,
            max_checks,
            bounds,
        );
        self.bytes += doc.bytes();
        let coverage = doc.coverage();
        self.docs.insert(doc_id.to_string(), doc);
        Ok((coverage, stop_reason))
    }

    /// Checks up to `max_checks` pending words in `doc_id` under `bounds`.
    pub fn step(
        &mut self,
        doc_id: &str,
        session: &Session,
        max_checks: usize,
        bounds: &Bounds,
    ) -> Result<Coverage, LiveError> {
        self.step_with_stop_for(doc_id, session, 0, max_checks, bounds)
            .map(|(coverage, _)| coverage)
    }

    pub(crate) fn step_with_stop_for(
        &mut self,
        doc_id: &str,
        session: &Session,
        slot_idx: usize,
        max_checks: usize,
        bounds: &Bounds,
    ) -> Result<(Coverage, Option<StopReason>), LiveError> {
        self.check_owner(doc_id, slot_idx)?;
        if !self.docs.contains_key(doc_id) {
            return Err(LiveError::UnknownDocument {
                doc_id: doc_id.to_string(),
            });
        }
        let inventory = self.inventory(session, slot_idx)?;
        let current_rev = session.lexicon_revision_of(slot_idx);
        let mut doc = self.docs.remove(doc_id).expect("doc existed");
        self.bytes -= doc.bytes();
        let other_docs_bytes = self.bytes;

        if doc.revision != current_rev {
            doc.invalidate_for_revision(current_rev);
        }
        let mut stop_reason = None;
        if doc.pending_types > 0 && max_checks > 0 {
            let mut pending_words: Vec<String> = doc
                .words
                .iter()
                .filter(|(_, e)| matches!(e.record, Record::Pending))
                .map(|(w, _)| w.to_string())
                .collect();
            pending_words.sort();
            let mut checks_done = 0usize;
            for word in pending_words {
                if checks_done >= max_checks {
                    break;
                }
                if let Some(reason) = bounds.stop_now(0) {
                    stop_reason = Some(reason);
                    break;
                }
                match check_word_record(session, slot_idx, &inventory, &word, &doc.revision, bounds)
                {
                    CheckOutcome::RevisionChanged(new_rev) => {
                        doc.invalidate_for_revision(new_rev);
                        break;
                    }
                    CheckOutcome::Interrupted(reason) => {
                        stop_reason = Some(reason);
                        break;
                    }
                    CheckOutcome::Resolved(record) => {
                        checks_done += 1;
                        doc.resolve_pending_within_cap(
                            &word,
                            record,
                            other_docs_bytes,
                            self.limits.max_bytes,
                        );
                    }
                }
            }
        }

        self.bytes += doc.bytes();
        let coverage = doc.coverage();
        self.docs.insert(doc_id.to_string(), doc);
        Ok((coverage, stop_reason))
    }

    fn apply_word_edit_batches(
        &mut self,
        doc_id: &str,
        session: &Session,
        slot_idx: usize,
        batches: impl IntoIterator<Item = (Vec<String>, Vec<String>)>,
        max_checks: usize,
        bounds: &Bounds,
    ) -> Result<(Coverage, Option<StopReason>), LiveError> {
        self.ensure_can_open(doc_id, slot_idx)?;
        let inventory = self.inventory(session, slot_idx)?;

        let net = {
            let existing = self.docs.get(doc_id);
            validate_and_merge_batches(doc_id, existing, batches)?
        };

        let current_rev = session.lexicon_revision_of(slot_idx);
        let (existed, mut doc) = match self.docs.remove(doc_id) {
            Some(mut existing) => {
                self.bytes -= existing.bytes();
                if existing.revision != current_rev {
                    existing.invalidate_for_revision(current_rev);
                }
                (true, existing)
            }
            None => {
                let gen = self.alloc_generation();
                (
                    false,
                    DocumentCounts::new(doc_id, slot_idx, gen, current_rev),
                )
            }
        };
        let other_docs_bytes = self.bytes;

        let remove_res: Result<BTreeMap<String, u32>, LiveError> = (|| {
            let mut added = BTreeMap::new();
            for (word, delta) in net {
                if delta < 0 {
                    doc.remove_occurrences(&word, (-delta) as u32)?;
                } else if delta > 0 {
                    added.insert(word, delta as u32);
                }
            }
            Ok(added)
        })();
        let added = match remove_res {
            Ok(added) => added,
            Err(err) => {
                if existed {
                    self.bytes += doc.bytes();
                    self.docs.insert(doc_id.to_string(), doc);
                }
                return Err(err);
            }
        };

        let stop_reason = self.apply_additions(
            &mut doc,
            session,
            slot_idx,
            &inventory,
            added,
            other_docs_bytes,
            max_checks,
            bounds,
        );

        self.bytes += doc.bytes();
        let coverage = doc.coverage();
        self.docs.insert(doc_id.to_string(), doc);
        Ok((coverage, stop_reason))
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_additions(
        &self,
        doc: &mut DocumentCounts,
        session: &Session,
        slot_idx: usize,
        inventory: &Inventory,
        added: BTreeMap<String, u32>,
        other_docs_bytes: usize,
        max_checks: usize,
        bounds: &Bounds,
    ) -> Option<StopReason> {
        let mut checks_done = 0usize;
        let mut stop_reason = None;
        for (word, count) in added {
            if doc
                .add_existing(&word, count)
                .expect("validated addition cannot overflow")
            {
                continue;
            }
            let min_entry_bytes = WORD_ENTRY_OVERHEAD + word.len();
            if other_docs_bytes
                .saturating_add(doc.bytes())
                .saturating_add(min_entry_bytes)
                > self.limits.max_bytes
            {
                doc.uncounted_types += 1;
                doc.uncounted_tokens += u64::from(count);
                continue;
            }
            let record = if checks_done < max_checks && stop_reason.is_none() {
                if let Some(reason) = bounds.stop_now(0) {
                    stop_reason = Some(reason);
                    Record::Pending
                } else {
                    match check_word_record(
                        session,
                        slot_idx,
                        inventory,
                        &word,
                        &doc.revision,
                        bounds,
                    ) {
                        CheckOutcome::RevisionChanged(new_rev) => {
                            doc.invalidate_for_revision(new_rev);
                            checks_done += 1;
                            match check_word_record(
                                session,
                                slot_idx,
                                inventory,
                                &word,
                                &doc.revision,
                                bounds,
                            ) {
                                CheckOutcome::Resolved(rec) => rec,
                                CheckOutcome::Interrupted(reason) => {
                                    stop_reason = Some(reason);
                                    Record::Pending
                                }
                                CheckOutcome::RevisionChanged(newer_rev) => {
                                    doc.invalidate_for_revision(newer_rev);
                                    Record::Pending
                                }
                            }
                        }
                        CheckOutcome::Interrupted(reason) => {
                            stop_reason = Some(reason);
                            Record::Pending
                        }
                        CheckOutcome::Resolved(rec) => {
                            checks_done += 1;
                            rec
                        }
                    }
                }
            } else {
                Record::Pending
            };
            doc.insert_new_within_cap(word, count, record, other_docs_bytes, self.limits.max_bytes);
        }
        stop_reason
    }
}

fn validate_and_merge_batches(
    doc_id: &str,
    existing: Option<&DocumentCounts>,
    batches: impl IntoIterator<Item = (Vec<String>, Vec<String>)>,
) -> Result<BTreeMap<String, i64>, LiveError> {
    let mut net: BTreeMap<String, i64> = BTreeMap::new();
    let existing_occ = |w: &str| -> i64 { existing.map_or(0, |doc| i64::from(doc.occurrences(w))) };
    for (removed, added) in batches {
        for word in removed {
            let current = existing_occ(&word) + net.get(&word).copied().unwrap_or(0);
            if current <= 0 {
                return Err(LiveError::DocumentDrift {
                    doc_id: doc_id.to_string(),
                    word,
                });
            }
            *net.entry(word).or_default() -= 1;
        }
        for word in added {
            let current = existing_occ(&word) + net.get(&word).copied().unwrap_or(0);
            if current >= i64::from(u32::MAX) {
                return Err(LiveError::Overflow(format!(
                    "word {word:?} occurrences would exceed u32::MAX"
                )));
            }
            *net.entry(word).or_default() += 1;
        }
    }
    Ok(net)
}

enum CheckOutcome {
    Resolved(Record),
    Interrupted(StopReason),
    RevisionChanged(Revision),
}

fn interrupt_reason(verdict: &crate::WordVerdict) -> StopReason {
    if verdict.cancelled {
        StopReason::Cancelled
    } else if verdict.timed_out {
        StopReason::Deadline
    } else if verdict.word_mem_capped || verdict.capture_capped {
        StopReason::MemoryLimit
    } else {
        StopReason::WorkLimit
    }
}

fn check_word_record(
    session: &Session,
    slot_idx: usize,
    inventory: &Inventory,
    word: &str,
    expected_rev: &Revision,
    bounds: &Bounds,
) -> CheckOutcome {
    let written = session.check_word_bounded_of(slot_idx, word, bounds);
    if &written.revision != expected_rev {
        return CheckOutcome::RevisionChanged(written.revision.clone());
    }
    if written.cancelled || (bounds.names_a_bound() && written.stopped()) {
        return CheckOutcome::Interrupted(interrupt_reason(&written));
    }
    let mut stopped = written.stopped();
    let mut readings = extract_readings(inventory, &written.structured);
    let lower = lowercase_for_locale(word, session.check_language_of(slot_idx));
    if readings.is_empty() && lower != word {
        let lower_verdict = session.check_word_bounded_of(slot_idx, &lower, bounds);
        if &lower_verdict.revision != expected_rev {
            return CheckOutcome::RevisionChanged(lower_verdict.revision.clone());
        }
        if lower_verdict.cancelled || (bounds.names_a_bound() && lower_verdict.stopped()) {
            return CheckOutcome::Interrupted(interrupt_reason(&lower_verdict));
        }
        stopped |= lower_verdict.stopped();
        readings = extract_readings(inventory, &lower_verdict.structured);
    }
    if stopped {
        CheckOutcome::Resolved(Record::Incomplete)
    } else if readings.is_empty() {
        CheckOutcome::Resolved(Record::Unparsed)
    } else {
        CheckOutcome::Resolved(Record::Parsed(Box::new(ParsedData::from_readings(
            &readings,
        ))))
    }
}

fn to_nfc(word: &str) -> std::borrow::Cow<'_, str> {
    if unicode_normalization::is_nfc(word) {
        word.into()
    } else {
        word.nfc().collect::<String>().into()
    }
}

fn segment_nfc(
    text: &str,
    profile: &pg_analyzer::SegmentationProfile,
    policy: &EffectiveTextPolicy,
) -> Vec<String> {
    segment_words_with_policy(text, profile, Joining::Joiners, policy)
        .into_iter()
        .map(|occ| occ.text.nfc().collect())
        .collect()
}
