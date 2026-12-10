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
//! [`ScreenLayers::build`] reduces each distinct layer once (a [`LayerPool`]), then composes each
//! maximal run of adjacent minimal layers that have no edit arcs into one layer,
//! left to right, reducing after every step. A layer that writes tags joins like any other: the
//! reduced table has no tags and the screen reads none. A query pins its carrier layers, which stay
//! apart. The top layer, which the screen reads as a free input tape, and the layers of a repeated
//! block (a unit of at most `MAX_UNIT` layers whose tables repeat back to back more than three times,
//! the shape the screen's cycle detection skips) stay apart; a block of two or three copies composes. The screen reads the
//! relation of the whole stack, so replacing a run by its composition changes no answer, and the
//! many small phonology layers of a grammar stop costing one pre-image each. Epsilon moves are
//! sequenced by a one-bit filter (Mohri, Pereira and Riley 2002): between two matched moves every
//! move of the first layer that writes nothing precedes every move of the second that reads nothing.
//!
//! Composition runs over the order, the sequence of pool ids, and a composed run is itself put in the
//! pool, keyed by the layer it extends and the layer it adds. A run shared by several orders (the
//! carrier stacks of one query share every unmarked layer) is composed once; deduplicated layers stay
//! shared.
//!
//! A step ends the run, leaving the layers composed so far and starting the next run at the layer
//! that did not fit, when it passes a compose cap ([`ReduceCaps::max_compose_states`] and its
//! siblings) or when its table is more than [`ReduceCaps::compose_keep_percent`] per cent of the
//! layers it replaces, or when an input layer or the result has more than
//! [`ReduceCaps::compose_max_arcs_per_state`] arcs per state (dense tables, as in Amharic, grow
//! under composition without shortening the screen). A cap hit never gives an answer; it only
//! leaves layers separate. Zero compose states compose nothing ([`ScreenLayers::build_per_layer`] is that reference).

use std::collections::HashMap;
use std::rc::Rc;

use rustc_hash::FxHashMap;

mod compose;
mod labels;
mod nfa;
mod pieces;

pub(crate) use labels::LabelTable;
pub(crate) use nfa::{ReduceScratch, ReduceStop, TokenNfa};
pub(crate) use pieces::{SetArc, SetOut, NO_INPUT};

use super::{Arc, Input, Layer, LayerScratch, NfaLayer, Output, StateId, Tag, Token, NO_IMAGE};
use crate::{Interrupt, InterruptReason};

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
    /// A layer whose class arcs expand to more pairs than this skips the subset construction and is quotiented at set level, so its classes are never expanded.
    pub max_pair_expansion: u64,
    /// Signature entries the bisimulation quotient may build, summed over its rounds.
    pub max_work: u64,
    /// Subset construction work: members stored in subsets plus member arcs scanned, summed.
    pub max_subset_work: u64,
    /// States of a composed layer before it is reduced. Zero turns composition off.
    pub max_compose_states: usize,
    /// Pair arcs of a composed layer before it is reduced.
    pub max_compose_arcs: usize,
    /// Composition work: arcs scanned and pairs matched, summed over one step.
    pub max_compose_work: u64,
    /// A composition is kept only when its states plus arcs are at most this per cent of the
    /// layers it replaces.
    pub compose_keep_percent: usize,
    /// A step is refused when an input layer or its result has more arcs than this many per state.
    pub compose_max_arcs_per_state: usize,
}

