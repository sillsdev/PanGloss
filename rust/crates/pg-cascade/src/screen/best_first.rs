//! Bounded weighted best-first (A*) extraction of distinct survivor strings from [`Ball`].

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use rustc_hash::{FxHashMap, FxHashSet};

use super::ball::Ball;
use crate::layer::Token;

/// How often heap pops poll the caller's optional cancellation flag.
const INTERRUPT_POLL_MASK: usize = 255;

/// Sentinel length for states that cannot reach a final state or can reach a final state via a cycle.
const LEN_INF: u32 = u32::MAX;

/// Per-operation non-negative weighted edit costs for [`Ball::best_first_strings`] (`None` disallows; exact match costs `0`).
pub trait WeightedEditCost {
    /// Cost of inserting output token `tok` without consuming a query token.
    fn insert(&self, tok: Token) -> Option<u64>;
    /// Cost of deleting query token `q` without emitting an output token.
    fn delete(&self, q: Token) -> Option<u64>;
    /// Cost of substituting query token `q` with distinct output token `tok`.
    fn substitute(&self, q: Token, tok: Token) -> Option<u64>;
    /// Cost of swapping adjacent distinct query tokens `(q0, q1)` to emit `(q1, q0)`.
    fn transpose(&self, q0: Token, q1: Token) -> Option<u64>;
}

/// Uniform weighted Damerau-Levenshtein (optimal string alignment) edit costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlatEditCost {
    pub insert: u64,
    pub delete: u64,
    pub substitute: u64,
    pub transpose: u64,
}

impl WeightedEditCost for FlatEditCost {
    #[inline]
    fn insert(&self, _tok: Token) -> Option<u64> {
        Some(self.insert)
    }

    #[inline]
    fn delete(&self, _q: Token) -> Option<u64> {
        Some(self.delete)
    }

    #[inline]
    fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
        Some(if q == tok { 0 } else { self.substitute })
    }

    #[inline]
    fn transpose(&self, _q0: Token, _q1: Token) -> Option<u64> {
        Some(self.transpose)
    }
}

/// Bounds and cooperative cancellation for [`Ball::best_first_strings`].
#[derive(Clone, Copy, Debug)]
pub struct BestFirstLimits<'a> {
    /// Inclusive maximum weighted edit cost to explore and emit.
    pub max_cost: u64,
    /// Maximum number of distinct survivor strings to return.
    pub max_results: usize,
    /// Maximum number of min-heap pops before returning [`BestFirstStopReason::StepCap`].
    pub max_pops: usize,
    /// Optional cooperative cancellation flag polled every 256 pops.
    pub interrupt: Option<&'a AtomicBool>,
}

/// Why [`Ball::best_first_strings`] terminated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BestFirstStopReason {
    /// Every distinct survivor within `max_cost` was emitted.
    Complete,
    /// Emitted `max_results` lowest-cost survivors while more remained within `max_cost`.
    MaxResults,
    /// Hit `max_pops` before finishing the search.
    StepCap,
    /// Caller's `interrupt` flag fired.
    Interrupted,
    /// A live cycle in the ball allows zero-cost insertion, which would not terminate.
    ZeroCostCycle,
}

/// Outcome of [`Ball::best_first_strings`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BestFirstOutcome {
    /// Distinct survivor strings and their exact minimum weighted edit cost, sorted by `(cost, tokens)`.
    pub results: Vec<(Vec<Token>, u64)>,
    /// Why extraction ended.
    pub stop: BestFirstStopReason,
    /// Number of min-heap entries popped.
    pub pops: usize,
}

/// Interned output prefix stored as a parent chain so heap entries stay O(1) to push.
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

    fn push(&mut self, parent: u32, tok: Token) -> u32 {
        if let Some(&id) = self.intern.get(&(parent, tok)) {
            return id;
        }
        let id = self.nodes.len() as u32;
        let len = self.nodes[parent as usize].len + 1;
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
    len: u32,
    prefix_id: u32,
    state: u32,
}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reverse order turns `BinaryHeap` into a min-heap on `(f, g, -q_pos, len, prefix_id, state)`.
        other
            .f
            .cmp(&self.f)
            .then_with(|| other.g.cmp(&self.g))
            .then_with(|| self.q_pos.cmp(&other.q_pos))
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

struct BallAnalysis {
    live: Vec<bool>,
    min_len: Vec<u32>,
    max_len: Vec<u32>,
    has_zero_cost_cycle: bool,
    min_ins_cost: Option<u64>,
    min_del_cost: Option<u64>,
}

