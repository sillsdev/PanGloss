//! Generic entry- and byte-bounded cache with second-chance (clock) eviction and hit/eviction stats.

use std::borrow::Borrow;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

/// Entry and byte ceilings governing a `SecondChanceCache`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheLimits {
    /// Maximum number of live entries retained.
    pub max_entries: usize,
    /// Maximum estimated byte footprint retained.
    pub max_bytes: usize,
}

impl CacheLimits {
    pub const fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries,
            max_bytes,
        }
    }
}

/// Lifetime counters for cache hits, misses, insertions, evictions, and invalidations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub insertions: u64,
    pub evictions: u64,
    pub invalidations: u64,
}

struct Entry<V> {
    value: V,
    bytes: usize,
    /// Set on hit; cleared by the clock hand before evicting.
    referenced: bool,
}

/// Bounded map with second-chance eviction, reusable across verdict, suggest, and future predict caches.
pub(crate) struct SecondChanceCache<K, V> {
    limits: CacheLimits,
    entries: HashMap<K, Entry<V>>,
    order: VecDeque<K>,
    bytes: usize,
    stats: CacheStats,
}

impl<K, V> SecondChanceCache<K, V>
where
    K: Eq + Hash + Clone,
{
    pub(crate) fn new(limits: CacheLimits) -> Self {
        Self {
            limits,
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            stats: CacheStats::default(),
        }
    }

    pub(crate) fn limits(&self) -> CacheLimits {
        self.limits
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> CacheStats {
        self.stats
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn record_miss(&mut self) {
        self.stats.misses += 1;
    }

    pub(crate) fn oldest_key(&self) -> Option<&K> {
        self.order.front()
    }

    pub(crate) fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.entries.contains_key(key)
    }

    /// Iterates over every cached `(key, value)` pair without changing recency or stats.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter().map(|(key, entry)| (key, &entry.value))
    }

    /// Looks up `key` without marking it referenced or changing hit/miss counters.
    pub(crate) fn peek<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.entries.get(key).map(|entry| &entry.value)
    }

    /// Looks up `key`, marking it referenced on a hit and updating hit/miss counters.
    pub(crate) fn get<Q>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let Some(entry) = self.entries.get_mut(key) else {
            self.stats.misses += 1;
            return None;
        };
        entry.referenced = true;
        self.stats.hits += 1;
        Some(&entry.value)
    }

    /// Inserts `(key, value)` only if `key` is absent and fits within configured limits.
    pub(crate) fn insert_if_absent(&mut self, key: K, value: V, bytes: usize) -> bool {
        if self.entries.contains_key(&key) {
            return false;
        }
        if self.limits.max_entries == 0 || bytes > self.limits.max_bytes {
            return false;
        }
        self.evict_for(bytes);
        self.store(key, value, bytes);
        true
    }

    /// Inserts `(key, value)`, replacing any existing entry for `key` unless `bytes` exceeds the whole byte cap.
    pub(crate) fn insert(&mut self, key: K, value: V, bytes: usize) -> bool {
        if self.limits.max_entries == 0 || bytes > self.limits.max_bytes {
            return false;
        }
        if let Some(old) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old.bytes);
            self.order.retain(|k| k != &key);
        }
        self.evict_for(bytes);
        self.store(key, value, bytes);
        true
    }

    /// Drops every entry and records them under `stats.invalidations`.
    pub(crate) fn clear(&mut self) {
        let dropped = self.entries.len();
        if dropped > 0 {
            self.stats.invalidations += dropped as u64;
        }
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }

    /// Drops every entry for which `keep(key, value)` returns `false`, returning the number removed.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) -> usize {
        self.retain_mut(|key, value| keep(key, value))
    }

    /// Drops every entry for which `keep(key, value)` returns `false`, allowing in-place mutation of kept values.
    pub(crate) fn retain_mut(&mut self, keep: impl FnMut(&K, &mut V) -> bool) -> usize {
        self.retain_mut_on_drop(keep, |_, _| {})
    }

    /// Drops every entry for which `keep(key, value)` returns `false`, passing each removed pair to `on_drop`.
    pub(crate) fn retain_mut_on_drop(
        &mut self,
        mut keep: impl FnMut(&K, &mut V) -> bool,
        mut on_drop: impl FnMut(&K, &V),
    ) -> usize {
        let mut removed = 0usize;
        let mut freed = 0usize;
        self.entries.retain(|key, entry| {
            if keep(key, &mut entry.value) {
                true
            } else {
                on_drop(key, &entry.value);
                removed += 1;
                freed += entry.bytes;
                false
            }
        });
        if removed > 0 {
            self.bytes = self.bytes.saturating_sub(freed);
            self.stats.invalidations += removed as u64;
            if self.entries.is_empty() {
                self.order.clear();
            } else {
                self.order.retain(|k| self.entries.contains_key(k));
            }
        }
        removed
    }

    /// Updates capacity caps, evicting existing entries if the cache exceeds the new bounds.
    pub(crate) fn set_limits(&mut self, limits: CacheLimits) {
        self.set_limits_on_evict(limits, |_, _| {});
    }

    /// Updates capacity caps, passing each evicted `(key, value)` pair to `on_evict`.
    pub(crate) fn set_limits_on_evict(
        &mut self,
        limits: CacheLimits,
        mut on_evict: impl FnMut(K, V),
    ) {
        self.limits = limits;
        while self.entries.len() > self.limits.max_entries || self.bytes > self.limits.max_bytes {
            let Some((key, value)) = self.evict_one_entry() else {
                break;
            };
            on_evict(key, value);
        }
    }

    fn store(&mut self, key: K, value: V, bytes: usize) {
        self.bytes += bytes;
        self.stats.insertions += 1;
        self.order.push_back(key.clone());
        self.entries.insert(
            key,
            Entry {
                value,
                bytes,
                referenced: false,
            },
        );
    }

    fn evict_for(&mut self, incoming_bytes: usize) {
        while self.entries.len() >= self.limits.max_entries
            || self.bytes.saturating_add(incoming_bytes) > self.limits.max_bytes
        {
            if !self.evict_one() {
                break;
            }
        }
    }

    fn evict_one(&mut self) -> bool {
        self.evict_one_entry().is_some()
    }

    /// Second chance: an entry hit since the hand last passed goes to the back once; an unhit one is evicted and returned.
    pub(crate) fn evict_one_entry(&mut self) -> Option<(K, V)> {
        for _ in 0..=self.order.len() * 2 {
            let key = self.order.pop_front()?;
            let Some(entry) = self.entries.get_mut(&key) else {
                continue;
            };
            if entry.referenced {
                entry.referenced = false;
                self.order.push_back(key);
                continue;
            }
            if let Some(gone) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub(gone.bytes);
                self.stats.evictions += 1;
                return Some((key, gone.value));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_chance_eviction_and_stats_hold() {
        let mut cache = SecondChanceCache::new(CacheLimits::new(3, 1024));
        assert!(cache.insert("a", 1, 10));
        assert!(cache.insert("b", 2, 10));
        assert!(cache.insert("c", 3, 10));
        assert_eq!(cache.get("a"), Some(&1));
        assert_eq!(cache.get("missing"), None);

        // Inserting "d" skips referenced "a" (clears flag, sends to back) and evicts "b".
        assert!(cache.insert("d", 4, 10));
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.bytes(), 30);
        assert_eq!(cache.get("b"), None);
        assert_eq!(cache.get("a"), Some(&1));
        assert_eq!(cache.get("c"), Some(&3));
        assert_eq!(cache.get("d"), Some(&4));

        let stats = cache.stats();
        assert_eq!(stats.insertions, 4);
        assert_eq!(stats.evictions, 1);
        assert_eq!(stats.hits, 4);
        assert_eq!(stats.misses, 2);
    }

    #[test]
    fn byte_cap_and_oversized_refusal_hold() {
        let mut cache = SecondChanceCache::new(CacheLimits::new(100, 25));
        assert!(cache.insert("a", 1, 10));
        assert!(cache.insert("b", 2, 10));
        assert!(!cache.insert("huge", 9, 26));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.bytes(), 20);

        assert!(cache.insert("c", 3, 15));
        assert_eq!(cache.bytes(), 25);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get("a"), None);
        assert_eq!(cache.get("b"), Some(&2));
        assert_eq!(cache.get("c"), Some(&3));
        assert_eq!(cache.stats().evictions, 1);
    }

    #[test]
    fn retain_and_clear_track_invalidations_and_update_bytes() {
        let mut cache = SecondChanceCache::new(CacheLimits::new(10, 1024));
        cache.insert((0usize, "x"), 10, 12);
        cache.insert((1usize, "x"), 20, 18);
        cache.insert((0usize, "y"), 30, 15);

        let dropped = cache.retain(|(slot, _), _| *slot != 0);
        assert_eq!(dropped, 2);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.bytes(), 18);
        assert_eq!(cache.get(&(1, "x")), Some(&20));
        assert_eq!(cache.stats().invalidations, 2);

        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.bytes(), 0);
        assert_eq!(cache.stats().invalidations, 3);
    }

    #[test]
    fn insert_if_absent_and_replace_and_set_limits() {
        let mut cache = SecondChanceCache::new(CacheLimits::new(4, 100));
        assert!(cache.insert_if_absent("k", 1, 20));
        assert!(!cache.insert_if_absent("k", 2, 50));
        assert_eq!(cache.get("k"), Some(&1));
        assert_eq!(cache.bytes(), 20);

        assert!(cache.insert("k", 2, 50));
        assert_eq!(cache.get("k"), Some(&2));
        assert_eq!(cache.bytes(), 50);

        cache.insert("m", 3, 40);
        assert_eq!(cache.bytes(), 90);
        cache.set_limits(CacheLimits::new(1, 50));
        assert_eq!(cache.limits(), CacheLimits::new(1, 50));
        assert_eq!(cache.len(), 1);
        assert!(cache.bytes() <= 50);
    }
}
