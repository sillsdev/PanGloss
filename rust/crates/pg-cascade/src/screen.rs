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
//! # Set labels
//!
//! An arc of the per-word automaton carries a token or an interned set of tokens (`LabelTable`, one per word), and a state keeps one arc per target
//! state, labelled with the union. A set arc stands for exactly the arcs of its members, so the automaton accepts the same strings as its
//! expansion; the product loop expands members as before, and the reduction merges arcs to one block by label union. A plain arc costs 1 step,
//! a set operation `1 + ceil(words / 8)`.
//!
//! # The last layer
//!
//! The reduced pre-image of the layer next to the top is only ever asked whether the top layer can write a string of it, so when that layer
//! is one layer (not a repeated block) it is never built: `fused::search` walks the product of top, layer and word automaton and stops at
//! the first triple whose three states are final. Emptiness depends only on languages, and reduction keeps them, so the answer is the
//! pipeline's; a cap still ends the word `Undecided`.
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
//! # The identity test
//!
//! `Table::identity_complete` decides whether `(x, x)` is in the layer for every string `x` over the alphabet. Let `F` be the greatest set
//! of final states such that every state of `F`, for each token `t`, has an arc that reads `t` and writes `t` into a state of `F` (a narrow arc
//! with equal input and output, or a `Same` arc whose input set holds `t`). If the start state is in `F`, any string is read and written
//! unchanged along a path that stays in `F` and ends in a final state, so the layer contains the identity. `F` is found by removing states
//! that fail the condition until none does. The test is sufficient, not necessary: identity written through an epsilon move or an image
//! map is missed, which costs the early `Yes` and never makes a wrong one. Tests: `witness_tests` has the true and false cases.
//!
//! # The early `Yes`
//!
//! When every layer above a pass of the pipeline contains the identity (`Table::identity_complete`), a string the top layer writes into that
//! pass's automaton `A_j` is a complete accepting path: the string goes unchanged through the layers above the pass, and `A_j` is the
//! pre-image of the word through the layers below it. So after each pre-image of such a pass `witness` asks the same exact question as
//! the end of the pipeline, `top_writes_into(top, A_j)`, and answers `Yes` on the first hit without building the passes that remain. A miss,
//! or a test that runs out of its own 300 000 steps or of bytes, concludes nothing and the pipeline goes on as before, so the early test
//! never produces a `No` or an `Undecided`, and a `Yes` it produces is exact. Its steps are counted in `ScreenStats::steps` but not against
//! the word's step cap. The test is only tried on automata of 256 states or more: without that floor it added 2.4% steps on tam and
//! answered nothing, while on Amharic 5247 of 5268 hits had 256 states or more. A grammar whose layers above a pass fail the identity
//! test keeps the old path unchanged. Tests: `witness_tests` runs the screen with the test on every automaton against the product on
//! stacks that mix identity-containing layers and permutations; the `IdentityAlways` mutation (every table passes the identity test) must
//! turn it red.
//!
//! Tests: `tests` compares the screen with the product probe on random stacks with repeated blocks; `nfa_tests` compares set-labelled
//! automata with their expansion; each mutation must turn its comparison red.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet, FxHasher};

use super::budget::{BuildMeter, BuildRefused};
use super::layer::{
    LabelTable, Layer, ReduceMutation, ReduceScratch, ReduceStop, SetOut, Token, TokenNfa,
};

mod ball;
mod ball_run;
pub use ball::{build as ball_build, Ball, StringsStop};
use ball_run::Halt;
pub use ball_run::{BallOutcome, BallPhase};

#[cfg(test)]
mod ball_tests;
#[cfg(test)]
mod cap_tests;
pub mod chain;
mod codec;
pub use codec::SCREEN_CODEC_VERSION;
mod coreach;
#[cfg(test)]
mod coreach_tests;
mod dense;
mod extra_top;
#[cfg(test)]
mod extra_top_tests;
use extra_top::TopMode;
pub use extra_top::{ExtraTop, SUPPLIED_TOP_MAX_BYTES};
mod fused;
#[cfg(test)]
mod fused_tests;
#[cfg(test)]
mod nfa_tests;
pub mod pin_readout;
pub use pin_readout::{pin_readout, PinReadout, PinScreen};
#[cfg(test)]
mod pin_readout_tests;
#[cfg(test)]
mod set_arc_tests;
pub(crate) mod shared;
pub mod surface_acceptor;
pub use surface_acceptor::{SurfaceBallStop, SurfaceBuildCaps, SurfaceNfa};
#[cfg(test)]
mod surface_acceptor_tests;
mod table;
#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod tests;
pub mod trace;
#[cfg(test)]
mod witness_tests;

use dense::DenseIndex;
use fused::{top_writes_into, top_writes_into_with_stop, FusedScratch, TopScratch};
use table::{Table, EPS};

/// Most cells of the dense node index of one pre-image.
const DENSE_LIMIT: usize = 1 << 22;

/// Retained dense cells kept across words without shrinking (4 MiB at 8 bytes/cell).
const SOFT_DENSE_CELLS: usize = 1 << 19;

