//! The lazy product (plan section 3, S.3, S.4, S.5): best-first expansion over interned
//! `(i, u, q_1 .. q_L)` states, a pre-pass over the eager bottom suffix, and the backward trim.
//!
//! Decisions that are easy to break and are pinned by the tests:
//! - **No epsilon-filter.** Every interleaving is explored; states are interned on the key and
//!   product arcs are stored per `(src, dst, weight, edits)` with the UNION of their tag sets.
//! - **The top layer's input tape is free**: its token and class arcs are moves too (the main pass
//!   takes `arcs_free` at layer 0, as the pre-pass does at its cut), so a top layer with input
//!   arcs never silently loses a word.
//! - **Every layer's epsilon-input arcs are moves at every state**, not only when a lower layer
//!   asks for a token (mutation C63).
//! - **The pre-pass has its own budgets and never makes a word `Incomplete`**: an overrun frees it,
//!   shortens the suffix, and finally means `h = 0` (C51, C65).
//! - **Budgets end the word.** An overrun returns `Incomplete` naming the dimension; nothing
//!   truncates the worklist and carries on (C20, C36). Bytes are charged before allocation.
//! - **Creation test** (S.5): a move to a state with `u` edits used and path weight `g` is taken
//!   iff `u <= E`, `h_{E-u} < inf` and `g + h <= theta`. `h` is exact on the suffix product, so
//!   best-first order on `f = g + h` pops with non-decreasing `f`.
//! - **Per-word scratch** lives in [`ProductScratch`] and is reset at the start of every run (C77).
//! - **Each `(layer, token)` is walked once per expansion** (#765). Below a layer a chain depends
//!   only on that layer, the token it reads, the tuple and the word position, so its ways down are
//!   kept for the expansion, two ways with the same states, weight, edits and word read merged into
//!   one carrying the union of their tags (product arcs union their tags anyway, C39). Re-walking
//!   them for every chain above cost the product of the layers' fan-outs. One step is charged per
//!   way combined, and the ways kept are checked against the bytes the meter has left.
//!
//! Edit counts: a path's edits `u` are part of the state key. The pre-pass table is keyed by the
//! suffix tuple and `u`, which equals the edits used so far only if every layer that carries an
//! edit is inside the suffix; the effective cut is therefore pulled up to the first such layer.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::hash::Hasher;

use rustc_hash::{FxHashMap, FxHasher};

use super::budget::{
    state_bytes, tagset_bytes, CascadeStop, PrepassBudget, WordBudget, WordMeter, ID_LIMIT,
    QUEUE_ENTRY_BYTES,
};
use super::layer::{Layer, LayerScratch, StateId, Tag, Token};
use super::trim::{
    distance_to_accept, trim, trim_bytes, GraphArc, RawGraph, TrimmedGraph, KEY_PREFIX,
};

const INF: u32 = u32::MAX;

/// Which suffixes to try for the pre-pass, first to last.
/// A cut is the index of the first suffix layer. Each attempt gets fresh `states` and `bytes`
/// limits (each failed attempt drops its table before the next starts), while `steps` halves
/// after each overrun so total pre-pass steps stay strictly below `2 * budget.steps` regardless
/// of ladder length. After the last overrun (or once `steps` halves to zero) there is no pre-pass.
#[derive(Clone, Debug)]
pub struct PrepassPlan {
    pub cuts: Vec<usize>,
    pub budget: PrepassBudget,
}

impl PrepassPlan {
    pub fn none() -> Self {
        PrepassPlan {
            cuts: Vec::new(),
            budget: PrepassBudget::default(),
        }
    }

    /// The exact pre-pass over the suffix from layer 1 (the layers below the lexicon), under the
    /// default budget. It prunes only states with no accepting path; an overrun means no heuristic.
    pub fn exact() -> Self {
        PrepassPlan {
            cuts: vec![1],
            budget: PrepassBudget::default(),
        }
    }

