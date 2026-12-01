//! A lazy, memoised yes/no screen over the edit-0 layer product (#651, #649; ADR 0017).
//!
//! [`Screen`] answers "does the edit-0 product accept this word?" with no weights, tags, heap or
//! graph. It is a subset construction built on demand: a DFA state is a sorted set of interned layer
//! tuples `(q_0 .. q_L)`, closed under the moves that write no surface token. Tuple moves, DFA states
//! and `(state, token)` transitions are memoised for the life of the grammar, not per word, so the
//! cost of a wordform falls as the batch grows. A warm word is one table lookup per token.
//!
//! # Answers
//!
//! `Yes` and `No` are exact for the edit-0 product. Anything the screen cannot prove is
//! `Undecided(reason)`, never `No`: a lazy (non-eager) layer, a layer with edit arcs, layers with
//! different alphabets, a token outside the alphabet, and any state, tuple, byte or step cap. The caller
//! keeps the existing unknown-character handling: characters are mapped to tokens before the screen
//! sees them, and a token outside the alphabet is `Undecided`.
//!
//! # Proof sketch
//!
//! Moves. The tuple moves are the product's own: a chain starting at any layer `k` (layer 0 reads a
//! free input tape, so any arc of layer 0 may start a chain; a layer `k > 0` starts one with an
//! epsilon-input arc), each arc's output token feeding an arc of layer `k + 1` that reads it, until
//! an arc writes nothing (the chain ends) or the bottom layer writes a surface token. Arcs with
//! `edits != 0` are not taken. Weights and tags are dropped; they never influence which words are
//! accepted.
//!
//! Language. Let `M` be the edit-0 product as an NFA over the surface alphabet, with a move that
//! writes no surface token an epsilon move. The DFA state reached from the start by a word `w` is the
//! epsilon-closure of the set of tuples reachable in `M` by reading `w`; this is the standard subset
//! construction, and each `(state, token)` entry is computed from the same moves the product uses.
//! A state accepts when some tuple in it has every layer final, which is the product's accepting
//! condition. Hence `Yes` iff `M` accepts `w`. The absorbing dead state is the empty set: reaching it
//! means every real transition was exhausted, which is the only way `No` arises.
//!
//! Pruning (#649), word-independent. For a layer `k` and its state `s` let `can_read[k][s]` be true
//! when some path of arcs from `s` consumes an input token, and `silent[k][s]` true when a final
//! state is reachable from `s` through arcs that write nothing. Both are computed once per grammar
//! over every arc of the layer, so each over-approximates what the edit-0 product can do. A tuple
//! `q` is dropped when for some adjacent pair `(k-1, k)`:
//! `!can_read[k][q_k] && !silent[k-1][q_{k-1}]`. Suppose `q` lay on an accepting path of `M`. Layer
//! `k` never reads again from `q_k`, so no token layer `k-1` writes can be consumed: every later arc
//! of layer `k-1` on that path writes nothing. Acceptance needs layer `k-1` final at the end, so a
//! final state is reachable from `q_{k-1}` through arcs that write nothing, so `silent[k-1][q_{k-1}]`
//! holds and the rule would not have fired. Contrapositive: a dropped tuple is on no accepting path,
//! so dropping it cannot change the language. The rule only errs by keeping a dead tuple. A state id
//! the tables do not know counts as live. `can_read` of layer 0 is never consulted (the pair is
//! `(k-1, k)` with `k >= 1`).
//!
//! Caps. State, tuple and byte caps are charged before each allocation. A word that would pass one
//! ends `Undecided` and the tables are flushed (everything is recomputable, so a flush is sound); the
//! tables are also flushed at a word boundary once they pass half a cap, so a normal word starts with
//! room. A step budget per word counts every arc visited while generating moves, so the transient
//! chain vectors are bounded too; a word that spends it ends `Undecided("budget.screen-steps")`
//! with the tables kept (no memo entry is written half done).
//!
//! Reasons follow ADR 0017: `budget.*` for caps and steps, `construct.*` for what the screen cannot
//! model, and the probe's own `construct.unknown-character` for a token outside the alphabet.
//!
//! Tests: `tests` compares the screen with the product probe on random layer stacks with pruning on
//! and off; two mutations (a pruning precondition dropped, a cap answering `No`) must each make that
//! comparison fail.

