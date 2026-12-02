//! Layers reduced for the yes/no screen: determinised, trimmed and minimised once per grammar.
//!
//! The screen's DFA state is a set of layer tuples, so redundant states inside one layer multiply
//! into the tuple count. The raw layers are unreduced NFAs (Swahili's Lex has 11,294 states, its
//! zone 0 2,318 of which about 37 are distinct). [`ScreenLayers`] replaces each layer, once, by an
//! equivalent smaller one.
//!
//! # What is preserved
//!
//! A layer is read as an automaton over the alphabet of `(input, output)` pairs, where an
//! epsilon input and an epsilon output are ordinary symbols (`NOSYM`). Class arcs are expanded to
//! one pair per member token; `Same` and `Image` outputs are resolved to the token they write.
//! Determinising that automaton, dropping states that reach no final state and merging states
//! with the same future (Moore refinement) preserves the set of accepted pair strings exactly,
//! epsilon pairs included, so the position of every epsilon move relative to every token move is
//! unchanged. The screen's product only consults the layer's pair-string language (finer than its
//! relation), so its answers are identical, not merely a superset. Tags and weights are dropped;
//! the screen never reads them.
//! A layer with an edit arc is left raw, so the screen's `EditLayer` refusal still fires.
//!
//! # Caps and fallback
//!
//! The subset construction can blow up on a nondeterministic layer, so it stops at
//! [`ReduceCaps::max_states`] states, [`ReduceCaps::max_arcs`] arcs or [`ReduceCaps::max_subset_work`]
//! stored members plus scanned member arcs (each subset is stored once). Past a cap the layer falls
//! back to its quotient by strong bisimulation (no determinising, so no blow-up), bounded by
//! [`ReduceCaps::max_work`]; past that, or when the quotient removes no state, to the raw layer.
//! Every rung accepts the same pair strings.
//!
//! # Composed runs
//!
//! [`ScreenLayers::build`] then composes each maximal run of adjacent determinised layers that
//! write no tags into one layer, left to right, and reduces after every step. The screen reads the
//! relation of the whole stack, so replacing a run by its composition changes no answer, and the
//! many two-state layers of a grammar stop multiplying into the tuple width. Epsilon moves are
//! sequenced by a one-bit filter (Mohri, Pereira and Riley 2002): between two matched moves every
//! move of the first layer that writes nothing precedes every move of the second that reads
//! nothing. A step past a compose cap ([`ReduceCaps::max_compose_states`] and its siblings) ends
//! the run, the layers composed so far are kept and the layer that did not fit starts the next
//! run. Zero caps compose nothing. Tagged layers stay apart because the analysis probe reads their
//! tags; layers with edit arcs and raw layers stay apart too.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

mod compose;

use super::{Arc, Input, Layer, LayerScratch, NfaLayer, StateId, Tag, Token};

/// "No token": an epsilon input or an epsilon output in a pair arc.
const NOSYM: u32 = u32::MAX;

#[cfg(test)]
thread_local! {
    /// Determinisations started on this thread: a test seam for "no layer is determinised twice".
    pub(crate) static MINIMAL_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

static NO_TAGS: [Tag; 0] = [];

type Pair = (u32, u32, u32);

/// Bounds on the reduction of one layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReduceCaps {
    /// Subset-construction states.
    pub max_states: usize,
    /// Pair arcs, counted for the expanded source and for the subset automaton.
    pub max_arcs: usize,
    /// Signature entries the bisimulation quotient may build, summed over its rounds.
    pub max_work: u64,
    /// Subset construction work: members stored in subsets plus member arcs scanned, summed.
    pub max_subset_work: u64,
    /// States of a composed layer before it is reduced. Zero turns composition off.
    pub max_compose_states: usize,
    /// Pair arcs of a composed layer before it is reduced.
    pub max_compose_arcs: usize,
    /// Composition work: arcs of the first operand scanned plus matching arcs of the second.
    pub max_compose_work: u64,
}

