//! A word-driven backward yes/no screen over the edit-0 layer product (#949, #651; ADR 0017).
//!
//! [`Screen`] answers "does the edit-0 product accept this word?" with no weights, tags, heap or
//! graph. For a word `w` it starts from `A = {w}` at the surface and pulls it up one layer at a time,
//! `A <- pre_k(A) = { x : (x, y) in layer k, y in A }`, and each pre-image is reduced by an
//! epsilon-free bisimulation quotient. The word is accepted iff the top layer (layer 0, a free input
//! tape) can write some string of the final `A`.
//!
//! # Answers
//!
//! `Yes` and `No` are exact for the edit-0 product. Anything the screen cannot prove is
//! `Undecided(reason)`, never `No`: a lazy layer, a layer with edit arcs, layers with different
//! alphabets, a token outside the alphabet, and any state, step or byte cap. Reasons follow ADR 0017:
//! `budget.*` for caps, `construct.*` for what the screen cannot model.
//!
//! # Proof sketch
//!
//! Composition is associative, so `w` is in the range of `L_0 . L_1 ... L_n` iff `range(L_0)` meets
//! `pre_1(... pre_n({w}))`; each pre-image is built from the layer's own edit-0 arcs, as the product
//! takes them. Reducing `A` never removes a string: epsilon removal keeps every path (a state is final
//! when a final state is epsilon-reachable), trimming drops only states on no accepting path, and the
//! quotient merges states of equal colour keeping the union of their arcs and finals, so even a colour
//! collision only adds strings. The screen therefore answers `Yes` for every accepted word, and a `No`
//! is the empty language, which no addition can make.
//!
//! # Identical layers
//!
//! The copies of an unordered stratum are adjacent layers with equal tables, or a short unit of
//! layers that repeats. Over such a block the unit's pre-image is a deterministic function of the automaton, so the first automaton that repeats
//! (a fixpoint, or a cycle of period `p`) fixes every later one: the remaining copies are skipped and
//! the block's result is the stored automaton at the right phase. The automata seen in the block are
//! compared by full equality (a hash only finds candidates), are kept for one word and dropped at its
//! end, and are charged with the tables against `max_bytes`; passing it ends the word `Undecided`. Nothing carries
//! across words.
//!
//! Tests: `tests` compares the screen with the product probe on random stacks with repeated blocks;
//! each mutation there must turn that comparison red.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet, FxHasher};

use super::layer::{Layer, LayerScratch, ReduceMutation, ReduceStop, Token, TokenNfa};

#[cfg(test)]
mod cap_tests;
#[cfg(test)]
mod tests;

const EPS: u32 = u32::MAX;

/// Most cells of the dense node index of one pre-image.
const DENSE_LIMIT: usize = 1 << 22;

/// Accounted bytes of one visited pair of a hash set or map.
const PAIR_BYTES: u64 = 24;

/// Accounted bytes of one pre-image node apart from its entries: the pair, two row headers and a final flag.
const NODE_BYTES: u64 = 8 + 48 + 1;

/// The longest run of layers tried as one repeating unit.
const MAX_UNIT: usize = 4;

/// Why the screen could not decide a word. [`ScreenReason::code`] is the stable code for
/// `undecided(reason)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScreenReason {
    /// The grammar has no layers.
    NoLayers,
    /// Layers disagree about the alphabet size.
    AlphabetMismatch,
    /// A layer is not eager (a copy buffer interning per-word states).
    LazyLayer,
    /// A layer has arcs with edits; the screen is the edit-0 engine and refuses rather than guess.
    EditLayer,
    /// A token is not in the alphabet.
    TokenOutsideAlphabet,
    /// One pre-image had more than `max_states` states.
    StateCap,
    /// The layer tables, or the automata one word keeps to find a repeat, passed `max_bytes`.
    ByteCap,
    /// One word needed more than `max_steps` arc visits.
    StepCap,
}