use rustc_hash::{FxHashMap, FxHasher};
use std::hash::Hasher;

use super::layer::{Arc, Layer, LayerScratch, Token};

#[cfg(test)]
mod tests;

const UNSET: u32 = u32::MAX;
const DEAD: u32 = 0;

/// Why the screen could not decide a word. [`ScreenReason::code`] is the stable code for
/// `undecided(reason)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScreenReason {
    /// The grammar has no layers.
    NoLayers,
    /// Layers disagree about the alphabet size.
    AlphabetMismatch,
    /// A layer is not eager (a copy buffer interning per-word states): its states cannot be shared
    /// across words.
    LazyLayer,
    /// A layer has arcs with edits; the screen is the edit-0 engine and refuses rather than guess.
    EditLayer,
    /// A token is not in the alphabet.
    TokenOutsideAlphabet,
    /// More DFA states than `max_dstates`.
    StateCap,
    /// More interned tuples than `max_tuples`.
    TupleCap,
    /// More table bytes than `max_bytes`.
    ByteCap,
    /// One word needed more than `max_steps` arc visits to build its transitions.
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
            ScreenReason::TupleCap => "budget.screen-tuples",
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

/// Memory limits of one screen's memoised tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenCaps {
    pub max_dstates: usize,
    pub max_tuples: usize,
    /// Accounted bytes of the memoised tables: an estimate of the real allocation, charged before
    /// it is made.
    pub max_bytes: u64,
    /// Arc visits one word may spend building new transitions (a warm word spends none).
    pub max_steps: u64,
}

impl Default for ScreenCaps {
    fn default() -> Self {
        ScreenCaps {
            max_dstates: 1_000_000,
            max_tuples: 4_000_000,
            max_bytes: 256 << 20,
            max_steps: 20_000_000,
        }
    }
}

/// Structured counters, read with [`Screen::stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScreenStats {
    pub dstates: usize,
    pub tuples: usize,
    pub bytes: u64,
    pub flushes: u64,
    /// Tuples the word-independent pruning rule dropped (over the life of the screen).
    pub pruned_tuples: u64,
    pub yes: u64,
    pub no: u64,
    pub undecided: u64,
}

#[derive(Clone, Copy)]
struct Overflow(ScreenReason);

/// A mutation a test turns on to prove the gate can go red.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mutation {
    /// Prune on `!can_read[k]` alone, dropping the `silent` precondition.
    PruneIgnoresSilent,
    /// A cap answers `No` instead of `Undecided`.
    CapAnswersNo,
    /// Test `can_read` on the upper layer of the pair instead of the lower one.
    PruneWrongLayer,
}

/// Interned slices: one copy in a flat pool, a hash-only index with collision chains.
#[derive(Default)]
struct Arena {
    data: Vec<u32>,
    off: Vec<u32>,
    head: FxHashMap<u64, u32>,
    next: Vec<u32>,
}

