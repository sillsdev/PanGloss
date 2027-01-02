//! Shared weighted best-first (A*) edit-distance engine for `Ball` and `SurfaceNfa`.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use rustc_hash::{FxHashMap, FxHashSet};

use super::best_first::{BestFirstLimits, BestFirstOutcome, BestFirstStopReason, WeightedEditCost};
use crate::layer::Token;

/// Bitmask controlling how often search and analysis loops poll the caller's stop check.
pub(super) const INTERRUPT_POLL_MASK: usize = 255;

/// Outcome of an on-demand zero-cost-insert safety check on an automaton transition target.
pub(super) enum ZeroInsertAction {
    Allow,
    ZeroCostCycle,
    Interrupted,
}

/// Internal adapter unifying `Ball` and `SurfaceNfa` for `run_best_first`.
pub(super) trait EditAutomaton {
    /// Start state identifier.
    fn start_state(&self) -> u32;
    /// Whether `state` is accepting.
    fn is_final(&self, state: u32) -> bool;
    /// Whether `state` can reach an accepting state.
    fn is_live(&self, state: u32) -> bool;
    /// Whether state domination keys must distinguish `edits_used`.
    fn track_edits(&self) -> bool;
    /// Admissible lower bound from `(state, q_pos)` to acceptance (`None` prunes the state).
    fn heuristic(
        &self,
        state: u32,
        q_pos: usize,
        q_len: usize,
        edits_used: u8,
        max_edits: Option<u8>,
    ) -> Option<u64>;
    /// Calls `f(tok, to)` for each live outgoing arc; stops early if `f` returns `false`.
    fn for_each_live_arc(&self, state: u32, f: impl FnMut(Token, u32) -> bool) -> bool;
    /// Calls `f(to)` for each live outgoing arc labeled `tok`.
    fn for_each_live_target(&self, state: u32, tok: Token, f: impl FnMut(u32));
    /// Checks whether inserting onto `to` at zero cost when `max_edits` is `None` risks a live cycle.
    fn check_zero_cost_insert(
        &self,
        to: u32,
        zero_safe: &mut FxHashSet<u32>,
        stop_check: &mut dyn FnMut() -> bool,
    ) -> ZeroInsertAction {
        let _ = (to, zero_safe, stop_check);
        ZeroInsertAction::Allow
    }
}

/// Computes the minimum cost of `ab -> (t1, t2)` via composed `trans+sub` or `sub+trans` (excluding 1-edit cases).
pub(super) fn composed_sub_trans_cost<C: WeightedEditCost>(
    cost: &C,
    a: Token,
    b: Token,
    t1: Token,
    t2: Token,
) -> Option<u64> {
    let mut best: Option<u64> = None;
    let mut consider = |c: Option<u64>| {
        if let Some(v) = c {
            best = Some(best.map_or(v, |prev| prev.min(v)));
        }
    };
    if t2 == a && t1 != a && t1 != b {
        if a != b {
            consider(
                cost.transpose(a, b)
                    .zip(cost.substitute(b, t1))
                    .and_then(|(c1, c2)| c1.checked_add(c2)),
            );
        }
        consider(
            cost.substitute(b, t1)
                .zip(cost.transpose(a, t1))
                .and_then(|(c1, c2)| c1.checked_add(c2)),
        );
    }
    if t1 == b && t2 != b && t2 != a {
        if a != b {
            consider(
                cost.transpose(a, b)
                    .zip(cost.substitute(a, t2))
                    .and_then(|(c1, c2)| c1.checked_add(c2)),
            );
        }
        consider(
            cost.substitute(a, t2)
                .zip(cost.transpose(t2, b))
                .and_then(|(c1, c2)| c1.checked_add(c2)),
        );
    }
    best
}

/// Interned output prefix stored as a parent chain so heap pushes stay O(1).
#[derive(Clone, Copy)]
struct PrefixNode {
    parent: u32,
    tok: Token,
    len: u32,
}

struct PrefixArena {
    nodes: Vec<PrefixNode>,
    intern: FxHashMap<(u32, Token), u32>,
}

impl PrefixArena {
    fn new() -> Self {
        Self {
            nodes: vec![PrefixNode {
                parent: u32::MAX,
                tok: 0,
                len: 0,
            }],
            intern: FxHashMap::default(),
        }
    }