impl ScreenReason {
    pub fn code(self) -> &'static str {
        match self {
            ScreenReason::NoLayers => "construct.no-layers",
            ScreenReason::AlphabetMismatch => "construct.alphabet-mismatch",
            ScreenReason::LazyLayer => "construct.lazy-layer",
            ScreenReason::EditLayer => "construct.edit-layer",
            ScreenReason::TokenOutsideAlphabet => "construct.unknown-character",
            ScreenReason::StateCap => "budget.screen-states",
            ScreenReason::ByteCap => "budget.screen-bytes",
            ScreenReason::StepCap => "budget.screen-steps",
        }
    }
}

/// One word's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screened {
    Yes,
    No,
    Undecided(ScreenReason),
}

/// Per-word limits of one screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenCaps {
    /// Most states one raw pre-image may have before it is reduced.
    pub max_states: usize,
    /// Accounted bytes of the layer tables plus the automata one word keeps to find a repeat in a block of identical layers.
    pub max_bytes: u64,
    /// Arc visits one word may spend.
    pub max_steps: u64,
}

impl Default for ScreenCaps {
    fn default() -> Self {
        ScreenCaps {
            max_states: 200_000,
            max_bytes: 256 << 20,
            max_steps: 50_000_000,
        }
    }
}

/// Structured counters, read with [`Screen::stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScreenStats {
    /// Bytes of the layer tables read once per screen.
    pub table_bytes: u64,
    /// Pre-images computed.
    pub preimages: u64,
    /// Blocks of identical layers cut short by a repeated automaton.
    pub cycle_skips: u64,
    /// The largest reduced automaton, in states.
    pub peak_states: usize,
    /// Arc visits over every word.
    pub steps: u64,
    pub yes: u64,
    pub no: u64,
    pub undecided: u64,
}

/// A test turns one of these on to prove the comparison with the product can go red.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mutation {
    /// A cycle skip lands one copy early.
    CycleWrongPhase,
    /// A cap answers `No` instead of `Undecided`.
    CapAnswersNo,
    /// A reduction pass of [`TokenNfa::reduced`] goes wrong.
    Reduce(ReduceMutation),
}

/// One layer as explicit arcs grouped by output, read once through [`Layer`].
#[derive(PartialEq, Eq, Hash)]
struct Table {
    start: u32,
    finals: Vec<bool>,
    /// Per state: arcs that write nothing, `(input or EPS, to)`.
    eps_out: Vec<Vec<(u32, u32)>>,
    /// Per state: `(output, input or EPS, to)`, sorted.
    by_out: Vec<Vec<(u32, u32, u32)>>,
}

impl Table {
    /// `Err` once this one table passes `budget` accounted bytes, before the rest of it is built.
    fn read(layer: &dyn Layer, budget: u64) -> Result<Table, ScreenReason> {
        let uni = layer.universe();
        let mut scratch = LayerScratch::default();
        let mut ids: FxHashMap<u32, u32> = FxHashMap::default();
        let mut order: Vec<u32> = Vec::new();
        let s0 = layer.start(&mut scratch);
        ids.insert(s0, 0);
        order.push(s0);
        let mut t = Table {
            start: 0,
            finals: Vec::new(),
            eps_out: Vec::new(),
            by_out: Vec::new(),
        };
        let mut i = 0;
        let mut kept = 0u64;
        while i < order.len() {
            let s = order[i];
            i += 1;
            let mut raw: Vec<(u32, Option<u32>, u32)> = Vec::new();
            let room = budget.saturating_sub(kept);
            let mut over = false;
            for input in std::iter::once(None).chain((0..uni).map(Some)) {
                layer.arcs_from(&mut scratch, s, input, &mut |a| {
                    if a.edits == 0 && !over {
                        raw.push((input.unwrap_or(EPS), a.output, a.to));
                        over = raw.len() as u64 * 12 > room;
                    }
                });
                if over {
                    return Err(ScreenReason::ByteCap);
                }
            }
            let mut eps = Vec::new();
            let mut outs = Vec::new();
            for (inp, out, to) in raw {
                let n = ids.len() as u32;
                let to = *ids.entry(to).or_insert_with(|| {
                    order.push(to);
                    n
                });
                match out {
                    None => eps.push((inp, to)),
                    Some(o) => outs.push((o, inp, to)),
                }
            }
            eps.sort_unstable();
            eps.dedup();
            outs.sort_unstable();
            outs.dedup();
            t.finals.push(layer.is_final(&scratch, s));
            kept += eps.len() as u64 * 8 + outs.len() as u64 * 12 + 49;
            t.eps_out.push(eps);
            t.by_out.push(outs);
            if kept > budget {
                return Err(ScreenReason::ByteCap);
            }
        }
        Ok(t)
    }

