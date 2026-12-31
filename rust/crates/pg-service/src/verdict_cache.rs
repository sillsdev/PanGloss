//! The session's word-verdict cache, bounded by entries and bytes, evicting by second chance.

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use pg_featstruct::{FeatureStruct, FeatureValue};
use pg_lexicon::Revision;
use pg_parse::{AnalysisProvenance, MorphOccurrence, SuppliedRoot, WordAnalysis};

use crate::morpheme_index::{
    extract_keys, verdict_uses_any_in_set, worst_case_bytes, MorphemeIndex, MorphemeKey,
    MorphemeKeySet,
};
use crate::resource_profile::ResourceProfile;
#[cfg(test)]
use crate::second_chance_cache::CacheStats;
use crate::second_chance_cache::{CacheLimits, SecondChanceCache};
use crate::verdict::{Status, WordVerdict};

/// The most verdicts a session keeps under [`ResourceProfile::Balanced`].
pub(crate) const MAX_ENTRIES: usize = 131_072;
/// The most bytes the cached verdicts may hold under [`ResourceProfile::Balanced`], counted as an upper bound (keys, bookkeeping and everything an analysis owns).
pub(crate) const MAX_BYTES: usize = 32 * 1024 * 1024;

/// What one entry costs besides its word and verdict: a hash slot, a queue slot, the key's `Arc` header, the flag, and the `NotWord` counters.
const ENTRY_OVERHEAD: usize = 104;
/// The heap of one revision string (`rev_<n>`), rounded up.
const REVISION_HEAP: usize = 16;

enum Slot {
    /// A finished search with no analysis and no stop: only the work counts are worth keeping.
    NotWord {
        candidates_generated: usize,
        work_steps: usize,
    },
    Full(Arc<WordVerdict>),
}

#[derive(Clone, PartialEq, Eq)]
struct VerdictKey(usize, Arc<str>);

impl Hash for VerdictKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
        self.1.as_ref().hash(state);
    }
}

trait VerdictKeyRef {
    fn slot(&self) -> usize;
    fn word(&self) -> &str;
}

impl VerdictKeyRef for VerdictKey {
    fn slot(&self) -> usize {
        self.0
    }
    fn word(&self) -> &str {
        &self.1
    }
}

impl VerdictKeyRef for (usize, &str) {
    fn slot(&self) -> usize {
        self.0
    }
    fn word(&self) -> &str {
        self.1
    }
}

impl PartialEq for dyn VerdictKeyRef + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.slot() == other.slot() && self.word() == other.word()
    }
}

impl Eq for dyn VerdictKeyRef + '_ {}

impl Hash for dyn VerdictKeyRef + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.slot().hash(state);
        self.word().hash(state);
    }
}

impl<'a> Borrow<dyn VerdictKeyRef + 'a> for VerdictKey {
    fn borrow(&self) -> &(dyn VerdictKeyRef + 'a) {
        self
    }
}

