//! Per-morpheme inverted index over finished cached verdicts; stopped and guessed verdicts are excluded so incomplete analyses never match.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use pg_grammar::model::MorphemeId;
use pg_lexicon::Revision;
use pg_parse::{AnalysisProvenance, WordAnalysis};

use crate::verdict::WordVerdict;

/// Estimated heap cost of one `Arc<str>` posting slot plus hashbrown control overhead at ~75% load.
const POSTING_BYTES: usize = 12;
/// Estimated heap cost of one `MorphemeKey` bucket and empty `HashSet` header.
const BUCKET_OVERHEAD: usize = 64;
/// Fixed `Arc<str>` header overhead added to a supplied entry id's byte length.
const SUPPLIED_KEY_OVERHEAD: usize = 16;

/// Canonical morpheme key stored in [`MorphemeIndex`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MorphemeKey {
    /// Compiled dense `MorphemeId` (`grammar.morphemes` index), excluding `MorphemeId::GUESSED`.
    Grammar(u32),
    /// Canonical supplied or override entry id, covering head and compound non-heads.
    Supplied(Arc<str>),
}

struct SlotIndex {
    revision: Revision,
    /// `morpheme_key -> set of NFD word Arcs` shared with `VerdictKey.1`.
    postings: HashMap<MorphemeKey, HashSet<Arc<str>>>,
    /// Accounted posting and bucket bytes for this slot.
    bytes: usize,
}

/// Inverted index from `(grammar_slot, revision, morpheme_key)` to cached NFD wordforms.
#[derive(Default)]
pub(crate) struct MorphemeIndex {
    slots: HashMap<usize, SlotIndex>,
    bytes: usize,
}

impl MorphemeIndex {
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// Returns the exact index byte delta for adding deduplicated `keys` of an unindexed word.
    pub(crate) fn additional_bytes(
        &self,
        grammar_slot: usize,
        revision: &Revision,
        keys: &[MorphemeKey],
    ) -> usize {
        if keys.is_empty() {
            return 0;
        }
        let Some(slot) = self.slots.get(&grammar_slot) else {
            return worst_case_bytes(keys);
        };
        if slot.revision != *revision {
            return worst_case_bytes(keys);
        }
        keys.iter()
            .map(|key| {
                let bucket = if slot.postings.contains_key(key) {
                    0
                } else {
                    bucket_bytes(key)
                };
                bucket + POSTING_BYTES
            })
            .sum()
    }

    /// Indexes deduplicated `keys` for `word` under `(grammar_slot, revision)`.
    pub(crate) fn insert_keys(
        &mut self,
        grammar_slot: usize,
        revision: Revision,
        word: Arc<str>,
        keys: Vec<MorphemeKey>,
    ) {
        if keys.is_empty() {
            return;
        }
        let slot = match self.slots.entry(grammar_slot) {
            Entry::Occupied(entry) => {
                let slot = entry.into_mut();
                if slot.revision != revision {
                    self.bytes = self.bytes.saturating_sub(slot.bytes);
                    slot.postings.clear();
                    slot.bytes = 0;
                    slot.revision = revision;
                }
                slot
            }
            Entry::Vacant(entry) => entry.insert(SlotIndex {
                revision,
                postings: HashMap::new(),
                bytes: 0,
            }),
        };
        let mut added = 0usize;
        for key in keys {
            let extra_bucket = bucket_bytes(&key);
            match slot.postings.entry(key) {
                Entry::Occupied(mut bucket) => {
                    if bucket.get_mut().insert(Arc::clone(&word)) {
                        added += POSTING_BYTES;
                    }
                }
                Entry::Vacant(vacant) => {
                    let mut set = HashSet::new();
                    set.insert(Arc::clone(&word));
                    vacant.insert(set);
                    added += extra_bucket + POSTING_BYTES;
                }
            }
        }
        slot.bytes += added;
        self.bytes += added;
    }

    /// Removes `word`'s postings by re-deriving keys from the evicted or dropped verdict.
    pub(crate) fn remove_verdict(
        &mut self,
        grammar_slot: usize,
        word: &str,
        verdict: &WordVerdict,
    ) {
        let keys = extract_keys(verdict);
        if keys.is_empty() {
            return;
        }
        let Some(slot) = self.slots.get_mut(&grammar_slot) else {
            return;
        };
        let mut freed = 0usize;
        for key in &keys {
            let remove_bucket = if let Some(bucket) = slot.postings.get_mut(key) {
                if bucket.remove(word) {
                    freed += POSTING_BYTES;
                }
                bucket.is_empty()
            } else {
                false
            };
            if remove_bucket {
                slot.postings.remove(key);
                freed += bucket_bytes(key);
            }
        }
        slot.bytes = slot.bytes.saturating_sub(freed);
        self.bytes = self.bytes.saturating_sub(freed);
        if slot.postings.is_empty() {
            self.slots.remove(&grammar_slot);
        }
    }