    fn bytes(&self) -> u64 {
        let arcs: usize = self.eps_out.iter().map(Vec::len).sum::<usize>() * 8
            + self.by_out.iter().map(Vec::len).sum::<usize>() * 12;
        (arcs + self.finals.len() * 49) as u64
    }
}

/// Why one word stopped.
type Stop = ScreenReason;

/// `{ x : (x, y) in t, y in a }` as a trimmed NFA over `(layer state, a state)`.
fn preimage(
    t: &Table,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    fault: Option<ReduceMutation>,
) -> Result<TokenNfa, Stop> {
    if a.is_empty() {
        return Ok(TokenNfa::empty());
    }
    let (nq, na) = (t.finals.len(), a.states());
    let held = held + a.bytes();
    // a dense (layer state, automaton state) index when it is small; otherwise a hash map
    let mut dense: Vec<u32> = if nq * na <= DENSE_LIMIT {
        vec![u32::MAX; nq * na]
    } else {
        Vec::new()
    };
    let node_bytes = NODE_BYTES + if dense.is_empty() { PAIR_BYTES } else { 0 };
    let fixed = held + dense.len() as u64 * 4;
    let mut entry_bytes = 0u64;
    let mut ids: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    let mut nodes: Vec<(u32, u32)> = vec![(t.start, 0)];
    if dense.is_empty() {
        ids.insert((t.start, 0), 0);
    } else {
        dense[t.start as usize * na] = 0;
    }
    let mut eps: Vec<Vec<u32>> = Vec::new();
    let mut arcs: Vec<Vec<(u32, u32)>> = Vec::new();
    let mut r: Vec<(u32, (u32, u32))> = Vec::new();
    let mut i = 0;
    while i < nodes.len() {
        if *steps > caps.max_steps {
            return Err(ScreenReason::StepCap);
        }
        if nodes.len() > caps.max_states {
            return Err(ScreenReason::StateCap);
        }
        if fixed + nodes.len() as u64 * node_bytes + entry_bytes > caps.max_bytes {
            return Err(ScreenReason::ByteCap);
        }
        let (q, s) = nodes[i];
        i += 1;
        r.clear();
        for &s2 in &a.eps[s as usize] {
            r.push((EPS, (q, s2)));
        }
        for &(inp, to) in &t.eps_out[q as usize] {
            r.push((inp, (to, s)));
        }
        let row = &t.by_out[q as usize];
        for &(o, s2) in &a.arcs[s as usize] {
            let lo = row.partition_point(|&(k, _, _)| k < o);
            for &(k, inp, to) in &row[lo..] {
                if k != o {
                    break;
                }
                r.push((inp, (to, s2)));
            }
        }
        *steps += r.len() as u64 + 1;
        let mut ev = Vec::new();
        let mut av = Vec::new();
        for &(inp, nn) in &r {
            let n = nodes.len() as u32;
            let id = if dense.is_empty() {
                *ids.entry(nn).or_insert_with(|| {
                    nodes.push(nn);
                    n
                })
            } else {
                let slot = &mut dense[nn.0 as usize * na + nn.1 as usize];
                if *slot == u32::MAX {
                    *slot = n;
                    nodes.push(nn);
                }
                *slot
            };
            if inp == EPS {
                ev.push(id);
            } else {
                av.push((inp, id));
            }
        }
        ev.sort_unstable();
        ev.dedup();
        av.sort_unstable();
        av.dedup();
        entry_bytes += ev.len() as u64 * 4 + av.len() as u64 * 8;
        eps.push(ev);
        arcs.push(av);
    }
    if fixed + nodes.len() as u64 * node_bytes + entry_bytes > caps.max_bytes {
        return Err(ScreenReason::ByteCap);
    }
    let finals: Vec<bool> = nodes
        .iter()
        .map(|&(q, s)| t.finals[q as usize] && a.finals[s as usize])
        .collect();
    let raw = TokenNfa { finals, eps, arcs };
    raw.reduced(steps, (caps.max_steps, caps.max_bytes), fault)
        .map_err(|stop| match stop {
            ReduceStop::Steps => ScreenReason::StepCap,
            ReduceStop::Bytes => ScreenReason::ByteCap,
        })
}

