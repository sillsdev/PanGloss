//! Lazy weighted best-first edit search directly on `SurfaceNfa` without eager edit-ball construction.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::atomic::Ordering as AtomicOrdering;

use rustc_hash::{FxHashMap, FxHashSet};

use super::best_first::{BestFirstLimits, BestFirstOutcome, BestFirstStopReason, WeightedEditCost};
use super::surface_acceptor::SurfaceNfa;
use crate::layer::Token;

/// Bitmask controlling how often the search loop polls the caller's stop check.
const INTERRUPT_POLL_MASK: usize = 255;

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
    g: u64,
    q_pos: u32,
    edits_used: u8,
    len: u32,
    prefix_id: u32,
    state: u32,
}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap on `g`, breaking ties deterministically toward closer-to-goal states.
        other
            .g
            .cmp(&self.g)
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

/// Key uniquely identifying a search configuration; `edits_key` is 0 when `max_edits` is `None`.
type StateKey = (u32, u32, u32, u8);

impl SurfaceNfa {
    /// Extracts distinct accepted strings in ascending `(weighted_osa_cost, tokens)` order without building an eager edit ball.
    pub fn best_first_edit_strings<C: WeightedEditCost>(
        &self,
        query: &[Token],
        cost: &C,
        max_edits: Option<u8>,
        limits: BestFirstLimits<'_>,
    ) -> BestFirstOutcome {
        self.best_first_edit_strings_with_stop(query, cost, max_edits, limits, || false)
    }