    /// Suffix fallback ladder for a `layer_count`-layer cascade: tries every cut from layer 1
    /// (below the lexicon) through `layer_count - 1` until one fits, or falls back to none.
    pub fn ladder(layer_count: usize) -> Self {
        PrepassPlan {
            cuts: (1..layer_count).collect(),
            budget: PrepassBudget::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Request<'w> {
    pub word: &'w [Token],
    pub max_edits: u8,
    /// Weight ceiling in thousandths.
    pub theta: Option<u32>,
    pub budget: WordBudget,
    pub prepass: PrepassPlan,
}

impl<'w> Request<'w> {
    pub fn new(word: &'w [Token], max_edits: u8) -> Self {
        Request {
            word,
            max_edits,
            theta: None,
            budget: WordBudget::for_edits(max_edits),
            prepass: PrepassPlan::exact(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrepassUsed {
    /// A pre-pass over the suffix starting at this layer index (the effective cut).
    Suffix(usize),
    None,
}

/// A requested pre-pass cut that was changed or skipped, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrepassNote {
    /// The cut was moved up to the first edit-carrying layer (the table's `u` must equal the word's).
    PulledUpToFirstEdit { requested: usize, cut: usize },
    /// The suffix from `cut` would hold a lazy layer: no pre-pass for this request.
    LazyLayerInSuffix { requested: usize, cut: usize },
    /// The cut leaves no suffix layer.
    EmptySuffix { requested: usize },
    /// Two requested cuts became the same suffix; the second is not a new rung.
    DuplicateCut { requested: usize, cut: usize },
}

#[derive(Clone, Debug)]
pub struct Report {
    pub states: u64,
    pub arcs: u64,
    pub steps: u64,
    pub bytes: u64,
    pub peak_queue: usize,
    pub prepass: PrepassUsed,
    pub prepass_attempts_overrun: u32,
    /// Why requested cuts did not become attempts (the ladder collapsing is visible here).
    pub prepass_notes: Vec<PrepassNote>,
    pub prepass_states: u64,
    pub prepass_steps: u64,
    pub prepass_bytes: u64,
    /// True when `f` never decreased from one expansion to the next (consistency of `h`).
    pub f_monotone: bool,
    /// The least weight of an accepting path, over all accepting states created.
    pub best_weight: Option<u64>,
}

#[derive(Debug)]
pub enum Outcome {
    Complete { graph: TrimmedGraph, report: Report },
    Incomplete { stop: CascadeStop, report: Report },
}

impl Outcome {
    pub fn report(&self) -> &Report {
        match self {
            Outcome::Complete { report, .. } | Outcome::Incomplete { report, .. } => report,
        }
    }
}

/// Open-addressing index over the flat key arena; slot 0 is empty, else `id + 1`.
#[derive(Default)]
struct KeyIndex {
    slots: Vec<u32>,
    len: usize,
}

fn hash_key(key: &[u32]) -> u64 {
    let mut h = FxHasher::default();
    for &w in key {
        h.write_u32(w);
    }
    h.finish()
}

impl KeyIndex {
    fn find(&self, arena: &[u32], width: usize, key: &[u32], hash: u64) -> Option<u32> {
        if self.slots.is_empty() {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut at = hash as usize & mask;
        loop {
            match self.slots[at] {
                0 => return None,
                s => {
                    let id = (s - 1) as usize;
                    if &arena[id * width..(id + 1) * width] == key {
                        return Some(id as u32);
                    }
                }
            }
            at = (at + 1) & mask;
        }
    }

    /// Append `key` (known absent) to the arena and index it; returns its id.
    fn insert(&mut self, arena: &mut Vec<u32>, width: usize, key: &[u32], hash: u64) -> u32 {
        if (self.len + 1) * 2 > self.slots.len() {
            self.grow(arena, width);
        }
        let id = (arena.len() / width) as u32;
        arena.extend_from_slice(key);
        self.place(id, hash);
        self.len += 1;
        id
    }

    fn place(&mut self, id: u32, hash: u64) {
        let mask = self.slots.len() - 1;
        let mut at = hash as usize & mask;
        while self.slots[at] != 0 {
            at = (at + 1) & mask;
        }
        self.slots[at] = id + 1;
    }

    fn grow(&mut self, arena: &[u32], width: usize) {
        let cap = (self.slots.len() * 2).max(64);
        self.slots = vec![0; cap];
        for id in 0..self.len {
            let h = hash_key(&arena[id * width..(id + 1) * width]);
            self.place(id as u32, h);
        }
    }

    fn len(&self) -> usize {
        self.len
    }
}

#[derive(Default)]
struct Tables {
    keys: Vec<u32>,
    index: KeyIndex,
    g: Vec<u64>,
    closed: Vec<bool>,
    accepting: Vec<bool>,
    arcs: Vec<GraphArc>,
    arc_index: FxHashMap<(u32, u32, u32, u8), u32>,
    tag_sets: Vec<Box<[Tag]>>,
    tag_index: FxHashMap<Box<[Tag]>, u32>,
}

/// Everything a word changes. The layers stay shared and immutable; this is reset per word.
pub struct ProductScratch {
    layer: Vec<LayerScratch>,
    tables: Tables,
}

impl ProductScratch {
    pub fn new(layer_count: usize) -> Self {
        ProductScratch {
            layer: (0..layer_count).map(|_| LayerScratch::default()).collect(),
            tables: Tables::default(),
        }
    }

    pub fn reset(&mut self) {
        for l in &mut self.layer {
            l.reset();
        }
        self.tables = Tables::default();
    }
}

/// A move: the layers whose state changed, the position, and the summed weight, edits and tags.
struct Acc {
    changed: Vec<(usize, StateId)>,
    weight: u64,
    edits: u32,
    tags: Vec<Tag>,
    i: usize,
}

/// The pass's meter, shared with its `emit`.
type Meter<'c, 'm> = &'c RefCell<&'m mut WordMeter>;
type Emit<'c> = &'c mut dyn FnMut(&Acc) -> Result<(), CascadeStop>;

/// One way down from a layer reading a token: new states, summed weight and edits, tag union, word read.
struct Down {
    changed: Vec<(usize, StateId)>,
    weight: u64,
    edits: u32,
    tags: Vec<Tag>,
    reads: bool,
}

/// The hash of a [`Down`] without its tags (`head` then `tail` is its `changed`).
fn down_hash(
    head: (usize, StateId),
    tail: &[(usize, StateId)],
    w: u64,
    e: u32,
    reads: bool,
) -> u64 {
    let mut h = FxHasher::default();
    for &(l, s) in std::iter::once(&head).chain(tail) {
        h.write_usize(l);
        h.write_u32(s);
    }
    h.write_u64(w);
    h.write_u32(e);
    h.write_u8(reads as u8);
    h.finish()
}

/// Nominal bytes of one stored [`Down`] and its dedup entry.
fn down_bytes(changed: usize, tags: usize) -> u64 {
    64 + 16 * changed as u64 + 4 * tags as u64
}

/// The ways down of one expansion, keyed by `(layer, token)`; cleared before every expansion.
#[derive(Default)]
struct Downs {
    index: FxHashMap<(usize, Token), usize>,
    lists: Vec<Vec<Down>>,
}

struct Walk<'c, 'a, 'm> {
    layers: &'a [&'a dyn Layer],
    lscr: &'c mut [LayerScratch],
    q: &'c [u32],
    word: &'c [Token],
    /// The word position of the tuple being expanded.
    i: usize,
    meter: Meter<'c, 'm>,
    emit: Emit<'c>,
    downs: &'c mut Downs,
}

impl<'a> Walk<'_, 'a, '_> {
    /// Hand a layer's scratch the bytes still free before a call.
    fn begin(&mut self, l: usize) {
        let left = self.meter.borrow().bytes_left();
        self.lscr[l].begin(left);
    }

    fn charge_steps(&self, n: u64) -> Result<(), CascadeStop> {
        self.meter.borrow_mut().charge_steps(n)
    }

    /// Charge a layer call's steps and interned bytes; a refused intern ends the word on bytes.
    fn end(&mut self, l: usize, st: u64) -> Result<(), CascadeStop> {
        if self.lscr[l].refused() {
            return Err(CascadeStop::ProductBytes);
        }
        let bytes = self.lscr[l].take_charged();
        let mut m = self.meter.borrow_mut();
        m.charge_steps(st)?;
        m.charge_bytes(bytes)
    }

    /// The ways down from layer `l` reading `t`, walked on first use: an index into `downs.lists`.
    fn below(&mut self, l: usize, t: Token) -> Result<usize, CascadeStop> {
        if let Some(&k) = self.downs.index.get(&(l, t)) {
            return Ok(k);
        }
        let layer: &'a dyn Layer = self.layers[l];
        let mut arcs = Vec::new();
        self.begin(l);
        let st = layer.arcs_from(&mut self.lscr[l], self.q[l], Some(t), &mut |a| arcs.push(a));
        self.end(l, st)?;
        let mut list: Vec<Down> = Vec::new();
        // a way's hash to its first entry in `list`, then `chain` to the next with the same hash
        let mut heads: FxHashMap<u64, u32> = FxHashMap::default();
        let mut chain: Vec<u32> = Vec::new();
        let meter = self.meter;
        for a in &arcs {
            let w = a.weight as u64;
            let e = a.edits as u32;
            // the ways below first: walking them takes room
            let sub = match a.output {
                Some(u) if l + 1 < self.layers.len() => Some(self.below(l + 1, u)?),
                _ => None,
            };
            let head = (l, a.to);
            let mut add = |tail: &[(usize, StateId)],
                           weight: u64,
                           edits: u32,
                           more: &[Tag],
                           reads: bool|
             -> Result<(), CascadeStop> {
                let h = down_hash(head, tail, weight, edits, reads);
                let mut at = heads.get(&h).copied();
                while let Some(i) = at {
                    let d = &list[i as usize];
                    if d.weight == weight
                        && d.edits == edits
                        && d.reads == reads
                        && d.changed[0] == head
                        && d.changed[1..] == *tail
                    {
                        break;
                    }
                    at = Some(chain[i as usize]).filter(|&n| n != u32::MAX);
                }
                let at = match at {
                    Some(i) => i as usize,
                    None => {
                        meter
                            .borrow_mut()
                            .hold_bytes(down_bytes(tail.len() + 1, 0))?;
                        let mut changed = Vec::with_capacity(tail.len() + 1);
                        changed.push(head);
                        changed.extend_from_slice(tail);
                        let i = list.len() as u32;
                        chain.push(heads.insert(h, i).unwrap_or(u32::MAX));
                        list.push(Down {
                            changed,
                            weight,
                            edits,
                            tags: Vec::new(),
                            reads,
                        });
                        i as usize
                    }
                };
                let d = &mut list[at];
                let missing = a
                    .tags
                    .iter()
                    .chain(more)
                    .filter(|t| d.tags.binary_search(t).is_err())
                    .count();
                if missing > 0 {
                    meter.borrow_mut().hold_bytes(4 * missing as u64)?;
                    d.tags.extend(a.tags.iter().chain(more).copied());
                    d.tags.sort();
                    d.tags.dedup();
                }
                Ok(())
            };
            match a.output {
                None => {
                    self.charge_steps(1)?;
                    add(&[], w, e, &[], false)?;
                }
                Some(u) if l + 1 == self.layers.len() => {
                    if self.i < self.word.len() && self.word[self.i] == u {
                        self.charge_steps(1)?;
                        add(&[], w, e, &[], true)?;
                    }
                }
                Some(_) => {
                    let k = sub.expect("walked above for a token written to a lower layer");
                    self.charge_steps(self.downs.lists[k].len() as u64)?;
                    for d in &self.downs.lists[k] {
                        add(&d.changed, w + d.weight, e + d.edits, &d.tags, d.reads)?;
                    }
                }
            }
        }
        let k = self.downs.lists.len();
        self.downs.lists.push(list);
        self.downs.index.insert((l, t), k);
        Ok(k)
    }

    /// Every move from the tuple: a first arc at any layer `>= lo`, then each way down below it.
    fn all_moves(&mut self, lo: usize, free_top: bool) -> Result<(), CascadeStop> {
        self.downs.index.clear();
        self.downs.lists.clear();
        self.meter.borrow_mut().release();
        let i = self.i;
        let mut acc = Acc {
            changed: Vec::new(),
            weight: 0,
            edits: 0,
            tags: Vec::new(),
            i,
        };
        for l in lo..self.layers.len() {
            let layer: &'a dyn Layer = self.layers[l];
            let mut first = Vec::new();
            self.begin(l);
            let st = if l == lo && free_top {
                layer.arcs_free(&mut self.lscr[l], self.q[l], &mut |a| first.push(a))
            } else {
                layer.arcs_from(&mut self.lscr[l], self.q[l], None, &mut |a| first.push(a))
            };
            self.end(l, st)?;
            for a in first {
                let set = |acc: &mut Acc| {
                    acc.changed.clear();
                    acc.changed.push((l, a.to));
                    acc.weight = a.weight as u64;
                    acc.edits = a.edits as u32;
                    acc.tags.clear();
                    acc.tags.extend_from_slice(a.tags);
                    acc.i = i;
                };
                match a.output {
                    None => {
                        set(&mut acc);
                        (self.emit)(&acc)?;
                    }
                    Some(t) if l + 1 == self.layers.len() => {
                        if i < self.word.len() && self.word[i] == t {
                            set(&mut acc);
                            acc.i += 1;
                            (self.emit)(&acc)?;
                        }
                    }
                    Some(t) => {
                        let k = self.below(l + 1, t)?;
                        self.charge_steps(self.downs.lists[k].len() as u64)?;
                        for d in &self.downs.lists[k] {
                            set(&mut acc);
                            acc.changed.extend_from_slice(&d.changed);
                            acc.weight += d.weight;
                            acc.edits += d.edits;
                            acc.tags.extend_from_slice(&d.tags);
                            acc.i += d.reads as usize;
                            (self.emit)(&acc)?;
                        }
                    }
                }
            }
        }
        self.meter.borrow_mut().release();
        Ok(())
    }
}

struct PrepassTable {
    cut: usize,
    dist: FxHashMap<Box<[u32]>, u32>,
}

enum PrepassResult {
    Table(PrepassTable),
    Overrun,
}

#[derive(Default)]
struct PrepassStats {
    states: u64,
    steps: u64,
    bytes: u64,
}

pub struct Product<'a> {
    layers: &'a [&'a dyn Layer],
}

fn sorted_union(a: &[Tag], b: &[Tag]) -> Vec<Tag> {
    let mut m = a.to_vec();
    m.extend_from_slice(b);
    m.sort();
    m.dedup();
    m
}

impl Tables {
    /// Intern a tag set, charging the bytes before it is stored.
    fn intern_tags(&mut self, meter: &mut WordMeter, tags: &[Tag]) -> Result<u32, CascadeStop> {
        if let Some(&id) = self.tag_index.get(tags) {
            return Ok(id);
        }
        if self.tag_sets.len() as u64 >= ID_LIMIT {
            return Err(CascadeStop::ProductBytes);
        }
        meter.charge_bytes(tagset_bytes(tags.len()))?;
        let id = self.tag_sets.len() as u32;
        self.tag_sets.push(tags.into());
        self.tag_index.insert(tags.into(), id);
        Ok(id)
    }
}

/// Why a set of layers is not a product.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProductError {
    NoLayers,
    /// A layer's alphabet differs from layer 0's, so a token written above would silently match nothing.
    UniverseMismatch {
        layer: usize,
        expected: u32,
        found: u32,
    },
}

impl<'a> Product<'a> {
    pub fn new(layers: &'a [&'a dyn Layer]) -> Result<Self, ProductError> {
        let first = layers.first().ok_or(ProductError::NoLayers)?.universe();
        for (layer, l) in layers.iter().enumerate() {
            if l.universe() != first {
                return Err(ProductError::UniverseMismatch {
                    layer,
                    expected: first,
                    found: l.universe(),
                });
            }
        }
        Ok(Product { layers })
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// The suffix start used for a requested cut (pulled up over edit layers), or why there is none.
    fn effective_cut(&self, requested: usize) -> Result<usize, PrepassNote> {
        let l = self.layers.len();
        let first_edit = self.layers.iter().position(|x| x.has_edits()).unwrap_or(l);
        let cut = requested.min(first_edit);
        if cut >= l {
            return Err(PrepassNote::EmptySuffix { requested });
        }
        if self.layers[cut..].iter().any(|x| !x.is_eager()) {
            return Err(PrepassNote::LazyLayerInSuffix { requested, cut });
        }
        Ok(cut)
    }

    fn prepass(
        &self,
        cut: usize,
        req: &Request,
        budget: PrepassBudget,
    ) -> (PrepassResult, PrepassStats) {
        let mut stats = PrepassStats::default();
        let mut meter = WordMeter::for_prepass(budget);
        let r = self.prepass_inner(cut, req, &mut meter);
        stats.states = meter.states;
        stats.steps = meter.steps;
        stats.bytes = meter.peak_bytes();
        match r {
            Ok(t) => (PrepassResult::Table(t), stats),
            Err(_) => (PrepassResult::Overrun, stats),
        }
    }

    fn prepass_inner(
        &self,
        cut: usize,
        req: &Request,
        meter: &mut WordMeter,
    ) -> Result<PrepassTable, CascadeStop> {
        let l = self.layers.len();
        let n = req.word.len();
        let e_max = req.max_edits as u32;
        let width = KEY_PREFIX + (l - cut);
        let mut lscr: Vec<LayerScratch> = (0..l).map(|_| LayerScratch::default()).collect();
        let mut keys: Vec<u32> = Vec::new();
        let mut index = KeyIndex::default();
        let mut arcs: Vec<(u32, u32, u32)> = Vec::new();
        let mut start_key = vec![0u32; width];
        for k in cut..l {
            start_key[KEY_PREFIX + k - cut] = self.layers[k].start(&mut lscr[k]);
        }
        meter.charge_state(state_bytes(width))?;
        index.insert(&mut keys, width, &start_key, hash_key(&start_key));
        let mut next = 0usize;
        // buffers reused across expansions
        let mut cur: Vec<u32> = Vec::with_capacity(width);
        let mut q = vec![0u32; l];
        let mut pend_keys: Vec<u32> = Vec::new();
        let mut pend_w: Vec<u32> = Vec::new();
        let mut downs = Downs::default();
        while next < index.len() {
            cur.clear();
            cur.extend_from_slice(&keys[next * width..(next + 1) * width]);
            let cur_id = next as u32;
            next += 1;
            q[cut..].copy_from_slice(&cur[KEY_PREFIX..]);
            pend_keys.clear();
            pend_w.clear();
            let meter_cell = RefCell::new(&mut *meter);
            let mut emit = |acc: &Acc| -> Result<(), CascadeStop> {
                let u2 = cur[1] + acc.edits;
                if u2 > e_max {
                    return Ok(());
                }
                let at = pend_keys.len();
                pend_keys.extend_from_slice(&cur);
                let key = &mut pend_keys[at..];
                key[0] = acc.i as u32;
                key[1] = u2;
                for &(ly, s) in &acc.changed {
                    key[KEY_PREFIX + ly - cut] = s;
                }
                pend_w.push(acc.weight.min(INF as u64 - 1) as u32);
                Ok(())
            };
            let mut walk = Walk {
                layers: self.layers,
                lscr: &mut lscr,
                q: &q,
                word: req.word,
                i: cur[0] as usize,
                meter: &meter_cell,
                emit: &mut emit,
                downs: &mut downs,
            };
            walk.all_moves(cut, true)?;
            // transient: the moves of this one state, charged to the pre-pass meter
            meter.charge_bytes(pend_w.len() as u64 * (4 * width as u64 + 8))?;
            for (key, &w) in pend_keys.chunks_exact(width).zip(&pend_w) {
                let hash = hash_key(key);
                let id = match index.find(&keys, width, key, hash) {
                    Some(id) => id,
                    None => {
                        meter.charge_state(state_bytes(width))?;
                        index.insert(&mut keys, width, key, hash)
                    }
                };
                meter.charge_bytes(super::budget::ARC_BYTES)?;
                arcs.push((cur_id, id, w));
            }
        }
        let count = index.len();
        let accepting: Vec<bool> = (0..count)
            .map(|s| {
                let key = &keys[s * width..(s + 1) * width];
                key[0] as usize == n
                    && (cut..l)
                        .all(|k| self.layers[k].is_final(&lscr[k], key[KEY_PREFIX + k - cut]))
            })
            .collect();
        // transient: reverse adjacency, distances and the table, charged before they are built
        meter.charge_bytes(count as u64 * 48 + arcs.len() as u64 * 24)?;
        let dist = distance_to_accept(count, &arcs, &accepting);
        let mut table = FxHashMap::default();
        for s in 0..count {
            if dist[s] != INF {
                table.insert(keys[s * width..(s + 1) * width].into(), dist[s]);
            }
        }
        Ok(PrepassTable { cut, dist: table })
    }

    /// Run one request. `scratch` is reset first, so the same scratch serves any number of words.
    pub fn run(&self, scratch: &mut ProductScratch, req: &Request) -> Outcome {
        scratch.reset();
        let l = self.layers.len();
        assert_eq!(scratch.layer.len(), l);
        let n = req.word.len();
        let e_max = req.max_edits as u32;
        let width = KEY_PREFIX + l;

        // Pre-pass: first attempt, fallbacks, then none (h = 0). Never `Incomplete`.
        let mut report = Report {
            states: 0,
            arcs: 0,
            steps: 0,
            bytes: 0,
            peak_queue: 0,
            prepass: PrepassUsed::None,
            prepass_attempts_overrun: 0,
            prepass_notes: Vec::new(),
            prepass_states: 0,
            prepass_steps: 0,
            prepass_bytes: 0,
            f_monotone: true,
            best_weight: None,
        };
        let mut table: Option<PrepassTable> = None;
        let mut tried: Vec<usize> = Vec::new();
        for &requested in &req.prepass.cuts {
            let mut budget = req.prepass.budget;
            budget.steps = budget
                .steps
                .checked_shr(report.prepass_attempts_overrun)
                .unwrap_or(0);
            if req.prepass.budget.steps > 0 && budget.steps == 0 {
                break;
            }
            let cut = match self.effective_cut(requested) {
                Ok(c) => c,
                Err(note) => {
                    report.prepass_notes.push(note);
                    continue;
                }
            };
            if cut < requested {
                report
                    .prepass_notes
                    .push(PrepassNote::PulledUpToFirstEdit { requested, cut });
            }
            if tried.contains(&cut) {
                report
                    .prepass_notes
                    .push(PrepassNote::DuplicateCut { requested, cut });
                continue;
            }
            tried.push(cut);
            let (res, st) = self.prepass(cut, req, budget);
            report.prepass_states += st.states;
            report.prepass_steps += st.steps;
            report.prepass_bytes += st.bytes;
            match res {
                PrepassResult::Table(t) => {
                    report.prepass = PrepassUsed::Suffix(t.cut);
                    table = Some(t);
                    break;
                }
                PrepassResult::Overrun => report.prepass_attempts_overrun += 1,
            }
        }
        let h_buf = std::cell::RefCell::new(Vec::<u32>::with_capacity(width));
        let h_of = |key: &[u32]| -> u32 {
            match &table {
                None => 0,
                Some(t) => {
                    let mut k = h_buf.borrow_mut();
                    k.clear();
                    k.extend_from_slice(&key[..KEY_PREFIX]);
                    k.extend_from_slice(&key[KEY_PREFIX + t.cut..]);
                    t.dist.get(k.as_slice()).copied().unwrap_or(INF)
                }
            }
        };

        let mut meter = WordMeter::new(req.budget);
        let ProductScratch { layer, tables } = scratch;
        let mut heap: BinaryHeap<Reverse<(u64, u32, u64)>> = BinaryHeap::new();

        macro_rules! finish_incomplete {
            ($stop:expr) => {{
                report.states = meter.states;
                report.arcs = meter.arcs;
                report.steps = meter.steps;
                report.bytes = meter.peak_bytes();
                return Outcome::Incomplete {
                    stop: $stop,
                    report,
                };
            }};
        }

        let mut start_key = vec![0u32; width];
        for k in 0..l {
            layer[k].begin(meter.bytes_left());
            start_key[KEY_PREFIX + k] = self.layers[k].start(&mut layer[k]);
            if layer[k].refused() {
                finish_incomplete!(CascadeStop::ProductBytes)
            }
            if let Err(s) = meter.charge_bytes(layer[k].take_charged()) {
                finish_incomplete!(s)
            }
        }
        let h0 = h_of(&start_key);
        let theta_ok = |g: u64, h: u32| req.theta.is_none_or(|t| g + h as u64 <= t as u64);
        if h0 == INF || !theta_ok(0, h0) {
            // Proven non-word: no accepting path can exist.
            report.states = 0;
            return Outcome::Complete {
                graph: TrimmedGraph {
                    layers: l,
                    word_len: n,
                    theta: req.theta,
                    ..TrimmedGraph::default()
                },
                report,
            };
        }
        if let Err(s) = meter.charge_state(state_bytes(width)) {
            finish_incomplete!(s)
        }
        if let Err(s) = meter.charge_bytes(QUEUE_ENTRY_BYTES) {
            finish_incomplete!(s)
        }
        tables
            .index
            .insert(&mut tables.keys, width, &start_key, hash_key(&start_key));
        tables.g.push(0);
        tables.closed.push(false);
        tables.accepting.push(false);
        heap.push(Reverse((h0 as u64, 0, 0)));

        let mut last_f = 0u64;
        // buffers reused across expansions
        let mut cur: Vec<u32> = Vec::with_capacity(width);
        let mut q: Vec<u32> = Vec::with_capacity(l);
        let mut key: Vec<u32> = Vec::with_capacity(width);
        let mut tags: Vec<Tag> = Vec::new();
        let mut downs = Downs::default();
        while let Some(Reverse((f, id, g))) = heap.pop() {
            report.peak_queue = report.peak_queue.max(heap.len() + 1);
            let idu = id as usize;
            if tables.closed[idu] || tables.g[idu] != g {
                continue;
            }
            tables.closed[idu] = true;
            debug_assert!(f >= last_f, "f decreased: h is not consistent");
            if f < last_f {
                report.f_monotone = false;
            }
            last_f = f;
            cur.clear();
            cur.extend_from_slice(&tables.keys[idu * width..(idu + 1) * width]);
            let accepting = cur[0] as usize == n
                && (0..l).all(|k| self.layers[k].is_final(&layer[k], cur[KEY_PREFIX + k]));
            if accepting {
                tables.accepting[idu] = true;
                report.best_weight = Some(report.best_weight.map_or(g, |b| b.min(g)));
            }
            q.clear();
            q.extend_from_slice(&cur[KEY_PREFIX..]);
            let result = {
                let tables = &mut *tables;
                let meter_cell = RefCell::new(&mut meter);
                let heap_cell = RefCell::new(&mut heap);
                let mut emit = |acc: &Acc| -> Result<(), CascadeStop> {
                    let u2 = cur[1] + acc.edits;
                    if u2 > e_max {
                        return Ok(());
                    }
                    key.clear();
                    key.extend_from_slice(&cur);
                    key[0] = acc.i as u32;
                    key[1] = u2;
                    for &(ly, s) in &acc.changed {
                        key[KEY_PREFIX + ly] = s;
                    }
                    let h = h_of(&key);
                    if h == INF {
                        return Ok(());
                    }
                    let g2 = g + acc.weight;
                    if !theta_ok(g2, h) {
                        return Ok(());
                    }
                    let mut meter = meter_cell.borrow_mut();
                    let khash = hash_key(&key);
                    let dst = match tables.index.find(&tables.keys, width, &key, khash) {
                        Some(d) => d,
                        None => {
                            meter.charge_state(state_bytes(width))?;
                            let d = tables.index.insert(&mut tables.keys, width, &key, khash);
                            debug_assert_eq!(d as usize, tables.g.len());
                            tables.g.push(u64::MAX);
                            tables.closed.push(false);
                            tables.accepting.push(false);
                            d
                        }
                    };
                    if g2 < tables.g[dst as usize] && !tables.closed[dst as usize] {
                        meter.charge_bytes(QUEUE_ENTRY_BYTES)?;
                        tables.g[dst as usize] = g2;
                        let kd = &tables.keys[dst as usize * width..(dst as usize + 1) * width];
                        let hd = h_of(kd);
                        heap_cell
                            .borrow_mut()
                            .push(Reverse((g2 + hd as u64, dst, g2)));
                    }
                    tags.clear();
                    tags.extend_from_slice(&acc.tags);
                    tags.sort();
                    tags.dedup();
                    let w32 = acc.weight.min(INF as u64 - 1) as u32;
                    let edits8 =
                        u8::try_from(acc.edits).expect("edits fit u8: u2 <= e_max was checked");
                    let akey = (id, dst, w32, edits8);
                    match tables.arc_index.get(&akey).copied() {
                        None => {
                            meter.charge_arc()?;
                            let tid = tables.intern_tags(&mut meter, &tags)?;
                            tables.arc_index.insert(akey, tables.arcs.len() as u32);
                            tables.arcs.push(GraphArc {
                                src: id,
                                dst,
                                weight: w32,
                                edits: edits8,
                                tags: tid,
                            });
                        }
                        Some(ai) => {
                            let old = tables.arcs[ai as usize].tags;
                            let merged = sorted_union(&tables.tag_sets[old as usize], &tags);
                            let tid = tables.intern_tags(&mut meter, &merged)?;
                            tables.arcs[ai as usize].tags = tid;
                        }
                    }
                    Ok(())
                };
                let mut walk = Walk {
                    layers: self.layers,
                    lscr: layer,
                    q: &q,
                    word: req.word,
                    i: cur[0] as usize,
                    meter: &meter_cell,
                    emit: &mut emit,
                    downs: &mut downs,
                };
                walk.all_moves(0, true)
            };
            if let Err(stop) = result {
                finish_incomplete!(stop)
            }
        }

        // the trim's adjacency, flags and copy of the graph, charged before they are built
        if let Err(s) =
            meter.charge_bytes(trim_bytes(tables.accepting.len(), tables.arcs.len(), width))
        {
            finish_incomplete!(s)
        }
        report.states = meter.states;
        report.arcs = meter.arcs;
        report.steps = meter.steps;
        report.bytes = meter.peak_bytes();
        let t = std::mem::take(tables);
        let graph = trim(RawGraph {
            layers: l,
            word_len: n,
            theta: req.theta,
            keys: t.keys,
            accepting: t.accepting,
            arcs: t.arcs,
            tag_sets: t.tag_sets,
        });
        Outcome::Complete { graph, report }
    }
}

#[cfg(test)]
mod key_index_tests {
    use super::*;
    use std::collections::HashMap;