fn key(a: &TokenNfa) -> u64 {
    let mut h = FxHasher::default();
    a.hash(&mut h);
    h.finish()
}

/// Whether the top layer (a free input tape) can write some string of the epsilon-free `a`.
fn top_writes_into(
    t: &Table,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
) -> Result<bool, Stop> {
    if a.is_empty() {
        return Ok(false);
    }
    let held = held + a.bytes();
    let mut seen: FxHashSet<(u32, u32)> = FxHashSet::default();
    let mut stack = vec![(t.start, 0u32)];
    seen.insert((t.start, 0));
    while let Some((q, s)) = stack.pop() {
        if t.finals[q as usize] && a.finals[s as usize] {
            return Ok(true);
        }
        if *steps > caps.max_steps {
            return Err(ScreenReason::StepCap);
        }
        if held + seen.len() as u64 * (PAIR_BYTES + 8) > caps.max_bytes {
            return Err(ScreenReason::ByteCap);
        }
        let mut next: Vec<(u32, u32)> = Vec::new();
        for &(_, to) in &t.eps_out[q as usize] {
            next.push((to, s));
        }
        let row = &t.by_out[q as usize];
        for &(o, s2) in &a.arcs[s as usize] {
            let lo = row.partition_point(|&(k, _, _)| k < o);
            for &(k, _, to) in &row[lo..] {
                if k != o {
                    break;
                }
                next.push((to, s2));
            }
        }
        *steps += next.len() as u64 + 1;
        for nn in next {
            if seen.insert(nn) {
                stack.push(nn);
            }
        }
    }
    Ok(false)
}

/// The backward screen over one layer stack. One per thread; it owns its tables and keeps nothing
/// between words but counters.
pub struct Screen {
    tables: Arc<Vec<Table>>,
    /// Table index per layer: layers with equal tables share one.
    ids: Arc<Vec<usize>>,
    universe: usize,
    refusal: Option<ScreenReason>,
    caps: ScreenCaps,
    /// The byte cap the screen was built with; a run may lower `caps.max_bytes` but not raise it.
    ceiling: u64,
    stats: ScreenStats,
    #[cfg(test)]
    pub(crate) mutation: Option<Mutation>,
}

impl Screen {
    pub fn new(layers: &[&dyn Layer], caps: ScreenCaps) -> Self {
        let universe = layers.first().map_or(0, |x| x.universe() as usize);
        let mut me = Screen {
            tables: Arc::new(Vec::new()),
            ids: Arc::new(Vec::new()),
            universe,
            refusal: Self::admit(layers, universe),
            caps,
            ceiling: caps.max_bytes,
            stats: ScreenStats::default(),
            #[cfg(test)]
            mutation: None,
        };
        if me.refusal.is_none() {
            me.refusal = me.read(layers).err();
        }
        me
    }