/// Precomputes reachability, min/max distance-to-final, admissible cost lower bounds, and live zero-cost cycle check.
fn analyze_ball<C: WeightedEditCost>(ball: &Ball, query: &[Token], cost: &C) -> BallAnalysis {
    let n = ball.finals.len();
    if n == 0 {
        return BallAnalysis {
            live: Vec::new(),
            min_len: Vec::new(),
            max_len: Vec::new(),
            has_zero_cost_cycle: false,
            min_ins_cost: None,
            min_del_cost: None,
        };
    }
    let mut rev: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (s, row) in ball.arcs.iter().enumerate() {
        for &(_, to) in row {
            rev[to as usize].push(s as u32);
        }
    }
    // Forward reachability from start state 0.
    let mut fwd = vec![false; n];
    fwd[0] = true;
    let mut stack = vec![0u32];
    while let Some(s) = stack.pop() {
        for &(_, to) in &ball.arcs[s as usize] {
            if !std::mem::replace(&mut fwd[to as usize], true) {
                stack.push(to);
            }
        }
    }
    // Backward BFS from finals for exact `min_len_to_final` and co-reachability.
    let mut min_len = vec![LEN_INF; n];
    let mut queue = std::collections::VecDeque::new();
    for (s, &is_fin) in ball.finals.iter().enumerate() {
        if is_fin {
            min_len[s] = 0;
            queue.push_back(s as u32);
        }
    }
    while let Some(v) = queue.pop_front() {
        let next_d = min_len[v as usize].saturating_add(1);
        for &u in &rev[v as usize] {
            if min_len[u as usize] == LEN_INF {
                min_len[u as usize] = next_d;
                queue.push_back(u);
            }
        }
    }
    let live: Vec<bool> = (0..n).map(|s| fwd[s] && min_len[s] != LEN_INF).collect();
    if !live[0] {
        return BallAnalysis {
            live,
            min_len,
            max_len: vec![LEN_INF; n],
            has_zero_cost_cycle: false,
            min_ins_cost: None,
            min_del_cost: None,
        };
    }

    // Kahn's algorithm on the live subgraph (both forward and reverse) to find exact `max_len` and cycles.
    let mut out_deg = vec![0u32; n];
    let mut in_deg = vec![0u32; n];
    let mut live_rev: Vec<Vec<u32>> = vec![Vec::new(); n];
    for s in 0..n {
        if !live[s] {
            continue;
        }
        for &(_, to) in &ball.arcs[s] {
            let t = to as usize;
            if live[t] {
                out_deg[s] += 1;
                in_deg[t] += 1;
                live_rev[t].push(s as u32);
            }
        }
    }
    let mut rev_out_deg = out_deg.clone();
    let mut max_len = vec![LEN_INF; n];
    let mut q_rev: Vec<u32> = (0..n as u32)
        .filter(|&s| live[s as usize] && rev_out_deg[s as usize] == 0)
        .collect();
    for &s in &q_rev {
        max_len[s as usize] = 0;
    }
    let mut acyclic_rev = vec![false; n];
    while let Some(v) = q_rev.pop() {
        acyclic_rev[v as usize] = true;
        let mut best = 0u32;
        for &(_, to) in &ball.arcs[v as usize] {
            let t = to as usize;
            if live[t] && max_len[t] != LEN_INF {
                best = best.max(max_len[t].saturating_add(1));
            }
        }
        max_len[v as usize] = best;
        for &u in &live_rev[v as usize] {
            let slot = &mut rev_out_deg[u as usize];
            *slot -= 1;
            if *slot == 0 {
                q_rev.push(u);
            }
        }
    }
    let mut q_fwd: Vec<u32> = (0..n as u32)
        .filter(|&s| live[s as usize] && in_deg[s as usize] == 0)
        .collect();
    let mut acyclic_fwd = vec![false; n];
    while let Some(u) = q_fwd.pop() {
        acyclic_fwd[u as usize] = true;
        for &(_, to) in &ball.arcs[u as usize] {
            let t = to as usize;
            if live[t] {
                let slot = &mut in_deg[t];
                *slot -= 1;
                if *slot == 0 {
                    q_fwd.push(to);
                }
            }
        }
    }
    let on_cycle = |s: usize| live[s] && !acyclic_rev[s] && !acyclic_fwd[s];

    let mut min_ins_cost: Option<u64> = None;
    let mut has_zero_cost_cycle = false;
    let mut ins_cache: FxHashMap<Token, Option<u64>> = FxHashMap::default();
    for s in 0..n {
        if !live[s] {
            continue;
        }
        for &(tok, to) in &ball.arcs[s] {
            let t = to as usize;
            if !live[t] {
                continue;
            }
            let ins = *ins_cache.entry(tok).or_insert_with(|| cost.insert(tok));
            if let Some(c) = ins {
                min_ins_cost = Some(min_ins_cost.map_or(c, |m| m.min(c)));
                if c == 0 && on_cycle(s) && on_cycle(t) {
                    has_zero_cost_cycle = true;
                }
            }
        }
    }
    let mut min_del_cost: Option<u64> = None;
    for &q in query {
        if let Some(c) = cost.delete(q) {
            min_del_cost = Some(min_del_cost.map_or(c, |m| m.min(c)));
        }
    }
    BallAnalysis {
        live,
        min_len,
        max_len,
        has_zero_cost_cycle,
        min_ins_cost,
        min_del_cost,
    }
}