/// Retained elements per scratch buffer kept across words without shrinking.
const SOFT_BUF_ELEMS: usize = 1 << 16;

/// Accounted bytes of one visited pair of a hash set or map.
const PAIR_BYTES: u64 = 24;

/// Accounted bytes of one pre-image node apart from its entries: the pair, two row headers and a final flag.
const NODE_BYTES: u64 = 8 + 48 + 1;

/// The fewest states an automaton has for an early `Yes` test; below it the test costs more than it saves (module header).
const WITNESS_MIN_STATES: usize = 256;

/// The steps one early-`Yes` test may take; a test that runs out is a miss, never an answer.
const WITNESS_MAX_STEPS: u64 = 300_000;

/// The longest run of layers tried as one repeating unit.
pub(crate) const MAX_UNIT: usize = 4;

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
    /// The operation does not support an attached [`ExtraTop`] overlay.
    SuppliedRoots,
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
            ScreenReason::SuppliedRoots => "lexicon.supplied-roots",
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
    /// Pre-images computed, each fused last-layer search counting as one.
    pub preimages: u64,
    /// Blocks of identical layers cut short by a repeated automaton.
    pub cycle_skips: u64,
    /// The largest reduced automaton in states; the fused search builds none, so it is 0 for two layers.
    pub peak_states: usize,
    /// Arc visits over every word.
    pub steps: u64,
    pub yes: u64,
    pub no: u64,
    pub undecided: u64,
}

/// Deterministic size metrics of a compiled screen's reduced layer tables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompiledScreenCost {
    /// Total layers in the compiled stack.
    pub layers: usize,
    /// Distinct reduced table bytes across all layers.
    pub table_bytes: u64,
    /// Maximum state count in any single reduced table.
    pub max_table_states: usize,
    /// Serialized byte size of the Tier-1 surface NFA when built.
    pub surface_nfa_bytes: Option<u64>,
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
    /// A query chain forgets the marked term at each carrier.
    ChainDropsMarked,
    /// Not a fault: the marked chain runs every copy of a block, the pipeline its cycle skip is compared with.
    NoMarkedSkip,
    /// A ball block's cycle skip lands one copy early.
    BallWrongPhase,
    /// The ball answers with its own language, skipping the forward pass.
    BallSkipsForward,
    /// Determinising a ball language keeps a subset only when all its states accept.
    BallDeterminiseLosesFinal,
    /// A cap in the forward pass answers an empty language instead of `Undecided`.
    BallForwardCapIsNo,
    /// The fused last-layer search has a planted fault.
    Fused(fused::FusedMutation),
    /// Not a fault: no early `Yes` is tried, the pipeline it is compared with.
    NoWitness,
    /// Every plan block counts as holding only identity layers.
    IdentityAlways,
    /// Not a fault: the last pre-image is built and reduced, the pipeline the fused search is compared with.
    Unfused,
    /// Planted fault: skips the `ExtraTop` overlay in `TopMode::Union`.
    SkipExtraTop,
    /// Planted fault: passes `Lex`'s `CoReach` table to `ExtraTop`'s fused search.
    ExtraTopUsesCoreach,
    /// Planted fault: skips `S ∘ Marked(Z)` in `chain::run_marked` / `fused_marked_last`.
    SkipExtraTopMarked,
    /// Planted fault: skips `Marked(S) ∘ Z` in `chain::run_marked`.
    SkipExtraMark,
}

/// Why one word stopped.
type Stop = ScreenReason;

/// Optional cooperative stop callback with decoupled borrow and closure lifetimes.
pub(super) type StopCb<'a, 'b> = Option<&'a mut (dyn FnMut(u64) -> bool + 'b)>;

pub(super) use shared::trim_vec;

/// Scratch of one screen: the raw pre-image, its reduction and the stamped dense node index. Reused by
/// every pre-image of every word and reset between pre-images (no semantic state survives a pre-image).
pub(crate) struct Scratch {
    reduce: ReduceScratch,
    /// The set labels of the word being screened; cleared by `Screen::run` before each word.
    labels: LabelTable,
    /// The `(node, label)` parts of one node's arcs, grouped by node into set arcs.
    parts: Vec<(u32, u32)>,
    /// The members of a set label being walked.
    members: Vec<u32>,
    /// Per set of the table being read, its label in this word's table, or `u32::MAX`.
    tcache: Vec<u32>,
    dense: DenseIndex,
    nodes: Vec<(u32, u32)>,
    ids: FxHashMap<(u32, u32), u32>,
    /// The buffers of the fused last-layer search.
    fused: FusedScratch,
    /// The buffers of the top-layer emptiness check.
    top: TopScratch,
    /// Reusable buffers for the Tier-1 surface NFA, allocated on first use.
    nfa: Option<surface_acceptor::NfaScratch>,
}

impl Default for Scratch {
    fn default() -> Self {
        Self::with_dense_limit(DENSE_LIMIT)
    }
}