    fn admit(layers: &[&dyn Layer], universe: usize) -> Option<ScreenReason> {
        if layers.is_empty() {
            return Some(ScreenReason::NoLayers);
        }
        if layers.iter().any(|x| x.universe() as usize != universe) {
            return Some(ScreenReason::AlphabetMismatch);
        }
        if layers.iter().any(|x| !x.is_eager()) {
            return Some(ScreenReason::LazyLayer);
        }
        if layers.iter().any(|x| x.has_edits()) {
            return Some(ScreenReason::EditLayer);
        }
        None
    }

    fn read(&mut self, layers: &[&dyn Layer]) -> Result<(), ScreenReason> {
        let tables =
            Arc::get_mut(&mut self.tables).expect("the tables are unshared while they are read");
        let ids = Arc::get_mut(&mut self.ids).expect("the ids are unshared while they are read");
        let mut by_key: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        // a layer handed over twice is the same object: its table is read once
        let mut by_layer: FxHashMap<*const (), usize> = FxHashMap::default();
        for l in layers {
            if let Some(&id) = by_layer.get(&(*l as *const dyn Layer as *const ())) {
                ids.push(id);
                continue;
            }
            let t = Table::read(*l, self.caps.max_bytes)?;
            let mut h = FxHasher::default();
            t.hash(&mut h);
            let slot = by_key.entry(h.finish()).or_default();
            let id = match slot.iter().copied().find(|&i| tables[i] == t) {
                Some(i) => i,
                None => {
                    self.stats.table_bytes += t.bytes();
                    tables.push(t);
                    slot.push(tables.len() - 1);
                    tables.len() - 1
                }
            };
            by_layer.insert(*l as *const dyn Layer as *const (), id);
            ids.push(id);
            if self.stats.table_bytes > self.caps.max_bytes {
                return Err(ScreenReason::ByteCap);
            }
        }
        Ok(())
    }