    /// Like `best_first_edit_strings`, polling `should_stop` cooperatively alongside `limits.interrupt`.
    pub fn best_first_edit_strings_with_stop<C: WeightedEditCost, F: FnMut() -> bool>(
        &self,
        query: &[Token],
        cost: &C,
        max_edits: Option<u8>,
        limits: BestFirstLimits<'_>,
        mut should_stop: F,
    ) -> BestFirstOutcome {
        let mut stop_check = || {
            limits
                .interrupt
                .is_some_and(|flag| flag.load(AtomicOrdering::Relaxed))
                || should_stop()
        };
        if stop_check() {
            return BestFirstOutcome {
                results: Vec::new(),
                stop: BestFirstStopReason::Interrupted,
                pops: 0,
            };
        }
        if self.states() == 0 {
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
        let start = self.start_state();
        let track_edits = max_edits.is_some();
        let mut arena = PrefixArena::new();
        let mut heap = BinaryHeap::new();
        let mut best_cost: FxHashMap<StateKey, u64> = FxHashMap::default();
        let mut emitted: FxHashSet<u32> = FxHashSet::default();
        let mut results: Vec<(Vec<Token>, u64)> = Vec::new();
        let mut pending_tier: Vec<(Vec<Token>, u64)> = Vec::new();
        let mut tier_cost: Option<u64> = None;

        best_cost.insert((0, start, 0, 0), 0);
        heap.push(HeapItem {
            g: 0,
            q_pos: 0,
            edits_used: 0,
            len: 0,
            prefix_id: 0,
            state: start,
        });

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

        let key_edits = |edits: u8| if track_edits { edits } else { 0 };

        let try_push = |heap: &mut BinaryHeap<HeapItem>,
                        best_cost: &mut FxHashMap<StateKey, u64>,
                        prefix_id: u32,
                        len: u32,
                        state: u32,
                        q_pos: u32,
                        edits_used: u8,
                        g: u64| {
            let key = (prefix_id, state, q_pos, key_edits(edits_used));
            if best_cost.get(&key).copied().is_some_and(|prev| prev <= g) {
                return;
            }
            best_cost.insert(key, g);
            heap.push(HeapItem {
                g,
                q_pos,
                edits_used,
                len,
                prefix_id,
                state,
            });
        };

        let is_dominated = |best_cost: &FxHashMap<StateKey, u64>,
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
                if item.g > tc {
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
            if q_pos == q_len && self.is_final(state) && emitted.insert(item.prefix_id) {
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
            let next_edits = item.edits_used.saturating_add(1);

            // 1. Delete `query[q_pos]` without advancing the NFA.
            if can_edit && q_pos < q_len {
                if let Some(op_cost) = cost.delete(query[q_pos]) {
                    if let Some(ng) = item.g.checked_add(op_cost) {
                        if ng <= limits.max_cost {
                            try_push(
                                &mut heap,
                                &mut best_cost,
                                item.prefix_id,
                                item.len,
                                state,
                                item.q_pos + 1,
                                next_edits,
                                ng,
                            );
                        }
                    }
                }
            }

            let (toks, tos) = self.row_arcs(state);
            if can_edit {
                // 2. Insert any NFA arc without advancing `q_pos`.
                for (&tok, &to) in toks.iter().zip(tos.iter()) {
                    if let Some(op_cost) = cost.insert(tok) {
                        if op_cost == 0 && to == state && max_edits.is_none() {
                            stop_reason = BestFirstStopReason::ZeroCostCycle;
                            break;
                        }
                        if let Some(ng) = item.g.checked_add(op_cost) {
                            if ng <= limits.max_cost
                                && !is_dominated(
                                    &best_cost,
                                    &arena,
                                    item.prefix_id,
                                    tok,
                                    to,
                                    item.q_pos,
                                    next_edits,
                                    ng,
                                )
                            {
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
                                );
                            }
                        }
                    }
                }
                if matches!(stop_reason, BestFirstStopReason::ZeroCostCycle) {
                    break;
                }

                // 3. Match (`tok == q`, 0 edits) or substitute (`tok != q`, 1 edit).
                if q_pos < q_len {
                    let q = query[q_pos];
                    let nq = item.q_pos + 1;
                    for (&tok, &to) in toks.iter().zip(tos.iter()) {
                        let e = if tok == q {
                            item.edits_used
                        } else {
                            next_edits
                        };
                        if let Some(op_cost) = cost.substitute(q, tok) {
                            if let Some(ng) = item.g.checked_add(op_cost) {
                                if ng <= limits.max_cost
                                    && !is_dominated(
                                        &best_cost,
                                        &arena,
                                        item.prefix_id,
                                        tok,
                                        to,
                                        nq,
                                        e,
                                        ng,
                                    )
                                {
                                    let pid = arena.push(item.prefix_id, tok);
                                    try_push(
                                        &mut heap,
                                        &mut best_cost,
                                        pid,
                                        item.len + 1,
                                        to,
                                        nq,
                                        e,
                                        ng,
                                    );
                                }
                            }
                        }
                    }
                }
            } else if q_pos < q_len {
                // Edit budget exhausted: binary-search only exact token matches.
                let q = query[q_pos];
                let nq = item.q_pos + 1;
                if let Some(op_cost) = cost.substitute(q, q) {
                    if let Some(ng) = item.g.checked_add(op_cost) {
                        if ng <= limits.max_cost {
                            for &to in self.targets_for(state, q) {
                                if !is_dominated(
                                    &best_cost,
                                    &arena,
                                    item.prefix_id,
                                    q,
                                    to,
                                    nq,
                                    item.edits_used,
                                    ng,
                                ) {
                                    let pid = arena.push(item.prefix_id, q);
                                    try_push(
                                        &mut heap,
                                        &mut best_cost,
                                        pid,
                                        item.len + 1,
                                        to,
                                        nq,
                                        item.edits_used,
                                        ng,
                                    );
                                }
                            }
                        }
                    }
                }
            }

            // 4. Adjacent transpose: 2-arc lookup `(q1 -> mid, q0 -> to)` for `q0 != q1`.
            if can_edit && q_pos + 1 < q_len {
                let q0 = query[q_pos];
                let q1 = query[q_pos + 1];
                if q0 != q1 {
                    if let Some(op_cost) = cost.transpose(q0, q1) {
                        if let Some(ng) = item.g.checked_add(op_cost) {
                            if ng <= limits.max_cost {
                                let nq = item.q_pos + 2;
                                for &mid in self.targets_for(state, q1) {
                                    for &to in self.targets_for(mid, q0) {
                                        let dominated = arena
                                            .get(item.prefix_id, q1)
                                            .and_then(|p1| arena.get(p1, q0))
                                            .is_some_and(|p2| {
                                                best_cost
                                                    .get(&(p2, to, nq, key_edits(next_edits)))
                                                    .copied()
                                                    .is_some_and(|prev| prev <= ng)
                                            });
                                        if !dominated {
                                            let p1 = arena.push(item.prefix_id, q1);
                                            let p2 = arena.push(p1, q0);
                                            try_push(
                                                &mut heap,
                                                &mut best_cost,
                                                p2,
                                                item.len + 2,
                                                to,
                                                nq,
                                                next_edits,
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
        }

        if matches!(stop_reason, BestFirstStopReason::Complete) && !pending_tier.is_empty() {
            let overflowed = flush_tier(&mut pending_tier, &mut results, limits.max_results);
            if overflowed {
                stop_reason = BestFirstStopReason::MaxResults;
            }
        }
        BestFirstOutcome {
            results,
            stop: stop_reason,
            pops,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::screen::ball_build;
    use crate::screen::best_first::FlatEditCost;

    struct AsymmetricCost;

    impl WeightedEditCost for AsymmetricCost {
        fn substitute(&self, from: Token, to: Token) -> Option<u64> {
            if from == to {
                return Some(0);
            }
            match (from, to) {
                (0, 1) => Some(25),
                (1, 0) => Some(75),
                _ => Some(100),
            }
        }

        fn insert(&self, tok: Token) -> Option<u64> {
            match tok {
                2 => None,
                _ => Some(110),
            }
        }

        fn delete(&self, tok: Token) -> Option<u64> {
            match tok {
                3 => None,
                _ => Some(90),
            }
        }

        fn transpose(&self, first: Token, second: Token) -> Option<u64> {
            if first == 0 && second == 1 {
                Some(40)
            } else {
                Some(80)
            }
        }
    }

    fn ball_reference<C: WeightedEditCost>(
        nfa: &SurfaceNfa,
        query: &[Token],
        alpha: &[Token],
        cost: &C,
        k: u8,
        max_cost: u64,
    ) -> Vec<(Vec<Token>, u64)> {
        let q_units: Vec<Vec<Token>> = query.iter().map(|&t| vec![t]).collect();
        let a_units: Vec<Vec<Token>> = alpha.iter().map(|&t| vec![t]).collect();
        let ball = ball_build::edit_ball(&q_units, &a_units, k, 1 << 22, &|u| (u[0], true))
            .expect("edit ball builds");
        let mut sc = crate::screen::surface_acceptor::NfaScratch::new(nfa.states());
        let (res, _) = nfa.survivors_stoppable_with_phase(
            &ball,
            50_000,
            64,
            5_000_000,
            64 * 1024 * 1024,
            &mut sc,
            &mut || false,
        );
        let strings = res.expect("survivors enumerate");
        let mut out = Vec::new();
        for s in strings {
            if let Some(c) = osa_cost(query, &s, cost, k) {
                if c <= max_cost {
                    out.push((s, c));
                }
            }
        }
        out.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
        out.dedup_by(|a, b| a.0 == b.0);
        // Double-check each emitted string is actually accepted by the NFA.
        for (s, _) in &out {
            assert!(
                nfa.accepts_bounded(s, &mut sc, 10_000, None)
                    .ok()
                    .expect("accepted check")
                    .0
            );
        }
        out
    }

    fn osa_cost<C: WeightedEditCost>(
        q: &[Token],
        s: &[Token],
        cost: &C,
        max_edits: u8,
    ) -> Option<u64> {
        let (m, n) = (q.len(), s.len());
        let k = max_edits as usize;
        let inf = u64::MAX / 4;
        let mut dp = vec![vec![vec![inf; k + 1]; n + 1]; m + 1];
        dp[0][0][0] = 0;
        for i in 0..=m {
            for j in 0..=n {
                for e in 0..=k {
                    let cur = dp[i][j][e];
                    if cur == inf {
                        continue;
                    }
                    if i < m && e < k {
                        if let Some(c) = cost.delete(q[i]) {
                            dp[i + 1][j][e + 1] = dp[i + 1][j][e + 1].min(cur + c);
                        }
                    }
                    if j < n && e < k {
                        if let Some(c) = cost.insert(s[j]) {
                            dp[i][j + 1][e + 1] = dp[i][j + 1][e + 1].min(cur + c);
                        }
                    }
                    if i < m && j < n {
                        let ne = if q[i] == s[j] { e } else { e + 1 };
                        if ne <= k {
                            if let Some(c) = cost.substitute(q[i], s[j]) {
                                dp[i + 1][j + 1][ne] = dp[i + 1][j + 1][ne].min(cur + c);
                            }
                        }
                    }
                    if i + 1 < m
                        && j + 1 < n
                        && e < k
                        && q[i] != q[i + 1]
                        && q[i] == s[j + 1]
                        && q[i + 1] == s[j]
                    {
                        if let Some(c) = cost.transpose(q[i], q[i + 1]) {
                            dp[i + 2][j + 2][e + 1] = dp[i + 2][j + 2][e + 1].min(cur + c);
                        }
                    }
                }
            }
        }
        let best = *dp[m][n].iter().min().unwrap();
        (best < inf).then_some(best)
    }

    fn base_limits(max_cost: u64, max_results: usize) -> BestFirstLimits<'static> {
        BestFirstLimits {
            max_cost,
            max_results,
            max_pops: 200_000,
            interrupt: None,
        }
    }

    #[test]
    fn matches_ball_reference_on_acyclic_diamond_and_asymmetric_costs() {
        // Diamond NFA accepting [0,1,2] via two paths (0->1->3->5 and 0->2->4->5).
        let nfa = SurfaceNfa::from_raw_for_test(
            4,
            0,
            vec![false, false, false, false, false, true, true],
            &[
                (0, 0, 1),
                (0, 0, 2),
                (0, 1, 1),
                (0, 2, 6),
                (1, 1, 3),
                (1, 0, 3),
                (2, 1, 4),
                (3, 2, 5),
                (4, 2, 5),
                (5, 3, 6),
                (6, 2, 6),
            ],
        );
        let alpha = [0u32, 1, 2, 3];
        let flat = FlatEditCost {
            insert: 100,
            delete: 100,
            substitute: 100,
            transpose: 80,
        };
        let asym = AsymmetricCost;
        for query in [&[0, 1, 2][..], &[0, 1, 2, 3][..], &[1, 0][..]] {
            for k in [0u8, 1, 2] {
                for max_cost in [0u64, 50, 100, 200, 250] {
                    let want_flat = ball_reference(&nfa, query, &alpha, &flat, k, max_cost);
                    let got_flat = nfa.best_first_edit_strings(
                        query,
                        &flat,
                        Some(k),
                        base_limits(max_cost, 100),
                    );
                    assert_eq!(got_flat.stop, BestFirstStopReason::Complete);
                    assert_eq!(
                        got_flat.results, want_flat,
                        "flat q={query:?} k={k} mc={max_cost}"
                    );

                    let want_asym = ball_reference(&nfa, query, &alpha, &asym, k, max_cost);
                    let got_asym = nfa.best_first_edit_strings(
                        query,
                        &asym,
                        Some(k),
                        base_limits(max_cost, 100),
                    );
                    assert_eq!(got_asym.stop, BestFirstStopReason::Complete);
                    assert_eq!(
                        got_asym.results, want_asym,
                        "asym q={query:?} k={k} mc={max_cost}"
                    );
                }
            }
        }
    }

    #[test]
    fn matches_ball_reference_on_cyclic_nfa_and_guards_zero_cost_cycle() {
        // Accepts (0|1)* 2 with productive cycle on state 0.
        let nfa = SurfaceNfa::from_raw_for_test(
            3,
            0,
            vec![false, true],
            &[(0, 0, 0), (0, 1, 0), (0, 2, 1)],
        );
        let alpha = [0u32, 1, 2];
        let flat = FlatEditCost {
            insert: 100,
            delete: 100,
            substitute: 100,
            transpose: 80,
        };
        let query = [0u32, 1, 2];
        for k in [0u8, 1, 2] {
            let want = ball_reference(&nfa, &query, &alpha, &flat, k, 200);
            let got = nfa.best_first_edit_strings(&query, &flat, Some(k), base_limits(200, 500));
            assert_eq!(got.stop, BestFirstStopReason::Complete);
            assert_eq!(got.results, want, "cyclic k={k}");
        }

        // Unbounded max_edits with zero-cost insert self-loop fails closed cleanly.
        struct ZeroInsert;
        impl WeightedEditCost for ZeroInsert {
            fn substitute(&self, f: Token, t: Token) -> Option<u64> {
                Some(if f == t { 0 } else { 10 })
            }
            fn insert(&self, _tok: Token) -> Option<u64> {
                Some(0)
            }
            fn delete(&self, _tok: Token) -> Option<u64> {
                Some(10)
            }
            fn transpose(&self, _f: Token, _s: Token) -> Option<u64> {
                Some(10)
            }
        }
        let z = nfa.best_first_edit_strings(&query, &ZeroInsert, None, base_limits(10, 10));
        assert_eq!(z.stop, BestFirstStopReason::ZeroCostCycle);

        // With bounded max_edits, even zero-cost inserts terminate cleanly.
        let zb = nfa.best_first_edit_strings(&query, &ZeroInsert, Some(1), base_limits(10, 50));
        assert_eq!(zb.stop, BestFirstStopReason::Complete);
        assert!(zb.results.iter().any(|(s, c)| s == &[0, 1, 2] && *c == 0));
    }

    #[test]
    fn handles_empty_nfa_empty_query_max_results_step_cap_and_interrupt() {
        let flat = FlatEditCost {
            insert: 100,
            delete: 100,
            substitute: 100,
            transpose: 80,
        };
        let empty = SurfaceNfa::from_raw_for_test(2, 0, vec![], &[]);
        let res = empty.best_first_edit_strings(&[0], &flat, Some(2), base_limits(200, 10));
        assert_eq!(res.stop, BestFirstStopReason::Complete);
        assert!(res.results.is_empty());

        let nfa = SurfaceNfa::from_raw_for_test(
            3,
            0,
            vec![true, true, true],
            &[(0, 0, 1), (0, 1, 1), (1, 2, 2), (0, 2, 2)],
        );
        // Empty query returns "", "0", "1", "2" in deterministic (cost, tokens) order.
        let eq = nfa.best_first_edit_strings(&[], &flat, Some(1), base_limits(100, 10));
        assert_eq!(eq.stop, BestFirstStopReason::Complete);
        assert_eq!(
            eq.results,
            vec![(vec![], 0), (vec![0], 100), (vec![1], 100), (vec![2], 100),]
        );

        let zero_cap = nfa.best_first_edit_strings(&[], &flat, Some(1), base_limits(100, 0));
        assert_eq!(zero_cap.stop, BestFirstStopReason::MaxResults);
        assert!(zero_cap.results.is_empty());

        let top2 = nfa.best_first_edit_strings(&[], &flat, Some(1), base_limits(100, 2));
        assert_eq!(top2.stop, BestFirstStopReason::MaxResults);
        assert_eq!(top2.results, vec![(vec![], 0), (vec![0], 100)]);

        let step_cap = nfa.best_first_edit_strings(
            &[],
            &flat,
            Some(2),
            BestFirstLimits {
                max_cost: 200,
                max_results: 10,
                max_pops: 2,
                interrupt: None,
            },
        );
        assert_eq!(step_cap.stop, BestFirstStopReason::StepCap);

        let flag = AtomicBool::new(true);
        let stopped = nfa.best_first_edit_strings(
            &[],
            &flat,
            Some(2),
            BestFirstLimits {
                max_cost: 200,
                max_results: 10,
                max_pops: 100,
                interrupt: Some(&flag),
            },
        );
        assert_eq!(stopped.stop, BestFirstStopReason::Interrupted);

        let mut polls = 0usize;
        let stopped_cb = nfa.best_first_edit_strings_with_stop(
            &[],
            &flat,
            Some(2),
            base_limits(200, 10),
            || {
                polls += 1;
                polls >= 1
            },
        );
        assert_eq!(stopped_cb.stop, BestFirstStopReason::Interrupted);
    }
}
