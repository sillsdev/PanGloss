//! Shared plain-layer `Table` cache and screen constructors for query screens and traces (#739).

use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use rustc_hash::{FxHashMap, FxHashSet, FxHasher};

use super::chain::{CarrierLayers, Mark};
use super::table::Table;
use super::{
    CompiledScreenCost, Scratch, Screen, ScreenCaps, ScreenReason, ScreenStats, TopMode,
    WITNESS_MAX_STEPS, WITNESS_MIN_STATES,
};
use crate::layer::Layer;

/// Content-indexed view of a session [`Screen`]'s tables so query screens can reuse identical `Arc<Table>` allocations.
pub struct SharedTables {
    by_hash: FxHashMap<u64, Vec<Arc<Table>>>,
    ptrs: FxHashSet<usize>,
}

impl SharedTables {
    fn from_tables(tables: &[Arc<Table>]) -> Self {
        let mut by_hash: FxHashMap<u64, Vec<Arc<Table>>> = FxHashMap::default();
        let mut ptrs = FxHashSet::default();
        for table in tables {
            if !ptrs.insert(Arc::as_ptr(table) as usize) {
                continue;
            }
            let mut h = FxHasher::default();
            table.hash(&mut h);
            by_hash
                .entry(h.finish())
                .or_default()
                .push(Arc::clone(table));
        }
        Self { by_hash, ptrs }
    }

    fn intern(&self, hash: u64, table: Table) -> Arc<Table> {
        if let Some(slot) = self.by_hash.get(&hash) {
            if let Some(existing) = slot.iter().find(|t| ***t == table) {
                return Arc::clone(existing);
            }
        }
        Arc::new(table)
    }

    /// Marks every shared table allocation as already accounted in `seen`.
    pub fn seed_seen(&self, seen: &mut FxHashSet<usize>) {
        seen.extend(self.ptrs.iter().copied());
    }

    /// Number of distinct table allocations held by the session screen.
    pub fn len(&self) -> usize {
        self.ptrs.len()
    }

    /// Whether the session screen holds no tables.
    pub fn is_empty(&self) -> bool {
        self.ptrs.is_empty()
    }
}

/// A tag-only `Quotient`/`Raw` carrier whose copy-0 prefix is trimmed and copy-1 reuses the base `Arc<Table>`.
pub(crate) struct SplitCarrier {
    pub(crate) layer: usize,
    pub(crate) copy0: Arc<Table>,
    pub(crate) copy1_gid: usize,
    pub(crate) copy1: CachedTable,
}

#[derive(Clone)]
pub(crate) struct CachedTable {
    pub(super) table: Arc<Table>,
    pub(super) hash: u64,
    pub(super) universe: usize,
    pub(crate) state_map: Option<Arc<FxHashMap<u32, u32>>>,
}

impl CachedTable {
    #[cfg(test)]
    pub(crate) fn read(layer: &dyn Layer, max_bytes: u64) -> Result<Self, ScreenReason> {
        Self::read_with_shared(layer, max_bytes, None)
    }

    /// Reads and hashes a single layer, reusing an identical `Arc<Table>` from `shared` when present.
    pub(crate) fn read_with_shared(
        layer: &dyn Layer,
        max_bytes: u64,
        shared: Option<&SharedTables>,
    ) -> Result<Self, ScreenReason> {
        Self::read_with_options(layer, max_bytes, shared, false)
    }

    /// Like [`Self::read_with_shared`], optionally keeping the BFS `layer_state -> table_state` mapping.
    pub(crate) fn read_with_options(
        layer: &dyn Layer,
        max_bytes: u64,
        shared: Option<&SharedTables>,
        keep_state_map: bool,
    ) -> Result<Self, ScreenReason> {
        let (t, state_map) = Table::read_with_map(layer, max_bytes, keep_state_map)?;
        let mut h = FxHasher::default();
        t.hash(&mut h);
        let hash = h.finish();
        let table = match shared {
            Some(s) => s.intern(hash, t),
            None => Arc::new(t),
        };
        Ok(CachedTable {
            table,
            hash,
            universe: layer.universe() as usize,
            state_map: state_map.map(Arc::new),
        })
    }
}