impl Default for ReduceCaps {
    fn default() -> Self {
        ReduceCaps {
            max_states: 1_000_000,
            max_arcs: 20_000_000,
            max_work: 400_000_000,
            max_subset_work: 100_000_000,
            max_compose_states: 50_000,
            max_compose_arcs: 500_000,
            max_compose_work: 50_000_000,
        }
    }
}

/// Which form a layer took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduction {
    /// Determinised, trimmed and minimised over the pair alphabet.
    Minimal,
    /// The strong-bisimulation quotient: the subset construction passed a cap.
    Quotient,
    /// The layer itself: both reductions passed a cap, gained nothing, or the layer has edit arcs.
    Raw,
}

/// A mutation a test turns on to prove the equivalence check can go red. Never set outside tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum ReduceMutation {
    /// A subset is final when its first member is, not when any member is.
    FinalFromFirstMember,
    /// Moore refinement stops after the first round: states that differ later are merged.
    StopRefinementEarly,
    /// The quotient ignores outputs when it compares states.
    QuotientIgnoresOutput,
    /// Epsilon-input pairs are lost when the layer is expanded to pair arcs.
    DropEpsilonInput,
    /// The quotient layer reads a block id as a raw state id when it asks whether a state is final.
    QuotientFinalFromBlockId,
    /// A composed layer is final when its first operand is, not when both are.
    ComposeFinalsFromFirstOnly,
    /// The first operand's moves that write nothing are dropped from a composition.
    ComposeSkipsEpsilonOutput,
    /// A second-operand move that reads nothing is forbidden after a first-operand move that writes nothing.
    ComposeBlocksEpsilonInputAfterEpsilonOutput,
    /// A layer that writes tags may join a composed run.
    ComposeAdmitsTaggedLayer,
}

type Mutation = Option<ReduceMutation>;

fn mutated(have: Mutation, want: ReduceMutation) -> bool {
    cfg!(test) && have == Some(want)
}

/// A determinised, trimmed, minimised layer over the pair alphabet. No tags, no weights, no edits.
#[derive(Clone, Debug)]
pub struct TableLayer {
    universe: u32,
    start: u32,
    finals: Vec<bool>,
    /// Per state, arcs sorted by `(input, output, to)`; `NOSYM` is an epsilon input or output.
    arcs: Vec<Vec<Pair>>,
    /// Per state, the distinct `(output, to)` of its arcs: what `arcs_free` emits, once each.
    free: Vec<Vec<(u32, u32)>>,
}

impl TableLayer {
    fn new(universe: u32, start: u32, finals: Vec<bool>, arcs: Vec<Vec<Pair>>) -> Self {
        let free = arcs
            .iter()
            .map(|v| {
                let mut f: Vec<(u32, u32)> = v.iter().map(|&(_, b, t)| (b, t)).collect();
                f.sort_unstable();
                f.dedup();
                f
            })
            .collect();
        TableLayer {
            universe,
            start,
            finals,
            arcs,
            free,
        }
    }

    pub fn state_count(&self) -> usize {
        self.finals.len()
    }

    pub fn arc_count(&self) -> usize {
        self.arcs.iter().map(Vec::len).sum()
    }

    /// Accepted pair strings up to `max_len` pairs, `NOSYM` for epsilon: a test oracle.
    #[cfg(test)]
    pub(crate) fn pair_strings(
        &self,
        max_len: usize,
    ) -> std::collections::BTreeSet<Vec<(u32, u32)>> {
        walk_strings(
            max_len,
            self.start,
            |s| self.finals[s as usize],
            |s| self.arcs[s as usize].clone(),
        )
    }
}

/// The quotient of an [`NfaLayer`] by strong bisimulation, tags and weights ignored.
#[derive(Debug)]
pub struct QuotientLayer<'l> {
    inner: &'l NfaLayer,
    block: Vec<u32>,
    rep: Vec<u32>,
    mutation: Mutation,
}

impl QuotientLayer<'_> {
    pub fn state_count(&self) -> usize {
        self.rep.len()
    }
}

