//! Finished (`complete: true`) `predict` answers kept per workspace; second-chance eviction, bounded in entries and bytes.

use std::sync::Arc;

use pg_lexicon::Revision;

use crate::ops::predict::{PredictAnswer, PredictRootRef, PreferredFrame};
use crate::resource_profile::ResourceProfile;
#[cfg(test)]
use crate::second_chance_cache::CacheStats;
use crate::second_chance_cache::{CacheLimits, SecondChanceCache};

/// Most `predict` answers a workspace keeps under [`ResourceProfile::Balanced`].
pub const MAX_ENTRIES: usize = 4 * 1024;
/// Most estimated bytes cached `predict` answers keep under [`ResourceProfile::Balanced`].
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

/// Every input that can affect a `predict` answer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PredictKey {
    pub grammar_slot: usize,
    pub slot_revision: Revision,
    pub training_key: u64,
    /// `(document_id, generation, word_version, shape_version)` when `documentId` is set; `None` otherwise.
    pub doc_state: Option<(String, u64, u64, u64)>,
    pub weights_sha: String,
    pub cost_table_hash: Option<[u8; 32]>,
    pub turkish: bool,
    pub prefix: Option<String>,
    pub root: Option<PredictRootRef>,
    pub max_edits: u8,
    pub max_candidates: usize,
    pub max_stems: usize,
    pub max_synthesized: usize,
    pub include_supplied: bool,
    pub include_metadata: bool,
    pub include_prefix_branches: bool,
    pub preferred_frames: Option<Vec<PreferredFrame>>,
    pub preferred_classes: Option<Vec<String>>,
    pub max_work: Option<usize>,
    pub word_timeout_ms: Option<u64>,
    pub max_mem_mib: Option<usize>,
}

/// Bounded workspace-level cache of finished `predict` answers.
pub struct PredictCache {
    cache: SecondChanceCache<PredictKey, Arc<PredictAnswer>>,
}

impl Default for PredictCache {
    fn default() -> Self {
        Self::with_limits(ResourceProfile::Balanced.predict_cache_limits())
    }
}

fn weigh(key: &PredictKey, answer: &PredictAnswer) -> usize {
    let opt_str = |s: &Option<String>| s.as_ref().map_or(0, String::len);
    let affix_bytes = |a: &crate::ops::predict::PredictAffixMeta| {
        a.id.len()
            + a.rule_id.len()
            + opt_str(&a.msa_guid)
            + opt_str(&a.msa_class)
            + opt_str(&a.slot)
            + a.side.len()
            + a.zone.len()
            + opt_str(&a.gloss)
            + 64
    };
    let root_bytes = |r: &crate::ops::predict::PredictRootMeta| {
        opt_str(&r.entry_guid)
            + opt_str(&r.msa_guid)
            + opt_str(&r.supplied_entry)
            + opt_str(&r.stem_class)
            + opt_str(&r.pos)
            + opt_str(&r.inflection_class)
            + 48
    };
    let candidates: usize = answer
        .candidates
        .iter()
        .map(|c| {
            let root = c.root.as_ref().map_or(0, root_bytes);
            let affixes: usize = c
                .affixes
                .as_ref()
                .map_or(0, |a| a.iter().map(affix_bytes).sum());
            let alts: usize = c.alternative_readings.as_ref().map_or(0, |rs| {
                rs.iter()
                    .map(|r| {
                        r.root.as_ref().map_or(0, root_bytes)
                            + r.affixes.iter().map(affix_bytes).sum::<usize>()
                            + 32
                    })
                    .sum()
            });
            c.word.len() + 96 + root + affixes + alts
        })
        .sum();
    let branches: usize = answer.prefix_branches.as_ref().map_or(0, |bs| {
        bs.iter()
            .map(|b| {
                let morphs: usize = b
                    .morphemes
                    .iter()
                    .map(|m| {
                        m.id.len()
                            + m.rule_id.len()
                            + m.forms.iter().map(String::len).sum::<usize>()
                            + 64
                    })
                    .sum();
                b.surface_prefix.len() + morphs + 64
            })
            .sum()
    });
    let key_bytes = opt_str(&key.prefix)
        + key.weights_sha.len()
        + key.doc_state.as_ref().map_or(0, |(id, _, _, _)| id.len())
        + key.root.as_ref().map_or(0, |r| {
            opt_str(&r.entry_guid) + opt_str(&r.msa_guid) + opt_str(&r.supplied_entry)
        })
        + key.preferred_frames.as_ref().map_or(0, |fs| {
            fs.iter()
                .map(|f| {
                    opt_str(&f.stem_class) + f.affix_ids.iter().map(String::len).sum::<usize>() + 16
                })
                .sum()
        })
        + key
            .preferred_classes
            .as_ref()
            .map_or(0, |cs| cs.iter().map(String::len).sum::<usize>() + 16)
        + 192;
    key_bytes + candidates + branches
}

impl PredictCache {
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

    pub fn get(&mut self, key: &PredictKey) -> Option<Arc<PredictAnswer>> {
        self.cache.get(key).map(Arc::clone)
    }

    /// Evicts cached answers bound to `(slot, doc_id)` when a document is closed.
    pub fn evict_document(&mut self, slot: usize, doc_id: &str) {
        self.cache.retain(|existing, _| {
            !(existing.grammar_slot == slot
                && existing
                    .doc_state
                    .as_ref()
                    .is_some_and(|(id, _, _, _)| id == doc_id))
        });
    }

