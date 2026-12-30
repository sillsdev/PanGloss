//! Two-generation bounded optional memo cache shared across `pg-rules` and `pg-parse`.

use std::hash::Hash;

pub use hashbrown::Equivalent;
use rustc_hash::FxBuildHasher;

use super::WorkBudget;

/// Default aggregate byte ceiling (1 MiB, split equally across the optional memo pool tables).
pub const DEFAULT_MEMO_CAP_BYTES: usize = 1024 * 1024;

/// Number of optional two-generation memo caches sharing `WorkBudget::memo_cap`.
pub const MEMO_POOL_TABLE_COUNT: usize = 4;

/// Per-table fair-share byte ceiling derived from an aggregate memo pool cap.
pub const fn memo_table_cap(pool_cap: usize) -> usize {
    pool_cap / MEMO_POOL_TABLE_COUNT
}

/// Bit-indexed identifier for optional per-word memo tables.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MemoTable {
    RootAnswers = 0,
    RootSearchCache = 1,
    AffixedMemo = 2,
    SplitMemo = 3,
    ShapeGraph = 4,
    Twins = 5,
}

impl MemoTable {
    pub const fn bit(self) -> u8 {
        1u8 << (self as u8)
    }

    /// Slot index for caches participating in the shared `WorkBudget` memo pool.
    pub const fn pool_index(self) -> Option<usize> {
        let idx = self as usize;
        if idx < MEMO_POOL_TABLE_COUNT {
            Some(idx)
        } else {
            None
        }
    }
}

/// Telemetry recorded when an optional memo table rolls over or has a charge refused.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoOverflow {
    /// Bitmask of `MemoTable::bit()` values that rolled over or refused an insert.
    pub tables: u8,
    /// Peak bytes held by optional memo tables on the budget during this word.
    pub peak_optional_bytes: usize,
}

impl MemoOverflow {
    pub const fn any(self) -> bool {
        self.tables != 0
    }

    pub const fn has(self, table: MemoTable) -> bool {
        (self.tables & table.bit()) != 0
    }
}

/// A glibc chunk: 8-byte header, 16-byte steps, 32 bytes at least.
pub const fn chunk(bytes: usize) -> usize {
    if bytes == 0 {
        0
    } else if bytes > usize::MAX - 23 {
        usize::MAX
    } else {
        let aligned = bytes.saturating_add(8 + 15) & !15;
        if aligned < 32 {
            32
        } else {
            aligned
        }
    }
}

/// Buckets a hashbrown table with this usable capacity has allocated.
pub const fn buckets_of(capacity: usize) -> usize {
    match capacity {
        0 => 0,
        1..=7 => (capacity + 1).next_power_of_two(),
        _ => (capacity / 7).saturating_mul(8),
    }
}

/// Bytes of a hashbrown table with this many buckets: slots, one control byte per bucket and a trailing group.
pub const fn table_bytes(buckets: usize, slot: usize) -> usize {
    if buckets == 0 {
        0
    } else {
        let slots = buckets.saturating_mul(slot);
        let aligned_slots = if slots > usize::MAX - 15 {
            usize::MAX
        } else {
            slots.saturating_add(15) & !15
        };
        chunk(aligned_slots.saturating_add(buckets).saturating_add(16))
    }
}

/// Buckets after a hashbrown table next doubles.
pub const fn grown_buckets(buckets: usize) -> usize {
    if buckets == 0 {
        4
    } else {
        buckets.saturating_mul(2)
    }
}

struct GenEntry<V> {
    value: V,
    bytes: usize,
}

type GenMap<K, V> = hashbrown::HashMap<K, GenEntry<V>, FxBuildHasher>;

/// Deterministic two-generation cache budgeted at `cap / 2` accounted bytes per generation.
/// Lookup checks `current`, then `prev`; inserts write to `current` and roll over when full.
pub struct OptionalGenCache<K, V> {
    table: MemoTable,
    gen_cap: usize,
    current: GenMap<K, V>,
    prev: GenMap<K, V>,
    current_entry_bytes: usize,
    current_table_bytes: usize,
    prev_bytes: usize,
    memory: Option<WorkBudget>,
    rollovers: usize,
    refused: usize,
}

impl<K, V> OptionalGenCache<K, V> {
    /// Creates a cache capped at `cap` bytes total (`cap / 2` per generation), clamped to its fair share of `memory`.
    pub fn new(table: MemoTable, cap: usize, memory: Option<WorkBudget>) -> Self {
        let effective_cap = match memory.as_ref() {
            Some(budget) if table.pool_index().is_some() => cap.min(budget.memo_table_cap()),
            _ => cap,
        };
        Self {
            table,
            gen_cap: effective_cap / 2,
            current: GenMap::with_hasher(FxBuildHasher),
            prev: GenMap::with_hasher(FxBuildHasher),
            current_entry_bytes: 0,
            current_table_bytes: 0,
            prev_bytes: 0,
            memory,
            rollovers: 0,
            refused: 0,
        }
    }

