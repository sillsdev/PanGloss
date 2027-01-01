//! Finished `suggest` answers kept per session; second-chance eviction, bounded in entries and bytes.

use std::sync::Arc;

use crate::ops::suggest::SuggestAnswer;
use crate::resource_profile::ResourceProfile;
#[cfg(test)]
use crate::second_chance_cache::CacheStats;
use crate::second_chance_cache::{CacheLimits, SecondChanceCache};
use pg_lexicon::Revision;

/// The most answers a session keeps under [`ResourceProfile::Balanced`].
pub const MAX_ENTRIES: usize = 16 * 1024;
/// The most bytes (an estimate: the words, keys and a fixed cost per suggestion) a session keeps under [`ResourceProfile::Balanced`].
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
    /// Hash of active slot `MLM1` model(s) and `lm_units_per_nat`; `0` when absent or inactive.
    pub morphlm: u64,
    /// Hash of `contextLeft` and `contextRight` tokens; `0` when both are empty.
    pub context_hash: u64,
    pub marks: Vec<String>,
    /// The `tr` or `az` casing the text policy chose, which a `textPolicy` edit can change.
    pub casing: Option<String>,
}

/// The answers of one session, for one lexicon revision at a time.
pub struct SuggestCache {
    cache: SecondChanceCache<SuggestKey, Arc<SuggestAnswer>>,
}

impl Default for SuggestCache {
    fn default() -> Self {
        Self::with_limits(ResourceProfile::Balanced.suggest_cache_limits())
    }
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
    pub fn with_limits(limits: CacheLimits) -> Self {
        Self {
            cache: SecondChanceCache::new(limits),
        }
    }

    pub fn set_limits(&mut self, limits: CacheLimits) {
        self.cache.set_limits(limits);
    }

    #[cfg(test)]
    pub fn limits(&self) -> CacheLimits {
        self.cache.limits()
    }

    #[cfg(test)]
    pub fn stats(&self) -> CacheStats {
        self.cache.stats()
    }

    pub fn get(&mut self, key: &SuggestKey) -> Option<Arc<SuggestAnswer>> {
        self.cache.get(key).map(Arc::clone)
    }

    pub fn insert(&mut self, key: SuggestKey, answer: Arc<SuggestAnswer>) {
        if !key.slot_revisions.is_empty() {
            let slot_revisions = &key.slot_revisions;
            self.cache.retain(|existing, _| {
                !slot_revisions.iter().any(|(slot, rev)| {
                    existing
                        .slot_revisions
                        .iter()
                        .any(|(eslot, erev)| eslot == slot && erev != rev)
                })
            });
        } else if self
            .cache
            .oldest_key()
            .is_some_and(|oldest| oldest.revision != key.revision)
        {
            self.cache.clear();
        }
        let bytes = weigh(&key, &answer);
        self.cache.insert(key, answer, bytes);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.cache.len()
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.cache.bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::suggest::SuggestAnswer;

    fn key(word: &str) -> SuggestKey {
        SuggestKey {
            casing: None,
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
            morphlm: 0,
            context_hash: 0,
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

    #[test]
    fn profile_limits_and_stats_and_revision_invalidation_hold() {
        let low = ResourceProfile::LowMemory.suggest_cache_limits();
        let mut cache = SuggestCache::with_limits(low);
        assert_eq!(cache.limits(), low);
        cache.set_limits(CacheLimits::new(2, 16 * 1024));
        assert_eq!(cache.limits(), CacheLimits::new(2, 16 * 1024));

        let mut k1 = key("a");
        let mut k2 = key("b");
        let mut k3 = key("c");
        let r1: Revision = serde_json::from_str("\"rev_1\"").expect("a revision");
        k1.revision = Revision::initial();
        k2.revision = Revision::initial();
        k3.revision = r1.clone();

        cache.insert(k1.clone(), answer());
        cache.insert(k2.clone(), answer());
        assert!(cache.get(&k1).is_some());
        assert!(cache.get(&k3).is_none());
        cache.insert(k3.clone(), answer());
        assert_eq!(cache.len(), 1);
        assert!(cache.get(&k3).is_some());

        let stats = cache.stats();
        assert_eq!(stats.insertions, 3);
        assert_eq!(stats.invalidations, 2);
        assert_eq!(stats.hits, 2);
        assert_eq!(stats.misses, 1);
    }
}