    #[inline]
    fn get(&self, parent: u32, tok: Token) -> Option<u32> {
        self.intern.get(&(parent, tok)).copied()
    }

    fn push(&mut self, parent: u32, tok: Token) -> u32 {
        if let Some(&id) = self.intern.get(&(parent, tok)) {
            return id;
        }
        let id = u32::try_from(self.nodes.len()).expect("prefix arena exceeded u32::MAX nodes");
        let len = self.nodes[parent as usize]
            .len
            .checked_add(1)
            .expect("prefix length exceeded u32::MAX");
        self.nodes.push(PrefixNode { parent, tok, len });
        self.intern.insert((parent, tok), id);
        id
    }

    fn materialize(&self, mut id: u32) -> Vec<Token> {
        let len = self.nodes[id as usize].len as usize;
        let mut out = Vec::with_capacity(len);
        while id != 0 {
            let node = self.nodes[id as usize];
            out.push(node.tok);
            id = node.parent;
        }
        out.reverse();
        out
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct HeapItem {
    f: u64,
    g: u64,
    q_pos: u32,
    edits_used: u8,
    len: u32,
    prefix_id: u32,
    state: u32,
}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap on `f`, breaking ties toward larger `g` (closer to goal), then `q_pos` desc.
        other
            .f
            .cmp(&self.f)
            .then_with(|| self.g.cmp(&other.g))
            .then_with(|| self.q_pos.cmp(&other.q_pos))
            .then_with(|| other.edits_used.cmp(&self.edits_used))
            .then_with(|| other.len.cmp(&self.len))
            .then_with(|| other.prefix_id.cmp(&self.prefix_id))
            .then_with(|| other.state.cmp(&self.state))
    }
}

impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Key uniquely identifying a search configuration; `edits_key` is 0 when `track_edits` is false.
type StateKey = (u32, u32, u32, u8);

fn flush_tier(
    pending: &mut Vec<(Vec<Token>, u64)>,
    results: &mut Vec<(Vec<Token>, u64)>,
    max_results: usize,
) -> bool {
    if pending.is_empty() {
        return false;
    }
    pending.sort_by(|a, b| a.0.cmp(&b.0));
    for entry in pending.drain(..) {
        if results.len() >= max_results {
            return true;
        }
        results.push(entry);
    }
    false
}