    /// Drops every posting bucket belonging to `grammar_slot`.
    pub(crate) fn clear_slot(&mut self, grammar_slot: usize) {
        if let Some(removed) = self.slots.remove(&grammar_slot) {
            self.bytes = self.bytes.saturating_sub(removed.bytes);
        }
    }

    /// Re-stamps `grammar_slot`'s active revision when surviving entries keep identical morpheme sets.
    pub(crate) fn set_revision(&mut self, grammar_slot: usize, new_rev: Revision) {
        if let Some(slot) = self.slots.get_mut(&grammar_slot) {
            slot.revision = new_rev;
        }
    }

    /// Returns the posting set for `(grammar_slot, revision, key)` if present and current.
    pub(crate) fn words_using_for(
        &self,
        grammar_slot: usize,
        revision: &Revision,
        key: &MorphemeKey,
    ) -> Option<&HashSet<Arc<str>>> {
        let slot = self.slots.get(&grammar_slot)?;
        if slot.revision != *revision {
            return None;
        }
        slot.postings.get(key)
    }

    /// Returns whether `word` is indexed under at least one key in `keys` at `(grammar_slot, revision)`.
    pub(crate) fn contains_any(
        &self,
        grammar_slot: usize,
        revision: &Revision,
        word: &str,
        keys: &[MorphemeKey],
    ) -> bool {
        let Some(slot) = self.slots.get(&grammar_slot) else {
            return false;
        };
        if slot.revision != *revision {
            return false;
        }
        keys.iter()
            .any(|key| slot.postings.get(key).is_some_and(|set| set.contains(word)))
    }

    #[cfg(test)]
    pub(crate) fn slot_revision(&self, grammar_slot: usize) -> Option<&Revision> {
        self.slots.get(&grammar_slot).map(|slot| &slot.revision)
    }

    #[cfg(test)]
    pub(crate) fn slot_bytes_sum(&self) -> usize {
        self.slots.values().map(|slot| slot.bytes).sum()
    }

    #[cfg(test)]
    pub(crate) fn live_postings(
        &self,
    ) -> impl Iterator<Item = (usize, &Revision, &MorphemeKey, &HashSet<Arc<str>>)> {
        self.slots.iter().flat_map(|(&slot_idx, slot)| {
            slot.postings
                .iter()
                .map(move |(key, set)| (slot_idx, &slot.revision, key, set))
        })
    }

    #[cfg(test)]
    pub(crate) fn recompute_bytes(&self) -> usize {
        self.slots
            .values()
            .map(|slot| {
                slot.postings
                    .iter()
                    .map(|(key, set)| bucket_bytes(key) + set.len() * POSTING_BYTES)
                    .sum::<usize>()
            })
            .sum()
    }
}

/// Upper bound on index bytes if every key creates a fresh bucket and posting.
pub(crate) fn worst_case_bytes(keys: &[MorphemeKey]) -> usize {
    keys.iter()
        .map(|key| bucket_bytes(key) + POSTING_BYTES)
        .sum()
}

fn bucket_bytes(key: &MorphemeKey) -> usize {
    BUCKET_OVERHEAD
        + match key {
            MorphemeKey::Grammar(_) => 0,
            MorphemeKey::Supplied(id) => id.len() + SUPPLIED_KEY_OVERHEAD,
        }
}

enum RawKey<'a> {
    Grammar(u32),
    Supplied(&'a str),
}

/// Reusable pre-hashed target key set built once per query so broad `root.class:` lookups never rebuild `HashSet`s per word.
#[derive(Clone, Debug, Default)]
pub(crate) struct MorphemeKeySet {
    keys: Vec<MorphemeKey>,
    grammar_ids: HashSet<u32>,
    supplied_ids: HashSet<Arc<str>>,
}

impl MorphemeKeySet {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn from_keys(keys: impl IntoIterator<Item = MorphemeKey>) -> Self {
        let mut set = Self::new();
        for key in keys {
            set.insert(key);
        }
        set
    }

    pub(crate) fn insert(&mut self, key: MorphemeKey) -> bool {
        let added = match &key {
            MorphemeKey::Grammar(id) => self.grammar_ids.insert(*id),
            MorphemeKey::Supplied(id) => self.supplied_ids.insert(Arc::clone(id)),
        };
        if added {
            self.keys.push(key);
        }
        added
    }

    pub(crate) fn insert_grammar(&mut self, id: u32) -> bool {
        if self.grammar_ids.insert(id) {
            self.keys.push(MorphemeKey::Grammar(id));
            true
        } else {
            false
        }
    }

