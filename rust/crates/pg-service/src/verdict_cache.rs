//! The session's word-verdict cache: a bounded second-chance (CLOCK) cache that keeps work done while a person types.
//!
//! Both bounds are hard. A session holds at most [`MAX_ENTRIES`] verdicts and about [`MAX_BYTES`] of them. A
//! misspelled word, which is nearly every suggest candidate, is kept as a few bytes of counts and rebuilt on a hit,
//! so 100k of them cost far less than the byte bound; a word with analyses costs its analyses and is what the byte
//! bound is for.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use pg_lexicon::Revision;
use pg_parse::{MorphOccurrence, WordAnalysis};

use crate::verdict::{Status, WordVerdict};

/// The most verdicts a session keeps.
pub(crate) const MAX_ENTRIES: usize = 131_072;
/// The most estimated bytes the cached verdicts may hold (keys, bookkeeping and analyses).
pub(crate) const MAX_BYTES: usize = 32 * 1024 * 1024;

/// What one entry costs besides its word and verdict: a hash slot, a queue slot, the key's `Arc` header and the flag.
const ENTRY_OVERHEAD: usize = 96;
/// The heap of one revision string (`rev_<n>`), rounded up.
const REVISION_HEAP: usize = 16;
/// A feature structure's heap is not measured; this is the charge per analysis for it.
const FEATURE_STRUCT_CHARGE: usize = 512;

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

/// Verdicts for one lexicon revision, keyed by NFD wordform. A new revision drops the old ones: a root added changes
/// any word's answer. Grammar and configuration are constant for a session, so they are not in the key.
#[derive(Default)]
pub struct VerdictCache {
    revision: Option<Revision>,
    entries: HashMap<Arc<str>, Entry>,
    order: VecDeque<Arc<str>>,
    bytes: usize,
}

impl VerdictCache {
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn get(&mut self, revision: &Revision, word: &str) -> Option<Arc<WordVerdict>> {
        if self.revision.as_ref() != Some(revision) {
            return None;
        }
        let entry = self.entries.get_mut(word)?;
        entry.referenced = true;
        Some(match &entry.slot {
            Slot::Full(verdict) => Arc::clone(verdict),
            Slot::NotWord {
                candidates_generated,
            } => Arc::new(not_word(*candidates_generated, revision.clone())),
        })
    }

    pub(crate) fn insert(&mut self, word: &str, verdict: Arc<WordVerdict>) {
        if self.revision.as_ref() != Some(&verdict.revision) {
            self.entries.clear();
            self.order.clear();
            self.bytes = 0;
            self.revision = Some(verdict.revision.clone());
        }
        if self.entries.contains_key(word) {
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
        while self.entries.len() >= MAX_ENTRIES || self.bytes + bytes > MAX_BYTES {
            if !self.evict_one() {
                break;
            }
        }
        let key: Arc<str> = Arc::from(word);
        self.bytes += bytes;
        self.order.push_back(Arc::clone(&key));
        self.entries.insert(
            key,
            Entry {
                slot,
                bytes,
                referenced: false,
            },
        );
    }

    /// Second chance: a word hit since it was last passed over goes to the back once, an unhit one goes.
    fn evict_one(&mut self) -> bool {
        // Every entry gets at most one reprieve per pass, so this ends within twice the queue length.
        for _ in 0..=self.order.len() * 2 {
            let Some(key) = self.order.pop_front() else {
                return false;
            };
            let Some(entry) = self.entries.get_mut(&key) else {
                continue;
            };
            if entry.referenced {
                entry.referenced = false;
                self.order.push_back(key);
                continue;
            }
            self.bytes -= entry.bytes;
            self.entries.remove(&key);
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
        timed_out: false,
        cancelled: false,
        guessed: false,
        candidates_generated,
        revision,
    }
}

/// An estimate of the heap one cached verdict holds.
pub(crate) fn verdict_bytes(verdict: &WordVerdict) -> usize {
    let strings: usize = verdict
        .analyses
        .iter()
        .map(|(morphemes, glosses)| {
            2 * std::mem::size_of::<String>() + morphemes.len() + glosses.len()
        })
        .sum();
    let structured: usize = verdict
        .structured
        .iter()
        .map(|analysis: &WordAnalysis| {
            std::mem::size_of::<WordAnalysis>()
                + FEATURE_STRUCT_CHARGE
                + analysis.morpheme_ids.len() * std::mem::size_of::<u32>()
                + analysis.morph_occurrences.len() * std::mem::size_of::<MorphOccurrence>()
                + analysis.morpheme_roots.len()
                    * std::mem::size_of::<Option<pg_parse::SuppliedRoot>>()
        })
        .sum();
    std::mem::size_of::<WordVerdict>() + REVISION_HEAP + strings + structured
}

#[cfg(test)]
#[path = "verdict_cache_tests.rs"]
mod tests;
