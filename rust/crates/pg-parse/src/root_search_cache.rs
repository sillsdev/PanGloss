//! Per-word cache of complete, ordered grammar-trie results.

#[cfg(test)]
thread_local! {
    static TEST_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TEST_LAST_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn test_disable(disabled: bool) {
    TEST_DISABLED.with(|value| value.set(disabled));
}

#[cfg(test)]
pub(crate) fn test_last_hits() -> usize {
    TEST_LAST_HITS.with(std::cell::Cell::get)
}

use pg_fst::work::{chunk, Equivalent, MemoTable, OptionalGenCache, WorkBudget};
use pg_grammar_model::model::{AllomorphId, LexEntryId, StratumId};
use pg_shape::Shape;

type ResultPair = (AllomorphId, LexEntryId);

#[derive(Clone, PartialEq, Eq, Hash)]
struct CacheKey(StratumId, Shape);

#[derive(Hash)]
struct LookupKey<'a>(StratumId, &'a Shape);

impl Equivalent<CacheKey> for LookupKey<'_> {
    fn equivalent(&self, key: &CacheKey) -> bool {
        self.0 == key.0 && self.1 == &key.1
    }
}

struct Entry {
    results: Box<[ResultPair]>,
    charge: usize,
}

pub(crate) struct RootSearchCache {
    cache: OptionalGenCache<CacheKey, Entry>,
    hits: usize,
}

impl RootSearchCache {
    pub(crate) fn new(memory: Option<WorkBudget>) -> Self {
        Self {
            cache: OptionalGenCache::with_budget(MemoTable::RootSearchCache, memory),
            hits: 0,
        }
    }

    pub(crate) fn get(&mut self, stratum: StratumId, shape: &Shape) -> Option<Vec<ResultPair>> {
        let entry = self.cache.get(&LookupKey(stratum, shape))?;
        for _ in 0..entry.charge {
            if !pg_fst::work::consume() {
                return Some(Vec::new());
            }
        }
        self.hits += 1;
        Some(entry.results.to_vec())
    }

    pub(crate) fn insert(
        &mut self,
        stratum: StratumId,
        shape: &Shape,
        results: &[ResultPair],
        search_work: usize,
    ) {
        #[cfg(test)]
        if TEST_DISABLED.with(std::cell::Cell::get) {
            return;
        }
        let charge = shape.key_work().saturating_add(results.len()).max(1);
        // An entry made while work is suspended would let a later lookup pay its small charge for a search the word never paid for, so a recorded parse would spend less than an unrecorded one.
        if search_work <= charge || pg_fst::work::stopped() || pg_fst::work::suspended() {
            return;
        }
        let entry_bytes = shape.heap_bytes().saturating_add(chunk(
            results
                .len()
                .saturating_mul(std::mem::size_of::<ResultPair>()),
        ));
        self.cache.insert(
            CacheKey(stratum, shape.clone()),
            Entry {
                results: results.into(),
                charge,
            },
            entry_bytes,
        );
    }

