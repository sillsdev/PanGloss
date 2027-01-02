//! Bounded weighted best-first (A*) extraction of distinct survivor strings from [`Ball`].

use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use rustc_hash::FxHashMap;

use super::ball::Ball;
use super::best_first_core::{self, EditAutomaton, INTERRUPT_POLL_MASK};
use crate::layer::Token;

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
    /// Optional admissible lower bound on `insert(tok)` across allowed tokens (`None` disables the insert heuristic on `SurfaceNfa`).
    fn min_insert_cost(&self) -> Option<u64> {
        None
    }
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

    #[inline]
    fn min_insert_cost(&self) -> Option<u64> {
        Some(self.insert)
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

struct BallAdapter<'a> {
    ball: &'a Ball,
    analysis: &'a BallAnalysis,
}

impl EditAutomaton for BallAdapter<'_> {
    #[inline]
    fn start_state(&self) -> u32 {
        0
    }

    #[inline]
    fn is_final(&self, state: u32) -> bool {
        self.ball.finals[state as usize]
    }

    #[inline]
    fn is_live(&self, state: u32) -> bool {
        self.analysis.live[state as usize]
    }

    #[inline]
    fn track_edits(&self) -> bool {
        false
    }

    fn heuristic(
        &self,
        state: u32,
        q_pos: usize,
        q_len: usize,
        _edits_used: u8,
        _max_edits: Option<u8>,
    ) -> Option<u64> {
        let s = state as usize;
        if !self.analysis.live[s] {
            return None;
        }
        let rem_q = (q_len - q_pos) as u32;
        let min_l = self.analysis.min_len[s];
        let mut h = 0u64;
        if min_l > rem_q {
            let shortfall = u64::from(min_l - rem_q);
            let ins = self.analysis.min_ins_cost?;
            h = h.max(shortfall.saturating_mul(ins));
        }
        let max_l = self.analysis.max_len[s];
        if max_l != LEN_INF && rem_q > max_l {
            let excess = u64::from(rem_q - max_l);
            let del = self.analysis.min_del_cost?;
            h = h.max(excess.saturating_mul(del));
        }
        Some(h)
    }

    #[inline]
    fn for_each_live_arc(&self, state: u32, mut f: impl FnMut(Token, u32) -> bool) -> bool {
        for &(tok, to) in &self.ball.arcs[state as usize] {
            if self.analysis.live[to as usize] && !f(tok, to) {
                return false;
            }
        }
        true
    }

    #[inline]
    fn for_each_live_target(&self, state: u32, tok: Token, mut f: impl FnMut(u32)) {
        for &(t, to) in &self.ball.arcs[state as usize] {
            if t == tok && self.analysis.live[to as usize] {
                f(to);
            }
        }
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
        let adapter = BallAdapter {
            ball: self,
            analysis: &analysis,
        };
        best_first_core::run_best_first(&adapter, query, cost, None, limits, &mut stop_check)
    }
}