impl Default for ReduceCaps {
    fn default() -> Self {
        ReduceCaps {
            max_states: 1_000_000,
            max_arcs: 20_000_000,
            max_pair_expansion: 4_000_000,
            max_work: 400_000_000,
            max_subset_work: 100_000_000,
            max_compose_states: 50_000,
            max_compose_arcs: 500_000,
            max_compose_work: 50_000_000,
            compose_keep_percent: 600,
            compose_max_arcs_per_state: 150,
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
    /// Epsilon removal on a token NFA forgets that a state reaching a final by epsilon is final.
    NfaEpsRemovalLosesFinal,
    /// The quotient of a token NFA starts from one block, so final and non-final states merge.
    NfaQuotientIgnoresFinals,
    /// Arcs of one set-level row merge whatever their targets.
    SetPiecesMergeIgnoresTarget,
    /// An image function's members are grouped by output and one group loses a member.
    SetImageGroupDropsMember,
    /// A union of set labels drops one of its tokens.
    SetUnionDropsToken,
    /// Two different set labels intern to one id when they have as many members.
    SetInternCollision,
    /// Arcs of a row merge into one arc whatever their targets.
    SetMergeIgnoresTarget,
    /// A composed layer is final when its first operand is, not when both are.
    ComposeFinalsFromFirstOnly,
    /// First-operand moves that write nothing are dropped from a composition.
    ComposeSkipsEpsilonOutput,
    /// After a first-operand move that writes nothing, second-operand moves that read nothing are blocked.
    ComposeBlocksEpsilonInputAfterEpsilonOutput,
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

/// Reduced layers interned by content: a layer equal to one already reduced is not reduced again.
#[derive(Debug)]
pub struct LayerPool<'l> {
    caps: ReduceCaps,
    mutation: Mutation,
    reduced: Vec<ReducedLayer<'l>>,
    seen: FxHashMap<u64, Vec<(&'l NfaLayer, usize)>>,
    /// Per id: whether the layer may join a composed run (minimal, no edit arcs; a tag-writing layer joins because the screen reads no tags).
    eligible: Vec<bool>,
    /// Per id: the table size of the source layers it replaces (its own size for a source layer).
    weight: Vec<usize>,
    /// Compositions already tried, by (layer extended, layer added); `None` when the step was refused.
    joined: FxHashMap<(usize, usize), Option<usize>>,
}

impl<'l> LayerPool<'l> {
    pub fn new(caps: ReduceCaps) -> Self {
        Self::with_mutation(caps, None)
    }

    fn with_mutation(caps: ReduceCaps, mutation: Mutation) -> Self {
        LayerPool {
            caps,
            mutation,
            reduced: Vec::new(),
            seen: FxHashMap::default(),
            eligible: Vec::new(),
            weight: Vec::new(),
            joined: FxHashMap::default(),
        }
    }

    /// The id of the reduced form of `layer`, reducing it only when no equal layer was interned.
    pub fn intern(&mut self, layer: &'l NfaLayer) -> usize {
        let slot = self.seen.entry(layer.shape_key()).or_default();
        if let Some(&(_, id)) = slot.iter().find(|(l, _)| *l == layer) {
            return id;
        }
        let id = self.reduced.len();
        let reduced = layer.reduced_with(self.caps, self.mutation);
        let table_size = match &reduced {
            ReducedLayer::Minimal(t) => Some(t.size()),
            _ => None,
        };
        self.eligible.push(table_size.is_some() && !layer.has_edits);
        self.weight.push(table_size.unwrap_or(0));
        self.reduced.push(reduced);
        slot.push((layer, id));
        id
    }

    pub fn layer(&self, id: usize) -> &ReducedLayer<'l> {
        &self.reduced[id]
    }

    /// How many distinct source layers were reduced (composed runs not counted).
    pub fn distinct(&self) -> usize {
        self.reduced.len() - self.joined.values().flatten().count()
    }
}

/// The layers of one grammar, one reduced layer per source layer (equal source layers share one),
/// for the screen to borrow through [`ScreenLayers::refs`].
#[derive(Debug)]
pub struct ScreenLayers<'l> {
    pool: LayerPool<'l>,
    order: Vec<usize>,
    /// Source layer ranges (first, last) that were composed into one layer, in layer order.
    composed: Vec<(usize, usize)>,
}

impl<'l> ScreenLayers<'l> {
    /// Reduce every distinct layer once, then compose each maximal run of adjacent layers.
    pub fn build(layers: &'l [NfaLayer], caps: ReduceCaps) -> Self {
        Self::build_with(layers, caps, None, Some(&[]))
    }

    /// Like [`ScreenLayers::build`], with the layers marked in `pinned` never composed: a query reads
    /// a carrier layer on its own. [`ScreenLayers::position`] maps a source index to the built one.
    pub fn build_pinned(layers: &'l [NfaLayer], caps: ReduceCaps, pinned: &[bool]) -> Self {
        Self::build_with(layers, caps, None, Some(pinned))
    }