    pub(crate) fn finish(&self) {
        #[cfg(test)]
        TEST_LAST_HITS.with(|value| value.set(self.hits));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_shape::ShapeBuilder;

    fn shape(cd: u32) -> Shape {
        let mut builder = ShapeBuilder::new();
        builder.push_segment(cd);
        builder.finish()
    }

    #[test]
    fn hits_preserve_order_and_are_charged_per_word() {
        let mut cache = RootSearchCache::new(None);
        let s = shape(5);
        let raw = vec![
            (AllomorphId(7), LexEntryId(8)),
            (AllomorphId(1), LexEntryId(3)),
        ];
        let budget = WorkBudget::new(100);
        let _scope = budget.enter();
        cache.insert(StratumId(0), &s, &raw, 50);
        assert!(cache.get(StratumId(1), &s).is_none());
        assert_eq!(cache.get(StratumId(0), &s), Some(raw));
        assert!(budget.used() > 0);
        assert!(RootSearchCache::new(None).get(StratumId(0), &s).is_none());
    }

    #[test]
    fn rolls_over_and_rejects_oversized_entries_within_cap() {
        let budget = WorkBudget::new(usize::MAX).with_memo_cap(Some(8 * 1024));
        let mut cache = RootSearchCache::new(Some(budget.clone()));
        for i in 0..2000 {
            cache.insert(
                StratumId(0),
                &shape(i),
                &[(AllomorphId(i), LexEntryId(i))],
                100,
            );
            assert!(cache.cache.bytes() <= 8 * 1024);
            assert_eq!(budget.optional_bytes(), cache.cache.bytes());
        }
        assert!(budget.memo_capped());
        assert!(budget.memo_overflow().has(MemoTable::RootSearchCache));
        assert!(cache.get(StratumId(0), &shape(0)).is_none());
        assert_eq!(
            cache.get(StratumId(0), &shape(1999)),
            Some(vec![(AllomorphId(1999), LexEntryId(1999))])
        );
        let huge = vec![(AllomorphId(0), LexEntryId(0)); 1024 * 1024];
        cache.insert(StratumId(0), &shape(2001), &huge, usize::MAX);
        assert!(cache.get(StratumId(0), &shape(2001)).is_none());
        assert!(cache.cache.bytes() <= 8 * 1024);
        assert!(budget.optional_peak() <= 8 * 1024);
        drop(cache);
        assert_eq!(budget.optional_bytes(), 0);
    }

    #[test]
    fn stopped_search_is_not_cached() {
        let mut cache = RootSearchCache::new(None);
        let budget = WorkBudget::new(1);
        let _scope = budget.enter();
        assert!(pg_fst::work::consume());
        cache.insert(StratumId(0), &shape(1), &[], 100);
        assert!(cache.get(StratumId(0), &shape(1)).is_none());
    }

    #[test]
    fn high_stratum_id_fits_within_the_shared_cache_cap() {
        let budget = WorkBudget::new(usize::MAX);
        let mut cache = RootSearchCache::new(Some(budget.clone()));
        let s = shape(3);
        let raw = vec![(AllomorphId(1), LexEntryId(2))];
        cache.insert(StratumId(u8::MAX), &s, &raw, 100);
        assert_eq!(cache.get(StratumId(u8::MAX), &s), Some(raw));
        assert!(cache.cache.bytes() <= pg_fst::work::DEFAULT_MEMO_CAP_BYTES);
        drop(cache);
        assert_eq!(budget.optional_bytes(), 0);
    }

    #[test]
    fn an_entry_that_cannot_fit_leaves_the_held_entries() {
        let mut cache = RootSearchCache::new(None);
        cache.insert(
            StratumId(0),
            &shape(1),
            &[(AllomorphId(1), LexEntryId(1))],
            100,
        );
        // Larger than one generation even when empty.
        let huge = vec![(AllomorphId(0), LexEntryId(0)); pg_fst::work::DEFAULT_MEMO_CAP_BYTES];
        cache.insert(StratumId(0), &shape(2), &huge, usize::MAX);
        assert!(cache.get(StratumId(0), &shape(1)).is_some());
        assert!(cache.get(StratumId(0), &shape(2)).is_none());
        assert!(cache.cache.bytes() <= pg_fst::work::DEFAULT_MEMO_CAP_BYTES);
    }

    #[test]
    fn parse_outcome_surfaces_memo_capped_under_tight_memo_cap() {
        let grammar = std::sync::Arc::new(
            pg_grammar::load(include_str!("morpher/parse/root_cache_test_grammar.xml")).unwrap(),
        );
        let base = crate::EngineConfig::cli()
            .with_memo_cap_bytes(Some(pg_fst::work::DEFAULT_MEMO_CAP_BYTES))
            .build(grammar.clone());
        let tight = crate::EngineConfig::cli()
            .with_memo_cap_bytes(Some(128))
            .build(grammar);
        let wide_out = base.parse_word("zudzit");
        let tight_out = tight.parse_word("zudzit");
        assert!(!wide_out.memo_capped);
        assert!(tight_out.memo_capped);
        assert!(tight_out.memo_overflow.has(MemoTable::RootSearchCache));
        assert_eq!(
            crate::result_multiset(&tight_out.analyses),
            crate::result_multiset(&wide_out.analyses)
        );
    }
}