/// Result of checking one cached wordform against target morpheme keys without changing recency.
pub(crate) enum CachedMorphMatch<'a> {
    /// Cached finished verdict and at least one queried `MorphemeKey` matches.
    Hit(&'a Arc<WordVerdict>),
    /// Cached finished verdict (or `NotWord` / `invalid_shape`) with no matching key.
    FinishedMiss,
    /// Cached stopped verdict; caller inspects partial hits or reports undecided.
    Stopped(&'a Arc<WordVerdict>),
    /// Absent from cache (miss, evicted, or stale revision).
    Absent,
}

/// Verdicts keyed by `(grammar_slot, nfd_word)` under one session-wide budget; a new revision drops only that slot.
pub struct VerdictCache {
    revisions: HashMap<usize, Revision>,
    cache: SecondChanceCache<VerdictKey, Slot>,
    morpheme_index: MorphemeIndex,
}

impl Default for VerdictCache {
    fn default() -> Self {
        Self::with_limits(ResourceProfile::Balanced.verdict_cache_limits())
    }
}

impl VerdictCache {
    pub(crate) fn with_limits(limits: CacheLimits) -> Self {
        Self {
            revisions: HashMap::new(),
            cache: SecondChanceCache::new(limits),
            morpheme_index: MorphemeIndex::default(),
        }
    }

    pub(crate) fn set_limits(&mut self, limits: CacheLimits) {
        let index = &mut self.morpheme_index;
        self.cache.set_limits_on_evict(limits, |key, slot| {
            if let Slot::Full(verdict) = slot {
                index.remove_verdict(key.0, &key.1, &verdict);
            }
        });
        while self
            .cache
            .bytes()
            .saturating_add(self.morpheme_index.bytes())
            > limits.max_bytes
        {
            let Some((key, slot)) = self.cache.evict_one_entry() else {
                break;
            };
            if let Slot::Full(verdict) = slot {
                self.morpheme_index.remove_verdict(key.0, &key.1, &verdict);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn limits(&self) -> CacheLimits {
        self.cache.limits()
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> CacheStats {
        self.cache.stats()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.cache.len()
    }

    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.cache.bytes() + self.morpheme_index.bytes()
    }

    #[cfg(test)]
    pub(crate) fn cache_bytes(&self) -> usize {
        self.cache.bytes()
    }

    #[cfg(test)]
    pub(crate) fn morpheme_index(&self) -> &MorphemeIndex {
        &self.morpheme_index
    }

    #[cfg(test)]
    pub(crate) fn iter_full(&self) -> impl Iterator<Item = (usize, &str, &Arc<WordVerdict>)> {
        self.cache.iter().filter_map(|(key, slot)| match slot {
            Slot::Full(verdict) => Some((key.0, key.1.as_ref(), verdict)),
            Slot::NotWord { .. } => None,
        })
    }

    #[cfg(test)]
    pub(crate) fn get(&mut self, revision: &Revision, word: &str) -> Option<Arc<WordVerdict>> {
        self.get_for(0, revision, word)
    }

    #[cfg(test)]
    pub(crate) fn insert(&mut self, word: &str, verdict: Arc<WordVerdict>) {
        self.insert_for(0, word, verdict);
    }

    /// Looks up one verdict without marking it referenced or changing hit/miss counters.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn peek_for(
        &self,
        grammar_slot: usize,
        revision: &Revision,
        word: &str,
    ) -> Option<Arc<WordVerdict>> {
        if self.revisions.get(&grammar_slot) != Some(revision) {
            return None;
        }
        let lookup = (grammar_slot, word);
        let slot = self.cache.peek(&lookup as &dyn VerdictKeyRef)?;
        Some(match slot {
            Slot::Full(verdict) => Arc::clone(verdict),
            Slot::NotWord {
                candidates_generated,
                work_steps,
            } => Arc::new(not_word(
                *candidates_generated,
                *work_steps,
                revision.clone(),
            )),
        })
    }

    /// Returns the posting set for `(grammar_slot, revision, key)` if present and current.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn words_using_for(
        &self,
        grammar_slot: usize,
        revision: &Revision,
        key: &MorphemeKey,
    ) -> Option<&HashSet<Arc<str>>> {
        self.morpheme_index
            .words_using_for(grammar_slot, revision, key)
    }

    /// Checks one NFD word against a pre-hashed [`MorphemeKeySet`] without touching second-chance recency or allocating.
    pub(crate) fn match_word_with_set(
        &self,
        grammar_slot: usize,
        revision: &Revision,
        word: &str,
        targets: &MorphemeKeySet,
    ) -> CachedMorphMatch<'_> {
        if self.revisions.get(&grammar_slot) != Some(revision) {
            return CachedMorphMatch::Absent;
        }
        let lookup = (grammar_slot, word);
        let Some(slot) = self.cache.peek(&lookup as &dyn VerdictKeyRef) else {
            return CachedMorphMatch::Absent;
        };
        match slot {
            Slot::NotWord { .. } => CachedMorphMatch::FinishedMiss,
            Slot::Full(verdict) => {
                if verdict.stopped() {
                    return CachedMorphMatch::Stopped(verdict);
                }
                if verdict.guessed {
                    return CachedMorphMatch::Absent;
                }
                if verdict.invalid_shape || targets.is_empty() {
                    return CachedMorphMatch::FinishedMiss;
                }
                let hit = if targets.len() <= 16 {
                    self.morpheme_index
                        .contains_any(grammar_slot, revision, word, targets.keys())
                } else {
                    verdict_uses_any_in_set(verdict, targets)
                };
                if hit {
                    CachedMorphMatch::Hit(verdict)
                } else {
                    CachedMorphMatch::FinishedMiss
                }
            }
        }
    }

    /// Checks one NFD word against `keys` without touching second-chance recency.
    #[cfg(test)]
    pub(crate) fn match_word_for(
        &self,
        grammar_slot: usize,
        revision: &Revision,
        word: &str,
        keys: &[MorphemeKey],
    ) -> CachedMorphMatch<'_> {
        let targets = MorphemeKeySet::from_keys(keys.iter().cloned());
        self.match_word_with_set(grammar_slot, revision, word, &targets)
    }

    pub(crate) fn get_for(
        &mut self,
        grammar_slot: usize,
        revision: &Revision,
        word: &str,
    ) -> Option<Arc<WordVerdict>> {
        if self.revisions.get(&grammar_slot) != Some(revision) {
            self.cache.record_miss();
            return None;
        }
        let lookup = (grammar_slot, word);
        let slot = self.cache.get(&lookup as &dyn VerdictKeyRef)?;
        Some(match slot {
            Slot::Full(verdict) => Arc::clone(verdict),
            Slot::NotWord {
                candidates_generated,
                work_steps,
            } => Arc::new(not_word(
                *candidates_generated,
                *work_steps,
                revision.clone(),
            )),
        })
    }

    pub(crate) fn insert_for(
        &mut self,
        grammar_slot: usize,
        word: &str,
        verdict: Arc<WordVerdict>,
    ) {
        if self.revisions.get(&grammar_slot) != Some(&verdict.revision) {
            self.cache.retain(|key, _| key.0 != grammar_slot);
            self.morpheme_index.clear_slot(grammar_slot);
            self.revisions
                .insert(grammar_slot, verdict.revision.clone());
        }
        let lookup = (grammar_slot, word);
        if self.cache.contains_key(&lookup as &dyn VerdictKeyRef) {
            return;
        }
        let revision = verdict.revision.clone();
        let (slot, payload, keys) = if is_plain_not_word(&verdict) {
            (
                Slot::NotWord {
                    candidates_generated: verdict.candidates_generated,
                    work_steps: verdict.work_steps,
                },
                0,
                Vec::new(),
            )
        } else {
            let payload = verdict_bytes(&verdict);
            let keys = extract_keys(&verdict);
            (Slot::Full(verdict), payload, keys)
        };
        let entry_bytes = ENTRY_OVERHEAD + word.len() + payload;
        let limits = self.cache.limits();
        if limits.max_entries == 0
            || entry_bytes.saturating_add(worst_case_bytes(&keys)) > limits.max_bytes
        {
            return;
        }
        while self.cache.len() >= limits.max_entries
            || self
                .cache
                .bytes()
                .saturating_add(self.morpheme_index.bytes())
                .saturating_add(entry_bytes)
                .saturating_add(self.morpheme_index.additional_bytes(
                    grammar_slot,
                    &revision,
                    &keys,
                ))
                > limits.max_bytes
        {
            let Some((evicted_key, evicted_slot)) = self.cache.evict_one_entry() else {
                break;
            };
            if let Slot::Full(evicted_verdict) = evicted_slot {
                self.morpheme_index
                    .remove_verdict(evicted_key.0, &evicted_key.1, &evicted_verdict);
            }
        }
        let word_arc: Arc<str> = Arc::from(word);
        if self.cache.insert_if_absent(
            VerdictKey(grammar_slot, Arc::clone(&word_arc)),
            slot,
            entry_bytes,
        ) && !keys.is_empty()
        {
            self.morpheme_index
                .insert_keys(grammar_slot, revision, word_arc, keys);
        }
    }

    pub(crate) fn revision_of(&self, grammar_slot: usize) -> Option<&Revision> {
        self.revisions.get(&grammar_slot)
    }

    pub(crate) fn clear_slot(&mut self, grammar_slot: usize) {
        self.cache.retain(|key, _| key.0 != grammar_slot);
        self.morpheme_index.clear_slot(grammar_slot);
        self.revisions.remove(&grammar_slot);
    }

    /// Drops `grammar_slot` only if its cached revision is strictly older than `new_rev`.
    pub(crate) fn clear_slot_if_older_than(&mut self, grammar_slot: usize, new_rev: &Revision) {
        if let Some(cached) = self.revisions.get(&grammar_slot) {
            if cached.number() < new_rev.number() {
                self.clear_slot(grammar_slot);
            }
        }
    }

    /// Returns cached NFD keys at `old_rev` that survive stop/removal checks and need add-screening.
    pub(crate) fn snapshot_keys_for_screen(
        &self,
        grammar_slot: usize,
        old_rev: &Revision,
        mut drop_full: impl FnMut(&WordVerdict) -> bool,
    ) -> Option<Vec<Arc<str>>> {
        if self.revisions.get(&grammar_slot) != Some(old_rev) {
            return None;
        }
        let mut keys = Vec::new();
        for (key, slot) in self.cache.iter() {
            if key.0 != grammar_slot {
                continue;
            }
            let needs_screen = match slot {
                Slot::NotWord { .. } => true,
                Slot::Full(verdict) => !verdict.stopped() && !drop_full(verdict),
            };
            if needs_screen {
                keys.push(Arc::clone(&key.1));
            }
        }
        Some(keys)
    }

    /// Advances `grammar_slot` from `old_rev` to `new_rev`, keeping approved entries and re-stamping surviving verdicts.
    pub(crate) fn advance_revision(
        &mut self,
        grammar_slot: usize,
        old_rev: &Revision,
        new_rev: &Revision,
        mut keep_full: impl FnMut(&str, &WordVerdict) -> bool,
        mut keep_not_word: impl FnMut(&str) -> bool,
    ) -> bool {
        if self.revisions.get(&grammar_slot) != Some(old_rev) {
            return false;
        }
        let index = &mut self.morpheme_index;
        self.cache.retain_mut_on_drop(
            |key, slot| {
                if key.0 != grammar_slot {
                    return true;
                }
                match slot {
                    Slot::NotWord { .. } => keep_not_word(&key.1),
                    Slot::Full(verdict) => {
                        if !keep_full(&key.1, verdict) {
                            return false;
                        }
                        Arc::make_mut(verdict).revision = new_rev.clone();
                        true
                    }
                }
            },
            |key, slot| {
                if let Slot::Full(verdict) = slot {
                    index.remove_verdict(key.0, &key.1, verdict);
                }
            },
        );
        self.morpheme_index
            .set_revision(grammar_slot, new_rev.clone());
        self.revisions.insert(grammar_slot, new_rev.clone());
        true
    }
}