    /// Inserts a `complete: true` answer, dropping stale entries for the same slot revision/training or modified document version.
    pub fn insert(&mut self, key: PredictKey, answer: Arc<PredictAnswer>) {
        if !answer.complete || answer.stop_reason.is_some() {
            return;
        }
        let slot = key.grammar_slot;
        let rev = &key.slot_revision;
        let training = key.training_key;
        let doc_id_and_ver = key
            .doc_state
            .as_ref()
            .map(|(id, gen, wv, sv)| (id.as_str(), *gen, *wv, *sv));
        self.cache.retain(|existing, _| {
            if existing.grammar_slot != slot {
                return true;
            }
            if existing.slot_revision != *rev || existing.training_key != training {
                return false;
            }
            if let (Some((doc_id, gen, wv, sv)), Some((ed_id, eg, ew, es))) =
                (doc_id_and_ver, existing.doc_state.as_ref())
            {
                if ed_id == doc_id && (*eg != gen || *ew != wv || *es != sv) {
                    return false;
                }
            }
            true
        });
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
    use crate::ops::predict::{PredictSources, PredictStats};
    use crate::StopReason;

    fn base_key(prefix: &str) -> PredictKey {
        PredictKey {
            grammar_slot: 0,
            slot_revision: Revision::initial(),
            training_key: 0,
            doc_state: None,
            weights_sha: "w0".into(),
            cost_table_hash: None,
            turkish: false,
            prefix: Some(prefix.into()),
            root: None,
            max_edits: 0,
            max_candidates: 20,
            max_stems: 32,
            max_synthesized: 64,
            include_supplied: true,
            include_metadata: true,
            include_prefix_branches: true,
            preferred_frames: None,
            preferred_classes: None,
            max_work: None,
            word_timeout_ms: None,
            max_mem_mib: None,
        }
    }

    fn answer(complete: bool, stop_reason: Option<StopReason>) -> Arc<PredictAnswer> {
        Arc::new(PredictAnswer {
            prefix: Some("ab".into()),
            complete,
            stop_reason,
            sources: PredictSources {
                training_shape: false,
                word_counts: false,
                document_words: false,
            },
            prefix_branches: None,
            candidates: Vec::new(),
            stats: PredictStats {
                stems_matched: 0,
                synthesized: 0,
                attested_hits: 0,
            },
        })
    }

    #[test]
    fn skips_incomplete_entries_and_isolates_revision_training_and_doc_versions() {
        let mut cache = PredictCache::default();
        let k_doc1_v0 = PredictKey {
            doc_state: Some(("doc1".into(), 1, 0, 0)),
            ..base_key("ab")
        };
        let k_doc1_v1 = PredictKey {
            doc_state: Some(("doc1".into(), 1, 1, 0)),
            ..base_key("ab")
        };
        let k_doc1_reopen = PredictKey {
            doc_state: Some(("doc1".into(), 2, 0, 0)),
            ..base_key("ab")
        };
        let k_doc2_v0 = PredictKey {
            doc_state: Some(("doc2".into(), 1, 0, 0)),
            ..base_key("ab")
        };
        let k_nodoc = base_key("ab");

        // Incomplete answers are never stored.
        cache.insert(k_nodoc.clone(), answer(false, Some(StopReason::WorkLimit)));
        assert_eq!(cache.len(), 0);

        cache.insert(k_nodoc.clone(), answer(true, None));
        cache.insert(k_doc1_v0.clone(), answer(true, None));
        cache.insert(k_doc2_v0.clone(), answer(true, None));
        assert_eq!(cache.len(), 3);

        // Updating doc1 invalidates only doc1's old version.
        cache.insert(k_doc1_v1.clone(), answer(true, None));
        assert!(cache.get(&k_doc1_v0).is_none());
        assert!(cache.get(&k_doc1_v1).is_some());
        assert!(cache.get(&k_doc2_v0).is_some());
        assert!(cache.get(&k_nodoc).is_some());

        // Reopening doc1 with a new generation never hits the old entry.
        assert!(cache.get(&k_doc1_reopen).is_none());
        cache.evict_document(0, "doc1");
        assert!(cache.get(&k_doc1_v1).is_none());
        assert!(cache.get(&k_doc2_v0).is_some());
        assert!(cache.get(&k_nodoc).is_some());

        // Different training key invalidates slot 0 entries.
        let k_train = PredictKey {
            training_key: 7,
            ..base_key("ab")
        };
        cache.insert(k_train.clone(), answer(true, None));
        assert_eq!(cache.len(), 1);
        assert!(cache.get(&k_train).is_some());

        // Different slot revision invalidates slot 0 but keeps slot 1.
        let k_slot1 = PredictKey {
            grammar_slot: 1,
            ..base_key("ab")
        };
        cache.insert(k_slot1.clone(), answer(true, None));
        let rev1: Revision = serde_json::from_str("\"rev_1\"").expect("revision");
        let k_rev1 = PredictKey {
            slot_revision: rev1,
            training_key: 7,
            ..base_key("ab")
        };
        cache.insert(k_rev1.clone(), answer(true, None));
        assert!(cache.get(&k_train).is_none());
        assert!(cache.get(&k_rev1).is_some());
        assert!(cache.get(&k_slot1).is_some());
    }

    #[test]
    fn bounds_and_profile_limits_hold() {
        let low = ResourceProfile::LowMemory.predict_cache_limits();
        let mut cache = PredictCache::with_limits(low);
        assert_eq!(cache.limits(), low);
        for i in 0..(low.max_entries + 32) {
            cache.insert(base_key(&format!("p{i}")), answer(true, None));
        }
        assert!(cache.len() <= low.max_entries);
        assert!(cache.bytes() <= low.max_bytes);
        assert!(cache.stats().insertions == (low.max_entries + 32) as u64);
    }
}