    /// Reduce every distinct layer once and compose nothing.
    pub fn build_per_layer(layers: &'l [NfaLayer], caps: ReduceCaps) -> Self {
        Self::build_with(layers, caps, None, None)
    }

    /// [`Self::build`] that asks `interrupt` before each layer it reduces and stops with the reason, so a request's cancel or deadline waits for one layer's reduction at most.
    pub fn build_until(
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
        if let Some(reason) = interrupt.why() {
            return Err(reason);
        }
        let (order, composed) = pool.compose_order(&order, &[], interrupt)?;
        Ok(ScreenLayers {
            pool,
            order,
            composed,
        })
    }

    #[cfg(test)]
    pub(crate) fn build_mutated(
        layers: &'l [NfaLayer],
        caps: ReduceCaps,
        mutation: Mutation,
    ) -> Self {
        Self::build_with(layers, caps, mutation, None)
    }

    #[cfg(test)]
    pub(crate) fn build_composed_mutated(
        layers: &'l [NfaLayer],
        caps: ReduceCaps,
        mutation: Mutation,
    ) -> Self {
        Self::build_with(layers, caps, mutation, Some(&[]))
    }

    fn build_with(
        layers: &'l [NfaLayer],
        caps: ReduceCaps,
        mutation: Mutation,
        pinned: Option<&[bool]>,
    ) -> Self {
        let mut pool = LayerPool::with_mutation(caps, mutation);
        let order: Vec<usize> = layers.iter().map(|l| pool.intern(l)).collect();
        let Some(pinned) = pinned else {
            return ScreenLayers {
                pool,
                order,
                composed: Vec::new(),
            };
        };
        let (order, composed) = pool
            .compose_order(&order, pinned, &Interrupt::never())
            .expect("a build that never stops composes to the end");
        ScreenLayers {
            pool,
            order,
            composed,
        }
    }

    /// Where source layer `source` sits in the built stack: each composed run before it is one layer.
    /// A layer inside a run has no position of its own; pin the layers that must keep one.
    pub fn position(&self, source: usize) -> usize {
        let folded: usize = self
            .composed
            .iter()
            .filter(|&&(_, last)| last < source)
            .map(|&(first, last)| last - first)
            .sum();
        source - folded
    }

    /// Per built layer, the highest source layer it stands for.
    pub fn source_layers(&self) -> Vec<usize> {
        let mut tops = Vec::new();
        let mut s = 0;
        while s < self.order.len() + self.composed.iter().map(|&(f, l)| l - f).sum::<usize>() {
            match self.composed.iter().find(|&&(first, _)| first == s) {
                Some(&(_, last)) => {
                    tops.push(last);
                    s = last + 1;
                }
                None => {
                    tops.push(s);
                    s += 1;
                }
            }
        }
        tops
    }

    /// The (first, last) source layer of every composed run, in layer order.
    pub fn composed_runs(&self) -> &[(usize, usize)] {
        &self.composed
    }

    pub fn layers(&self) -> Vec<&ReducedLayer<'l>> {
        self.order.iter().map(|&i| self.pool.layer(i)).collect()
    }

    /// How many distinct layers were reduced.
    pub fn distinct(&self) -> usize {
        self.pool.distinct()
    }

    pub fn refs(&self) -> Vec<&dyn Layer> {
        self.order
            .iter()
            .map(|&i| self.pool.layer(i) as &dyn Layer)
            .collect()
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
        if self.has_edits {
            return ReducedLayer::Raw(self);
        }
        if self.pair_expansion() <= caps.max_pair_expansion {
            if let Some(t) = self.minimal(caps, mutation) {
                if t.state_count() <= minimal_state_allowance(self.state_count()) {
                    return ReducedLayer::Minimal(t);
                }
            }
        }
        if let Some(q) = self.quotient(caps, mutation) {
            if q.state_count() < self.state_count() {
                return ReducedLayer::Quotient(q);
            }
        }
        ReducedLayer::Raw(self)
    }