#[cfg(test)]
thread_local! {
    /// Test hooks: every hash equal, and a lookup that trusts the bucket head.
    pub(crate) static FORCE_COLLISIONS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static FIND_HEAD_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn hash_of(s: &[u32]) -> u64 {
    #[cfg(test)]
    if FORCE_COLLISIONS.with(|c| c.get()) {
        return 0;
    }
    let mut h = FxHasher::default();
    h.write_usize(s.len());
    for &x in s {
        h.write_u32(x);
    }
    h.finish()
}

impl Arena {
    fn clear(&mut self) {
        *self = Arena::default();
    }

    fn len(&self) -> usize {
        self.off.len()
    }

    fn get(&self, i: u32) -> &[u32] {
        let lo = self.off[i as usize] as usize;
        let hi = self
            .off
            .get(i as usize + 1)
            .map_or(self.data.len(), |&h| h as usize);
        &self.data[lo..hi]
    }

    fn find(&self, s: &[u32]) -> Option<u32> {
        let mut i = *self.head.get(&hash_of(s))?;
        while i != UNSET {
            #[cfg(test)]
            if FIND_HEAD_ONLY.with(|c| c.get()) {
                return Some(i);
            }
            if self.get(i) == s {
                return Some(i);
            }
            i = self.next[i as usize];
        }
        None
    }

    /// `None` when the pool would pass 32-bit offsets.
    fn push(&mut self, s: &[u32]) -> Option<u32> {
        if self.data.len() + s.len() >= u32::MAX as usize || self.off.len() >= UNSET as usize - 1 {
            return None;
        }
        let id = self.off.len() as u32;
        self.off.push(self.data.len() as u32);
        self.data.extend_from_slice(s);
        let prev = self.head.insert(hash_of(s), id).unwrap_or(UNSET);
        self.next.push(prev);
        Some(id)
    }
}

#[derive(Default)]
struct Facts {
    can_read: Vec<Vec<bool>>,
    silent: Vec<Vec<bool>>,
}

type TokenMoves = Box<[(Token, u32)]>;
type Move = (Vec<(usize, u32)>, Option<Token>);

/// A lazy memoised DFA over the edit-0 product of `layers`. One per thread; reuse it across words.
pub struct Screen<'a> {
    layers: &'a [&'a dyn Layer],
    l: usize,
    universe: usize,
    refusal: Option<ScreenReason>,
    scr: Vec<LayerScratch>,
    caps: ScreenCaps,
    prune: bool,
    facts: Facts,
    tuples: Arena,
    tup_final: Vec<bool>,
    eps_succ: Vec<Option<Box<[u32]>>>,
    chr_succ: Vec<Option<TokenMoves>>,
    dstates: Arena,
    accepting: Vec<bool>,
    rows: Vec<u32>,
    start: u32,
    bytes: u64,
    steps: u64,
    stats: ScreenStats,
    #[cfg(test)]
    pub(crate) mutation: Option<Mutation>,
}