/// Runs bounded weighted best-first extraction over any `EditAutomaton`.
pub(super) fn run_best_first<A: EditAutomaton, C: WeightedEditCost>(
    automaton: &A,
    query: &[Token],
    cost: &C,
    max_edits: Option<u8>,
    limits: BestFirstLimits<'_>,
    stop_check: &mut dyn FnMut() -> bool,
) -> BestFirstOutcome {
    let start = automaton.start_state();
    if !automaton.is_live(start) {
        return BestFirstOutcome {
            results: Vec::new(),
            stop: BestFirstStopReason::Complete,
            pops: 0,
        };
    }
    if limits.max_results == 0 {
        return BestFirstOutcome {
            results: Vec::new(),
            stop: BestFirstStopReason::MaxResults,
            pops: 0,
        };
    }
    let q_len = query.len();
    let _ = u32::try_from(q_len).expect("query length exceeded u32::MAX");
    let Some(h0) = automaton.heuristic(start, 0, q_len, 0, max_edits) else {
        return BestFirstOutcome {
            results: Vec::new(),
            stop: BestFirstStopReason::Complete,
            pops: 0,
        };
    };
    if h0 > limits.max_cost {
        return BestFirstOutcome {
            results: Vec::new(),
            stop: BestFirstStopReason::Complete,
            pops: 0,
        };
    }

    let track_edits = automaton.track_edits();
    let key_edits = |edits: u8| if track_edits { edits } else { 0 };

    let mut arena = PrefixArena::new();
    let mut heap = BinaryHeap::new();
    let mut best_cost: FxHashMap<StateKey, u64> = FxHashMap::default();
    let mut emitted: FxHashSet<u32> = FxHashSet::default();
    let mut results: Vec<(Vec<Token>, u64)> = Vec::new();
    let mut pending_tier: Vec<(Vec<Token>, u64)> = Vec::new();
    let mut tier_cost: Option<u64> = None;
    let mut zero_safe: FxHashSet<u32> = FxHashSet::default();

    best_cost.insert((0, start, 0, 0), 0);
    heap.push(HeapItem {
        f: h0,
        g: 0,
        q_pos: 0,
        edits_used: 0,
        len: 0,
        prefix_id: 0,
        state: start,
    });

    let candidate_f = |state: u32, q_pos: usize, edits_used: u8, g: u64| -> Option<u64> {
        if g > limits.max_cost {
            return None;
        }
        let h = automaton.heuristic(state, q_pos, q_len, edits_used, max_edits)?;
        let f = g.checked_add(h)?;
        (f <= limits.max_cost).then_some(f)
    };

    let try_push = |heap: &mut BinaryHeap<HeapItem>,
                    best_cost: &mut FxHashMap<StateKey, u64>,
                    prefix_id: u32,
                    len: u32,
                    state: u32,
                    q_pos: u32,
                    edits_used: u8,
                    g: u64,
                    f: u64| {
        let key = (prefix_id, state, q_pos, key_edits(edits_used));
        if best_cost.get(&key).copied().is_some_and(|prev| prev <= g) {
            return;
        }
        best_cost.insert(key, g);
        heap.push(HeapItem {
            f,
            g,
            q_pos,
            edits_used,
            len,
            prefix_id,
            state,
        });
    };

    let is_dom1 = |best_cost: &FxHashMap<StateKey, u64>,
                   arena: &PrefixArena,
                   parent: u32,
                   tok: Token,
                   state: u32,
                   q_pos: u32,
                   edits_used: u8,
                   g: u64|
     -> bool {
        let Some(existing) = arena.get(parent, tok) else {
            return false;
        };
        best_cost
            .get(&(existing, state, q_pos, key_edits(edits_used)))
            .copied()
            .is_some_and(|prev| prev <= g)
    };

    let is_dom2 = |best_cost: &FxHashMap<StateKey, u64>,
                   arena: &PrefixArena,
                   parent: u32,
                   t1: Token,
                   t2: Token,
                   state: u32,
                   q_pos: u32,
                   edits_used: u8,
                   g: u64|
     -> bool {
        arena
            .get(parent, t1)
            .and_then(|p1| arena.get(p1, t2))
            .is_some_and(|p2| {
                best_cost
                    .get(&(p2, state, q_pos, key_edits(edits_used)))
                    .copied()
                    .is_some_and(|prev| prev <= g)
            })
    };

    let is_dom3 = |best_cost: &FxHashMap<StateKey, u64>,
                   arena: &PrefixArena,
                   parent: u32,
                   t1: Token,
                   t2: Token,
                   t3: Token,
                   state: u32,
                   q_pos: u32,
                   edits_used: u8,
                   g: u64|
     -> bool {
        arena
            .get(parent, t1)
            .and_then(|p1| arena.get(p1, t2))
            .and_then(|p2| arena.get(p2, t3))
            .is_some_and(|p3| {
                best_cost
                    .get(&(p3, state, q_pos, key_edits(edits_used)))
                    .copied()
                    .is_some_and(|prev| prev <= g)
            })
    };

    let mut pops = 0usize;
    let mut raw_pops = 0usize;
    let mut stop_reason = BestFirstStopReason::Complete;
    while let Some(item) = heap.pop() {
        if (raw_pops & INTERRUPT_POLL_MASK) == 0 && stop_check() {
            stop_reason = BestFirstStopReason::Interrupted;
            break;
        }
        raw_pops += 1;
        // Flush any completed cost tier before enforcing `max_pops`.
        if let Some(tc) = tier_cost {
            if item.f > tc {
                let overflowed = flush_tier(&mut pending_tier, &mut results, limits.max_results);
                tier_cost = None;
                if overflowed {
                    stop_reason = BestFirstStopReason::MaxResults;
                    break;
                }
            }
        }
        if pops >= limits.max_pops {
            stop_reason = BestFirstStopReason::StepCap;
            break;
        }
        let key = (
            item.prefix_id,
            item.state,
            item.q_pos,
            key_edits(item.edits_used),
        );
        if best_cost
            .get(&key)
            .copied()
            .is_some_and(|prev| prev < item.g)
        {
            continue;
        }
        pops += 1;

        let q_pos = item.q_pos as usize;
        let state = item.state;
        if q_pos == q_len && automaton.is_final(state) && emitted.insert(item.prefix_id) {
            // Once `results` is full, confirming one more survivor proves `MaxResults`.
            if results.len() >= limits.max_results {
                stop_reason = BestFirstStopReason::MaxResults;
                break;
            }
            if tier_cost.is_none() {
                tier_cost = Some(item.g);
            }
            pending_tier.push((arena.materialize(item.prefix_id), item.g));
        }

        let can_edit = max_edits.is_none_or(|m| item.edits_used < m);
        let next_edits = if track_edits {
            item.edits_used.saturating_add(1)
        } else {
            0
        };

        if can_edit {
            // 1. Insert: emit a live arc without advancing `q_pos`.
            automaton.for_each_live_arc(state, |tok, to| {
                if let Some(op_cost) = cost.insert(tok) {
                    if op_cost == 0 && max_edits.is_none() {
                        match automaton.check_zero_cost_insert(to, &mut zero_safe, stop_check) {
                            ZeroInsertAction::Allow => {}
                            ZeroInsertAction::ZeroCostCycle => {
                                stop_reason = BestFirstStopReason::ZeroCostCycle;
                                return false;
                            }
                            ZeroInsertAction::Interrupted => {
                                stop_reason = BestFirstStopReason::Interrupted;
                                return false;
                            }
                        }
                    }
                    if let Some(ng) = item.g.checked_add(op_cost) {
                        if let Some(nf) = candidate_f(to, q_pos, next_edits, ng) {
                            if !is_dom1(
                                &best_cost,
                                &arena,
                                item.prefix_id,
                                tok,
                                to,
                                item.q_pos,
                                next_edits,
                                ng,
                            ) {
                                let pid = arena.push(item.prefix_id, tok);
                                try_push(
                                    &mut heap,
                                    &mut best_cost,
                                    pid,
                                    item.len + 1,
                                    to,
                                    item.q_pos,
                                    next_edits,
                                    ng,
                                    nf,
                                );
                            }
                        }
                    }
                }
                true
            });
            if !matches!(stop_reason, BestFirstStopReason::Complete) {
                break;
            }

            if q_pos < q_len {
                let q0 = query[q_pos];
                let nq = q_pos + 1;
                let nq_u32 = item.q_pos + 1;

                // 2. Delete: consume `q0` without advancing the automaton.
                if let Some(op_cost) = cost.delete(q0) {
                    if let Some(ng) = item.g.checked_add(op_cost) {
                        if let Some(nf) = candidate_f(state, nq, next_edits, ng) {
                            try_push(
                                &mut heap,
                                &mut best_cost,
                                item.prefix_id,
                                item.len,
                                state,
                                nq_u32,
                                next_edits,
                                ng,
                                nf,
                            );
                        }
                    }
                }

                // 3. Match (`tok == q0`, 0 edits, 0 cost) or Substitute (`tok != q0`, 1 edit).
                automaton.for_each_live_arc(state, |tok, to| {
                    let (e, op_cost) = if tok == q0 {
                        (item.edits_used, Some(0))
                    } else {
                        (next_edits, cost.substitute(q0, tok))
                    };
                    if let Some(op_cost) = op_cost {
                        if let Some(ng) = item.g.checked_add(op_cost) {
                            if let Some(nf) = candidate_f(to, nq, e, ng) {
                                if !is_dom1(
                                    &best_cost,
                                    &arena,
                                    item.prefix_id,
                                    tok,
                                    to,
                                    nq_u32,
                                    e,
                                    ng,
                                ) {
                                    let pid = arena.push(item.prefix_id, tok);
                                    try_push(
                                        &mut heap,
                                        &mut best_cost,
                                        pid,
                                        item.len + 1,
                                        to,
                                        nq_u32,
                                        e,
                                        ng,
                                        nf,
                                    );
                                }
                            }
                        }
                    }
                    true
                });

                // 4. Adjacent transpose: 2-arc lookup `(q1 -> mid, q0 -> to)` for `q0 != q1`.
                if q_pos + 1 < q_len {
                    let q1 = query[q_pos + 1];
                    if q0 != q1 {
                        if let Some(op_cost) = cost.transpose(q0, q1) {
                            if let Some(ng) = item.g.checked_add(op_cost) {
                                if ng <= limits.max_cost {
                                    let nq2 = q_pos + 2;
                                    let nq2_u32 = item.q_pos + 2;
                                    automaton.for_each_live_target(state, q1, |mid| {
                                        automaton.for_each_live_target(mid, q0, |to| {
                                            if let Some(nf) = candidate_f(to, nq2, next_edits, ng) {
                                                if !is_dom2(
                                                    &best_cost,
                                                    &arena,
                                                    item.prefix_id,
                                                    q1,
                                                    q0,
                                                    to,
                                                    nq2_u32,
                                                    next_edits,
                                                    ng,
                                                ) {
                                                    let p1 = arena.push(item.prefix_id, q1);
                                                    let p2 = arena.push(p1, q0);
                                                    try_push(
                                                        &mut heap,
                                                        &mut best_cost,
                                                        p2,
                                                        item.len + 2,
                                                        to,
                                                        nq2_u32,
                                                        next_edits,
                                                        ng,
                                                        nf,
                                                    );
                                                }
                                            }
                                        });
                                    });
                                }
                            }
                        }
                    }
                }
            }
        } else if q_pos < q_len {
            // Edit budget exhausted: match exact query token at zero extra cost.
            let q0 = query[q_pos];
            let nq = q_pos + 1;
            let nq_u32 = item.q_pos + 1;
            let ng = item.g;
            automaton.for_each_live_target(state, q0, |to| {
                if let Some(nf) = candidate_f(to, nq, item.edits_used, ng) {
                    if !is_dom1(
                        &best_cost,
                        &arena,
                        item.prefix_id,
                        q0,
                        to,
                        nq_u32,
                        item.edits_used,
                        ng,
                    ) {
                        let pid = arena.push(item.prefix_id, q0);
                        try_push(
                            &mut heap,
                            &mut best_cost,
                            pid,
                            item.len + 1,
                            to,
                            nq_u32,
                            item.edits_used,
                            ng,
                            nf,
                        );
                    }
                }
            });
        }

        // 5. Optional composed 2-step Damerau-Levenshtein overlap macros (consumes 2 edits).
        let can_edit2 = limits.composed_damerau2
            && max_edits.is_none_or(|m| item.edits_used.saturating_add(1) < m);
        if can_edit2 && q_pos + 1 < q_len {
            let a = query[q_pos];
            let b = query[q_pos + 1];
            let e2 = if track_edits {
                item.edits_used.saturating_add(2)
            } else {
                0
            };
            let nq2 = q_pos + 2;
            let nq2_u32 = item.q_pos + 2;
            let trans_ab = if a != b { cost.transpose(a, b) } else { None };
            automaton.for_each_live_arc(state, |t1, mid| {
                automaton.for_each_live_arc(mid, |t2, to| {
                    if let Some(op_cost) = composed_sub_trans_cost(cost, a, b, t1, t2) {
                        if let Some(ng) = item.g.checked_add(op_cost) {
                            if let Some(nf) = candidate_f(to, nq2, e2, ng) {
                                if !is_dom2(
                                    &best_cost,
                                    &arena,
                                    item.prefix_id,
                                    t1,
                                    t2,
                                    to,
                                    nq2_u32,
                                    e2,
                                    ng,
                                ) {
                                    let p1 = arena.push(item.prefix_id, t1);
                                    let p2 = arena.push(p1, t2);
                                    try_push(
                                        &mut heap,
                                        &mut best_cost,
                                        p2,
                                        item.len + 2,
                                        to,
                                        nq2_u32,
                                        e2,
                                        ng,
                                        nf,
                                    );
                                }
                            }
                        }
                    }
                    // trans(a, b) + ins(x): ab -> b x a
                    if t1 == b {
                        if let Some(tc) = trans_ab {
                            if let Some(ic) = cost.insert(t2) {
                                if let Some(ng) =
                                    tc.checked_add(ic).and_then(|c| item.g.checked_add(c))
                                {
                                    if ng <= limits.max_cost {
                                        automaton.for_each_live_target(to, a, |to3| {
                                            if let Some(nf) = candidate_f(to3, nq2, e2, ng) {
                                                if !is_dom3(
                                                    &best_cost,
                                                    &arena,
                                                    item.prefix_id,
                                                    b,
                                                    t2,
                                                    a,
                                                    to3,
                                                    nq2_u32,
                                                    e2,
                                                    ng,
                                                ) {
                                                    let p1 = arena.push(item.prefix_id, b);
                                                    let p2 = arena.push(p1, t2);
                                                    let p3 = arena.push(p2, a);
                                                    try_push(
                                                        &mut heap,
                                                        &mut best_cost,
                                                        p3,
                                                        item.len + 3,
                                                        to3,
                                                        nq2_u32,
                                                        e2,
                                                        ng,
                                                        nf,
                                                    );
                                                }
                                            }
                                        });
                                    }
                                }
                            }
                        }
                    }
                    true
                });
                true
            });
            if q_pos + 2 < q_len {
                let c = query[q_pos + 2];
                let nq3 = q_pos + 3;
                let nq3_u32 = item.q_pos + 3;
                // del(b) + trans(a, c): abc -> ca
                if a != c {
                    if let Some(op_cost) = cost
                        .delete(b)
                        .zip(cost.transpose(a, c))
                        .and_then(|(d, t)| d.checked_add(t))
                    {
                        if let Some(ng) = item.g.checked_add(op_cost) {
                            if ng <= limits.max_cost {
                                automaton.for_each_live_target(state, c, |mid| {
                                    automaton.for_each_live_target(mid, a, |to| {
                                        if let Some(nf) = candidate_f(to, nq3, e2, ng) {
                                            if !is_dom2(
                                                &best_cost,
                                                &arena,
                                                item.prefix_id,
                                                c,
                                                a,
                                                to,
                                                nq3_u32,
                                                e2,
                                                ng,
                                            ) {
                                                let p1 = arena.push(item.prefix_id, c);
                                                let p2 = arena.push(p1, a);
                                                try_push(
                                                    &mut heap,
                                                    &mut best_cost,
                                                    p2,
                                                    item.len + 2,
                                                    to,
                                                    nq3_u32,
                                                    e2,
                                                    ng,
                                                    nf,
                                                );
                                            }
                                        }
                                    });
                                });
                            }
                        }
                    }
                }
                // trans+trans: abc -> bca and abc -> cab
                let trans_bca = if a != b && a != c {
                    trans_ab
                        .zip(cost.transpose(a, c))
                        .and_then(|(t1, t2)| t1.checked_add(t2))
                } else {
                    None
                };
                let trans_cab = if b != c && a != c {
                    cost.transpose(b, c)
                        .zip(cost.transpose(a, c))
                        .and_then(|(t1, t2)| t1.checked_add(t2))
                } else {
                    None
                };
                for (op_cost, o1, o2, o3) in [(trans_bca, b, c, a), (trans_cab, c, a, b)] {
                    let Some(op_cost) = op_cost else { continue };
                    let Some(ng) = item.g.checked_add(op_cost) else {
                        continue;
                    };
                    if ng > limits.max_cost {
                        continue;
                    }
                    automaton.for_each_live_target(state, o1, |m1| {
                        automaton.for_each_live_target(m1, o2, |m2| {
                            automaton.for_each_live_target(m2, o3, |to| {
                                if let Some(nf) = candidate_f(to, nq3, e2, ng) {
                                    if !is_dom3(
                                        &best_cost,
                                        &arena,
                                        item.prefix_id,
                                        o1,
                                        o2,
                                        o3,
                                        to,
                                        nq3_u32,
                                        e2,
                                        ng,
                                    ) {
                                        let p1 = arena.push(item.prefix_id, o1);
                                        let p2 = arena.push(p1, o2);
                                        let p3 = arena.push(p2, o3);
                                        try_push(
                                            &mut heap,
                                            &mut best_cost,
                                            p3,
                                            item.len + 3,
                                            to,
                                            nq3_u32,
                                            e2,
                                            ng,
                                            nf,
                                        );
                                    }
                                }
                            });
                        });
                    });
                }
            }
        }
    }

    if matches!(stop_reason, BestFirstStopReason::Complete) && !pending_tier.is_empty() {
        let overflowed = flush_tier(&mut pending_tier, &mut results, limits.max_results);
        if overflowed {
            stop_reason = BestFirstStopReason::MaxResults;
        }
    }
    BestFirstOutcome {
        results: if matches!(stop_reason, BestFirstStopReason::ZeroCostCycle) {
            Vec::new()
        } else {
            results
        },
        stop: stop_reason,
        pops,
    }
}