impl BallAnalysis {
    /// Admissible lower bound on cost from `(state, q_pos)` to any accepting `(final, query.len())`.
    fn heuristic(&self, state: u32, q_pos: usize, q_len: usize) -> Option<u64> {
        let s = state as usize;
        if !self.live[s] {
            return None;
        }
        let rem_q = (q_len - q_pos) as u32;
        let min_l = self.min_len[s];
        let mut h = 0u64;
        if min_l > rem_q {
            let shortfall = u64::from(min_l - rem_q);
            let ins = self.min_ins_cost?;
            h = h.max(shortfall.saturating_mul(ins));
        }
        let max_l = self.max_len[s];
        if max_l != LEN_INF && rem_q > max_l {
            let excess = u64::from(rem_q - max_l);
            let del = self.min_del_cost?;
            h = h.max(excess.saturating_mul(del));
        }
        Some(h)
    }
}

impl Ball {
    /// Extracts distinct survivors in non-decreasing weighted Damerau-Levenshtein (optimal string alignment) cost from `query`.
    pub fn best_first_strings<C: WeightedEditCost>(
        &self,
        query: &[Token],
        cost: &C,
        limits: BestFirstLimits<'_>,
    ) -> BestFirstOutcome {
        let analysis = analyze_ball(self, query, cost);
        if analysis.live.is_empty() || !analysis.live[0] {
            return BestFirstOutcome {
                results: Vec::new(),
                stop: BestFirstStopReason::Complete,
                pops: 0,
            };
        }
        if analysis.has_zero_cost_cycle {
            return BestFirstOutcome {
                results: Vec::new(),
                stop: BestFirstStopReason::ZeroCostCycle,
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
        let Some(h0) = analysis.heuristic(0, 0, q_len) else {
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

        let mut arena = PrefixArena::new();
        let mut heap = BinaryHeap::new();
        let mut best_cost: FxHashMap<(u32, u32, u32), u64> = FxHashMap::default();
        let mut emitted: FxHashSet<u32> = FxHashSet::default();
        let mut results: Vec<(Vec<Token>, u64)> = Vec::new();
        let mut pending_tier: Vec<(Vec<Token>, u64)> = Vec::new();
        let mut tier_cost: Option<u64> = None;

        let start = HeapItem {
            f: h0,
            g: 0,
            q_pos: 0,
            len: 0,
            prefix_id: 0,
            state: 0,
        };
        best_cost.insert((0, 0, 0), 0);
        heap.push(start);

        let mut pops = 0usize;
        let flush_tier = |pending: &mut Vec<(Vec<Token>, u64)>,
                          results: &mut Vec<(Vec<Token>, u64)>,
                          max_results: usize|
         -> bool {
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
        };

        let push_state = |heap: &mut BinaryHeap<HeapItem>,
                          best_cost: &mut FxHashMap<(u32, u32, u32), u64>,
                          prefix_id: u32,
                          prefix_len: u32,
                          state: u32,
                          q_pos: usize,
                          g: u64| {
            if g > limits.max_cost {
                return;
            }
            let Some(h) = analysis.heuristic(state, q_pos, q_len) else {
                return;
            };
            let Some(f) = g.checked_add(h) else {
                return;
            };
            if f > limits.max_cost {
                return;
            }
            let q_u32 = q_pos as u32;
            let key = (prefix_id, state, q_u32);
            if let Some(&prev) = best_cost.get(&key) {
                if prev <= g {
                    return;
                }
            }
            best_cost.insert(key, g);
            heap.push(HeapItem {
                f,
                g,
                q_pos: q_u32,
                len: prefix_len,
                prefix_id,
                state,
            });
        };

        let mut stop_reason = BestFirstStopReason::Complete;
        while let Some(item) = heap.pop() {
            if (pops & INTERRUPT_POLL_MASK) == 0
                && limits
                    .interrupt
                    .is_some_and(|flag| flag.load(AtomicOrdering::Relaxed))
            {
                stop_reason = BestFirstStopReason::Interrupted;
                break;
            }
            if pops >= limits.max_pops {
                stop_reason = BestFirstStopReason::StepCap;
                break;
            }
            if let Some(tc) = tier_cost {
                if item.f > tc {
                    let hit_limit = flush_tier(&mut pending_tier, &mut results, limits.max_results);
                    tier_cost = None;
                    if hit_limit || results.len() >= limits.max_results {
                        stop_reason = BestFirstStopReason::MaxResults;
                        break;
                    }
                }
            }
            let key = (item.prefix_id, item.state, item.q_pos);
            if best_cost.get(&key).copied().is_some_and(|c| c < item.g) {
                continue;
            }
            pops += 1;

            let q_pos = item.q_pos as usize;
            let state = item.state as usize;
            if q_pos == q_len && self.finals[state] && emitted.insert(item.prefix_id) {
                if tier_cost.is_none() {
                    tier_cost = Some(item.g);
                }
                pending_tier.push((arena.materialize(item.prefix_id), item.g));
            }

            // 1. Insert: emit a live ball arc without advancing `q_pos`.
            for &(tok, to) in &self.arcs[state] {
                if !analysis.live[to as usize] {
                    continue;
                }
                if let Some(op_cost) = cost.insert(tok) {
                    if let Some(ng) = item.g.checked_add(op_cost) {
                        let next_prefix = arena.push(item.prefix_id, tok);
                        push_state(
                            &mut heap,
                            &mut best_cost,
                            next_prefix,
                            item.len + 1,
                            to,
                            q_pos,
                            ng,
                        );
                    }
                }
            }

            if q_pos < q_len {
                let q0 = query[q_pos];
                // 2. Delete: consume `q0` without emitting a token.
                if let Some(op_cost) = cost.delete(q0) {
                    if let Some(ng) = item.g.checked_add(op_cost) {
                        push_state(
                            &mut heap,
                            &mut best_cost,
                            item.prefix_id,
                            item.len,
                            item.state,
                            q_pos + 1,
                            ng,
                        );
                    }
                }

                // 3. Match / Substitute: consume `q0` and emit a live ball arc.
                for &(tok, to) in &self.arcs[state] {
                    if !analysis.live[to as usize] {
                        continue;
                    }
                    let op_cost = if tok == q0 {
                        Some(0)
                    } else {
                        cost.substitute(q0, tok)
                    };
                    if let Some(op_cost) = op_cost {
                        if let Some(ng) = item.g.checked_add(op_cost) {
                            let next_prefix = arena.push(item.prefix_id, tok);
                            push_state(
                                &mut heap,
                                &mut best_cost,
                                next_prefix,
                                item.len + 1,
                                to,
                                q_pos + 1,
                                ng,
                            );
                        }
                    }
                }

                // 4. Transpose: swap adjacent distinct `(q0, q1)` across two live ball arcs.
                if q_pos + 1 < q_len {
                    let q1 = query[q_pos + 1];
                    if q0 != q1 {
                        if let Some(op_cost) = cost.transpose(q0, q1) {
                            if let Some(ng) = item.g.checked_add(op_cost) {
                                for &(tok1, mid) in &self.arcs[state] {
                                    if tok1 != q1 || !analysis.live[mid as usize] {
                                        continue;
                                    }
                                    for &(tok2, to) in &self.arcs[mid as usize] {
                                        if tok2 != q0 || !analysis.live[to as usize] {
                                            continue;
                                        }
                                        let p1 = arena.push(item.prefix_id, tok1);
                                        let p2 = arena.push(p1, tok2);
                                        push_state(
                                            &mut heap,
                                            &mut best_cost,
                                            p2,
                                            item.len + 2,
                                            to,
                                            q_pos + 2,
                                            ng,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if matches!(stop_reason, BestFirstStopReason::Complete) && !pending_tier.is_empty() {
            let hit_limit = flush_tier(&mut pending_tier, &mut results, limits.max_results);
            if hit_limit {
                stop_reason = BestFirstStopReason::MaxResults;
            }
        }
        // Only flush completed tiers on early stops so no partial boundary tier is returned.
        BestFirstOutcome {
            results,
            stop: stop_reason,
            pops,
        }
    }
}