impl Scratch {
    #[cfg(test)]
    pub(crate) fn with_dense_limit(limit: usize) -> Self {
        Self::build_scratch(limit)
    }

    #[cfg(not(test))]
    fn with_dense_limit(limit: usize) -> Self {
        Self::build_scratch(limit)
    }

    fn build_scratch(limit: usize) -> Self {
        Scratch {
            reduce: ReduceScratch::default(),
            labels: LabelTable::default(),
            parts: Vec::new(),
            members: Vec::new(),
            tcache: Vec::new(),
            dense: DenseIndex::with_limit(limit),
            nodes: Vec::new(),
            ids: FxHashMap::default(),
            fused: FusedScratch::default(),
            top: TopScratch::default(),
            nfa: None,
        }
    }

    /// Shrinks buffers that grew past the high-water mark or `max_bytes` during a heavy word.
    pub(crate) fn trim_excess(&mut self, max_bytes: u64) {
        let dense_cap = ((max_bytes / DenseIndex::CELL_BYTES) as usize).min(SOFT_DENSE_CELLS);
        self.dense.trim(dense_cap);
        let buf_cap = ((max_bytes / 64) as usize).min(SOFT_BUF_ELEMS);
        trim_vec(&mut self.parts, buf_cap);
        trim_vec(&mut self.members, buf_cap);
        trim_vec(&mut self.tcache, buf_cap);
        trim_vec(&mut self.nodes, buf_cap);
        self.ids.clear();
        if self.ids.capacity() > buf_cap {
            self.ids.shrink_to(buf_cap);
        }
        self.labels.trim(buf_cap);
        self.reduce.trim(buf_cap);
        self.fused.trim(buf_cap);
        self.top.trim(buf_cap);
        if let Some(nfa) = self.nfa.as_mut() {
            nfa.trim(buf_cap);
        }
    }

    #[cfg(test)]
    pub(crate) fn labels_mut(&mut self) -> &mut LabelTable {
        &mut self.labels
    }
}

/// `{ x : (x, y) in t, y in a }` as a trimmed NFA over `(layer state, a state)`.
fn preimage(
    t: &Table,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    fault: Option<ReduceMutation>,
    scratch: &mut Scratch,
) -> Result<TokenNfa, Stop> {
    match preimage_with_stop(t, a, caps, held, steps, fault, scratch, None) {
        Ok(out) => Ok(out),
        Err(Halt::Reason(r)) => Err(r),
        Err(Halt::Stopped) => unreachable!("preimage passes no stop callback"),
    }
}

#[allow(clippy::too_many_arguments)]
fn preimage_with_stop(
    t: &Table,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    fault: Option<ReduceMutation>,
    scratch: &mut Scratch,
    stop: StopCb<'_, '_>,
) -> Result<TokenNfa, Halt> {
    if a.is_empty() {
        return Ok(TokenNfa::empty());
    }
    let (nq, na) = (t.finals.len(), a.states());
    let dense_cells = scratch.dense.cells_for(nq, na);
    if dense_cells > 0 {
        scratch.dense.begin(dense_cells);
    }
    product(t, a, caps, held, steps, fault, scratch, dense_cells, stop)
}