struct TableEntry {
    table: OnceLock<Result<CachedTable, ScreenReason>>,
    state_map: OnceLock<Result<Arc<FxHashMap<u32, u32>>, ScreenReason>>,
}

impl TableEntry {
    fn new() -> Self {
        Self {
            table: OnceLock::new(),
            state_map: OnceLock::new(),
        }
    }
}

type TableSlot = Arc<TableEntry>;

/// Thread-safe cache of `Table::read` results and their hashes, keyed by layer pool id.
pub(crate) struct TableCache {
    budget: u64,
    shared: Option<Arc<SharedTables>>,
    by_id: Mutex<Vec<Option<TableSlot>>>,
}

impl TableCache {
    #[cfg(test)]
    pub(crate) fn new(budget: u64) -> Self {
        Self::with_shared(budget, None)
    }

    pub(crate) fn with_shared(budget: u64, shared: Option<Arc<SharedTables>>) -> Self {
        TableCache {
            budget,
            shared,
            by_id: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn intern(&self, hash: u64, table: Table) -> Arc<Table> {
        match self.shared.as_deref() {
            Some(s) => s.intern(hash, table),
            None => Arc::new(table),
        }
    }

    pub(super) fn get(
        &self,
        id: usize,
        layer: &dyn Layer,
        max_bytes: u64,
    ) -> Result<CachedTable, ScreenReason> {
        self.get_base(id, layer, max_bytes, false)
    }

    pub(crate) fn get_base(
        &self,
        id: usize,
        layer: &dyn Layer,
        max_bytes: u64,
        keep_state_map: bool,
    ) -> Result<CachedTable, ScreenReason> {
        let cell = {
            let mut guard = self
                .by_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if id >= guard.len() {
                guard.resize_with(id + 1, || None);
            }
            Arc::clone(guard[id].get_or_insert_with(|| Arc::new(TableEntry::new())))
        };
        let res = cell.table.get_or_init(|| {
            CachedTable::read_with_options(
                layer,
                self.budget,
                self.shared.as_deref(),
                keep_state_map,
            )
        });
        match res {
            Ok(ct) if ct.table.bytes() > max_bytes => Err(ScreenReason::ByteCap),
            Ok(ct) if keep_state_map && ct.state_map.is_none() => {
                // Upgrade and cache `state_map` once so later tag-only queries avoid re-reading `layer`.
                let map_res = cell.state_map.get_or_init(|| {
                    Table::read_with_map(layer, self.budget, true).map(|(_, map)| {
                        Arc::new(map.expect("keep_map=true always returns a state map"))
                    })
                });
                match map_res {
                    Ok(map) => Ok(CachedTable {
                        state_map: Some(Arc::clone(map)),
                        ..ct.clone()
                    }),
                    Err(ScreenReason::ByteCap) if max_bytes > self.budget => {
                        Table::read_with_map(layer, max_bytes, true).map(|(_, map)| CachedTable {
                            state_map: Some(Arc::new(
                                map.expect("keep_map=true always returns a state map"),
                            )),
                            ..ct.clone()
                        })
                    }
                    Err(r) => Err(*r),
                }
            }
            Ok(ct) => Ok(ct.clone()),
            Err(ScreenReason::ByteCap) if max_bytes > self.budget => {
                CachedTable::read_with_options(
                    layer,
                    max_bytes,
                    self.shared.as_deref(),
                    keep_state_map,
                )
            }
            Err(r) => Err(*r),
        }
    }

    #[cfg(test)]
    pub(crate) fn cached_count(&self) -> usize {
        self.by_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|slot| slot.as_ref().is_some_and(|c| c.table.get().is_some()))
            .count()
    }
}

fn admit_all(
    plain: &[&dyn Layer],
    carriers: &[CarrierLayers<'_>],
    extra_marked: Option<&dyn Layer>,
    universe: usize,
) -> Option<ScreenReason> {
    if let Some(reason) = Screen::admit(plain, universe) {
        return Some(reason);
    }
    let extra_layers = carriers
        .iter()
        .flat_map(|c| std::iter::once(c.marked).chain(c.sites))
        .chain(extra_marked);
    for l in extra_layers {
        if l.universe() as usize != universe {
            return Some(ScreenReason::AlphabetMismatch);
        }
        if !l.is_eager() {
            return Some(ScreenReason::LazyLayer);
        }
        if l.has_edits() {
            return Some(ScreenReason::EditLayer);
        }
    }
    None
}

impl Screen {
    /// Returns a content-indexed view of this screen's `Arc<Table>` allocations for query table sharing.
    pub fn shared_tables(&self) -> SharedTables {
        SharedTables::from_tables(&self.tables)
    }

    /// Builds a plain or carrier screen reading plain tables from `cache`, skipping `block_plan` and `identity_above` (unused by `trace` and `query`).
    pub(crate) fn from_cached(
        plain_ids: &[usize],
        plain: &[&dyn Layer],
        carriers: &[CarrierLayers<'_>],
        tops: Vec<usize>,
        cache: &TableCache,
        caps: ScreenCaps,
    ) -> Screen {
        Self::from_cached_with_extra(
            plain_ids,
            plain,
            carriers,
            &[],
            None,
            None,
            tops,
            cache,
            caps,
        )
    }

    /// Like [`Self::from_cached`], also attaching split tag-only carriers and optional supplied-root overlay tables (#1582).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_cached_with_extra(
        plain_ids: &[usize],
        plain: &[&dyn Layer],
        carriers: &[CarrierLayers<'_>],
        split_carriers: &[SplitCarrier],
        extra_top: Option<Result<&CachedTable, ScreenReason>>,
        extra_marked: Option<&dyn Layer>,
        tops: Vec<usize>,
        cache: &TableCache,
        caps: ScreenCaps,
    ) -> Screen {
        let universe = plain.first().map_or(0, |x| x.universe() as usize);
        let mut refusal = admit_all(plain, carriers, extra_marked, universe);
        if refusal.is_none() {
            if let Some(res) = extra_top {
                match res {
                    Ok(ct) if ct.universe != universe => {
                        refusal = Some(ScreenReason::AlphabetMismatch);
                    }
                    Err(r) => refusal = Some(r),
                    Ok(_) => {}
                }
            }
        }
        let mut me = Screen {
            tables: Arc::new(Vec::new()),
            ids: Arc::new(Vec::new()),
            plan: Arc::new(Vec::new()),
            scratch: Scratch::default(),
            marks: Arc::new(Vec::new()),
            source: Arc::new(tops),
            universe,
            refusal,
            caps,
            ceiling: caps.max_bytes,
            stats: ScreenStats::default(),
            ok_above: Arc::new(Vec::new()),
            coreach: Arc::new(None),
            surface: Arc::new(None),
            top_mode: TopMode::Base,
            overlay_surface: None,
            guess_top: None,
            extra_top: None,
            extra_mark: None,
            found: false,
            cur_ok: false,
            witness_steps: 0,
            witness_min: WITNESS_MIN_STATES,
            witness_max: WITNESS_MAX_STEPS,
            #[cfg(test)]
            witness_hits: 0,
            #[cfg(test)]
            mutation: None,
        };
        if me.refusal.is_some() {
            return me;
        }
        let mut tables: Vec<Arc<Table>> = Vec::new();
        let mut ids: Vec<usize> = Vec::with_capacity(plain.len() + carriers.len() * 2);
        let mut table_bytes = 0u64;
        let mut by_key: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        let mut by_plain_id: FxHashMap<usize, usize> = FxHashMap::default();
        for (&gid, &l) in plain_ids.iter().zip(plain) {
            if let Some(&id) = by_plain_id.get(&gid) {
                ids.push(id);
                continue;
            }
            let ct = match cache.get(gid, l, caps.max_bytes) {
                Ok(ct) => ct,
                Err(r) => {
                    me.refusal = Some(r);
                    return me;
                }
            };
            let slot = by_key.entry(ct.hash).or_default();
            let id = match slot.iter().copied().find(|&i| *tables[i] == *ct.table) {
                Some(i) => i,
                None => {
                    table_bytes += ct.table.bytes();
                    let i = tables.len();
                    tables.push(ct.table);
                    slot.push(i);
                    i
                }
            };
            by_plain_id.insert(gid, id);
            ids.push(id);
            if table_bytes > caps.max_bytes {
                me.refusal = Some(ScreenReason::ByteCap);
                return me;
            }
        }
        let mut marks = Vec::new();
        let mut by_layer: FxHashMap<*const (), usize> = FxHashMap::default();
        let mut read_extra = |l: &dyn Layer| -> Result<usize, ScreenReason> {
            let ptr = l as *const dyn Layer as *const ();
            if let Some(&id) = by_layer.get(&ptr) {
                return Ok(id);
            }
            let t = Table::read(l, caps.max_bytes)?;
            let mut h = FxHasher::default();
            t.hash(&mut h);
            let hash = h.finish();
            let slot = by_key.entry(hash).or_default();
            let id = match slot.iter().copied().find(|&i| *tables[i] == t) {
                Some(i) => i,
                None => {
                    table_bytes += t.bytes();
                    let i = tables.len();
                    tables.push(cache.intern(hash, t));
                    slot.push(i);
                    i
                }
            };
            by_layer.insert(ptr, id);
            if table_bytes > caps.max_bytes {
                return Err(ScreenReason::ByteCap);
            }
            Ok(id)
        };
        if !carriers.is_empty() || !split_carriers.is_empty() {
            marks.resize(plain.len(), None);
            for c in carriers {
                let marked = match read_extra(c.marked) {
                    Ok(id) => id,
                    Err(r) => {
                        me.refusal = Some(r);
                        return me;
                    }
                };
                let sites = match c.sites.map(&mut read_extra).transpose() {
                    Ok(s) => s,
                    Err(r) => {
                        me.refusal = Some(r);
                        return me;
                    }
                };
                marks[c.layer] = Some(Mark {
                    marked,
                    copy0: None,
                    sites,
                });
            }
        }
        let extra_mark_id = match extra_marked.map(&mut read_extra).transpose() {
            Ok(id) => id,
            Err(r) => {
                me.refusal = Some(r);
                return me;
            }
        };
        drop(read_extra);
        let mut seen_copy0: FxHashSet<usize> = FxHashSet::default();
        for sc in split_carriers {
            let copy1_id = match by_plain_id.get(&sc.copy1_gid) {
                Some(&id) => id,
                None => {
                    let slot = by_key.entry(sc.copy1.hash).or_default();
                    match slot
                        .iter()
                        .copied()
                        .find(|&i| *tables[i] == *sc.copy1.table)
                    {
                        Some(i) => i,
                        None => {
                            table_bytes += sc.copy1.table.bytes();
                            let i = tables.len();
                            tables.push(Arc::clone(&sc.copy1.table));
                            slot.push(i);
                            i
                        }
                    }
                }
            };
            if seen_copy0.insert(Arc::as_ptr(&sc.copy0) as usize) {
                table_bytes += sc.copy0.bytes();
            }
            if table_bytes > caps.max_bytes {
                me.refusal = Some(ScreenReason::ByteCap);
                return me;
            }
            marks[sc.layer] = Some(Mark {
                marked: copy1_id,
                copy0: Some(Arc::clone(&sc.copy0)),
                sites: None,
            });
        }
        let mut extra_top_id = None;
        if let Some(Ok(ct)) = extra_top {
            let slot = by_key.entry(ct.hash).or_default();
            let id = match slot.iter().copied().find(|&i| *tables[i] == *ct.table) {
                Some(i) => i,
                None => {
                    table_bytes += ct.table.bytes();
                    let i = tables.len();
                    tables.push(Arc::clone(&ct.table));
                    slot.push(i);
                    i
                }
            };
            if table_bytes > caps.max_bytes {
                me.refusal = Some(ScreenReason::ByteCap);
                return me;
            }
            extra_top_id = Some(id);
        }
        me.tables = Arc::new(tables);
        me.ids = Arc::new(ids);
        me.marks = Arc::new(marks);
        me.extra_top = extra_top_id;
        me.extra_mark = extra_mark_id;
        me.stats.table_bytes = table_bytes;
        me
    }

    /// Another screen over the same tables with its own counters, for a second thread; the tables are shared, not copied.
    pub fn fork(&self) -> Screen {
        Screen {
            tables: Arc::clone(&self.tables),
            ids: Arc::clone(&self.ids),
            plan: Arc::clone(&self.plan),
            scratch: Scratch::default(),
            marks: Arc::clone(&self.marks),
            source: Arc::clone(&self.source),
            universe: self.universe,
            refusal: self.refusal,
            caps: self.caps,
            ceiling: self.ceiling,
            stats: ScreenStats {
                table_bytes: self.stats.table_bytes,
                ..ScreenStats::default()
            },
            ok_above: Arc::clone(&self.ok_above),
            coreach: Arc::clone(&self.coreach),
            surface: Arc::clone(&self.surface),
            top_mode: self.top_mode.clone(),
            overlay_surface: self.overlay_surface.clone(),
            guess_top: self.guess_top.clone(),
            extra_top: self.extra_top,
            extra_mark: self.extra_mark,
            found: false,
            cur_ok: false,
            witness_steps: 0,
            witness_min: self.witness_min,
            witness_max: self.witness_max,
            #[cfg(test)]
            witness_hits: 0,
            #[cfg(test)]
            mutation: self.mutation,
        }
    }

    /// Adds `other`'s per-word counters to this screen's, as if it had screened those words too.
    pub fn absorb(&mut self, other: &ScreenStats) {
        self.stats.preimages += other.preimages;
        self.stats.cycle_skips += other.cycle_skips;
        self.stats.peak_states = self.stats.peak_states.max(other.peak_states);
        self.stats.steps += other.steps;
        self.stats.yes += other.yes;
        self.stats.no += other.no;
        self.stats.undecided += other.undecided;
    }

    /// Why every word is `Undecided`, if the layers are not supported.
    pub fn refusal(&self) -> Option<ScreenReason> {
        self.refusal
    }

    pub fn stats(&self) -> ScreenStats {
        self.stats
    }

    /// Returns deterministic size metrics for this compiled screen's reduced tables.
    pub fn compiled_cost(&self) -> CompiledScreenCost {
        CompiledScreenCost {
            layers: self.ids.len(),
            table_bytes: self.stats.table_bytes,
            max_table_states: self
                .tables
                .iter()
                .map(|t| t.finals.len())
                .max()
                .unwrap_or(0),
            surface_nfa_bytes: self.surface_nfa_bytes(),
        }
    }

    /// Adds bytes of `Arc<Table>` allocations not yet in `seen` (keyed by `Arc::as_ptr` address).
    pub(crate) fn add_distinct_table_bytes(&self, seen: &mut FxHashSet<usize>) -> u64 {
        let mut total = 0u64;
        for table in self.tables.iter() {
            if seen.insert(Arc::as_ptr(table) as usize) {
                total += table.bytes();
            }
        }
        for mark in self.marks.iter().flatten() {
            if let Some(copy0) = &mark.copy0 {
                if seen.insert(Arc::as_ptr(copy0) as usize) {
                    total += copy0.bytes();
                }
            }
        }
        total
    }

    /// The bytes a run may hold, after `begin_run` lowered them to the request's bound.
    pub fn byte_budget(&self) -> u64 {
        self.caps.max_bytes
    }

    /// Starts a run: zeroes every counter but `table_bytes` so the next words are counted alone, and holds each word's automata to `max_bytes` (never above the construction cap).
    pub fn begin_run(&mut self, max_bytes: Option<u64>) {
        self.caps.max_bytes = max_bytes.map_or(self.ceiling, |bytes| bytes.min(self.ceiling));
        self.scratch.trim_excess(self.caps.max_bytes);
        self.stats = ScreenStats {
            table_bytes: self.stats.table_bytes,
            ..ScreenStats::default()
        };
    }
}

pub(crate) fn trim_vec<T>(v: &mut Vec<T>, max_elems: usize) {
    v.clear();
    if v.capacity() > max_elems {
        v.shrink_to(max_elems);
    }
}