/// One layer in the form the screen reads.
#[derive(Debug)]
pub enum ReducedLayer<'l> {
    Minimal(TableLayer),
    Quotient(QuotientLayer<'l>),
    Raw(&'l NfaLayer),
}

impl ReducedLayer<'_> {
    pub fn reduction(&self) -> Reduction {
        match self {
            ReducedLayer::Minimal(_) => Reduction::Minimal,
            ReducedLayer::Quotient(_) => Reduction::Quotient,
            ReducedLayer::Raw(_) => Reduction::Raw,
        }
    }

    pub fn state_count(&self) -> usize {
        match self {
            ReducedLayer::Minimal(t) => t.state_count(),
            ReducedLayer::Quotient(q) => q.state_count(),
            ReducedLayer::Raw(n) => n.state_count(),
        }
    }

    #[cfg(test)]
    pub(crate) fn pair_strings(
        &self,
        max_len: usize,
    ) -> std::collections::BTreeSet<Vec<(u32, u32)>> {
        match self {
            ReducedLayer::Minimal(t) => t.pair_strings(max_len),
            ReducedLayer::Quotient(q) => q.inner.raw_pair_strings(max_len, Some(&q.block)),
            ReducedLayer::Raw(n) => n.raw_pair_strings(max_len, None),
        }
    }
}

/// The layers of one grammar, reduced once, for the screen to borrow through [`ScreenLayers::refs`].
#[derive(Debug)]
pub struct ScreenLayers<'l> {
    layers: Vec<ReducedLayer<'l>>,
    /// Source layer ranges (first, last) that were composed into one layer, in layer order.
    composed: Vec<(usize, usize)>,
}

impl<'l> ScreenLayers<'l> {
    /// Reduce every layer, then compose each maximal run of adjacent untagged layers into one.
    pub fn build(layers: &'l [NfaLayer], caps: ReduceCaps) -> Self {
        Self::build_with(layers, caps, None, true)
    }

    /// Reduce every layer and compose nothing: one reduced layer per source layer.
    pub fn build_per_layer(layers: &'l [NfaLayer], caps: ReduceCaps) -> Self {
        Self::build_with(layers, caps, None, false)
    }

    #[cfg(test)]
    pub(crate) fn build_mutated(
        layers: &'l [NfaLayer],
        caps: ReduceCaps,
        mutation: Mutation,
    ) -> Self {
        Self::build_with(layers, caps, mutation, false)
    }

    #[cfg(test)]
    pub(crate) fn build_composed_mutated(
        layers: &'l [NfaLayer],
        caps: ReduceCaps,
        mutation: Mutation,
    ) -> Self {
        Self::build_with(layers, caps, mutation, true)
    }