#[allow(clippy::too_many_arguments)]
fn product(
    t: &Table,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    fault: Option<ReduceMutation>,
    scratch: &mut Scratch,
    dense_cells: usize,
    mut stop: StopCb<'_, '_>,
) -> Result<TokenNfa, Halt> {
    let na = a.states();
    let held = held + a.bytes();
    scratch.tcache.clear();
    scratch.tcache.resize(t.labels.set_count(), u32::MAX);
    let tab = &t.labels;
    let Scratch {
        reduce,
        labels,
        parts,
        members,
        tcache,
        dense,
        nodes,
        ids,
        ..
    } = scratch;
    let use_dense = dense_cells > 0;
    let node_bytes = NODE_BYTES + if use_dense { 0 } else { PAIR_BYTES };
    let fixed = held + dense_cells as u64 * DenseIndex::CELL_BYTES;
    let mut entry_bytes = 0u64;
    ids.clear();
    nodes.clear();
    nodes.push((t.start, 0));
    if use_dense {
        let inserted = dense.get_or_insert(t.start as usize * na, || 0);
        debug_assert_eq!(inserted, 0);
    } else {
        ids.insert((t.start, 0), 0);
    }
    reduce.begin();
    let mut i = 0;
    while i < nodes.len() {
        if *steps > caps.max_steps {
            return Err(ScreenReason::StepCap.into());
        }
        if nodes.len() > caps.max_states {
            return Err(ScreenReason::StateCap.into());
        }
        if fixed + labels.bytes() + nodes.len() as u64 * node_bytes + entry_bytes > caps.max_bytes {
            return Err(ScreenReason::ByteCap.into());
        }
        if (i & 255) == 0 && stop.as_deref_mut().is_some_and(|f| f(*steps)) {
            return Err(Halt::Stopped);
        }
        let (q, s) = nodes[i];
        i += 1;
        let (eps_from, arcs_from) = (reduce.eps.len(), reduce.arcs.len());
        parts.clear();
        let mut node = |to: u32, s: u32, nodes: &mut Vec<(u32, u32)>| -> u32 {
            let n = nodes.len() as u32;
            let nn = (to, s);
            if use_dense {
                dense.get_or_insert(to as usize * na + s as usize, || {
                    nodes.push(nn);
                    n
                })
            } else {
                *ids.entry(nn).or_insert_with(|| {
                    nodes.push(nn);
                    n
                })
            }
        };
        // a move of the table: its input (a table label or EPS) goes to node `(to, s2)`
        macro_rules! emit {
            ($inp:expr, $to:expr, $s2:expr) => {{
                let id = node($to, $s2, nodes);
                if $inp == EPS {
                    reduce.eps.push(id);
                } else {
                    let l = import(labels, tcache, tab, steps, $inp);
                    parts.push((id, l));
                }
            }};
        }
        for &(inp, to) in &t.quiet[q as usize] {
            *steps += 1;
            emit!(inp, to, s);
        }
        let narrow = &t.narrow[q as usize];
        for &(label, s2) in a.row(s) {
            let one = !labels.is_set(label);
            let cost = if one { 1 } else { labels.op_cost() };
            *steps += cost;
            if one {
                let lo = narrow.partition_point(|&(k, _, _)| k < label);
                for &(k, inp, to) in &narrow[lo..] {
                    if k != label {
                        break;
                    }
                    *steps += 1;
                    emit!(inp, to, s2);
                }
            } else if narrow.len() as u32 <= labels.len_of(label) {
                for &(k, inp, to) in narrow {
                    *steps += 1;
                    if labels.contains(label, k) {
                        emit!(inp, to, s2);
                    }
                }
            } else {
                members.clear();
                members.extend(labels.members(label));
                for &o in members.iter() {
                    let lo = narrow.partition_point(|&(k, _, _)| k < o);
                    for &(k, inp, to) in &narrow[lo..] {
                        if k != o {
                            break;
                        }
                        *steps += 1;
                        emit!(inp, to, s2);
                    }
                }
            }
            for w in &t.wide[q as usize] {
                if labels.faulted(ReduceMutation::ProductSkipsSetInputArcs) && tab.is_set(w.input) {
                    continue;
                }
                *steps += cost;
                match w.out {
                    SetOut::Same => {
                        if let Some(x) = labels.meet(label, tab, w.input) {
                            let id = node(w.to, s2, nodes);
                            parts.push((id, x));
                        }
                    }
                    SetOut::Any(r) => {
                        if labels.meets(label, tab, r) {
                            emit!(w.input, w.to, s2);
                        }
                    }
                    SetOut::Eps => {}
                }
            }
        }
        *steps += parts.len() as u64 + 1;
        // one arc per target node, labelled with the union of the labels that reach it
        parts.sort_unstable();
        parts.dedup();
        let mut k = 0;
        while k < parts.len() {
            let id = parts[k].0;
            let mut e = k + 1;
            while e < parts.len() && parts[e].0 == id {
                e += 1;
            }
            let label = if e == k + 1 {
                parts[k].1
            } else {
                labels.acc_clear();
                for &(_, l) in &parts[k..e] {
                    labels.acc_add(l);
                }
                *steps += (e - k) as u64 * labels.op_cost();
                labels.acc_finish()
            };
            reduce.arcs.push((label, id));
            k = e;
        }
        let fin = t.finals[q as usize] && a.finals[s as usize];
        entry_bytes += reduce.close_node(fin, eps_from, arcs_from);
    }
    if fixed + labels.bytes() + nodes.len() as u64 * node_bytes + entry_bytes > caps.max_bytes {
        return Err(ScreenReason::ByteCap.into());
    }
    let cur_steps = *steps;
    let out = if let Some(stop) = stop {
        let mut reduce_stop = || stop(cur_steps);
        reduce.reduce_with_stop(
            steps,
            (caps.max_steps, caps.max_bytes),
            fault,
            labels,
            Some(&mut reduce_stop),
        )
    } else {
        reduce.reduce_with_stop(steps, (caps.max_steps, caps.max_bytes), fault, labels, None)
    };
    out.map_err(|stop| match stop {
        ReduceStop::Steps => Halt::Reason(ScreenReason::StepCap),
        ReduceStop::Bytes => Halt::Reason(ScreenReason::ByteCap),
        ReduceStop::Stopped => Halt::Stopped,
    })
}

/// The label of this word's table for set `l` of the table `tab`, imported once per pre-image.
fn import(
    labels: &mut LabelTable,
    cache: &mut [u32],
    tab: &LabelTable,
    steps: &mut u64,
    l: u32,
) -> u32 {
    if !tab.is_set(l) {
        return l;
    }
    let k = tab.set_index(l);
    if cache[k] == u32::MAX {
        cache[k] = labels.import(tab, l);
        *steps += labels.op_cost();
    }
    cache[k]
}

fn key(a: &TokenNfa) -> u64 {
    let mut h = FxHasher::default();
    a.hash(&mut h);
    h.finish()
}

