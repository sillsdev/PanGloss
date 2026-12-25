//! Shared plain-layer `Table` cache and screen constructors for query screens and traces (#739).

use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use rustc_hash::{FxHashMap, FxHasher};

use super::chain::{CarrierLayers, Mark};
use super::table::Table;
use super::{
    Scratch, Screen, ScreenCaps, ScreenReason, ScreenStats, TopMode, WITNESS_MAX_STEPS,
    WITNESS_MIN_STATES,
};
use crate::layer::Layer;

#[derive(Clone)]
pub(super) struct CachedTable {
    pub(super) table: Arc<Table>,
    pub(super) hash: u64,
}

type TableSlot = Arc<OnceLock<Result<CachedTable, ScreenReason>>>;

/// Thread-safe cache of `Table::read` results and their hashes, keyed by layer pool id.
pub(crate) struct TableCache {
    budget: u64,
    by_id: Mutex<Vec<Option<TableSlot>>>,
}

impl TableCache {
    pub(crate) fn new(budget: u64) -> Self {
        TableCache {
            budget,
            by_id: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn get(
        &self,
        id: usize,
        layer: &dyn Layer,
        max_bytes: u64,
    ) -> Result<CachedTable, ScreenReason> {
        let cell = {
            let mut guard = self
                .by_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if id >= guard.len() {
                guard.resize_with(id + 1, || None);
            }
            Arc::clone(guard[id].get_or_insert_with(|| Arc::new(OnceLock::new())))
        };
        let res = cell.get_or_init(|| {
            let t = Table::read(layer, self.budget)?;
            let mut h = FxHasher::default();
            t.hash(&mut h);
            Ok(CachedTable {
                table: Arc::new(t),
                hash: h.finish(),
            })
        });
        match res {
            Ok(ct) if ct.table.bytes() > max_bytes => Err(ScreenReason::ByteCap),
            Ok(ct) => Ok(ct.clone()),
            Err(ScreenReason::ByteCap) if max_bytes > self.budget => {
                let t = Table::read(layer, max_bytes)?;
                let mut h = FxHasher::default();
                t.hash(&mut h);
                Ok(CachedTable {
                    table: Arc::new(t),
                    hash: h.finish(),
                })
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
            .filter(|slot| slot.as_ref().is_some_and(|c| c.get().is_some()))
            .count()
    }
}

fn admit_all(
    plain: &[&dyn Layer],
    carriers: &[CarrierLayers<'_>],
    universe: usize,
) -> Option<ScreenReason> {
    if let Some(reason) = Screen::admit(plain, universe) {
        return Some(reason);
    }
    for c in carriers {
        for l in std::iter::once(c.marked).chain(c.sites) {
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
    }
    None
}

impl Screen {
    /// Builds a plain or carrier screen reading plain tables from `cache`, skipping `block_plan` and `identity_above` (unused by `trace` and `query`).
    pub(crate) fn from_cached(
        plain_ids: &[usize],
        plain: &[&dyn Layer],
        carriers: &[CarrierLayers<'_>],
        tops: Vec<usize>,
        cache: &TableCache,
        caps: ScreenCaps,
    ) -> Screen {
        let universe = plain.first().map_or(0, |x| x.universe() as usize);
        let mut me = Screen {
            tables: Arc::new(Vec::new()),
            ids: Arc::new(Vec::new()),
            plan: Arc::new(Vec::new()),
            scratch: Scratch::default(),
            marks: Arc::new(Vec::new()),
            source: Arc::new(tops),
            universe,
            refusal: admit_all(plain, carriers, universe),
            caps,
            ceiling: caps.max_bytes,
            stats: ScreenStats::default(),
            ok_above: Arc::new(Vec::new()),
            coreach: Arc::new(None),
            top_mode: TopMode::Base,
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
        if !carriers.is_empty() {
            marks.resize(plain.len(), None);
            let mut by_layer: FxHashMap<*const (), usize> = FxHashMap::default();
            for c in carriers {
                let mut read_extra = |l: &dyn Layer| -> Result<usize, ScreenReason> {
                    let ptr = l as *const dyn Layer as *const ();
                    if let Some(&id) = by_layer.get(&ptr) {
                        return Ok(id);
                    }
                    let t = Table::read(l, caps.max_bytes)?;
                    let mut h = FxHasher::default();
                    t.hash(&mut h);
                    let slot = by_key.entry(h.finish()).or_default();
                    let id = match slot.iter().copied().find(|&i| *tables[i] == t) {
                        Some(i) => i,
                        None => {
                            table_bytes += t.bytes();
                            let i = tables.len();
                            tables.push(Arc::new(t));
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
                marks[c.layer] = Some(Mark { marked, sites });
            }
        }
        me.tables = Arc::new(tables);
        me.ids = Arc::new(ids);
        me.marks = Arc::new(marks);
        me.stats.table_bytes = table_bytes;
        me
    }
}