    fn build_with(
        layers: &'l [NfaLayer],
        caps: ReduceCaps,
        mutation: Mutation,
        compose: bool,
    ) -> Self {
        let (reduced, mut rejected): (Vec<ReducedLayer<'l>>, Vec<Option<TableLayer>>) = layers
            .iter()
            .map(|l| l.reduced_keeping_rejected(caps, mutation))
            .unzip();
        if !compose {
            return ScreenLayers {
                layers: reduced,
                composed: Vec::new(),
            };
        }
        let admit_tagged = mutated(mutation, ReduceMutation::ComposeAdmitsTaggedLayer);
        // A layer the size allowance refused may join a run; one that hit a cap has no table.
        let extra: Vec<Option<TableLayer>> = layers
            .iter()
            .zip(rejected.iter_mut())
            .map(|(n, t)| {
                if n.has_edits || (!admit_tagged && n.writes_tags()) {
                    None
                } else {
                    t.take()
                }
            })
            .collect();
        let table = |i: usize, slots: &[Option<ReducedLayer<'l>>]| -> bool {
            matches!(slots[i], Some(ReducedLayer::Minimal(_))) || extra[i].is_some()
        };
        let mut slots: Vec<Option<ReducedLayer<'l>>> = reduced.into_iter().map(Some).collect();
        let eligible: Vec<bool> = (0..slots.len())
            .map(|i| {
                let tagged = !admit_tagged && layers[i].writes_tags();
                !tagged && !layers[i].has_edits && table(i, &slots)
            })
            .collect();
        let tbl = |i: usize, slots: &[Option<ReducedLayer<'l>>]| -> Option<TableLayer> {
            match &slots[i] {
                Some(ReducedLayer::Minimal(t)) => Some(t.clone()),
                _ => extra[i].clone(),
            }
        };
        let mut out = Vec::with_capacity(slots.len());
        let mut composed = Vec::new();
        let mut i = 0;
        while i < slots.len() {
            let mut acc: Option<TableLayer> = None;
            let mut end = i;
            while eligible[i] && end + 1 < slots.len() && eligible[end + 1] {
                let next = match (&acc, tbl(end + 1, &slots)) {
                    (Some(a), Some(b)) => a.compose(&b, caps, mutation),
                    (None, Some(b)) => tbl(i, &slots).and_then(|a| a.compose(&b, caps, mutation)),
                    _ => None,
                };
                match next {
                    Some(t) => {
                        acc = Some(t);
                        end += 1;
                    }
                    None => break,
                }
            }
            match acc {
                Some(t) => {
                    out.push(ReducedLayer::Minimal(t));
                    composed.push((i, end));
                }
                None => out.extend(slots[i].take()),
            }
            i = end + 1;
        }
        ScreenLayers {
            layers: out,
            composed,
        }
    }

    pub fn layers(&self) -> &[ReducedLayer<'l>] {
        &self.layers
    }

    /// The (first, last) source layer of every composed run, in layer order.
    pub fn composed_runs(&self) -> &[(usize, usize)] {
        &self.composed
    }

    pub fn refs(&self) -> Vec<&dyn Layer> {
        self.layers.iter().map(|l| l as &dyn Layer).collect()
    }
}

/// Largest minimal layer that still replaces a raw one: a few extra states, never a blow-up.
fn minimal_state_allowance(raw: usize) -> usize {
    raw.saturating_mul(2).saturating_add(16)
}

impl NfaLayer {
    /// The cheapest equivalent form of this layer for the screen (see the module docs).
    pub fn reduced(&self, caps: ReduceCaps) -> ReducedLayer<'_> {
        self.reduced_with(caps, None)
    }