/// A run of layers `run` applies as one step: `unit` (bottom to top) repeated `reps` times.
struct Block {
    unit: Vec<usize>,
    reps: usize,
}

/// The backward screen over one layer stack. One per thread; it owns its tables and keeps nothing
/// between words but counters.
pub struct Screen {
    tables: Arc<Vec<Arc<Table>>>,
    /// Table index per layer: layers with equal tables share one.
    ids: Arc<Vec<usize>>,
    /// The blocks of the layer stack from the top down, fixed by the tables: computed once.
    plan: Arc<Vec<Block>>,
    /// The scratch every pre-image of this screen reuses; each thread's fork has its own.
    scratch: Scratch,
    /// Per layer, the carrier tables of a query screen (empty for a plain one); see [`chain`].
    marks: Arc<Vec<Option<chain::Mark>>>,
    /// Per layer of a composed stack, the highest source layer it stands for; empty when the layers are the source's.
    source: Arc<Vec<usize>>,
    universe: usize,
    refusal: Option<ScreenReason>,
    caps: ScreenCaps,
    /// The byte cap the screen was built with; a run may lower `caps.max_bytes` but not raise it.
    ceiling: u64,
    stats: ScreenStats,
    /// Per plan block, whether every layer of it and of every block above it contains the identity (an early `Yes` may be tried).
    ok_above: Arc<Vec<bool>>,
    /// Which (top, last-layer) pairs of the fused search can reach acceptance whatever the word; built once with the tables.
    coreach: Arc<Option<coreach::CoReach>>,
    /// Compiled epsilon-free surface NFA for Tier-1 yes/no and edit-ball screening on the base stack.
    surface: Arc<Option<surface_acceptor::SurfaceNfa>>,
    /// Active top-layer overlay mode (`Base`, `Union(S)`, or `Replace(S)`).
    top_mode: TopMode,
    /// Extra top-layer table index in `self.tables` for `S ∘ Marked(Z)` in query chains (#1582).
    extra_top: Option<usize>,
    /// Marked extra top-layer table index in `self.tables` for `Marked(S) ∘ Z` in query chains (#1582).
    extra_mark: Option<usize>,
    /// The current word is known `Yes` by an early test.
    found: bool,
    /// The block being run has the identity above every one of its passes.
    cur_ok: bool,
    /// Steps the early tests of the current word took; counted in `stats.steps`, apart from the word's cap.
    witness_steps: u64,
    /// The fewest states an automaton has to be tested for an early `Yes`; [`WITNESS_MIN_STATES`] unless a test lowers it.
    witness_min: usize,
    /// The steps one early-`Yes` test may take; [`WITNESS_MAX_STEPS`] unless a test lowers it.
    witness_max: u64,
    /// Early `Yes` answers given (tests only).
    #[cfg(test)]
    witness_hits: u64,
    #[cfg(test)]
    pub(crate) mutation: Option<Mutation>,
}

impl Screen {
    pub fn new(layers: &[&dyn Layer], caps: ScreenCaps) -> Self {
        Self::new_over(layers, layers, caps)
    }