impl<'a> Screen<'a> {
    pub fn new(layers: &'a [&'a dyn Layer], caps: ScreenCaps) -> Self {
        let l = layers.len();
        let mut me = Screen {
            layers,
            l,
            universe: layers.first().map_or(0, |x| x.universe() as usize),
            refusal: None,
            scr: (0..l).map(|_| LayerScratch::default()).collect(),
            caps,
            prune: true,
            facts: Facts::default(),
            tuples: Arena::default(),
            tup_final: Vec::new(),
            eps_succ: Vec::new(),
            chr_succ: Vec::new(),
            dstates: Arena::default(),
            accepting: Vec::new(),
            rows: Vec::new(),
            start: UNSET,
            bytes: 0,
            steps: 0,
            stats: ScreenStats::default(),
            #[cfg(test)]
            mutation: None,
        };
        me.refusal = me.admit();
        if me.refusal.is_none() {
            me.analyse();
        }
        me
    }

    /// Turn the word-independent pruning off (it only shrinks states; answers do not change).
    pub fn without_pruning(mut self) -> Self {
        self.prune = false;
        self
    }

    /// Why every word is `Undecided`, if the layers are not supported.
    pub fn refusal(&self) -> Option<ScreenReason> {
        self.refusal
    }

    pub fn stats(&self) -> ScreenStats {
        ScreenStats {
            dstates: self.dstates.len(),
            tuples: self.tuples.len(),
            bytes: self.bytes,
            ..self.stats
        }
    }

    fn admit(&self) -> Option<ScreenReason> {
        if self.l == 0 {
            return Some(ScreenReason::NoLayers);
        }
        if self
            .layers
            .iter()
            .any(|x| x.universe() as usize != self.universe)
        {
            return Some(ScreenReason::AlphabetMismatch);
        }
        if self.layers.iter().any(|x| !x.is_eager()) {
            return Some(ScreenReason::LazyLayer);
        }
        if self.layers.iter().any(|x| x.has_edits()) {
            return Some(ScreenReason::EditLayer);
        }
        None
    }

    /// Word-independent per-layer facts: `can_read[k][s]`, `silent[k][s]` (see the module docs).
    fn analyse(&mut self) {
        for k in 0..self.l {
            let layer: &'a dyn Layer = self.layers[k];
            let st0 = layer.start(&mut self.scr[k]);
            let mut ids: FxHashMap<u32, usize> = FxHashMap::default();
            let mut order = vec![st0];
            ids.insert(st0, 0);
            let mut direct = Vec::new();
            let mut fin = Vec::new();
            let mut edges: Vec<(usize, usize, bool)> = Vec::new();
            let mut i = 0;
            while i < order.len() {
                let s = order[i];
                let mut all: Vec<Arc<'a>> = Vec::new();
                layer.arcs_free(&mut self.scr[k], s, &mut |a| all.push(a));
                let mut eps_arcs = 0usize;
                layer.arcs_from(&mut self.scr[k], s, None, &mut |_| eps_arcs += 1);
                direct.push(all.len() > eps_arcs);
                fin.push(layer.is_final(&self.scr[k], s));
                for a in all {
                    let n = *ids.entry(a.to).or_insert_with(|| {
                        order.push(a.to);
                        order.len() - 1
                    });
                    edges.push((i, n, a.output.is_none()));
                }
                i += 1;
            }
            edges.sort_unstable();
            edges.dedup();
            let n = order.len();
            let mut rev_any: Vec<Vec<usize>> = vec![Vec::new(); n];
            let mut rev_silent: Vec<Vec<usize>> = vec![Vec::new(); n];
            for &(f, t, silent_out) in &edges {
                rev_any[t].push(f);
                if silent_out {
                    rev_silent[t].push(f);
                }
            }
            let spread = |mut mark: Vec<bool>, rev: &[Vec<usize>]| -> Vec<bool> {
                let mut stack: Vec<usize> = (0..n).filter(|&i| mark[i]).collect();
                while let Some(t) = stack.pop() {
                    for &f in &rev[t] {
                        if !mark[f] {
                            mark[f] = true;
                            stack.push(f);
                        }
                    }
                }
                mark
            };
            let rd = spread(direct, &rev_any);
            let sl = spread(fin, &rev_silent);
            let maxid = order.iter().copied().max().unwrap_or(0) as usize + 1;
            let mut cr = vec![true; maxid];
            let mut si = vec![true; maxid];
            for (idx, &sid) in order.iter().enumerate() {
                cr[sid as usize] = rd[idx];
                si[sid as usize] = sl[idx];
            }
            self.facts.can_read.push(cr);
            self.facts.silent.push(si);
        }
    }

    fn dead(&self, q: &[u32]) -> bool {
        if !self.prune {
            return false;
        }
        #[cfg(test)]
        let ignore_silent = self.mutation == Some(Mutation::PruneIgnoresSilent);
        #[cfg(not(test))]
        let ignore_silent = false;
        #[cfg(test)]
        let wrong_layer = self.mutation == Some(Mutation::PruneWrongLayer);
        #[cfg(not(test))]
        let wrong_layer = false;
        (1..self.l).any(|k| {
            let read_layer = if wrong_layer { k - 1 } else { k };
            let cannot_read = !self.facts.can_read[read_layer]
                .get(q[read_layer] as usize)
                .copied()
                .unwrap_or(true);
            let cannot_finish_silently = !self.facts.silent[k - 1]
                .get(q[k - 1] as usize)
                .copied()
                .unwrap_or(true);
            cannot_read && (ignore_silent || cannot_finish_silently)
        })
    }

    fn step_cost(&mut self, n: u64) -> Result<(), Overflow> {
        self.steps = self.steps.saturating_add(n);
        if self.steps > self.caps.max_steps {
            return Err(Overflow(ScreenReason::StepCap));
        }
        Ok(())
    }

    fn charge(&mut self, n: u64) -> Result<(), Overflow> {
        if self.bytes.saturating_add(n) > self.caps.max_bytes {
            return Err(Overflow(ScreenReason::ByteCap));
        }
        self.bytes += n;
        Ok(())
    }

    /// Drop every memoised table; the start state is rebuilt on the next word.
    fn flush(&mut self) {
        self.tuples.clear();
        self.tup_final = Vec::new();
        self.eps_succ = Vec::new();
        self.chr_succ = Vec::new();
        self.dstates.clear();
        self.accepting = Vec::new();
        self.rows = Vec::new();
        self.bytes = 0;
        self.start = UNSET;
        self.stats.flushes += 1;
    }

    /// The dead state and the start state, if they fit the caps.
    fn ensure_start(&mut self) -> Result<(), Overflow> {
        if self.start != UNSET {
            return Ok(());
        }
        self.new_dstate(&[])?; // DEAD = 0
        let st: Vec<u32> = (0..self.l)
            .map(|k| self.layers[k].start(&mut self.scr[k]))
            .collect();
        let t0 = self.intern_tuple(&st)?;
        self.start = self.closure(vec![t0])?;
        Ok(())
    }

    fn intern_tuple(&mut self, q: &[u32]) -> Result<u32, Overflow> {
        if let Some(id) = self.tuples.find(q) {
            return Ok(id);
        }
        if self.tuples.len() >= self.caps.max_tuples {
            return Err(Overflow(ScreenReason::TupleCap));
        }
        self.charge(4 * self.l as u64 + 64)?;
        let fin = (0..self.l).all(|k| self.layers[k].is_final(&self.scr[k], q[k]));
        let id = self.tuples.push(q).ok_or(Overflow(ScreenReason::ByteCap))?;
        self.tup_final.push(fin);
        self.eps_succ.push(None);
        self.chr_succ.push(None);
        Ok(id)
    }

    fn follow(
        &mut self,
        q: &[u32],
        l: usize,
        arc: Arc<'a>,
        changed: &mut Vec<(usize, u32)>,
        out: &mut Vec<Move>,
    ) -> Result<(), Overflow> {
        self.step_cost(1)?;
        if arc.edits != 0 {
            return Ok(());
        }
        changed.push((l, arc.to));
        match arc.output {
            None => out.push((changed.clone(), None)),
            Some(t) if l + 1 == self.l => out.push((changed.clone(), Some(t))),
            Some(t) => {
                let layer: &'a dyn Layer = self.layers[l + 1];
                let mut next: Vec<Arc<'a>> = Vec::new();
                layer.arcs_from(&mut self.scr[l + 1], q[l + 1], Some(t), &mut |a| {
                    next.push(a)
                });
                for a in next {
                    if let Err(e) = self.follow(q, l + 1, a, changed, out) {
                        changed.pop();
                        return Err(e);
                    }
                }
            }
        }
        changed.pop();
        Ok(())
    }

    fn moves(&mut self, q: &[u32]) -> Result<Vec<Move>, Overflow> {
        let mut out = Vec::new();
        for l in 0..self.l {
            let layer: &'a dyn Layer = self.layers[l];
            let mut first: Vec<Arc<'a>> = Vec::new();
            if l == 0 {
                layer.arcs_free(&mut self.scr[l], q[l], &mut |a| first.push(a));
            } else {
                layer.arcs_from(&mut self.scr[l], q[l], None, &mut |a| first.push(a));
            }
            for a in first {
                let mut ch = Vec::new();
                self.follow(q, l, a, &mut ch, &mut out)?;
            }
        }
        Ok(out)
    }

    fn ensure_moves(&mut self, t: u32) -> Result<(), Overflow> {
        if self.eps_succ[t as usize].is_some() {
            return Ok(());
        }
        let q: Vec<u32> = self.tuples.get(t).to_vec();
        let mv = self.moves(&q)?;
        let mut eps = Vec::new();
        let mut chr = Vec::new();
        for (changed, tok) in mv {
            let mut nq = q.clone();
            for (ly, s) in changed {
                nq[ly] = s;
            }
            if self.dead(&nq) {
                self.stats.pruned_tuples += 1;
                continue;
            }
            let id = self.intern_tuple(&nq)?;
            match tok {
                None => eps.push(id),
                Some(c) => chr.push((c, id)),
            }
        }
        eps.sort_unstable();
        eps.dedup();
        chr.sort_unstable();
        chr.dedup();
        self.charge(32 + 4 * eps.len() as u64 + 8 * chr.len() as u64)?;
        self.eps_succ[t as usize] = Some(eps.into());
        self.chr_succ[t as usize] = Some(chr.into());
        Ok(())
    }

    fn closure(&mut self, mut set: Vec<u32>) -> Result<u32, Overflow> {
        set.sort_unstable();
        set.dedup();
        let mut seen: rustc_hash::FxHashSet<u32> = set.iter().copied().collect();
        let mut i = 0;
        while i < set.len() {
            let t = set[i];
            i += 1;
            self.ensure_moves(t)?;
            let n = self.eps_succ[t as usize].as_ref().map_or(0, |s| s.len());
            for j in 0..n {
                let s = self.eps_succ[t as usize].as_ref().unwrap()[j];
                if seen.insert(s) {
                    set.push(s);
                }
            }
        }
        set.sort_unstable();
        if let Some(d) = self.dstates.find(&set) {
            return Ok(d);
        }
        self.new_dstate(&set)
    }

    fn new_dstate(&mut self, set: &[u32]) -> Result<u32, Overflow> {
        if self.dstates.len() >= self.caps.max_dstates {
            return Err(Overflow(ScreenReason::StateCap));
        }
        self.charge(4 * set.len() as u64 + 4 * self.universe as u64 + 64)?;
        let acc = set.iter().any(|&t| self.tup_final[t as usize]);
        let id = self
            .dstates
            .push(set)
            .ok_or(Overflow(ScreenReason::ByteCap))?;
        self.accepting.push(acc);
        self.rows.extend(std::iter::repeat_n(UNSET, self.universe));
        Ok(id)
    }

    fn step(&mut self, d: u32, c: Token) -> Result<u32, Overflow> {
        let set: Vec<u32> = self.dstates.get(d).to_vec();
        let mut v: Vec<u32> = Vec::new();
        for &t in &set {
            self.ensure_moves(t)?;
            let cs = self.chr_succ[t as usize].as_ref().unwrap();
            let lo = cs.partition_point(|&(k, _)| k < c);
            for &(k, to) in &cs[lo..] {
                if k != c {
                    break;
                }
                v.push(to);
            }
        }
        let n = if v.is_empty() { DEAD } else { self.closure(v)? };
        self.rows[d as usize * self.universe + c as usize] = n;
        Ok(n)
    }

    fn over_half_cap(&self) -> bool {
        self.bytes > self.caps.max_bytes / 2
            || self.dstates.len() > self.caps.max_dstates / 2
            || self.tuples.len() > self.caps.max_tuples / 2
    }

    fn walk(&mut self, word: &[Token]) -> Result<bool, Overflow> {
        self.ensure_start()?;
        let mut s = self.start;
        for &c in word {
            if s == DEAD {
                return Ok(false);
            }
            let n = self.rows[s as usize * self.universe + c as usize];
            s = if n != UNSET { n } else { self.step(s, c)? };
        }
        Ok(self.accepting[s as usize])
    }

    /// Does the edit-0 product accept `word`? `Undecided` whenever that cannot be proved.
    pub fn screen(&mut self, word: &[Token]) -> Screened {
        let answer = self.screen_inner(word);
        match answer {
            Screened::Yes => self.stats.yes += 1,
            Screened::No => self.stats.no += 1,
            Screened::Undecided(_) => self.stats.undecided += 1,
        }
        answer
    }

    fn screen_inner(&mut self, word: &[Token]) -> Screened {
        if let Some(r) = self.refusal {
            return Screened::Undecided(r);
        }
        if word.iter().any(|&c| c as usize >= self.universe) {
            return Screened::Undecided(ScreenReason::TokenOutsideAlphabet);
        }
        if self.over_half_cap() {
            self.flush();
        }
        self.steps = 0;
        match self.walk(word) {
            Ok(true) => Screened::Yes,
            Ok(false) => Screened::No,
            Err(Overflow(reason)) => {
                // a step overrun leaves consistent tables; a memory overrun frees them
                if reason != ScreenReason::StepCap {
                    self.flush();
                }
                #[cfg(test)]
                if self.mutation == Some(Mutation::CapAnswersNo) {
                    return Screened::No;
                }
                Screened::Undecided(reason)
            }
        }
    }
}