    fn reduced_with(&self, caps: ReduceCaps, mutation: Mutation) -> ReducedLayer<'_> {
        self.reduced_keeping_rejected(caps, mutation).0
    }

    /// [`Self::reduced_with`], plus the minimal table when the size allowance (not a cap) refused it.
    fn reduced_keeping_rejected(
        &self,
        caps: ReduceCaps,
        mutation: Mutation,
    ) -> (ReducedLayer<'_>, Option<TableLayer>) {
        if self.has_edits {
            return (ReducedLayer::Raw(self), None);
        }
        let mut rejected = None;
        if let Some(t) = self.minimal(caps, mutation) {
            if t.state_count() <= minimal_state_allowance(self.state_count()) {
                return (ReducedLayer::Minimal(t), None);
            }
            rejected = Some(t);
        }
        if let Some(q) = self.quotient(caps, mutation) {
            if q.state_count() < self.state_count() {
                return (ReducedLayer::Quotient(q), rejected);
            }
        }
        (ReducedLayer::Raw(self), rejected)
    }

    /// True when some arc writes a tag.
    fn writes_tags(&self) -> bool {
        self.arcs.iter().any(|a| !a.tags.is_empty())
    }

    /// Sorted, deduplicated pair arcs of state `i`; `None` on an unmapped image (it would read as epsilon).
    fn pair_arcs(&self, i: usize) -> Option<Vec<Pair>> {
        let st = &self.states[i];
        let mut v = Vec::new();
        let out = |a: &super::TableArc, t: u32| match self.output_for(a, t) {
            Some(NOSYM) => None,
            o => Some(o.unwrap_or(NOSYM)),
        };
        for &ai in &st.eps {
            let a = &self.arcs[ai as usize];
            v.push((NOSYM, out(a, 0)?, a.to));
        }
        for &(t, ai) in &st.toks {
            let a = &self.arcs[ai as usize];
            v.push((t, out(a, t)?, a.to));
        }
        for &ai in &st.classes {
            let a = &self.arcs[ai as usize];
            if let Input::Class(c) = a.input {
                for t in self.sets[c as usize].iter() {
                    v.push((t, out(a, t)?, a.to));
                }
            }
        }
        v.sort_unstable();
        v.dedup();
        Some(v)
    }

    /// Determinise over the pair alphabet, trim, minimise. `None` past a cap.
    fn minimal(&self, caps: ReduceCaps, mutation: Mutation) -> Option<TableLayer> {
        #[cfg(test)]
        MINIMAL_RUNS.with(|c| c.set(c.get() + 1));
        let mut src: Vec<Vec<Pair>> = Vec::with_capacity(self.states.len());
        for i in 0..self.states.len() {
            let mut v = self.pair_arcs(i)?;
            if mutated(mutation, ReduceMutation::DropEpsilonInput) {
                v.retain(|p| p.0 != NOSYM);
            }
            src.push(v);
        }
        let finals: Vec<bool> = self.states.iter().map(|s| s.is_final).collect();
        minimise_pairs(self.universe, self.start, src, &finals, caps, mutation)
    }

    /// The coarsest strong bisimulation, tags and weights ignored. `None` past `caps.max_work`.
    fn quotient(&self, caps: ReduceCaps, mutation: Mutation) -> Option<QuotientLayer<'_>> {
        let n = self.states.len();
        let mut work = 0u64;
        let mut room = caps.max_arcs;
        let mut src: Vec<Vec<Pair>> = Vec::with_capacity(n);
        for i in 0..n {
            let v = self.pair_arcs(i)?;
            room = room.checked_sub(v.len())?;
            src.push(v);
        }
        let mut block: Vec<u32> = self.states.iter().map(|s| u32::from(s.is_final)).collect();
        // the initial blocks, counted: a guess of two stops a refinement that splits a single block
        let mut count = block
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        loop {
            let mut sigs: Vec<(u32, Vec<Pair>)> = Vec::with_capacity(n);
            for i in 0..n {
                let mut v = src[i].clone();
                work += v.len() as u64 + 1;
                if work > caps.max_work {
                    return None;
                }
                for p in &mut v {
                    if mutated(mutation, ReduceMutation::QuotientIgnoresOutput) {
                        p.1 = NOSYM;
                    }
                    p.2 = block[p.2 as usize];
                }
                v.sort_unstable();
                v.dedup();
                sigs.push((block[i], v));
            }
            let mut ids: HashMap<&(u32, Vec<Pair>), u32> = HashMap::new();
            let mut next = Vec::with_capacity(n);
            for sig in &sigs {
                let fresh = ids.len() as u32;
                next.push(*ids.entry(sig).or_insert(fresh));
            }
            let c = ids.len();
            block = next;
            if c == count {
                break;
            }
            count = c;
        }
        let nblocks = block.iter().copied().max().map_or(0, |m| m as usize + 1);
        let mut rep = vec![u32::MAX; nblocks];
        for (s, &b) in block.iter().enumerate() {
            if rep[b as usize] == u32::MAX {
                rep[b as usize] = s as u32;
            }
        }
        Some(QuotientLayer {
            inner: self,
            block,
            rep,
            mutation,
        })
    }

    /// Accepted pair strings up to `max_len` pairs, walking the quotient when `block` is given.
    #[cfg(test)]
    pub(crate) fn raw_pair_strings(
        &self,
        max_len: usize,
        block: Option<&[u32]>,
    ) -> std::collections::BTreeSet<Vec<(u32, u32)>> {
        let map = |s: u32| block.map_or(s, |b| b[s as usize]);
        let rep: Vec<u32> = match block {
            Some(b) => {
                let mut r = vec![u32::MAX; b.iter().copied().max().map_or(0, |m| m as usize + 1)];
                for (s, &x) in b.iter().enumerate() {
                    if r[x as usize] == u32::MAX {
                        r[x as usize] = s as u32;
                    }
                }
                r
            }
            None => (0..self.states.len() as u32).collect(),
        };
        walk_strings(
            max_len,
            map(self.start),
            |s| self.states[rep[s as usize] as usize].is_final,
            |s| {
                self.pair_arcs(rep[s as usize] as usize)
                    .expect("test layers map every image")
                    .into_iter()
                    .map(|(a, b, t)| (a, b, map(t)))
                    .collect()
            },
        )
    }
}

