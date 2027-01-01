//! Shared reduced base layers and thread-safe composed-run cache for queries (#739).

use std::sync::{Arc, Mutex};

use rustc_hash::FxHashMap;

use super::compose::{compose_tables, in_repeated_block};
use super::{
    position_of, source_layers_of, LayerPool, NfaLayer, ReduceCaps, ReducedLayer, TableLayer,
};
use crate::layer::Layer;
use crate::{Interrupt, InterruptReason};

/// Pre-reduced base layers and a shared cache of composed runs over one source layer stack.
pub(crate) struct PlainLayerCache<'l> {
    caps: ReduceCaps,
    base_len: usize,
    base_reduced: Vec<Arc<ReducedLayer<'l>>>,
    base_eligible: Vec<bool>,
    base_weight: Vec<usize>,
    order: Vec<usize>,
    repeated: Vec<bool>,
    composed: Mutex<ComposedCache<'l>>,
}

struct ComposedCache<'l> {
    reduced: Vec<Arc<ReducedLayer<'l>>>,
    weight: Vec<usize>,
    joined: FxHashMap<(usize, usize), Option<usize>>,
}

/// One pinned view over a [`PlainLayerCache`]: global pool ids, layer handles, and composed source ranges.
pub(crate) struct PinnedLayers<'l> {
    pub(crate) ids: Vec<usize>,
    pub(crate) layers: Vec<Arc<ReducedLayer<'l>>>,
    composed: Vec<(usize, usize)>,
}

impl<'l> PinnedLayers<'l> {
    pub(crate) fn position(&self, source: usize) -> usize {
        position_of(&self.composed, source)
    }

    pub(crate) fn source_layers(&self) -> Vec<usize> {
        source_layers_of(&self.composed, self.layers.len())
    }

    pub(crate) fn refs(&self) -> Vec<&dyn Layer> {
        self.layers.iter().map(|l| &**l as &dyn Layer).collect()
    }
}

impl<'l> PlainLayerCache<'l> {
    /// Reduces each distinct source layer in `layers` once, checking `interrupt` between reductions.
    pub(crate) fn build(
        layers: &'l [NfaLayer],
        caps: ReduceCaps,
        interrupt: &Interrupt,
    ) -> Result<Self, InterruptReason> {
        let mut pool = LayerPool::with_mutation(caps, None);
        let mut order = Vec::with_capacity(layers.len());
        for layer in layers {
            if let Some(reason) = interrupt.why() {
                return Err(reason);
            }
            order.push(pool.intern(layer));
        }
        let repeated = if caps.max_compose_states == 0 {
            vec![false; order.len()]
        } else {
            let tables: Vec<Option<&TableLayer>> = order
                .iter()
                .map(|&id| match &*pool.reduced[id] {
                    ReducedLayer::Minimal(t) => Some(t),
                    _ => None,
                })
                .collect();
            in_repeated_block(&tables)
        };
        let base_len = pool.reduced.len();
        Ok(PlainLayerCache {
            caps,
            base_len,
            base_reduced: pool.reduced,
            base_eligible: pool.eligible,
            base_weight: pool.weight,
            order,
            repeated,
            composed: Mutex::new(ComposedCache {
                reduced: Vec::new(),
                weight: Vec::new(),
                joined: FxHashMap::default(),
            }),
        })
    }

    /// Composes maximal unpinned runs, reusing cached composed layers across queries.
    pub(crate) fn compose_pinned(
        &self,
        pinned: &[bool],
        interrupt: &Interrupt,
    ) -> Result<PinnedLayers<'l>, InterruptReason> {
        let n = self.order.len();
        if self.caps.max_compose_states == 0 {
            let layers = self
                .order
                .iter()
                .map(|&id| Arc::clone(&self.base_reduced[id]))
                .collect();
            return Ok(PinnedLayers {
                ids: self.order.clone(),
                layers,
                composed: Vec::new(),
            });
        }
        let eligible: Vec<bool> = (0..n)
            .map(|i| {
                i > 0
                    && self.base_eligible[self.order[i]]
                    && !self.repeated[i]
                    && !pinned.get(i).copied().unwrap_or(false)
            })
            .collect();
        let mut ids = Vec::with_capacity(n);
        let mut composed = Vec::new();
        let mut i = 0;
        while i < n {
            let mut acc = self.order[i];
            let mut end = i;
            if eligible[i] && end + 1 < n && eligible[end + 1] {
                // Drain consecutive cached joins under one mutex acquisition before falling back to compose.
                let mut miss = None;
                {
                    let guard = self
                        .composed
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    while end + 1 < n && eligible[end + 1] {
                        let next = self.order[end + 1];
                        match guard.joined.get(&(acc, next)) {
                            Some(&Some(id)) => {
                                acc = id;
                                end += 1;
                            }
                            Some(&None) => break,
                            None => {
                                miss = Some(next);
                                break;
                            }
                        }
                    }
                }
                while let Some(next) = miss.take() {
                    if let Some(reason) = interrupt.why() {
                        return Err(reason);
                    }
                    match self.join(acc, next) {
                        Some(id) => {
                            acc = id;
                            end += 1;
                            if end + 1 < n && eligible[end + 1] {
                                miss = Some(self.order[end + 1]);
                            }
                        }
                        None => break,
                    }
                }
            }
            if end > i {
                composed.push((i, end));
            }
            ids.push(acc);
            i = end + 1;
        }
        let layers = self.get_all(&ids);
        Ok(PinnedLayers {
            ids,
            layers,
            composed,
        })
    }

    pub(crate) fn layer_id(&self, source: usize) -> usize {
        self.order[source]
    }

    pub(crate) fn base_layer(&self, id: usize) -> &ReducedLayer<'l> {
        &self.base_reduced[id]
    }

    fn entry_locked(&self, guard: &ComposedCache<'l>, id: usize) -> (Arc<ReducedLayer<'l>>, usize) {
        if id < self.base_len {
            (Arc::clone(&self.base_reduced[id]), self.base_weight[id])
        } else {
            let idx = id - self.base_len;
            (Arc::clone(&guard.reduced[idx]), guard.weight[idx])
        }
    }

    fn get_all(&self, ids: &[usize]) -> Vec<Arc<ReducedLayer<'l>>> {
        let needs_lock = ids.iter().any(|&id| id >= self.base_len);
        if !needs_lock {
            return ids
                .iter()
                .map(|&id| Arc::clone(&self.base_reduced[id]))
                .collect();
        }
        let guard = self
            .composed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ids.iter()
            .map(|&id| self.entry_locked(&guard, id).0)
            .collect()
    }

    fn join(&self, a: usize, b: usize) -> Option<usize> {
        let ((arc_a, wa), (arc_b, wb)) = {
            let guard = self
                .composed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(&done) = guard.joined.get(&(a, b)) {
                return done;
            }
            (self.entry_locked(&guard, a), self.entry_locked(&guard, b))
        };
        let made = match (&*arc_a, &*arc_b) {
            (ReducedLayer::Minimal(first), ReducedLayer::Minimal(next)) => {
                compose_tables(first, next, wa + wb, self.caps, None)
            }
            _ => None,
        };
        let mut guard = self
            .composed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(&done) = guard.joined.get(&(a, b)) {
            return done;
        }
        let id = made.map(|table| {
            let id = self.base_len + guard.reduced.len();
            guard.reduced.push(Arc::new(ReducedLayer::Minimal(table)));
            guard.weight.push(wa + wb);
            id
        });
        guard.joined.insert((a, b), id);
        id
    }
}