    /// A screen whose layer list is `layers`, reading the tables of `all` (`layers` first, then extra layers).
    fn new_over(layers: &[&dyn Layer], all: &[&dyn Layer], caps: ScreenCaps) -> Self {
        let universe = layers.first().map_or(0, |x| x.universe() as usize);
        let mut me = Screen {
            tables: Arc::new(Vec::new()),
            ids: Arc::new(Vec::new()),
            plan: Arc::new(Vec::new()),
            scratch: Scratch::default(),
            marks: Arc::new(Vec::new()),
            source: Arc::new(Vec::new()),
            universe,
            refusal: Self::admit(all, universe),
            caps,
            ceiling: caps.max_bytes,
            stats: ScreenStats::default(),
            ok_above: Arc::new(Vec::new()),
            coreach: Arc::new(None),
            surface: Arc::new(None),
            top_mode: TopMode::Base,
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
        if me.refusal.is_none() {
            me.refusal = me.read(all).err();
        }
        me.plan = Arc::new(me.block_plan());
        if me.refusal.is_none() {
            me.ok_above = Arc::new(me.identity_above());
        }
        me
    }

    /// Adds the table that lets the fused search drop pairs that cannot reach acceptance for any word, charged to `meter`.
    /// Called for plain and template-stage screens; a screen without the table answers the same, with more steps. A refusal leaves the screen without a table.
    pub fn add_coreach(&mut self, meter: &mut BuildMeter) -> Result<(), BuildRefused> {
        if self.refusal.is_some() || !self.fuses_last() || self.ids.len() < 2 {
            return Ok(());
        }
        let Some(&last) = self.plan.last().and_then(|b| b.unit.last()) else {
            return Ok(());
        };
        let table = coreach::CoReach::build(&self.tables[self.ids[0]], &self.tables[last], meter)?;
        self.coreach = Arc::new(Some(table));
        Ok(())
    }

    /// Whether a co-reachability table is attached to this screen.
    pub fn has_coreach(&self) -> bool {
        self.coreach.is_some()
    }

    /// Per plan block, whether the block and every block above it (nearer the top) hold only tables that contain the identity.
    fn identity_above(&self) -> Vec<bool> {
        let has: Vec<bool> = self
            .tables
            .iter()
            .map(|t| t.identity_complete(self.universe as u32))
            .collect();
        let mut ok = vec![false; self.plan.len()];
        for b in (0..self.plan.len()).rev() {
            ok[b] = self.plan[b].unit.iter().all(|&id| has[id])
                && (b + 1 == self.plan.len() || ok[b + 1]);
        }
        ok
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
            let id = match slot.iter().copied().find(|&i| *tables[i] == t) {
                Some(i) => i,
                None => {
                    self.stats.table_bytes += t.bytes();
                    tables.push(Arc::new(t));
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

    /// Serializes this screen's reduced tables and co-reachability bitset (`None` when refused or marked for query).
    pub fn encode_tables(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        codec::encode_screen_into(self, &mut out).then_some(out)
    }

    /// Reconstructs a live screen from encoded reduced tables while enforcing `limits` and `caps`.
    pub fn decode_tables(
        bytes: &[u8],
        limits: crate::codec::DecodeLimits,
        caps: ScreenCaps,
    ) -> Result<Self, crate::codec::CodecError> {
        codec::decode_screen_bytes(bytes, limits, caps)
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

    pub fn screen(&mut self, word: &[Token]) -> Screened {
        self.screen_inner(word, self.caps.max_steps, None)
            .expect("screen passes no stop callback")
    }

    /// Like `screen`, capping steps at `min(max_steps, caps.max_steps)` and polling `stop(steps)` cooperatively (`None` when stopped).
    pub fn screen_with_stop(
        &mut self,
        word: &[Token],
        max_steps: u64,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> Option<Screened> {
        self.screen_inner(word, self.caps.max_steps.min(max_steps), Some(stop))
    }

    fn screen_inner(
        &mut self,
        word: &[Token],
        max_steps: u64,
        mut stop: StopCb<'_, '_>,
    ) -> Option<Screened> {
        if let Some(r) = self.refusal {
            self.stats.undecided += 1;
            return Some(Screened::Undecided(r));
        }
        if word.iter().any(|&t| t as usize >= self.universe) {
            self.stats.undecided += 1;
            return Some(Screened::Undecided(ScreenReason::TokenOutsideAlphabet));
        }
        if let Some(ans) = self.try_surface_screen(word, max_steps, stop.as_deref_mut()) {
            return ans;
        }
        let saved = self.caps.max_steps;
        self.caps.max_steps = max_steps;
        let mut steps = 0u64;
        let out = self.run(word, &mut steps, stop);
        self.scratch.trim_excess(self.caps.max_bytes);
        self.caps.max_steps = saved;
        self.stats.steps += steps + self.witness_steps;
        self.witness_steps = 0;
        match out {
            Ok(true) => {
                self.stats.yes += 1;
                Some(Screened::Yes)
            }
            Ok(false) => {
                self.stats.no += 1;
                Some(Screened::No)
            }
            Err(Halt::Reason(r)) => {
                #[cfg(test)]
                if self.mutation == Some(Mutation::CapAnswersNo) {
                    self.stats.no += 1;
                    return Some(Screened::No);
                }
                self.stats.undecided += 1;
                Some(Screened::Undecided(r))
            }
            Err(Halt::Stopped) => None,
        }
    }

    fn run(
        &mut self,
        word: &[Token],
        steps: &mut u64,
        mut stop: StopCb<'_, '_>,
    ) -> Result<bool, Halt> {
        let mut a = TokenNfa::word(word);
        #[cfg(test)]
        let fault = match self.mutation {
            Some(Mutation::Reduce(m)) => Some(m),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        self.scratch.labels.begin_word(self.universe as u32, fault);
        let plan = Arc::clone(&self.plan);
        self.found = false;
        let mut tested = false;
        for (i, b) in plan.iter().enumerate() {
            self.cur_ok = self.witness_allowed(i);
            if self.cur_ok && !tested && self.witness(&a, stop.as_deref_mut())? {
                return Ok(true);
            }
            tested = self.cur_ok;
            if i + 1 == plan.len() && self.fuses_last() {
                if b.reps > 1 {
                    a = self.block(&b.unit, a, b.reps - 1, steps, stop.as_deref_mut())?;
                    if self.found {
                        return Ok(true);
                    }
                }
                let (last, rest) = b.unit.split_last().expect("a block has a layer");
                if !rest.is_empty() && !a.is_empty() {
                    a = self.unit_step(rest, &a, steps, stop.as_deref_mut())?;
                    if self.found {
                        return Ok(true);
                    }
                }
                return self.fused_last(*last, &a, steps, stop);
            }
            a = self.block(&b.unit, a, b.reps, steps, stop.as_deref_mut())?;
            if self.found {
                return Ok(true);
            }
            if a.is_empty() {
                return Ok(false);
            }
        }
        let held = self.held_bytes();
        let top_mode = self.top_mode.clone();
        match top_mode {
            TopMode::Base => top_writes_into_with_stop(
                &self.tables[self.ids[0]],
                &a,
                &self.scratch.labels,
                self.caps,
                held,
                steps,
                &mut self.scratch.top,
                stop,
            ),
            TopMode::Union(extra) => {
                if top_writes_into_with_stop(
                    &self.tables[self.ids[0]],
                    &a,
                    &self.scratch.labels,
                    self.caps,
                    held,
                    steps,
                    &mut self.scratch.top,
                    stop.as_deref_mut(),
                )? {
                    return Ok(true);
                }
                #[cfg(test)]
                if self.mutation == Some(Mutation::SkipExtraTop) {
                    return Ok(false);
                }
                top_writes_into_with_stop(
                    &extra.table,
                    &a,
                    &self.scratch.labels,
                    self.caps,
                    held,
                    steps,
                    &mut self.scratch.top,
                    stop,
                )
            }
            TopMode::Replace(extra) => top_writes_into_with_stop(
                &extra.table,
                &a,
                &self.scratch.labels,
                self.caps,
                held,
                steps,
                &mut self.scratch.top,
                stop,
            ),
        }
    }

    /// Whether the layer next to the top is searched with the top instead of having its pre-image built.
    fn fuses_last(&self) -> bool {
        #[cfg(test)]
        if self.mutation == Some(Mutation::Unfused) {
            return false;
        }
        true
    }

    fn fused_last(
        &mut self,
        id: usize,
        a: &TokenNfa,
        steps: &mut u64,
        mut stop: StopCb<'_, '_>,
    ) -> Result<bool, Halt> {
        #[allow(clippy::too_many_arguments)]
        fn run_one(
            top_table: &Table,
            last: &Table,
            a: &TokenNfa,
            caps: ScreenCaps,
            held: u64,
            fault: Option<fused::FusedMutation>,
            live: Option<&coreach::CoReach>,
            scratch: &mut Scratch,
            steps: &mut u64,
            stop: StopCb<'_, '_>,
        ) -> Result<bool, Halt> {
            match live {
                Some(live) => fused::search_with_stop::<true>(
                    top_table,
                    last,
                    a,
                    caps,
                    held,
                    steps,
                    fault,
                    scratch,
                    Some(live),
                    stop,
                ),
                None => fused::search_with_stop::<false>(
                    top_table, last, a, caps, held, steps, fault, scratch, None, stop,
                ),
            }
        }
        #[cfg(test)]
        let fault = match self.mutation {
            Some(Mutation::Fused(m)) => Some(m),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        #[cfg(test)]
        let skip_extra = self.mutation == Some(Mutation::SkipExtraTop);
        #[cfg(not(test))]
        let skip_extra = false;
        #[cfg(test)]
        let extra_uses_coreach = self.mutation == Some(Mutation::ExtraTopUsesCoreach);
        #[cfg(not(test))]
        let extra_uses_coreach = false;
        let tables = Arc::clone(&self.tables);
        let top = &tables[self.ids[0]];
        let last = &tables[id];
        let held = self.held_bytes();
        let top_mode = self.top_mode.clone();
        match top_mode {
            TopMode::Base => {
                let found = run_one(
                    top,
                    last,
                    a,
                    self.caps,
                    held,
                    fault,
                    (*self.coreach).as_ref(),
                    &mut self.scratch,
                    steps,
                    stop,
                )?;
                self.stats.preimages += 1;
                Ok(found)
            }
            TopMode::Union(extra) => {
                let found = run_one(
                    top,
                    last,
                    a,
                    self.caps,
                    held,
                    fault,
                    (*self.coreach).as_ref(),
                    &mut self.scratch,
                    steps,
                    stop.as_deref_mut(),
                )?;
                self.stats.preimages += 1;
                if found {
                    return Ok(true);
                }
                if skip_extra {
                    return Ok(false);
                }
                // `self.coreach` belongs to `Lex`; NEVER reuse it on `S` unless the planted-fault test asks.
                let extra_live = if extra_uses_coreach {
                    (*self.coreach).as_ref()
                } else {
                    None
                };
                let found = run_one(
                    &extra.table,
                    last,
                    a,
                    self.caps,
                    held,
                    fault,
                    extra_live,
                    &mut self.scratch,
                    steps,
                    stop,
                )?;
                self.stats.preimages += 1;
                Ok(found)
            }
            TopMode::Replace(extra) => {
                // `self.coreach` belongs to `Lex`; NEVER reuse it on `S` unless the planted-fault test asks.
                let extra_live = if extra_uses_coreach {
                    (*self.coreach).as_ref()
                } else {
                    None
                };
                let found = run_one(
                    &extra.table,
                    last,
                    a,
                    self.caps,
                    held,
                    fault,
                    extra_live,
                    &mut self.scratch,
                    steps,
                    stop,
                )?;
                self.stats.preimages += 1;
                Ok(found)
            }
        }
    }

    /// The blocks, from the top layer down, that `run` applies to every word.
    fn block_plan(&self) -> Vec<Block> {
        let mut plan = Vec::new();
        let mut k = self.ids.len().saturating_sub(1);
        while k >= 1 {
            let (unit, reps) = self.repeat_at(k);
            let from = k - unit * reps;
            let layers = (from + 1..=k)
                .rev()
                .take(unit)
                .map(|j| self.ids[j])
                .collect();
            plan.push(Block { unit: layers, reps });
            k = from;
        }
        plan
    }

    /// Whether an early `Yes` may be tried on the passes of plan block `i`.
    fn witness_allowed(&self, i: usize) -> bool {
        #[cfg(test)]
        if self.mutation == Some(Mutation::NoWitness) {
            return false;
        }
        #[cfg(test)]
        if self.mutation == Some(Mutation::IdentityAlways) {
            return true;
        }
        self.ok_above.get(i).copied().unwrap_or(false)
    }

    /// An early `Yes`: whether the top layer can write a string of `a`, a pass under identity layers only (see the module header).
    fn witness(&mut self, a: &TokenNfa, stop: StopCb<'_, '_>) -> Result<bool, Halt> {
        if a.states() < self.witness_min {
            return Ok(false);
        }
        let caps = ScreenCaps {
            max_steps: self.witness_max,
            ..self.caps
        };
        let mut spent = 0u64;
        let held = self.held_bytes();
        let hit = match &self.top_mode {
            TopMode::Base | TopMode::Union(_) => top_writes_into_with_stop(
                &self.tables[self.ids[0]],
                a,
                &self.scratch.labels,
                caps,
                held,
                &mut spent,
                &mut self.scratch.top,
                stop,
            ),
            TopMode::Replace(extra) => top_writes_into_with_stop(
                &extra.table,
                a,
                &self.scratch.labels,
                caps,
                held,
                &mut spent,
                &mut self.scratch.top,
                stop,
            ),
        };
        self.witness_steps += spent;
        match hit {
            Ok(true) => {
                self.found = true;
                #[cfg(test)]
                {
                    self.witness_hits += 1;
                }
                Ok(true)
            }
            Err(Halt::Stopped) => Err(Halt::Stopped),
            Ok(false) | Err(Halt::Reason(_)) => Ok(false),
        }
    }

    fn unit_step(
        &mut self,
        unit: &[usize],
        a: &TokenNfa,
        steps: &mut u64,
        mut stop: StopCb<'_, '_>,
    ) -> Result<TokenNfa, Halt> {
        let mut out = self.step_stoppable(unit[0], a, steps, stop.as_deref_mut())?;
        if self.cur_ok && self.witness(&out, stop.as_deref_mut())? {
            return Ok(out);
        }
        for &id in &unit[1..] {
            out = self.step_stoppable(id, &out, steps, stop.as_deref_mut())?;
            if self.cur_ok && self.witness(&out, stop.as_deref_mut())? {
                return Ok(out);
            }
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
        match self.step_stoppable(id, a, steps, None) {
            Ok(next) => Ok(next),
            Err(Halt::Reason(r)) => Err(r),
            Err(Halt::Stopped) => unreachable!("step passes no stop callback"),
        }
    }

    fn step_stoppable(
        &mut self,
        id: usize,
        a: &TokenNfa,
        steps: &mut u64,
        stop: StopCb<'_, '_>,
    ) -> Result<TokenNfa, Halt> {
        #[cfg(test)]
        let fault = match self.mutation {
            Some(Mutation::Reduce(m)) => Some(m),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        let held = self.held_bytes();
        let next = preimage_with_stop(
            &self.tables[id],
            a,
            self.caps,
            held,
            steps,
            fault,
            &mut self.scratch,
            stop,
        )?;
        if *steps > self.caps.max_steps {
            return Err(ScreenReason::StepCap.into());
        }
        self.stats.preimages += 1;
        self.stats.peak_states = self.stats.peak_states.max(next.states());
        Ok(next)
    }

    pub(super) fn step_with_scratch(
        &mut self,
        id: usize,
        a: &TokenNfa,
        steps: &mut u64,
        scratch: &mut Scratch,
    ) -> Result<TokenNfa, Stop> {
        #[cfg(test)]
        let fault = match self.mutation {
            Some(Mutation::Reduce(m)) => Some(m),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        let held = self.held_bytes();
        let next = preimage(&self.tables[id], a, self.caps, held, steps, fault, scratch)?;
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
        mut stop: StopCb<'_, '_>,
    ) -> Result<TokenNfa, Halt> {
        if len == 1 {
            return self.unit_step(unit, &a, steps, stop);
        }
        let mut bytes = self.held_bytes() + a.bytes();
        let mut index: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        index.entry(key(&a)).or_default().push(0);
        let mut seen: Vec<TokenNfa> = vec![a];
        loop {
            let t = seen.len();
            let next = self.unit_step(unit, &seen[t - 1], steps, stop.as_deref_mut())?;
            if self.found || next.is_empty() || t == len {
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
                return Err(ScreenReason::ByteCap.into());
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