#[cfg(test)]
fn walk_strings(
    max_len: usize,
    start: u32,
    is_final: impl Fn(u32) -> bool,
    arcs: impl Fn(u32) -> Vec<Pair>,
) -> std::collections::BTreeSet<Vec<(u32, u32)>> {
    let mut out = std::collections::BTreeSet::new();
    let mut frontier = vec![(start, Vec::new())];
    for _ in 0..=max_len {
        let mut next = Vec::new();
        for (s, path) in frontier {
            if is_final(s) {
                out.insert(path.clone());
            }
            for (a, b, t) in arcs(s) {
                let mut p = path.clone();
                p.push((a, b));
                next.push((t, p));
            }
        }
        frontier = next;
        if frontier.len() > 200_000 {
            break;
        }
    }
    out
}

/// States from which a final state is reachable.
fn live_states(arcs: &[Vec<Pair>], finals: &[bool]) -> Vec<bool> {
    let n = arcs.len();
    let mut rev: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (f, v) in arcs.iter().enumerate() {
        for &(_, _, t) in v {
            rev[t as usize].push(f as u32);
        }
    }
    let mut live = finals.to_vec();
    let mut stack: Vec<usize> = (0..n).filter(|&q| live[q]).collect();
    while let Some(t) = stack.pop() {
        for &f in &rev[t] {
            if !live[f as usize] {
                live[f as usize] = true;
                stack.push(f as usize);
            }
        }
    }
    live
}

/// Moore refinement of the live states: block ids and their count, in at most `max_rounds` rounds.
fn refine(
    arcs: &[Vec<Pair>],
    finals: &[bool],
    live: &[bool],
    max_rounds: usize,
) -> (Vec<u32>, usize) {
    let n = arcs.len();
    let mut block: Vec<u32> = (0..n)
        .map(|q| {
            if live[q] {
                u32::from(finals[q])
            } else {
                u32::MAX
            }
        })
        .collect();
    // the initial blocks, counted: a guess of two stops a refinement that splits a single block
    let mut count = block
        .iter()
        .filter(|&&b| b != u32::MAX)
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let mut rounds = 0usize;
    loop {
        let mut ids: HashMap<(u32, Vec<Pair>), u32> = HashMap::new();
        let mut next = vec![u32::MAX; n];
        for q in 0..n {
            if !live[q] {
                continue;
            }
            let sig: Vec<Pair> = arcs[q]
                .iter()
                .filter(|&&(_, _, t)| live[t as usize])
                .map(|&(a, b, t)| (a, b, block[t as usize]))
                .collect();
            let fresh = ids.len() as u32;
            next[q] = *ids.entry((block[q], sig)).or_insert(fresh);
        }
        let c = ids.len();
        block = next;
        rounds += 1;
        if c == count || rounds >= max_rounds {
            count = c;
            break;
        }
        count = c;
    }
    (block, count)
}