    /// Another screen over the same tables with its own counters, for a second thread; the tables are shared, not copied.
    pub fn fork(&self) -> Screen {
        Screen {
            tables: Arc::clone(&self.tables),
            ids: Arc::clone(&self.ids),
            universe: self.universe,
            refusal: self.refusal,
            caps: self.caps,
            ceiling: self.ceiling,
            stats: ScreenStats {
                table_bytes: self.stats.table_bytes,
                ..ScreenStats::default()
            },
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

    /// Starts a run: zeroes every counter but `table_bytes` so the next words are counted alone, and holds each word's automata to `max_bytes` (never above the construction cap).
    pub fn begin_run(&mut self, max_bytes: Option<u64>) {
        self.caps.max_bytes = max_bytes.map_or(self.ceiling, |bytes| bytes.min(self.ceiling));
        self.stats = ScreenStats {
            table_bytes: self.stats.table_bytes,
            ..ScreenStats::default()
        };
    }

    pub fn screen(&mut self, word: &[Token]) -> Screened {
        if let Some(r) = self.refusal {
            self.stats.undecided += 1;
            return Screened::Undecided(r);
        }
        if word.iter().any(|&t| t as usize >= self.universe) {
            self.stats.undecided += 1;
            return Screened::Undecided(ScreenReason::TokenOutsideAlphabet);
        }
        let mut steps = 0u64;
        let out = self.run(word, &mut steps);
        self.stats.steps += steps;
        match out {
            Ok(true) => {
                self.stats.yes += 1;
                Screened::Yes
            }
            Ok(false) => {
                self.stats.no += 1;
                Screened::No
            }
            Err(r) => {
                #[cfg(test)]
                if self.mutation == Some(Mutation::CapAnswersNo) {
                    self.stats.no += 1;
                    return Screened::No;
                }
                self.stats.undecided += 1;
                Screened::Undecided(r)
            }
        }
    }

    fn run(&mut self, word: &[Token], steps: &mut u64) -> Result<bool, Stop> {
        let mut a = TokenNfa::word(word);
        let mut k = self.ids.len() - 1;
        while k >= 1 {
            let (unit, reps) = self.repeat_at(k);
            let from = k - unit * reps;
            let layers: Vec<usize> = (from + 1..=k)
                .rev()
                .take(unit)
                .map(|j| self.ids[j])
                .collect();
            a = self.block(&layers, a, reps, steps)?;
            if a.is_empty() {
                return Ok(false);
            }
            k = from;
        }
        let held = self.stats.table_bytes;
        top_writes_into(&self.tables[self.ids[0]], &a, self.caps, held, steps)
    }

    fn unit_step(
        &mut self,
        unit: &[usize],
        a: &TokenNfa,
        steps: &mut u64,
    ) -> Result<TokenNfa, Stop> {
        let mut out = self.step(unit[0], a, steps)?;
        for &id in &unit[1..] {
            out = self.step(id, &out, steps)?;
        }
        Ok(out)
    }

    /// The repeating unit (at most `MAX_UNIT` layers) that ends at layer `k` and covers the most layers.
    fn repeat_at(&self, k: usize) -> (usize, usize) {
        let mut best = (1, 1);
        for unit in 1..=MAX_UNIT.min(k) {
            let mut reps = 1;
            while k >= (reps + 1) * unit
                && (0..unit).all(|j| self.ids[k - j] == self.ids[k - j - reps * unit])
            {
                reps += 1;
            }
            if reps > 1 && unit * reps > best.0 * best.1 {
                best = (unit, reps);
            }
        }
        best
    }

    fn step(&mut self, id: usize, a: &TokenNfa, steps: &mut u64) -> Result<TokenNfa, Stop> {
        #[cfg(test)]
        let fault = match self.mutation {
            Some(Mutation::Reduce(m)) => Some(m),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        let held = self.stats.table_bytes;
        let next = preimage(&self.tables[id], a, self.caps, held, steps, fault)?;
        if *steps > self.caps.max_steps {
            return Err(ScreenReason::StepCap);
        }
        self.stats.preimages += 1;
        self.stats.peak_states = self.stats.peak_states.max(next.states());
        Ok(next)
    }

    /// The layers `unit` (bottom to top) applied `len` times to `a`, cut short at the first repeated automaton.
    fn block(
        &mut self,
        unit: &[usize],
        a: TokenNfa,
        len: usize,
        steps: &mut u64,
    ) -> Result<TokenNfa, Stop> {
        if len == 1 {
            return self.unit_step(unit, &a, steps);
        }
        let mut bytes = self.stats.table_bytes + a.bytes();
        let mut index: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        index.entry(key(&a)).or_default().push(0);
        let mut seen: Vec<TokenNfa> = vec![a];
        loop {
            let t = seen.len();
            let next = self.unit_step(unit, &seen[t - 1], steps)?;
            if next.is_empty() || t == len {
                return Ok(next);
            }
            let h = key(&next);
            if let Some(i) = index
                .get(&h)
                .and_then(|v| v.iter().copied().find(|&i| seen[i] == next))
            {
                // seen[i] repeats at step t, so the automaton after `len` steps is seen[i + (len - i) % p].
                let p = t - i;
                #[allow(unused_mut)]
                let mut phase = (len - i) % p;
                #[cfg(test)]
                if self.mutation == Some(Mutation::CycleWrongPhase) {
                    phase = (phase + p - 1) % p;
                }
                self.stats.cycle_skips += 1;
                return Ok(seen.swap_remove(i + phase));
            }
            bytes += next.bytes();
            if bytes > self.caps.max_bytes {
                return Err(ScreenReason::ByteCap);
            }
            index.entry(h).or_default().push(t);
            seen.push(next);
        }
    }
}

#[cfg(test)]
impl Screen {
    pub(crate) fn with_mutation(mut self, m: Mutation) -> Self {
        self.mutation = Some(m);
        self
    }
}
