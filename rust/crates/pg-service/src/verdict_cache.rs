//! The session's word-verdict cache, bounded by entries and bytes, evicting by second chance.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use pg_featstruct::{FeatureStruct, FeatureValue};
use pg_lexicon::Revision;
use pg_parse::{AnalysisProvenance, MorphOccurrence, SuppliedRoot, WordAnalysis};

use crate::verdict::{Status, WordVerdict};

/// The most verdicts a session keeps.
pub(crate) const MAX_ENTRIES: usize = 131_072;
/// The most bytes the cached verdicts may hold, counted as an upper bound (keys, bookkeeping and everything an analysis owns).
pub(crate) const MAX_BYTES: usize = 32 * 1024 * 1024;

/// What one entry costs besides its word and verdict: a hash slot, a queue slot, the key's `Arc` header and the flag.
const ENTRY_OVERHEAD: usize = 96;
/// The heap of one revision string (`rev_<n>`), rounded up.
const REVISION_HEAP: usize = 16;

enum Slot {
    /// A finished search with no analysis and no stop: only the work count is worth keeping.
    NotWord {
        candidates_generated: usize,
    },
    Full(Arc<WordVerdict>),
}

struct Entry {
    slot: Slot,
    bytes: usize,
    referenced: bool,
}

type CacheKey = (usize, Arc<str>);

/// Verdicts keyed by `(grammar_slot, nfd_word)` under one session-wide budget; a new revision drops only that slot.
#[derive(Default)]
pub struct VerdictCache {
    revisions: HashMap<usize, Revision>,
    entries: HashMap<usize, HashMap<Arc<str>, Entry>>,
    order: VecDeque<CacheKey>,
    count: usize,
    bytes: usize,
}

impl VerdictCache {
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.count
    }

    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    #[cfg(test)]
    pub(crate) fn get(&mut self, revision: &Revision, word: &str) -> Option<Arc<WordVerdict>> {
        self.get_for(0, revision, word)
    }

    #[cfg(test)]
    pub(crate) fn insert(&mut self, word: &str, verdict: Arc<WordVerdict>) {
        self.insert_for(0, word, verdict);
    }

    pub(crate) fn get_for(
        &mut self,
        grammar_slot: usize,
        revision: &Revision,
        word: &str,
    ) -> Option<Arc<WordVerdict>> {
        if self.revisions.get(&grammar_slot) != Some(revision) {
            return None;
        }
        let entry = self.entries.get_mut(&grammar_slot)?.get_mut(word)?;
        entry.referenced = true;
        Some(match &entry.slot {
            Slot::Full(verdict) => Arc::clone(verdict),
            Slot::NotWord {
                candidates_generated,
            } => Arc::new(not_word(*candidates_generated, revision.clone())),
        })
    }

    pub(crate) fn insert_for(
        &mut self,
        grammar_slot: usize,
        word: &str,
        verdict: Arc<WordVerdict>,
    ) {
        if self.revisions.get(&grammar_slot) != Some(&verdict.revision) {
            self.clear_slot(grammar_slot);
            self.revisions
                .insert(grammar_slot, verdict.revision.clone());
        }
        if self
            .entries
            .get(&grammar_slot)
            .is_some_and(|map| map.contains_key(word))
        {
            return;
        }
        let (slot, payload) = if is_plain_not_word(&verdict) {
            (
                Slot::NotWord {
                    candidates_generated: verdict.candidates_generated,
                },
                0,
            )
        } else {
            let payload = verdict_bytes(&verdict);
            (Slot::Full(verdict), payload)
        };
        let bytes = ENTRY_OVERHEAD + word.len() + payload;
        // An entry larger than the whole bound is never kept.
        if bytes > MAX_BYTES {
            return;
        }
        while self.count >= MAX_ENTRIES || self.bytes + bytes > MAX_BYTES {
            if !self.evict_one() {
                break;
            }
        }
        let word_key: Arc<str> = Arc::from(word);
        self.count += 1;
        self.bytes += bytes;
        self.order.push_back((grammar_slot, Arc::clone(&word_key)));
        self.entries.entry(grammar_slot).or_default().insert(
            word_key,
            Entry {
                slot,
                bytes,
                referenced: false,
            },
        );
    }

    fn clear_slot(&mut self, grammar_slot: usize) {
        if let Some(removed) = self.entries.remove(&grammar_slot) {
            let freed: usize = removed.values().map(|e| e.bytes).sum();
            self.count = self.count.saturating_sub(removed.len());
            self.bytes = self.bytes.saturating_sub(freed);
            if self.entries.is_empty() {
                self.order.clear();
            } else {
                self.order.retain(|k| k.0 != grammar_slot);
            }
        }
    }

    /// Second chance: a word hit since it was last passed over goes to the back once, an unhit one goes.
    fn evict_one(&mut self) -> bool {
        // Every entry gets at most one reprieve per pass, so this ends within twice the queue length.
        for _ in 0..=self.order.len() * 2 {
            let Some((slot_idx, word_key)) = self.order.pop_front() else {
                return false;
            };
            let Some(slot_map) = self.entries.get_mut(&slot_idx) else {
                continue;
            };
            let Some(entry) = slot_map.get_mut(&word_key) else {
                continue;
            };
            if entry.referenced {
                entry.referenced = false;
                self.order.push_back((slot_idx, word_key));
                continue;
            }
            let gone_bytes = entry.bytes;
            slot_map.remove(&word_key);
            self.count = self.count.saturating_sub(1);
            self.bytes = self.bytes.saturating_sub(gone_bytes);
            return true;
        }
        false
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

fn not_word(candidates_generated: usize, revision: Revision) -> WordVerdict {
    WordVerdict {
        status: Status::Misspelled,
        analyses: Vec::new(),
        structured: Vec::new(),
        capped: false,
        capture_capped: false,
        word_mem_capped: false,
        invalid_shape: false,
        invalid_shape_position: None,
        timed_out: false,
        cancelled: false,
        guessed: false,
        candidates_generated,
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

fn analysis_bytes(analysis: &WordAnalysis) -> usize {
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
    analysis.morpheme_ids.capacity() * size_of::<u32>()
        + analysis.morph_occurrences.capacity() * size_of::<MorphOccurrence>()
        + feature_struct_bytes(&analysis.syn_fs)
        + analysis.mpr.heap_bytes()
        + analysis.guessed_string.as_ref().map_or(0, String::capacity)
        + analysis.supplied_root.as_ref().map_or(0, root_bytes)
        + analysis.morpheme_roots.capacity() * size_of::<Option<SuppliedRoot>>()
        + roots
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