/// A search that finished and found nothing, with no flag set: `Misspelled` is only produced then.
fn is_plain_not_word(verdict: &WordVerdict) -> bool {
    verdict.status == Status::Misspelled
        && verdict.analyses.is_empty()
        && verdict.structured.is_empty()
        && !verdict.stopped()
        && !verdict.invalid_shape
        && !verdict.guessed
}

fn not_word(candidates_generated: usize, work_steps: usize, revision: Revision) -> WordVerdict {
    WordVerdict {
        status: Status::Misspelled,
        analyses: Vec::new(),
        structured: Vec::new(),
        capped: false,
        capture_capped: false,
        word_mem_capped: false,
        depth_capped: false,
        invalid_shape: false,
        invalid_shape_position: None,
        timed_out: false,
        cancelled: false,
        guessed: false,
        candidates_generated,
        work_steps,
        had_duplicates: false,
        revision,
    }
}

/// An upper bound on the heap one cached verdict holds: capacities, not lengths, and shared feature entries are charged to every holder.
pub(crate) fn verdict_bytes(verdict: &WordVerdict) -> usize {
    let strings: usize = verdict
        .analyses
        .iter()
        .map(|(morphemes, glosses)| {
            2 * std::mem::size_of::<String>() + morphemes.capacity() + glosses.capacity()
        })
        .sum();
    let structured: usize = verdict.structured.iter().map(analysis_bytes).sum();
    std::mem::size_of::<WordVerdict>()
        + REVISION_HEAP
        + verdict.analyses.capacity() * std::mem::size_of::<(String, String)>()
        + strings
        + verdict.structured.capacity() * std::mem::size_of::<WordAnalysis>()
        + structured
}

