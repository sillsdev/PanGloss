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
    /// When `true`, enables composed 2-step Damerau-Levenshtein overlap macros (`trans+sub`/`sub+trans`, `trans+ins`, `del+trans`, `trans+trans`).
    pub composed_damerau2: bool,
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
    len: u32,
    prefix_id: u32,
    state: u32,
}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap on `f`, breaking ties toward larger `g` (closer to goal), then `q_pos` desc, `len`, `prefix_id`, `state`.
        other
            .f
            .cmp(&self.f)
            .then_with(|| self.g.cmp(&other.g))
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

/// Precomputes reachability, distance bounds, and live zero-cost cycle check; returns `None` if stopped.
fn analyze_ball<C: WeightedEditCost>(
    ball: &Ball,
    query: &[Token],
    cost: &C,
    should_stop: &mut dyn FnMut() -> bool,
) -> Option<BallAnalysis> {
    if should_stop() {
        return None;
    }
    let mut ticks = 0usize;
    let mut poll = |force: bool| -> bool {
        let stop = (force || (ticks & INTERRUPT_POLL_MASK) == 0) && should_stop();
        ticks += 1;
        stop
    };
    let n = ball.finals.len();
    if n == 0 {
        return Some(BallAnalysis {
            live: Vec::new(),
            min_len: Vec::new(),
            max_len: Vec::new(),
            has_zero_cost_cycle: false,
            min_ins_cost: None,
            min_del_cost: None,
        });
    }
    let mut rev: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (s, row) in ball.arcs.iter().enumerate() {
        if poll(false) {
            return None;
        }
        for &(_, to) in row {
            rev[to as usize].push(s as u32);
        }
    }
    // Forward reachability from start state 0.
    let mut fwd = vec![false; n];
    fwd[0] = true;
    let mut stack = vec![0u32];
    while let Some(s) = stack.pop() {
        if poll(false) {
            return None;
        }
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
        if poll(false) {
            return None;
        }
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
        return Some(BallAnalysis {
            live,
            min_len,
            max_len: vec![LEN_INF; n],
            has_zero_cost_cycle: false,
            min_ins_cost: None,
            min_del_cost: None,
        });
    }

    // Reverse Kahn's algorithm on the live subgraph computes exact `max_len` (LEN_INF when a cycle is reachable).
    let mut rev_out_deg = vec![0u32; n];
    let mut live_rev: Vec<Vec<u32>> = vec![Vec::new(); n];
    for s in 0..n {
        if poll(false) {
            return None;
        }
        if !live[s] {
            continue;
        }
        let s_u32 = u32::try_from(s).expect("ball state count exceeded u32::MAX");
        for &(_, to) in &ball.arcs[s] {
            let t = to as usize;
            if live[t] {
                rev_out_deg[s] += 1;
                live_rev[t].push(s_u32);
            }
        }
    }
    let mut max_len = vec![LEN_INF; n];
    let mut q_rev: Vec<u32> = (0..n)
        .filter(|&s| live[s] && rev_out_deg[s] == 0)
        .map(|s| u32::try_from(s).expect("ball state count exceeded u32::MAX"))
        .collect();
    for &s in &q_rev {
        max_len[s as usize] = 0;
    }
    while let Some(v) = q_rev.pop() {
        if poll(false) {
            return None;
        }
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

    let mut min_ins_cost: Option<u64> = None;
    let mut zero_adj: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut has_self_zero = false;
    let mut ins_cache: FxHashMap<Token, Option<u64>> = FxHashMap::default();
    for s in 0..n {
        if poll(false) {
            return None;
        }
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
                if c == 0 {
                    if s == t {
                        has_self_zero = true;
                    } else {
                        zero_adj[s].push(to);
                    }
                }
            }
        }
    }
    if poll(true) {
        return None;
    }
    let has_zero_cost_cycle = has_self_zero || has_nontrivial_scc(&zero_adj, &live);
    let mut min_del_cost: Option<u64> = None;
    for &q in query {
        if poll(false) {
            return None;
        }
        if let Some(c) = cost.delete(q) {
            min_del_cost = Some(min_del_cost.map_or(c, |m| m.min(c)));
        }
    }
    Some(BallAnalysis {
        live,
        min_len,
        max_len,
        has_zero_cost_cycle,
        min_ins_cost,
        min_del_cost,
    })
}

