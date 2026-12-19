//! Finished `suggest` answers kept per session; second-chance eviction, bounded in entries and bytes.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::ops::suggest::SuggestAnswer;
use pg_lexicon::Revision;

/// The most answers a session keeps.
pub const MAX_ENTRIES: usize = 16 * 1024;
/// The most bytes (an estimate: the words, keys and a fixed cost per suggestion) a session keeps.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Everything that changes a `suggest` answer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SuggestKey {
    pub grammar_id: String,
    pub config_hash: String,
    pub revision: Revision,
    /// Per-slot lexicon revisions for grammar groups queried in a multi-grammar session.
    pub slot_revisions: Vec<(usize, Revision)>,
    pub word: String,
    pub languages: Option<Vec<String>>,
    pub max_suggestions: u64,
    pub max_edits: u64,
    pub cost_table: Option<String>,
    pub max_cost_bits: Option<u64>,
    /// The request's `maxCandidates`: it can stop a search that an unbounded request finishes.
    pub max_candidates: Option<u64>,
    /// The id of the training counts the answer was searched with; 0 for none.
    pub training: u64,
    /// The identity of the weights that ranked the answer (`suggest_weights::Weights::identity`).
    pub weights: String,
    pub marks: Vec<String>,
}

struct Entry {
    answer: Arc<SuggestAnswer>,
    bytes: usize,
    /// Set by a hit; the clock hand clears it before it evicts.
    used: bool,
}

/// The answers of one session, for one lexicon revision at a time.
#[derive(Default)]
pub struct SuggestCache {
    entries: HashMap<SuggestKey, Entry>,
    order: VecDeque<SuggestKey>,
    bytes: usize,
}

/// A rough size of `answer`: what a bound on memory needs, not an exact count.
fn weigh(key: &SuggestKey, answer: &SuggestAnswer) -> usize {
    let suggestions: usize = answer
        .results
        .iter()
        .flat_map(|group| &group.suggestions)
        .map(|s| s.word.len() + 64)
        .sum();
    key.word.len() + key.grammar_id.len() + key.config_hash.len() + 256 + suggestions
}

impl SuggestCache {
    pub fn get(&mut self, key: &SuggestKey) -> Option<Arc<SuggestAnswer>> {
        let entry = self.entries.get_mut(key)?;
        entry.used = true;
        Some(Arc::clone(&entry.answer))
    }

    pub fn insert(&mut self, key: SuggestKey, answer: Arc<SuggestAnswer>) {
        if !key.slot_revisions.is_empty() {
            let mut freed = 0usize;
            self.entries.retain(|existing, entry| {
                let stale = key.slot_revisions.iter().any(|(slot, rev)| {
                    existing
                        .slot_revisions
                        .iter()
                        .any(|(eslot, erev)| eslot == slot && erev != rev)
                });
                if stale {
                    freed += entry.bytes;
                    false
                } else {
                    true
                }
            });
            if freed > 0 {
                self.bytes = self.bytes.saturating_sub(freed);
                self.order.retain(|k| self.entries.contains_key(k));
            }
        } else if self
            .order
            .front()
            .is_some_and(|oldest| oldest.revision != key.revision)
        {
            self.entries.clear();
            self.order.clear();
            self.bytes = 0;
        }
        let bytes = weigh(&key, &answer);
        if bytes > MAX_BYTES {
            return;
        }
        if let Some(old) = self.entries.remove(&key) {
            self.bytes -= old.bytes;
            self.order.retain(|k| *k != key);
        }
        while self.entries.len() >= MAX_ENTRIES || self.bytes + bytes > MAX_BYTES {
            let Some(hand) = self.order.pop_front() else {
                break;
            };
            match self.entries.get_mut(&hand) {
                Some(entry) if entry.used => {
                    entry.used = false;
                    self.order.push_back(hand);
                }
                Some(_) => {
                    if let Some(gone) = self.entries.remove(&hand) {
                        self.bytes -= gone.bytes;
                    }
                }
                None => {}
            }
        }
        self.bytes += bytes;
        self.order.push_back(key.clone());
        self.entries.insert(
            key,
            Entry {
                answer,
                bytes,
                used: false,
            },
        );
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::suggest::SuggestAnswer;

    fn key(word: &str) -> SuggestKey {
        SuggestKey {
            grammar_id: "g".into(),
            config_hash: "c".into(),
            revision: Revision::initial(),
            slot_revisions: Vec::new(),
            word: word.into(),
            languages: None,
            max_suggestions: 10,
            max_edits: 2,
            cost_table: None,
            max_cost_bits: None,
            max_candidates: None,
            training: 0,
            weights: String::new(),
            marks: Vec::new(),
        }
    }

    fn answer() -> Arc<SuggestAnswer> {
        Arc::new(SuggestAnswer {
            word: String::new(),
            screen: None,
            document_coverage: None,
            max_edits_applied: 0,
            results: Vec::new(),
            stage: None,
        })
    }

    #[test]
    fn the_entry_bound_holds_and_a_used_entry_outlives_an_unused_one() {
        let mut cache = SuggestCache::default();
        cache.insert(key("kept"), answer());
        assert!(cache.get(&key("kept")).is_some());
        for n in 0..MAX_ENTRIES {
            cache.insert(key(&format!("w{n}")), answer());
        }
        assert_eq!(cache.len(), MAX_ENTRIES);
        assert!(cache.get(&key("kept")).is_some(), "second chance");
        assert!(cache.get(&key("w0")).is_none(), "the oldest unused went");
    }

    #[test]
    fn the_byte_bound_holds() {
        let mut cache = SuggestCache::default();
        let long = "x".repeat(MAX_BYTES / 8);
        for n in 0..32 {
            cache.insert(key(&format!("{n}{long}")), answer());
        }
        assert!(cache.bytes() <= MAX_BYTES);
        assert!(cache.len() < 32);
    }
}