    pub(crate) fn insert_supplied(&mut self, id: &str) -> bool {
        if !self.supplied_ids.contains(id) {
            let arc: Arc<str> = Arc::from(id);
            self.supplied_ids.insert(Arc::clone(&arc));
            self.keys.push(MorphemeKey::Supplied(arc));
            true
        } else {
            false
        }
    }

    pub(crate) fn extend_from(&mut self, other: &Self) {
        for key in &other.keys {
            self.insert(key.clone());
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.keys.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub(crate) fn keys(&self) -> &[MorphemeKey] {
        &self.keys
    }

    pub(crate) fn contains_grammar(&self, id: u32) -> bool {
        self.grammar_ids.contains(&id)
    }

    pub(crate) fn contains_supplied(&self, id: &str) -> bool {
        self.supplied_ids.contains(id)
    }

    fn contains(&self, key: RawKey<'_>) -> bool {
        match key {
            RawKey::Grammar(id) => self.contains_grammar(id),
            RawKey::Supplied(id) => self.contains_supplied(id),
        }
    }
}

fn visit_verdict_keys<'a>(
    verdict: &'a WordVerdict,
    mut visit: impl FnMut(RawKey<'a>) -> bool,
) -> bool {
    if verdict.stopped()
        || verdict.guessed
        || verdict.invalid_shape
        || verdict.structured.is_empty()
    {
        return false;
    }
    verdict
        .structured
        .iter()
        .any(|analysis| visit_analysis_keys(analysis, &mut visit))
}

fn visit_analysis_keys<'a>(
    analysis: &'a WordAnalysis,
    visit: &mut impl FnMut(RawKey<'a>) -> bool,
) -> bool {
    if analysis.guessed {
        return false;
    }
    for &id in &analysis.morpheme_ids {
        if id != MorphemeId::GUESSED.0 && visit(RawKey::Grammar(id)) {
            return true;
        }
    }
    for occ in &analysis.morph_occurrences {
        if occ.morpheme_id != MorphemeId::GUESSED.0 && visit(RawKey::Grammar(occ.morpheme_id)) {
            return true;
        }
    }
    match &analysis.provenance {
        AnalysisProvenance::Supplied { entry_id }
        | AnalysisProvenance::SuppliedOverride { entry_id, .. } => {
            if visit(RawKey::Supplied(entry_id.as_str())) {
                return true;
            }
        }
        AnalysisProvenance::Grammar | AnalysisProvenance::Guessed => {}
    }
    if let Some(root) = &analysis.supplied_root {
        if visit(RawKey::Supplied(root.entry_id.as_str())) {
            return true;
        }
    }
    analysis
        .morpheme_roots
        .iter()
        .flatten()
        .any(|root| visit(RawKey::Supplied(root.entry_id.as_str())))
}

/// Extracts the deduplicated indexable morpheme keys from a finished, non-guessed verdict.
pub(crate) fn extract_keys(verdict: &WordVerdict) -> Vec<MorphemeKey> {
    if verdict.stopped()
        || verdict.guessed
        || verdict.invalid_shape
        || verdict.structured.is_empty()
    {
        return Vec::new();
    }
    let mut keys = Vec::new();
    let mut grammar_ids = HashSet::new();
    let mut supplied_ids = HashSet::new();
    visit_verdict_keys(verdict, |raw| {
        match raw {
            RawKey::Grammar(id) => {
                if grammar_ids.insert(id) {
                    keys.push(MorphemeKey::Grammar(id));
                }
            }
            RawKey::Supplied(id) => {
                if supplied_ids.insert(id) {
                    keys.push(MorphemeKey::Supplied(Arc::from(id)));
                }
            }
        }
        false
    });
    keys
}

/// Checks whether a finished, non-guessed verdict uses any key in `targets` without allocating.
pub(crate) fn verdict_uses_any_in_set(verdict: &WordVerdict, targets: &MorphemeKeySet) -> bool {
    if targets.is_empty() {
        return false;
    }
    visit_verdict_keys(verdict, |raw| targets.contains(raw))
}

/// Whether one reading, finished or partial, uses any key in `targets`: a guessed reading never does.
pub(crate) fn analysis_uses_any_in_set(analysis: &WordAnalysis, targets: &MorphemeKeySet) -> bool {
    visit_analysis_keys(analysis, &mut |raw| targets.contains(raw))
}

/// Checks whether a finished, non-guessed verdict uses any key in `targets`.
#[cfg(test)]
pub(crate) fn verdict_uses_any_key(verdict: &WordVerdict, targets: &[MorphemeKey]) -> bool {
    let set = MorphemeKeySet::from_keys(targets.iter().cloned());
    verdict_uses_any_in_set(verdict, &set)
}