/// Determinise a pair automaton, trim it and merge states with the same future. `None` past a cap.
fn minimise_pairs(
    universe: u32,
    nfa_start: u32,
    src: Vec<Vec<Pair>>,
    nfa_finals: &[bool],
    caps: ReduceCaps,
    mutation: Mutation,
) -> Option<TableLayer> {
    let mut budget = caps.max_arcs;
    for row in &src {
        budget = budget.checked_sub(row.len())?;
    }
    let mut work = caps.max_subset_work;
    let start: Rc<[u32]> = Rc::from(vec![nfa_start]);
    let mut ids: HashMap<Rc<[u32]>, u32> = HashMap::new();
    let mut sets: Vec<Rc<[u32]>> = vec![Rc::clone(&start)];
    ids.insert(start, 0);
    work = work.checked_sub(1)?;
    let mut arcs: Vec<Vec<Pair>> = Vec::new();
    let mut i = 0;
    while i < sets.len() {
        let mut by: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
        for &q in sets[i].iter() {
            let row = &src[q as usize];
            work = work.checked_sub(row.len() as u64 + 1)?;
            for &(a, b, t) in row {
                by.entry((a, b)).or_default().push(t);
            }
        }
        let mut out = Vec::with_capacity(by.len());
        for ((a, b), mut ts) in by {
            ts.sort_unstable();
            ts.dedup();
            let n = match ids.get(ts.as_slice()) {
                Some(&n) => n,
                None => {
                    if sets.len() >= caps.max_states {
                        return None;
                    }
                    work = work.checked_sub(ts.len() as u64 + 1)?;
                    let n = sets.len() as u32;
                    let set: Rc<[u32]> = Rc::from(ts);
                    sets.push(Rc::clone(&set));
                    ids.insert(set, n);
                    n
                }
            };
            out.push((a, b, n));
        }
        budget = budget.checked_sub(out.len())?;
        arcs.push(out);
        i += 1;
    }
    let n = sets.len();
    let finals: Vec<bool> = sets
        .iter()
        .map(|s| {
            if mutated(mutation, ReduceMutation::FinalFromFirstMember) {
                return nfa_finals[s[0] as usize];
            }
            s.iter().any(|&q| nfa_finals[q as usize])
        })
        .collect();
    let live = live_states(&arcs, &finals);
    if !live[0] {
        // the empty relation: one non-final state with no arc
        return Some(TableLayer::new(universe, 0, vec![false], vec![Vec::new()]));
    }
    let (block, nblocks) = refine(
        &arcs,
        &finals,
        &live,
        if mutated(mutation, ReduceMutation::StopRefinementEarly) {
            1
        } else {
            usize::MAX
        },
    );
    let mut m_arcs: Vec<Vec<Pair>> = vec![Vec::new(); nblocks];
    let mut m_fin = vec![false; nblocks];
    let mut done = vec![false; nblocks];
    for q in 0..n {
        if !live[q] || done[block[q] as usize] {
            continue;
        }
        done[block[q] as usize] = true;
        m_fin[block[q] as usize] = finals[q];
        let mut v: Vec<Pair> = arcs[q]
            .iter()
            .filter(|&&(_, _, t)| live[t as usize])
            .map(|&(a, b, t)| (a, b, block[t as usize]))
            .collect();
        v.sort_unstable();
        v.dedup();
        m_arcs[block[q] as usize] = v;
    }
    Some(TableLayer::new(universe, block[0], m_fin, m_arcs))
}

fn emit<'a>(f: &mut dyn FnMut(Arc<'a>), to: StateId, output: u32) {
    f(Arc {
        to,
        output: if output == NOSYM { None } else { Some(output) },
        tags: &NO_TAGS,
        weight: 0,
        edits: 0,
    });
}

impl Layer for TableLayer {
    fn universe(&self) -> u32 {
        self.universe
    }

    fn is_eager(&self) -> bool {
        true
    }

    fn start(&self, _: &mut LayerScratch) -> StateId {
        self.start
    }

    fn is_final(&self, _: &LayerScratch, s: StateId) -> bool {
        self.finals[s as usize]
    }