pub(crate) fn analysis_bytes(analysis: &WordAnalysis) -> usize {
    use std::mem::size_of;
    let provenance = match &analysis.provenance {
        AnalysisProvenance::Supplied { entry_id } => entry_id.capacity(),
        AnalysisProvenance::SuppliedOverride {
            entry_id,
            overridden_grammar_entry_id,
        } => entry_id.capacity() + overridden_grammar_entry_id.capacity(),
        AnalysisProvenance::Grammar | AnalysisProvenance::Guessed => 0,
    };
    let roots: usize = analysis
        .morpheme_roots
        .iter()
        .flatten()
        .map(root_bytes)
        .sum();
    let compound_plan = analysis.compound_plan.as_ref().map_or(0, |plan| {
        let non_heads: usize = plan
            .non_heads
            .iter()
            .map(|nh| nh.rules.capacity() * size_of::<pg_parse::NonHeadRule>())
            .sum();
        plan.head_rules.capacity() * size_of::<Option<u32>>()
            + plan.non_heads.capacity() * size_of::<pg_parse::NonHeadPlan>()
            + non_heads
    });
    analysis.morpheme_ids.capacity() * size_of::<u32>()
        + analysis.morph_occurrences.capacity() * size_of::<MorphOccurrence>()
        + feature_struct_bytes(&analysis.syn_fs)
        + analysis.mpr.heap_bytes()
        + analysis.guessed_string.as_ref().map_or(0, String::capacity)
        + analysis.supplied_root.as_ref().map_or(0, root_bytes)
        + analysis.morpheme_roots.capacity() * size_of::<Option<SuppliedRoot>>()
        + roots
        + compound_plan
        + provenance
}

fn root_bytes(root: &SuppliedRoot) -> usize {
    root.entry_id.capacity()
        + root.realization_id.capacity()
        + root.lexical_spelling.capacity()
        + root.gloss.capacity()
        + feature_struct_bytes(&root.syn_fs)
        + root.mpr.heap_bytes()
}

/// The entries of a feature structure and of every complex value nested in it, plus the shared slice's two counters.
fn feature_struct_bytes(fs: &FeatureStruct) -> usize {
    if fs.is_empty() {
        return 0;
    }
    2 * std::mem::size_of::<usize>()
        + std::mem::size_of_val(fs.entries())
        + fs.entries()
            .iter()
            .map(|(_, value)| match value {
                FeatureValue::Complex(inner) => feature_struct_bytes(inner),
                FeatureValue::Symbolic(_) => 0,
            })
            .sum::<usize>()
}

#[cfg(test)]
#[path = "verdict_cache_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "morpheme_index_tests.rs"]
mod morpheme_index_tests;