    /// Sorted, deduplicated pair arcs of state `i`; `None` on an unmapped image (it would read as epsilon).
    pub(crate) fn pair_arcs(&self, i: usize) -> Option<Vec<Pair>> {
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

    /// The label of class `c`: a token when it has one member, else an interned set.
    fn class_label(&self, c: u32, labels: &mut LabelTable) -> u32 {
        labels.acc_clear();
        labels.acc_add_words(self.sets[c as usize].words());
        labels.acc_finish()
    }

    /// Pairs the expansion of this layer holds before dedup: one per input token of every arc.
    pub(crate) fn pair_expansion(&self) -> u64 {
        self.arcs
            .iter()
            .map(|a| match a.input {
                Input::Class(c) => self.sets[c as usize].count(),
                _ => 1,
            })
            .sum()
    }

    /// Pushes the set-level arcs of state `i` onto `out`, unmerged, each standing for exactly the pairs [`Self::pair_arcs`] lists for it. `false` on an unmapped image (it would read as epsilon), as `pair_arcs` says `None`.
    pub(crate) fn set_arcs(
        &self,
        i: usize,
        labels: &mut LabelTable,
        out: &mut Vec<SetArc>,
    ) -> bool {
        let st = &self.states[i];
        for &ai in &st.eps {
            let a = &self.arcs[ai as usize];
            let o = match a.output {
                Output::Eps => SetOut::Eps,
                Output::Tok(x) => SetOut::Any(x),
                Output::Same | Output::Image(_) => continue,
            };
            out.push(SetArc {
                input: NO_INPUT,
                out: o,
                to: a.to,
            });
        }
        for &(t, ai) in &st.toks {
            let a = &self.arcs[ai as usize];
            let o = match a.output {
                Output::Eps => SetOut::Eps,
                Output::Tok(x) => SetOut::Any(x),
                Output::Same => SetOut::Any(t),
                Output::Image(k) => match self.images[k as usize][t as usize] {
                    NO_IMAGE => return false,
                    x => SetOut::Any(x),
                },
            };
            out.push(SetArc {
                input: t,
                out: o,
                to: a.to,
            });
        }
        for &ai in &st.classes {
            let a = &self.arcs[ai as usize];
            let Input::Class(c) = a.input else { continue };
            let input = self.class_label(c, labels);
            match a.output {
                Output::Eps => out.push(SetArc {
                    input,
                    out: SetOut::Eps,
                    to: a.to,
                }),
                Output::Tok(x) => out.push(SetArc {
                    input,
                    out: SetOut::Any(x),
                    to: a.to,
                }),
                Output::Same => out.push(SetArc {
                    input,
                    out: SetOut::Same,
                    to: a.to,
                }),
                Output::Image(k) => {
                    let image = &self.images[k as usize];
                    let mut by: Vec<(u32, u32)> = Vec::new();
                    for t in self.sets[c as usize].iter() {
                        if image[t as usize] == NO_IMAGE {
                            return false;
                        }
                        by.push((image[t as usize], t));
                    }
                    by.sort_unstable();
                    let mut r = 0;
                    while r < by.len() {
                        let mut e = r + 1;
                        while e < by.len() && by[e].0 == by[r].0 {
                            e += 1;
                        }
                        let mut group = &by[r..e];
                        if labels.faulted(ReduceMutation::SetImageGroupDropsMember)
                            && group.len() > 1
                        {
                            group = &group[1..];
                        }
                        labels.acc_clear();
                        for &(_, t) in group {
                            labels.acc_add(t);
                        }
                        let input = labels.acc_finish();
                        out.push(SetArc {
                            input,
                            out: SetOut::Any(by[r].0),
                            to: a.to,
                        });
                        r = e;
                    }
                }
            }
        }
        true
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

    /// The coarsest strong bisimulation of the set-level arcs, tags and weights ignored: states merge only when their arcs, merged per target block, are equal as written, so merged states are bisimilar over the pairs. `None` past `caps.max_work`.
    fn quotient(&self, caps: ReduceCaps, mutation: Mutation) -> Option<QuotientLayer<'_>> {
        let n = self.states.len();
        let mut work = 0u64;
        let mut room = caps.max_arcs;
        let mut labels = LabelTable::default();
        labels.begin_word(self.universe, mutation);
        let mut src: Vec<Vec<SetArc>> = Vec::with_capacity(n);
        for i in 0..n {
            let mut v = Vec::new();
            if !self.set_arcs(i, &mut labels, &mut v) {
                return None;
            }
            labels.merge_set_arcs(&mut v, 0, &mut work);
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
            let mut sigs: Vec<(u32, Vec<SetArc>)> = Vec::with_capacity(n);
            for i in 0..n {
                let mut v = src[i].clone();
                work += v.len() as u64 + 1;
                if work > caps.max_work {
                    return None;
                }
                for p in &mut v {
                    if mutated(mutation, ReduceMutation::QuotientIgnoresOutput) {
                        p.out = SetOut::Eps;
                    }
                    p.to = block[p.to as usize];
                }
                labels.merge_set_arcs(&mut v, 0, &mut work);
                if work > caps.max_work {
                    return None;
                }
                sigs.push((block[i], v));
            }
            let mut ids: HashMap<&(u32, Vec<SetArc>), u32> = HashMap::new();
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

/// Buffers of [`refine`], kept by a caller that refines many automata so none allocates per round.
#[derive(Default)]
pub(crate) struct RefineBufs {
    /// The block id of each state after the last round (`u32::MAX` for a dead state).
    pub(crate) block: Vec<u32>,
    next: Vec<u32>,
    states: Vec<u32>,
    arcs: Vec<(u64, u32)>,
    buf: Vec<(u64, u32)>,
    span: Vec<(u32, u32)>,
    sorted: Vec<u32>,
    merge: Vec<(u32, u32)>,
}

/// Moore refinement of the live states: block ids (`u32::MAX` for a dead state, left in `bufs.block`) and their count,
/// in at most `max_rounds` rounds. `push_arcs(q, out)` appends the `(symbol, target)` arcs of state
/// `q`; block ids are ranks of the sorted signatures, so isomorphic automata get identical ids.
/// `None` when `work` passes `max_work` at the end of a round, or when the label table passes its byte cap. With `labels` the symbols are set labels: a state's arcs to one
/// block merge into one arc labelled with the union, so equal behaviour gives equal signatures.
pub(super) fn refine<F: Fn(usize, &mut Vec<(u64, u32)>)>(
    bufs: &mut RefineBufs,
    push_arcs: F,
    mut labels: Option<(&mut LabelTable, u64)>,
    finals: &[bool],
    live: &[bool],
    max_rounds: usize,
    (work, max_work): (&mut u64, u64),
) -> Option<usize> {
    let RefineBufs {
        block,
        next,
        states,
        arcs,
        buf,
        span,
        sorted,
        merge,
    } = bufs;
    let n = live.len();
    states.clear();
    states.extend((0..n as u32).filter(|&q| live[q as usize]));
    let m = states.len();
    block.clear();
    block.extend((0..n).map(|q| {
        if live[q] {
            u32::from(finals[q])
        } else {
            u32::MAX
        }
    }));
    // the initial blocks, counted: a guess of two stops a refinement that splits a single block
    let mut count = usize::from(states.iter().any(|&q| !finals[q as usize]))
        + usize::from(states.iter().any(|&q| finals[q as usize]));
    let mut rounds = 0usize;
    span.clear();
    span.resize(m, (0, 0));
    loop {
        buf.clear();
        for (i, &q) in states.iter().enumerate() {
            arcs.clear();
            push_arcs(q as usize, arcs);
            *work += arcs.len() as u64 + 1;
            let s = buf.len();
            let live_arcs = arcs.iter().filter(|&&(_, t)| live[t as usize]);
            let w = if let Some((labels, max_bytes)) = labels.as_mut() {
                merge.clear();
                merge.extend(live_arcs.map(|&(x, t)| (x as u32, block[t as usize])));
                labels.merge_arcs(merge, 0, work);
                if labels.bytes() > *max_bytes {
                    return None;
                }
                buf.extend(merge.iter().map(|&(x, b)| (u64::from(x), b)));
                buf.len()
            } else {
                buf.extend(live_arcs.map(|&(x, t)| (x, block[t as usize])));
                buf[s..].sort_unstable();
                let mut w = s;
                for r in s..buf.len() {
                    if r == s || buf[r] != buf[w - 1] {
                        buf[w] = buf[r];
                        w += 1;
                    }
                }
                buf.truncate(w);
                w
            };
            span[i] = (s as u32, w as u32);
        }
        sorted.clear();
        sorted.extend(0..m as u32);
        let sig = |i: u32| &buf[span[i as usize].0 as usize..span[i as usize].1 as usize];
        let blk = |i: u32| block[states[i as usize] as usize];
        sorted.sort_unstable_by(|&x, &y| blk(x).cmp(&blk(y)).then_with(|| sig(x).cmp(sig(y))));
        next.clear();
        next.resize(n, u32::MAX);
        let mut distinct = 0u32;
        for i in 0..m {
            if i > 0 {
                let (p, q) = (sorted[i - 1], sorted[i]);
                if blk(p) != blk(q) || sig(p) != sig(q) {
                    distinct += 1;
                }
            }
            next[states[sorted[i] as usize] as usize] = distinct;
        }
        let c = if m == 0 { 0 } else { distinct as usize + 1 };
        std::mem::swap(block, next);
        rounds += 1;
        if *work > max_work {
            return None;
        }
        if c == count || rounds >= max_rounds {
            return Some(c);
        }
        count = c;
    }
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
    let mut ids: FxHashMap<Rc<[u32]>, u32> = FxHashMap::default();
    let mut moves: Vec<Pair> = Vec::new();
    let mut ts: Vec<u32> = Vec::new();
    let mut sets: Vec<Rc<[u32]>> = vec![Rc::clone(&start)];
    ids.insert(start, 0);
    work = work.checked_sub(1)?;
    let mut arcs: Vec<Vec<Pair>> = Vec::new();
    let mut i = 0;
    while i < sets.len() {
        moves.clear();
        for &q in sets[i].iter() {
            let row = &src[q as usize];
            work = work.checked_sub(row.len() as u64 + 1)?;
            moves.extend_from_slice(row);
        }
        moves.sort_unstable();
        moves.dedup();
        let mut out = Vec::new();
        let mut k = 0;
        while k < moves.len() {
            let (a, b, _) = moves[k];
            ts.clear();
            while k < moves.len() && (moves[k].0, moves[k].1) == (a, b) {
                ts.push(moves[k].2);
                k += 1;
            }
            let n = match ids.get(ts.as_slice()) {
                Some(&n) => n,
                None => {
                    if sets.len() >= caps.max_states {
                        return None;
                    }
                    work = work.checked_sub(ts.len() as u64 + 1)?;
                    let n = sets.len() as u32;
                    let set: Rc<[u32]> = Rc::from(ts.as_slice());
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
    let (block, nblocks) = if mutated(mutation, ReduceMutation::StopRefinementEarly) {
        partition_moore(&arcs, &finals, &live, 1)?
    } else {
        partition_hopcroft(&arcs, &finals, &live)
    };
    Some(quotient_table(
        universe, &arcs, &finals, &live, &block, nblocks,
    ))
}

/// Moore refinement of the live states in at most `max_rounds` rounds; the reference the tests hold [`partition_hopcroft`] to.
fn partition_moore(
    arcs: &[Vec<Pair>],
    finals: &[bool],
    live: &[bool],
    max_rounds: usize,
) -> Option<(Vec<u32>, usize)> {
    let mut bufs = RefineBufs::default();
    let nblocks = refine(
        &mut bufs,
        |q, out| {
            out.extend(
                arcs[q]
                    .iter()
                    .map(|&(a, b, t)| ((u64::from(a) << 32) | u64::from(b), t)),
            )
        },
        None,
        finals,
        live,
        max_rounds,
        (&mut 0, u64::MAX),
    )?;
    Some((bufs.block, nblocks))
}

/// The partition [`partition_moore`] reaches, by Hopcroft's worklist refinement in `O(arcs log states)` (`u32::MAX` marks a dead state).
fn partition_hopcroft(arcs: &[Vec<Pair>], finals: &[bool], live: &[bool]) -> (Vec<u32>, usize) {
    let n = arcs.len();
    // live arcs by target: (symbol, source)
    let mut off = vec![0u32; n + 1];
    for (q, row) in arcs.iter().enumerate() {
        if live[q] {
            for &(_, _, t) in row {
                if live[t as usize] {
                    off[t as usize + 1] += 1;
                }
            }
        }
    }
    for q in 0..n {
        off[q + 1] += off[q];
    }
    let mut cursor = off.clone();
    let mut preds = vec![(0u64, 0u32); off[n] as usize];
    for (q, row) in arcs.iter().enumerate() {
        if live[q] {
            for &(a, b, t) in row {
                if live[t as usize] {
                    let c = &mut cursor[t as usize];
                    preds[*c as usize] = ((u64::from(a) << 32) | u64::from(b), q as u32);
                    *c += 1;
                }
            }
        }
    }
    // a block is a segment of `elems`; the dead sink is implicit and never a splitter
    let mut elems: Vec<u32> = (0..n as u32)
        .filter(|&q| live[q as usize] && !finals[q as usize])
        .collect();
    let non_final = elems.len() as u32;
    elems.extend((0..n as u32).filter(|&q| live[q as usize] && finals[q as usize]));
    let m = elems.len() as u32;
    let mut loc = vec![0u32; n];
    let mut block = vec![u32::MAX; n];
    for (i, &q) in elems.iter().enumerate() {
        loc[q as usize] = i as u32;
    }
    let mut bstart: Vec<u32> = Vec::new();
    let mut bend: Vec<u32> = Vec::new();
    for (lo, hi) in [(0, non_final), (non_final, m)] {
        if lo < hi {
            let id = bstart.len() as u32;
            bstart.push(lo);
            bend.push(hi);
            for &q in &elems[lo as usize..hi as usize] {
                block[q as usize] = id;
            }
        }
    }
    let mut pending = vec![true; bstart.len()];
    let mut work: Vec<u32> = (0..bstart.len() as u32).collect();
    let mut marked: Vec<u32> = vec![0; bstart.len()];
    let mut touched: Vec<u32> = Vec::new();
    let mut members: Vec<u32> = Vec::new();
    let mut hits: Vec<(u64, u32)> = Vec::new();
    while let Some(s) = work.pop() {
        pending[s as usize] = false;
        members.clear();
        members.extend_from_slice(&elems[bstart[s as usize] as usize..bend[s as usize] as usize]);
        hits.clear();
        for &t in &members {
            hits.extend_from_slice(&preds[off[t as usize] as usize..off[t as usize + 1] as usize]);
        }
        hits.sort_unstable();
        hits.dedup();
        let mut i = 0;
        while i < hits.len() {
            let mut j = i;
            while j < hits.len() && hits[j].0 == hits[i].0 {
                j += 1;
            }
            // the states with an arc on this symbol into the splitter go to the end of their block
            for &(_, p) in &hits[i..j] {
                let b = block[p as usize] as usize;
                if marked[b] == 0 {
                    touched.push(b as u32);
                }
                let to = bend[b] - 1 - marked[b];
                let from = loc[p as usize];
                let moved = elems[to as usize];
                elems.swap(from as usize, to as usize);
                loc[p as usize] = to;
                loc[moved as usize] = from;
                marked[b] += 1;
            }
            for b in touched.drain(..) {
                let b = b as usize;
                let cnt = std::mem::take(&mut marked[b]);
                let size = bend[b] - bstart[b];
                if cnt == size {
                    continue;
                }
                let nb = bstart.len();
                bstart.push(bend[b] - cnt);
                bend.push(bend[b]);
                bend[b] -= cnt;
                pending.push(false);
                marked.push(0);
                for &q in &elems[bstart[nb] as usize..bend[nb] as usize] {
                    block[q as usize] = nb as u32;
                }
                if pending[b] || cnt <= size - cnt {
                    pending[nb] = true;
                    work.push(nb as u32);
                } else {
                    pending[b] = true;
                    work.push(b as u32);
                }
            }
            i = j;
        }
    }
    (block, bstart.len())
}

/// The quotient by `block`, numbered breadth-first from the start over sorted arcs, so equal languages give equal tables.
fn quotient_table(
    universe: u32,
    arcs: &[Vec<Pair>],
    finals: &[bool],
    live: &[bool],
    block: &[u32],
    nblocks: usize,
) -> TableLayer {
    let mut rep = vec![u32::MAX; nblocks];
    for q in (0..arcs.len()).rev() {
        if live[q] {
            rep[block[q] as usize] = q as u32;
        }
    }
    let mut id = vec![u32::MAX; nblocks];
    let mut order = vec![block[0]];
    id[block[0] as usize] = 0;
    let mut i = 0;
    while i < order.len() {
        for &(_, _, t) in &arcs[rep[order[i] as usize] as usize] {
            if live[t as usize] && id[block[t as usize] as usize] == u32::MAX {
                id[block[t as usize] as usize] = order.len() as u32;
                order.push(block[t as usize]);
            }
        }
        i += 1;
    }
    let mut m_fin = Vec::with_capacity(order.len());
    let mut m_arcs: Vec<Vec<Pair>> = Vec::with_capacity(order.len());
    for &b in &order {
        let q = rep[b as usize] as usize;
        m_fin.push(finals[q]);
        let mut v: Vec<Pair> = arcs[q]
            .iter()
            .filter(|&&(_, _, t)| live[t as usize])
            .map(|&(a, b, t)| (a, b, id[block[t as usize] as usize]))
            .collect();
        v.sort_unstable();
        v.dedup();
        m_arcs.push(v);
    }
    TableLayer::new(universe, 0, m_fin, m_arcs)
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

#[cfg(test)]
mod partition_tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// A random deterministic pair automaton: arcs sorted by `(input, output)`, at most one per symbol.
    fn random_dfa(rng: &mut Rng) -> (Vec<Vec<Pair>>, Vec<bool>) {
        let n = 1 + rng.below(40) as usize;
        let symbols = 1 + rng.below(4) as u32;
        let density = 1 + rng.below(100);
        // a small target pool makes equivalent states likely
        let pool = 1 + rng.below(n as u64) as usize;
        let arcs = (0..n)
            .map(|_| {
                let mut row = Vec::new();
                for x in 0..symbols {
                    if rng.below(100) < density {
                        row.push((x / 2, x % 2, rng.below(pool as u64) as u32));
                    }
                }
                row
            })
            .collect();
        let finals = (0..n).map(|_| rng.below(4) == 0).collect();
        (arcs, finals)
    }

    #[test]
    fn hopcroft_and_moore_make_the_same_table_on_random_automata() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut checked = 0;
        for _ in 0..20_000 {
            let (arcs, finals) = random_dfa(&mut rng);
            let live = live_states(&arcs, &finals);
            if !live[0] {
                continue;
            }
            let (mb, mn) = partition_moore(&arcs, &finals, &live, usize::MAX).unwrap();
            let (hb, hn) = partition_hopcroft(&arcs, &finals, &live);
            assert_eq!(mn, hn, "block counts differ on {arcs:?} {finals:?}");
            let m = quotient_table(0, &arcs, &finals, &live, &mb, mn);
            let h = quotient_table(0, &arcs, &finals, &live, &hb, hn);
            assert!(m.same_table(&h), "tables differ on {arcs:?} {finals:?}");
            checked += 1;
        }
        assert!(checked > 5_000, "only {checked} automata had a live start");
    }

    #[test]
    fn hopcroft_merges_equal_futures_in_a_cycle() {
        // 0 -a-> 1 -a-> 2 -a-> 0, all final: one block
        let arcs = vec![vec![(0, 0, 1)], vec![(0, 0, 2)], vec![(0, 0, 0)]];
        let finals = vec![true; 3];
        let live = live_states(&arcs, &finals);
        let (block, n) = partition_hopcroft(&arcs, &finals, &live);
        assert_eq!(n, 1);
        assert_eq!(block, vec![0, 0, 0]);
    }
}