    fn arcs_from<'a>(
        &'a self,
        _: &mut LayerScratch,
        s: StateId,
        input: Option<Token>,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        let v = &self.arcs[s as usize];
        let want = input.unwrap_or(NOSYM);
        let lo = v.partition_point(|&(a, _, _)| a < want);
        let mut steps = 0;
        for &(a, b, t) in &v[lo..] {
            if a != want {
                break;
            }
            steps += 1;
            emit(f, t, b);
        }
        steps
    }

    fn arcs_free<'a>(
        &'a self,
        _: &mut LayerScratch,
        s: StateId,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        let v = &self.free[s as usize];
        for &(b, t) in v {
            emit(f, t, b);
        }
        v.len() as u64
    }
}

impl Layer for QuotientLayer<'_> {
    fn universe(&self) -> u32 {
        self.inner.universe
    }

    fn is_eager(&self) -> bool {
        true
    }

    fn has_edits(&self) -> bool {
        self.inner.has_edits
    }

    fn start(&self, _: &mut LayerScratch) -> StateId {
        self.block[self.inner.start as usize]
    }

    fn is_final(&self, _: &LayerScratch, s: StateId) -> bool {
        if mutated(self.mutation, ReduceMutation::QuotientFinalFromBlockId) {
            return self.inner.states[s as usize].is_final;
        }
        self.inner.states[self.rep[s as usize] as usize].is_final
    }

    fn arcs_from<'a>(
        &'a self,
        sc: &mut LayerScratch,
        s: StateId,
        input: Option<Token>,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        let block = &self.block;
        self.inner
            .arcs_from(sc, self.rep[s as usize], input, &mut |mut a| {
                a.to = block[a.to as usize];
                f(a)
            })
    }

    fn arcs_free<'a>(
        &'a self,
        sc: &mut LayerScratch,
        s: StateId,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        let block = &self.block;
        self.inner
            .arcs_free(sc, self.rep[s as usize], &mut |mut a| {
                a.to = block[a.to as usize];
                f(a)
            })
    }
}

impl Layer for ReducedLayer<'_> {
    fn universe(&self) -> u32 {
        match self {
            ReducedLayer::Minimal(t) => t.universe(),
            ReducedLayer::Quotient(q) => q.universe(),
            ReducedLayer::Raw(n) => n.universe(),
        }
    }

    fn is_eager(&self) -> bool {
        true
    }

    fn has_edits(&self) -> bool {
        match self {
            ReducedLayer::Minimal(_) => false,
            ReducedLayer::Quotient(q) => q.has_edits(),
            ReducedLayer::Raw(n) => n.has_edits(),
        }
    }

    fn start(&self, sc: &mut LayerScratch) -> StateId {
        match self {
            ReducedLayer::Minimal(t) => t.start(sc),
            ReducedLayer::Quotient(q) => q.start(sc),
            ReducedLayer::Raw(n) => n.start(sc),
        }
    }

    fn is_final(&self, sc: &LayerScratch, s: StateId) -> bool {
        match self {
            ReducedLayer::Minimal(t) => t.is_final(sc, s),
            ReducedLayer::Quotient(q) => q.is_final(sc, s),
            ReducedLayer::Raw(n) => n.is_final(sc, s),
        }
    }

    fn arcs_from<'a>(
        &'a self,
        sc: &mut LayerScratch,
        s: StateId,
        input: Option<Token>,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        match self {
            ReducedLayer::Minimal(t) => t.arcs_from(sc, s, input, f),
            ReducedLayer::Quotient(q) => q.arcs_from(sc, s, input, f),
            ReducedLayer::Raw(n) => n.arcs_from(sc, s, input, f),
        }
    }

    fn arcs_free<'a>(
        &'a self,
        sc: &mut LayerScratch,
        s: StateId,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        match self {
            ReducedLayer::Minimal(t) => t.arcs_free(sc, s, f),
            ReducedLayer::Quotient(q) => q.arcs_free(sc, s, f),
            ReducedLayer::Raw(n) => n.arcs_free(sc, s, f),
        }
    }
}