    fn run(width: usize, n: u32, make: impl Fn(u32) -> Vec<u32>) {
        let mut arena = Vec::new();
        let mut idx = KeyIndex::default();
        let mut oracle: HashMap<Vec<u32>, u32> = HashMap::new();
        for x in 0..n {
            let k = make(x);
            assert_eq!(k.len(), width);
            let h = hash_key(&k);
            let got = idx.find(&arena, width, &k, h);
            assert_eq!(got, oracle.get(&k).copied(), "find before insert {k:?}");
            if got.is_none() {
                let id = idx.insert(&mut arena, width, &k, h);
                assert_eq!(id as usize, oracle.len());
                oracle.insert(k, id);
            }
        }
        assert_eq!(idx.len(), oracle.len());
        for (k, &id) in &oracle {
            assert_eq!(idx.find(&arena, width, k, hash_key(k)), Some(id));
            assert_eq!(
                &arena[id as usize * width..(id as usize + 1) * width],
                &k[..]
            );
        }
        // absent keys stay absent
        for x in 0..1000u32 {
            let k = vec![u32::MAX - x; width];
            if !oracle.contains_key(&k) {
                assert_eq!(idx.find(&arena, width, &k, hash_key(&k)), None);
            }
        }
    }

    #[test]
    fn key_index_matches_hashmap() {
        // duplicates, keys differing only in one word, structured product-like keys
        run(5, 300_000, |x| {
            vec![x % 7, (x / 7) % 3, x % 101, (x * 31) % 977, x % 50_000]
        });
        run(1, 200_000, |x| vec![(x % 70_000) << 16]);
        run(3, 200_000, |x| vec![0, 0, x % 90_000]);
        run(2, 100_000, |x| vec![x % 300, (x / 300) % 300]);
    }

    #[test]
    fn key_index_forced_collisions() {
        // every key hashes to the same slot: equality must still separate them
        let width = 2;
        let mut arena = Vec::new();
        let mut idx = KeyIndex::default();
        for x in 0..5_000u32 {
            let k = [x, x ^ 1];
            assert_eq!(idx.find(&arena, width, &k, 42), None);
            assert_eq!(idx.insert(&mut arena, width, &k, 42), x);
        }
        // regrow rehashes every key with the real hash; each must map back to its own id
        idx.grow(&arena, width);
        for x in 0..5_000u32 {
            let k = [x, x ^ 1];
            assert_eq!(idx.find(&arena, width, &k, hash_key(&k)), Some(x));
        }
        for x in 5_000..6_000u32 {
            let k = [x, x ^ 1];
            assert_eq!(idx.find(&arena, width, &k, hash_key(&k)), None);
        }
    }
}