/// Iterative Tarjan SCC over live zero-cost-insert arcs; returns true iff any SCC has size > 1.
fn has_nontrivial_scc(adj: &[Vec<u32>], live: &[bool]) -> bool {
    let n = adj.len();
    let mut index = vec![u32::MAX; n];
    let mut lowlink = vec![0u32; n];
    let mut on_stack = vec![false; n];
    let mut tarjan_stack = Vec::new();
    let mut next_index = 0u32;
    let mut call_stack: Vec<(u32, usize)> = Vec::new();
    for start in 0..n {
        if !live[start] || adj[start].is_empty() || index[start] != u32::MAX {
            continue;
        }
        let s_u32 = u32::try_from(start).expect("ball state count exceeded u32::MAX");
        index[start] = next_index;
        lowlink[start] = next_index;
        next_index += 1;
        tarjan_stack.push(s_u32);
        on_stack[start] = true;
        call_stack.push((s_u32, 0));
        while let Some((v, edge_idx)) = call_stack.last_mut() {
            let vu = *v as usize;
            if *edge_idx < adj[vu].len() {
                let w = adj[vu][*edge_idx];
                *edge_idx += 1;
                let wu = w as usize;
                if index[wu] == u32::MAX {
                    index[wu] = next_index;
                    lowlink[wu] = next_index;
                    next_index += 1;
                    tarjan_stack.push(w);
                    on_stack[wu] = true;
                    call_stack.push((w, 0));
                } else if on_stack[wu] {
                    lowlink[vu] = lowlink[vu].min(index[wu]);
                }
            } else {
                let v_done = *v;
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last() {
                    let pu = parent as usize;
                    lowlink[pu] = lowlink[pu].min(lowlink[vu]);
                }
                if lowlink[vu] == index[vu] {
                    let mut size = 0usize;
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w as usize] = false;
                        size += 1;
                        if w == v_done {
                            break;
                        }
                    }
                    if size > 1 {
                        return true;
                    }
                }
            }
        }
    }
    false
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
        self.best_first_strings_with_stop(query, cost, limits, || false)
    }

    /// Like `best_first_strings`, polling `should_stop` cooperatively inside analysis and search.
    pub fn best_first_strings_with_stop<C: WeightedEditCost, F: FnMut() -> bool>(
        &self,
        query: &[Token],
        cost: &C,
        limits: BestFirstLimits<'_>,
        mut should_stop: F,
    ) -> BestFirstOutcome {
        let mut stop_check = || {
            limits
                .interrupt
                .is_some_and(|flag| flag.load(AtomicOrdering::Relaxed))
                || should_stop()
        };
        let Some(analysis) = analyze_ball(self, query, cost, &mut stop_check) else {
            return BestFirstOutcome {
                results: Vec::new(),
                stop: BestFirstStopReason::Interrupted,
                pops: 0,
            };
        };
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
        let mut raw_pops = 0usize;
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

        let try_push_existing = |heap: &mut BinaryHeap<HeapItem>,
                                 best_cost: &mut FxHashMap<(u32, u32, u32), u64>,
                                 prefix_id: u32,
                                 prefix_len: u32,
                                 state: u32,
                                 q_pos: usize,
                                 g: u64,
                                 f: u64| {
            let q_u32 = u32::try_from(q_pos).expect("query length exceeded u32::MAX");
            let key = (prefix_id, state, q_u32);
            if best_cost.get(&key).copied().is_some_and(|prev| prev <= g) {
                return;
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

        let candidate_f = |state: u32, q_pos: usize, g: u64| -> Option<u64> {
            if g > limits.max_cost {
                return None;
            }
            let h = analysis.heuristic(state, q_pos, q_len)?;
            let f = g.checked_add(h)?;
            (f <= limits.max_cost).then_some(f)
        };

        let mut stop_reason = BestFirstStopReason::Complete;
        while let Some(item) = heap.pop() {
            if (raw_pops & INTERRUPT_POLL_MASK) == 0 && stop_check() {
                stop_reason = BestFirstStopReason::Interrupted;
                break;
            }
            raw_pops += 1;
            // Flush any completed tier before enforcing `max_pops` so finished tiers are preserved.
            if let Some(tc) = tier_cost {
                if item.f > tc {
                    let overflowed =
                        flush_tier(&mut pending_tier, &mut results, limits.max_results);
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
            let key = (item.prefix_id, item.state, item.q_pos);
            if best_cost.get(&key).copied().is_some_and(|c| c < item.g) {
                continue;
            }
            pops += 1;

            let q_pos = item.q_pos as usize;
            let state = item.state as usize;
            if q_pos == q_len && self.finals[state] && emitted.insert(item.prefix_id) {
                // Once `results` is already full, finding one more survivor proves `MaxResults`.
                if results.len() >= limits.max_results {
                    stop_reason = BestFirstStopReason::MaxResults;
                    break;
                }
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
                        if let Some(nf) = candidate_f(to, q_pos, ng) {
                            let q_u32 = item.q_pos;
                            if let Some(existing) = arena.get(item.prefix_id, tok) {
                                if best_cost
                                    .get(&(existing, to, q_u32))
                                    .copied()
                                    .is_some_and(|prev| prev <= ng)
                                {
                                    continue;
                                }
                            }
                            let next_prefix = arena.push(item.prefix_id, tok);
                            try_push_existing(
                                &mut heap,
                                &mut best_cost,
                                next_prefix,
                                item.len + 1,
                                to,
                                q_pos,
                                ng,
                                nf,
                            );
                        }
                    }
                }
            }

            if q_pos < q_len {
                let q0 = query[q_pos];
                // 2. Delete: consume `q0` without emitting a token.
                if let Some(op_cost) = cost.delete(q0) {
                    if let Some(ng) = item.g.checked_add(op_cost) {
                        if let Some(nf) = candidate_f(item.state, q_pos + 1, ng) {
                            try_push_existing(
                                &mut heap,
                                &mut best_cost,
                                item.prefix_id,
                                item.len,
                                item.state,
                                q_pos + 1,
                                ng,
                                nf,
                            );
                        }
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
                            if let Some(nf) = candidate_f(to, q_pos + 1, ng) {
                                let nq_u32 = u32::try_from(q_pos + 1)
                                    .expect("query length exceeded u32::MAX");
                                if let Some(existing) = arena.get(item.prefix_id, tok) {
                                    if best_cost
                                        .get(&(existing, to, nq_u32))
                                        .copied()
                                        .is_some_and(|prev| prev <= ng)
                                    {
                                        continue;
                                    }
                                }
                                let next_prefix = arena.push(item.prefix_id, tok);
                                try_push_existing(
                                    &mut heap,
                                    &mut best_cost,
                                    next_prefix,
                                    item.len + 1,
                                    to,
                                    q_pos + 1,
                                    ng,
                                    nf,
                                );
                            }
                        }
                    }
                }

                // 4. Transpose: swap adjacent distinct `(q0, q1)` across two live ball arcs.
                if q_pos + 1 < q_len {
                    let q1 = query[q_pos + 1];
                    if q0 != q1 {
                        if let Some(op_cost) = cost.transpose(q0, q1) {
                            if let Some(ng) = item.g.checked_add(op_cost) {
                                let nq = q_pos + 2;
                                let nq_u32 =
                                    u32::try_from(nq).expect("query length exceeded u32::MAX");
                                for &(tok1, mid) in &self.arcs[state] {
                                    if tok1 != q1 || !analysis.live[mid as usize] {
                                        continue;
                                    }
                                    for &(tok2, to) in &self.arcs[mid as usize] {
                                        if tok2 != q0 || !analysis.live[to as usize] {
                                            continue;
                                        }
                                        if let Some(nf) = candidate_f(to, nq, ng) {
                                            if let Some(p1) = arena.get(item.prefix_id, tok1) {
                                                if let Some(p2) = arena.get(p1, tok2) {
                                                    if best_cost
                                                        .get(&(p2, to, nq_u32))
                                                        .copied()
                                                        .is_some_and(|prev| prev <= ng)
                                                    {
                                                        continue;
                                                    }
                                                }
                                            }
                                            let p1 = arena.push(item.prefix_id, tok1);
                                            let p2 = arena.push(p1, tok2);
                                            try_push_existing(
                                                &mut heap,
                                                &mut best_cost,
                                                p2,
                                                item.len + 2,
                                                to,
                                                nq,
                                                ng,
                                                nf,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // 5. Optional composed 2-step Damerau-Levenshtein overlap macros.
                if limits.composed_damerau2 && q_pos + 1 < q_len {
                    let a = q0;
                    let b = query[q_pos + 1];
                    let nq2 = q_pos + 2;
                    let nq2_u32 = u32::try_from(nq2).expect("query length exceeded u32::MAX");
                    let trans_ab = if a != b { cost.transpose(a, b) } else { None };
                    for &(t1, mid) in &self.arcs[state] {
                        if !analysis.live[mid as usize] {
                            continue;
                        }
                        for &(t2, to) in &self.arcs[mid as usize] {
                            if !analysis.live[to as usize] {
                                continue;
                            }
                            if let Some(op_cost) = composed_sub_trans_cost(cost, a, b, t1, t2) {
                                if let Some(ng) = item.g.checked_add(op_cost) {
                                    if let Some(nf) = candidate_f(to, nq2, ng) {
                                        let dom = arena
                                            .get(item.prefix_id, t1)
                                            .and_then(|p1| arena.get(p1, t2))
                                            .is_some_and(|p2| {
                                                best_cost
                                                    .get(&(p2, to, nq2_u32))
                                                    .copied()
                                                    .is_some_and(|prev| prev <= ng)
                                            });
                                        if !dom {
                                            let p1 = arena.push(item.prefix_id, t1);
                                            let p2 = arena.push(p1, t2);
                                            try_push_existing(
                                                &mut heap,
                                                &mut best_cost,
                                                p2,
                                                item.len + 2,
                                                to,
                                                nq2,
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
                                            for &(t3, to3) in &self.arcs[to as usize] {
                                                if t3 != a || !analysis.live[to3 as usize] {
                                                    continue;
                                                }
                                                if let Some(nf) = candidate_f(to3, nq2, ng) {
                                                    let dom = arena
                                                        .get(item.prefix_id, b)
                                                        .and_then(|p1| arena.get(p1, t2))
                                                        .and_then(|p2| arena.get(p2, a))
                                                        .is_some_and(|p3| {
                                                            best_cost
                                                                .get(&(p3, to3, nq2_u32))
                                                                .copied()
                                                                .is_some_and(|prev| prev <= ng)
                                                        });
                                                    if !dom {
                                                        let p1 = arena.push(item.prefix_id, b);
                                                        let p2 = arena.push(p1, t2);
                                                        let p3 = arena.push(p2, a);
                                                        try_push_existing(
                                                            &mut heap,
                                                            &mut best_cost,
                                                            p3,
                                                            item.len + 3,
                                                            to3,
                                                            nq2,
                                                            ng,
                                                            nf,
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if q_pos + 2 < q_len {
                        let c = query[q_pos + 2];
                        let nq3 = q_pos + 3;
                        let nq3_u32 = u32::try_from(nq3).expect("query length exceeded u32::MAX");
                        let del_b_trans_ac = if a != c {
                            cost.delete(b)
                                .zip(cost.transpose(a, c))
                                .and_then(|(d, t)| d.checked_add(t))
                        } else {
                            None
                        };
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
                        // del(b) + trans(a, c): abc -> ca
                        if let Some(op_cost) = del_b_trans_ac {
                            if let Some(ng) = item.g.checked_add(op_cost) {
                                for &(t1, mid) in &self.arcs[state] {
                                    if t1 != c || !analysis.live[mid as usize] {
                                        continue;
                                    }
                                    for &(t2, to) in &self.arcs[mid as usize] {
                                        if t2 != a || !analysis.live[to as usize] {
                                            continue;
                                        }
                                        if let Some(nf) = candidate_f(to, nq3, ng) {
                                            let dom = arena
                                                .get(item.prefix_id, c)
                                                .and_then(|p1| arena.get(p1, a))
                                                .is_some_and(|p2| {
                                                    best_cost
                                                        .get(&(p2, to, nq3_u32))
                                                        .copied()
                                                        .is_some_and(|prev| prev <= ng)
                                                });
                                            if !dom {
                                                let p1 = arena.push(item.prefix_id, c);
                                                let p2 = arena.push(p1, a);
                                                try_push_existing(
                                                    &mut heap,
                                                    &mut best_cost,
                                                    p2,
                                                    item.len + 2,
                                                    to,
                                                    nq3,
                                                    ng,
                                                    nf,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        // trans+trans: abc -> bca and abc -> cab
                        for (op_cost, o1, o2, o3) in [(trans_bca, b, c, a), (trans_cab, c, a, b)] {
                            let Some(op_cost) = op_cost else { continue };
                            let Some(ng) = item.g.checked_add(op_cost) else {
                                continue;
                            };
                            for &(t1, m1) in &self.arcs[state] {
                                if t1 != o1 || !analysis.live[m1 as usize] {
                                    continue;
                                }
                                for &(t2, m2) in &self.arcs[m1 as usize] {
                                    if t2 != o2 || !analysis.live[m2 as usize] {
                                        continue;
                                    }
                                    for &(t3, to) in &self.arcs[m2 as usize] {
                                        if t3 != o3 || !analysis.live[to as usize] {
                                            continue;
                                        }
                                        if let Some(nf) = candidate_f(to, nq3, ng) {
                                            let dom = arena
                                                .get(item.prefix_id, o1)
                                                .and_then(|p1| arena.get(p1, o2))
                                                .and_then(|p2| arena.get(p2, o3))
                                                .is_some_and(|p3| {
                                                    best_cost
                                                        .get(&(p3, to, nq3_u32))
                                                        .copied()
                                                        .is_some_and(|prev| prev <= ng)
                                                });
                                            if !dom {
                                                let p1 = arena.push(item.prefix_id, o1);
                                                let p2 = arena.push(p1, o2);
                                                let p3 = arena.push(p2, o3);
                                                try_push_existing(
                                                    &mut heap,
                                                    &mut best_cost,
                                                    p3,
                                                    item.len + 3,
                                                    to,
                                                    nq3,
                                                    ng,
                                                    nf,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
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
        // Only flush completed tiers on early stops so no partial boundary tier is returned.
        BestFirstOutcome {
            results,
            stop: stop_reason,
            pops,
        }
    }
}