    /// Creates a cache using its fair share of `memory`'s memo pool cap (or 1 MiB standalone).
    pub fn with_budget(table: MemoTable, memory: Option<WorkBudget>) -> Self {
        let cap = match memory.as_ref() {
            Some(budget) if table.pool_index().is_some() => budget.memo_table_cap(),
            Some(budget) => budget.memo_cap().unwrap_or(DEFAULT_MEMO_CAP_BYTES),
            None => DEFAULT_MEMO_CAP_BYTES,
        };
        Self::new(table, cap, memory)
    }

    pub fn current_bytes(&self) -> usize {
        self.current_entry_bytes
            .saturating_add(self.current_table_bytes)
    }

    pub fn prev_bytes(&self) -> usize {
        self.prev_bytes
    }

    pub fn bytes(&self) -> usize {
        self.current_bytes().saturating_add(self.prev_bytes)
    }

    pub fn gen_cap(&self) -> usize {
        self.gen_cap
    }

    pub fn cap(&self) -> usize {
        self.gen_cap.saturating_mul(2)
    }

    pub fn rollovers(&self) -> usize {
        self.rollovers
    }

    pub fn refused(&self) -> usize {
        self.refused
    }

    pub fn current_len(&self) -> usize {
        self.current.len()
    }

    pub fn prev_len(&self) -> usize {
        self.prev.len()
    }

    fn record_overflow(&self) {
        if let Some(memory) = &self.memory {
            memory.record_memo_overflow(self.table);
        }
    }

    fn drop_prev(&mut self) {
        if self.prev_bytes > 0 {
            if let Some(memory) = &self.memory {
                memory.release_memo_table(self.table, self.prev_bytes);
            }
            self.prev_bytes = 0;
        }
        self.prev = GenMap::with_hasher(FxBuildHasher);
        self.record_overflow();
    }

    fn rollover(&mut self) {
        if self.prev_bytes > 0 {
            if let Some(memory) = &self.memory {
                memory.release_memo_table(self.table, self.prev_bytes);
            }
        }
        self.prev = std::mem::replace(&mut self.current, GenMap::with_hasher(FxBuildHasher));
        self.prev_bytes = self.current_bytes();
        self.current_entry_bytes = 0;
        self.current_table_bytes = 0;
        self.rollovers += 1;
        self.record_overflow();
    }

    fn refuse(&mut self) -> bool {
        self.record_overflow();
        self.refused += 1;
        false
    }

    // Keep budget accounting exact if shrink_to_fit leaves the table larger than charged_table.
    fn reconcile_shrunk_table(
        &mut self,
        charged_table: usize,
        entry_bytes: usize,
        shrunk_table: usize,
    ) {
        let credit = charged_table.saturating_add(entry_bytes);
        if shrunk_table <= credit {
            if let Some(memory) = &self.memory {
                let refund = credit - shrunk_table;
                if refund > 0 {
                    memory.release_memo_table(self.table, refund);
                }
            }
            self.current_table_bytes = shrunk_table;
        } else if self
            .memory
            .as_ref()
            .is_none_or(|m| m.try_charge_memo_table(self.table, shrunk_table - credit))
        {
            self.current_table_bytes = shrunk_table;
        } else {
            self.current_table_bytes = credit;
        }
    }

    fn try_charge_evicting_prev(&mut self, bytes: usize) -> bool {
        let Some(memory) = &self.memory else {
            return true;
        };
        if memory.try_charge_memo_table(self.table, bytes) {
            return true;
        }
        // Only drop `prev` when releasing it actually makes room for `bytes`.
        if self.prev_bytes == 0 || !memory.can_charge_memo_table(self.table, bytes, self.prev_bytes)
        {
            return false;
        }
        self.drop_prev();
        let charged = self
            .memory
            .as_ref()
            .is_none_or(|m| m.try_charge_memo_table(self.table, bytes));
        debug_assert!(charged, "checked feasibility before dropping prev");
        charged
    }
}

impl<K: Eq + Hash, V> OptionalGenCache<K, V> {
    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        Q: Hash + Equivalent<K> + ?Sized,
    {
        self.current
            .get(key)
            .or_else(|| self.prev.get(key))
            .map(|entry| &entry.value)
    }

    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        Q: Hash + Equivalent<K> + ?Sized,
    {
        if let Some(entry) = self.current.get_mut(key) {
            return Some(&mut entry.value);
        }
        self.prev.get_mut(key).map(|entry| &mut entry.value)
    }

    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        Q: Hash + Equivalent<K> + ?Sized,
    {
        self.current.contains_key(key) || self.prev.contains_key(key)
    }

    /// Inserts `(key, value)` accounted as `entry_bytes` plus hash-table overhead.
    /// Returns `false` when the entry exceeds one generation or the charge is denied.
    pub fn insert(&mut self, key: K, value: V, entry_bytes: usize) -> bool {
        let slot = std::mem::size_of::<(K, GenEntry<V>)>();
        if let Some(existing) = self.current.get_mut(&key) {
            let old = existing.bytes;
            if entry_bytes <= old {
                let freed = old - entry_bytes;
                existing.value = value;
                existing.bytes = entry_bytes;
                self.current_entry_bytes -= freed;
                if let Some(memory) = &self.memory {
                    if freed > 0 {
                        memory.release_memo_table(self.table, freed);
                    }
                }
                return true;
            }
            let delta = entry_bytes - old;
            if self.current_bytes().saturating_add(delta) <= self.gen_cap {
                if !self.try_charge_evicting_prev(delta) {
                    return self.refuse();
                }
                let existing = self.current.get_mut(&key).expect("key checked in current");
                existing.value = value;
                existing.bytes = entry_bytes;
                self.current_entry_bytes += delta;
                return true;
            }
            // Fall through to roll over into a fresh generation when growing in place would overflow.
        }

        let cur_cap = self.current.capacity();
        let projected_table = if self.current.len() < cur_cap {
            self.current_table_bytes
        } else {
            table_bytes(grown_buckets(buckets_of(cur_cap)), slot)
        };
        let mut table_delta = projected_table.saturating_sub(self.current_table_bytes);
        let mut needed = entry_bytes.saturating_add(table_delta);
        let mut rolled_fresh: Option<GenMap<K, V>> = None;
        if self.current_bytes().saturating_add(needed) > self.gen_cap {
            if entry_bytes >= self.gen_cap {
                return self.refuse();
            }
            // Reserve the fresh table before rolling over so feasibility uses its actual capacity.
            let mut fresh = GenMap::with_hasher(FxBuildHasher);
            fresh.reserve(1);
            let fresh_table = table_bytes(buckets_of(fresh.capacity()), slot);
            let fresh_needed = entry_bytes.saturating_add(fresh_table);
            if fresh_needed > self.gen_cap {
                return self.refuse();
            }
            // Check budget feasibility before rolling over so a doomed insert leaves both generations intact.
            if self.memory.as_ref().is_some_and(|m| {
                !m.can_charge_memo_table(self.table, fresh_needed, self.prev_bytes)
            }) {
                return self.refuse();
            }
            self.rollover();
            rolled_fresh = Some(fresh);
            table_delta = fresh_table;
            needed = fresh_needed;
        }
        if !self.try_charge_evicting_prev(needed) {
            return self.refuse();
        }
        if let Some(fresh) = rolled_fresh {
            self.current = fresh;
        }
        let charged_table = self.current_table_bytes + table_delta;
        // Reserve before inserting so any unexpected growth can be checked or undone without under-accounting.
        if self.current.len() == self.current.capacity() {
            self.current.reserve(1);
        }
        let actual_table = table_bytes(buckets_of(self.current.capacity()), slot);
        if actual_table < charged_table {
            if let Some(memory) = &self.memory {
                memory.release_memo_table(self.table, charged_table - actual_table);
            }
            self.current_table_bytes = actual_table;
        } else if actual_table > charged_table {
            let extra = actual_table - charged_table;
            let fits_gen = self
                .current_entry_bytes
                .saturating_add(entry_bytes)
                .saturating_add(actual_table)
                <= self.gen_cap;
            let charged_extra = fits_gen
                && self
                    .memory
                    .as_ref()
                    .is_none_or(|m| m.try_charge_memo_table(self.table, extra));
            if !charged_extra {
                self.current.shrink_to_fit();
                let shrunk_table = table_bytes(buckets_of(self.current.capacity()), slot);
                self.reconcile_shrunk_table(charged_table, entry_bytes, shrunk_table);
                return self.refuse();
            }
            self.current_table_bytes = actual_table;
        } else {
            self.current_table_bytes = actual_table;
        }
        self.current.insert(
            key,
            GenEntry {
                value,
                bytes: entry_bytes,
            },
        );
        self.current_entry_bytes += entry_bytes;
        true
    }
}

impl<K, V> Drop for OptionalGenCache<K, V> {
    fn drop(&mut self) {
        if let Some(memory) = &self.memory {
            let total = self.bytes();
            if total > 0 {
                memory.release_memo_table(self.table, total);
            }
        }
    }
}

#[cfg(test)]
mod tests;
