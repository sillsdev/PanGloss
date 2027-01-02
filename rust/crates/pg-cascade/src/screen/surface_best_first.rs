//! Lazy weighted best-first edit search directly on `SurfaceNfa` without eager edit-ball construction.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::atomic::Ordering as AtomicOrdering;

use rustc_hash::{FxHashMap, FxHashSet};

use super::best_first::{
    composed_sub_trans_cost, BestFirstLimits, BestFirstOutcome, BestFirstStopReason,
    WeightedEditCost,
};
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
    /// Extracts distinct accepted strings in ascending `(cost, tokens)` order (OSA, or composed 2-step Damerau-Levenshtein when `limits.composed_damerau2` is set) without building an eager edit ball.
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
        let _ = u32::try_from(q_len).expect("query length exceeded u32::MAX");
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
        let mut dead_zero_states: FxHashSet<u32> = FxHashSet::default();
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
                        if op_cost == 0 && max_edits.is_none() && !dead_zero_states.contains(&to) {
                            match has_live_zero_insert_cycle(self, to, cost, &mut stop_check) {
                                Some(Ok(true)) => {
                                    stop_reason = BestFirstStopReason::ZeroCostCycle;
                                    break;
                                }
                                Some(Ok(false)) => {
                                    // Record `to` if it cannot reach any final state, avoiding repeated checks.
                                    match can_reach_final(self, to, &mut stop_check) {
                                        Some(false) => {
                                            dead_zero_states.insert(to);
                                            continue;
                                        }
                                        Some(true) => {}
                                        None => {
                                            stop_reason = BestFirstStopReason::Interrupted;
                                            break;
                                        }
                                    }
                                }
                                Some(Err(())) | None => {
                                    stop_reason = BestFirstStopReason::Interrupted;
                                    break;
                                }
                            }
                        }
                        if op_cost == 0 && max_edits.is_none() && dead_zero_states.contains(&to) {
                            continue;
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
                if !matches!(stop_reason, BestFirstStopReason::Complete) {
                    break;
                }

                // 3. Match (`tok == q`, 0 edits, 0 cost) or substitute (`tok != q`, 1 edit).
                if q_pos < q_len {
                    let q = query[q_pos];
                    let nq = item.q_pos + 1;
                    for (&tok, &to) in toks.iter().zip(tos.iter()) {
                        let (e, op_cost) = if tok == q {
                            (item.edits_used, Some(0))
                        } else {
                            (next_edits, cost.substitute(q, tok))
                        };
                        if let Some(op_cost) = op_cost {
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
                // Edit budget exhausted: binary-search exact token matches at zero extra cost.
                let q = query[q_pos];
                let nq = item.q_pos + 1;
                let ng = item.g;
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

            // 5. Optional composed 2-step Damerau-Levenshtein overlap macros (consumes 2 edits).
            let can_edit2 = limits.composed_damerau2
                && max_edits.is_none_or(|m| item.edits_used.saturating_add(1) < m);
            if can_edit2 && q_pos + 1 < q_len {
                let a = query[q_pos];
                let b = query[q_pos + 1];
                let e2 = item.edits_used.saturating_add(2);
                let nq2 = item.q_pos + 2;
                let trans_ab = if a != b { cost.transpose(a, b) } else { None };
                for (&t1, &mid) in toks.iter().zip(tos.iter()) {
                    let (m_toks, m_tos) = self.row_arcs(mid);
                    for (&t2, &to) in m_toks.iter().zip(m_tos.iter()) {
                        if let Some(op_cost) = composed_sub_trans_cost(cost, a, b, t1, t2) {
                            if let Some(ng) = item.g.checked_add(op_cost) {
                                if ng <= limits.max_cost {
                                    let dom = arena
                                        .get(item.prefix_id, t1)
                                        .and_then(|p1| arena.get(p1, t2))
                                        .is_some_and(|p2| {
                                            best_cost
                                                .get(&(p2, to, nq2, key_edits(e2)))
                                                .copied()
                                                .is_some_and(|prev| prev <= ng)
                                        });
                                    if !dom {
                                        let p1 = arena.push(item.prefix_id, t1);
                                        let p2 = arena.push(p1, t2);
                                        try_push(
                                            &mut heap,
                                            &mut best_cost,
                                            p2,
                                            item.len + 2,
                                            to,
                                            nq2,
                                            e2,
                                            ng,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    // trans(a, b) + ins(x): ab -> b x a
                    if t1 == b {
                        if let Some(tc) = trans_ab {
                            for (&x, &m2) in m_toks.iter().zip(m_tos.iter()) {
                                if let Some(ic) = cost.insert(x) {
                                    if let Some(ng) =
                                        tc.checked_add(ic).and_then(|c| item.g.checked_add(c))
                                    {
                                        if ng <= limits.max_cost {
                                            for &to3 in self.targets_for(m2, a) {
                                                let dom = arena
                                                    .get(item.prefix_id, b)
                                                    .and_then(|p1| arena.get(p1, x))
                                                    .and_then(|p2| arena.get(p2, a))
                                                    .is_some_and(|p3| {
                                                        best_cost
                                                            .get(&(p3, to3, nq2, key_edits(e2)))
                                                            .copied()
                                                            .is_some_and(|prev| prev <= ng)
                                                    });
                                                if !dom {
                                                    let p1 = arena.push(item.prefix_id, b);
                                                    let p2 = arena.push(p1, x);
                                                    let p3 = arena.push(p2, a);
                                                    try_push(
                                                        &mut heap,
                                                        &mut best_cost,
                                                        p3,
                                                        item.len + 3,
                                                        to3,
                                                        nq2,
                                                        e2,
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
                if q_pos + 2 < q_len {
                    let c = query[q_pos + 2];
                    let nq3 = item.q_pos + 3;
                    // del(b) + trans(a, c): abc -> ca
                    if a != c {
                        if let Some(op_cost) = cost
                            .delete(b)
                            .zip(cost.transpose(a, c))
                            .and_then(|(d, t)| d.checked_add(t))
                        {
                            if let Some(ng) = item.g.checked_add(op_cost) {
                                if ng <= limits.max_cost {
                                    for &mid in self.targets_for(state, c) {
                                        for &to in self.targets_for(mid, a) {
                                            let dom = arena
                                                .get(item.prefix_id, c)
                                                .and_then(|p1| arena.get(p1, a))
                                                .is_some_and(|p2| {
                                                    best_cost
                                                        .get(&(p2, to, nq3, key_edits(e2)))
                                                        .copied()
                                                        .is_some_and(|prev| prev <= ng)
                                                });
                                            if !dom {
                                                let p1 = arena.push(item.prefix_id, c);
                                                let p2 = arena.push(p1, a);
                                                try_push(
                                                    &mut heap,
                                                    &mut best_cost,
                                                    p2,
                                                    item.len + 2,
                                                    to,
                                                    nq3,
                                                    e2,
                                                    ng,
                                                );
                                            }
                                        }
                                    }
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
                        for &m1 in self.targets_for(state, o1) {
                            for &m2 in self.targets_for(m1, o2) {
                                for &to in self.targets_for(m2, o3) {
                                    let dom = arena
                                        .get(item.prefix_id, o1)
                                        .and_then(|p1| arena.get(p1, o2))
                                        .and_then(|p2| arena.get(p2, o3))
                                        .is_some_and(|p3| {
                                            best_cost
                                                .get(&(p3, to, nq3, key_edits(e2)))
                                                .copied()
                                                .is_some_and(|prev| prev <= ng)
                                        });
                                    if !dom {
                                        let p1 = arena.push(item.prefix_id, o1);
                                        let p2 = arena.push(p1, o2);
                                        let p3 = arena.push(p2, o3);
                                        try_push(
                                            &mut heap,
                                            &mut best_cost,
                                            p3,
                                            item.len + 3,
                                            to,
                                            nq3,
                                            e2,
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
}

impl super::Screen {
    /// Runs lazy weighted best-first edit search (OSA, or composed 2-step Damerau-Levenshtein when `limits.composed_damerau2` is set) directly over the active Tier-1 `SurfaceNfa`(s).
    pub fn surface_best_first_edit_strings_with_stop<C: WeightedEditCost, F: FnMut() -> bool>(
        &self,
        query: &[Token],
        cost: &C,
        max_edits: Option<u8>,
        limits: BestFirstLimits<'_>,
        mut should_stop: F,
    ) -> Option<BestFirstOutcome> {
        if self.refusal.is_some() || !self.surface_overlay_ok() {
            return None;
        }
        let overlay_matches = match (&self.top_mode, &self.overlay_surface) {
            (super::TopMode::Base, _) => true,
            (super::TopMode::Union(extra) | super::TopMode::Replace(extra), Some(es)) => {
                es.matches(self, &extra.table)
            }
            _ => false,
        };
        if !overlay_matches {
            return None;
        }
        match &self.top_mode {
            super::TopMode::Base => {
                let nfa = (*self.surface).as_ref()?;
                Some(nfa.best_first_edit_strings_with_stop(
                    query,
                    cost,
                    max_edits,
                    limits,
                    should_stop,
                ))
            }
            super::TopMode::Replace(_) => {
                let es = self.overlay_surface.as_ref()?;
                Some(es.nfa.best_first_edit_strings_with_stop(
                    query,
                    cost,
                    max_edits,
                    limits,
                    should_stop,
                ))
            }
            super::TopMode::Union(_) => {
                let base = (*self.surface).as_ref()?;
                let es = self.overlay_surface.as_ref()?;
                let base_out = base.best_first_edit_strings_with_stop(
                    query,
                    cost,
                    max_edits,
                    limits,
                    &mut should_stop,
                );
                if !matches!(
                    base_out.stop,
                    BestFirstStopReason::Complete | BestFirstStopReason::MaxResults
                ) {
                    return Some(base_out);
                }
                if limits.max_results == 0 {
                    return Some(base_out);
                }
                let rem_pops = limits.max_pops.saturating_sub(base_out.pops);
                let extra_max_cost = match (base_out.stop, base_out.results.last()) {
                    (BestFirstStopReason::MaxResults, Some(&(_, last_cost))) => {
                        limits.max_cost.min(last_cost)
                    }
                    _ => limits.max_cost,
                };
                let extra_limits = BestFirstLimits {
                    max_cost: extra_max_cost,
                    max_results: limits.max_results,
                    max_pops: rem_pops,
                    interrupt: limits.interrupt,
                    composed_damerau2: limits.composed_damerau2,
                };
                let mut extra_out = es.nfa.best_first_edit_strings_with_stop(
                    query,
                    cost,
                    max_edits,
                    extra_limits,
                    &mut should_stop,
                );
                if !matches!(
                    extra_out.stop,
                    BestFirstStopReason::Complete | BestFirstStopReason::MaxResults
                ) {
                    extra_out.pops = extra_out.pops.saturating_add(base_out.pops);
                    return Some(extra_out);
                }
                let total_pops = base_out.pops.saturating_add(extra_out.pops);
                let mut merged: FxHashMap<Vec<Token>, u64> = FxHashMap::default();
                for (toks, c) in base_out.results.into_iter().chain(extra_out.results) {
                    merged
                        .entry(toks)
                        .and_modify(|prev| *prev = (*prev).min(c))
                        .or_insert(c);
                }
                let mut results: Vec<(Vec<Token>, u64)> = merged.into_iter().collect();
                results.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
                let truncated = results.len() > limits.max_results;
                results.truncate(limits.max_results);
                let capped = truncated
                    || ((matches!(base_out.stop, BestFirstStopReason::MaxResults)
                        || matches!(extra_out.stop, BestFirstStopReason::MaxResults))
                        && results.len() >= limits.max_results);
                Some(BestFirstOutcome {
                    results,
                    stop: if capped {
                        BestFirstStopReason::MaxResults
                    } else {
                        BestFirstStopReason::Complete
                    },
                    pops: total_pops,
                })
            }
        }
    }
}

/// Checks whether any state reachable from `start` via zero-cost-insert arcs lies on a live zero-cost cycle.
fn has_live_zero_insert_cycle<C: WeightedEditCost>(
    nfa: &SurfaceNfa,
    start: u32,
    cost: &C,
    stop_check: &mut dyn FnMut() -> bool,
) -> Option<Result<bool, ()>> {
    let mut adj: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
    let mut ins_cache: FxHashMap<Token, Option<u64>> = FxHashMap::default();
    let mut stack = vec![start];
    let mut self_loops: Vec<u32> = Vec::new();
    let mut ticks = 0usize;
    while let Some(u) = stack.pop() {
        if (ticks & INTERRUPT_POLL_MASK) == 0 && stop_check() {
            return Some(Err(()));
        }
        ticks += 1;
        if adj.contains_key(&u) {
            continue;
        }
        let mut out = Vec::new();
        let (toks, tos) = nfa.row_arcs(u);
        for (&tok, &to) in toks.iter().zip(tos.iter()) {
            let ins = *ins_cache.entry(tok).or_insert_with(|| cost.insert(tok));
            if ins == Some(0) {
                if to == u {
                    self_loops.push(u);
                } else {
                    out.push(to);
                    if !adj.contains_key(&to) {
                        stack.push(to);
                    }
                }
            }
        }
        adj.insert(u, out);
    }
    for u in self_loops {
        if can_reach_final(nfa, u, stop_check)? {
            return Some(Ok(true));
        }
    }
    // Iterative Tarjan SCC over the reachable zero-cost-insert subgraph.
    let mut index: FxHashMap<u32, u32> = FxHashMap::default();
    let mut lowlink: FxHashMap<u32, u32> = FxHashMap::default();
    let mut on_stack: FxHashSet<u32> = FxHashSet::default();
    let mut tarjan_stack: Vec<u32> = Vec::new();
    let mut next_index = 0u32;
    let mut call_stack: Vec<(u32, usize)> = Vec::new();
    let mut keys: Vec<u32> = adj.keys().copied().collect();
    keys.sort_unstable();
    for root in keys {
        if index.contains_key(&root) {
            continue;
        }
        index.insert(root, next_index);
        lowlink.insert(root, next_index);
        next_index += 1;
        tarjan_stack.push(root);
        on_stack.insert(root);
        call_stack.push((root, 0));
        while let Some((v, ei)) = call_stack.last_mut() {
            let v = *v;
            if (ticks & INTERRUPT_POLL_MASK) == 0 && stop_check() {
                return Some(Err(()));
            }
            ticks += 1;
            let nbrs = adj.get(&v).map_or(&[][..], Vec::as_slice);
            if *ei < nbrs.len() {
                let w = nbrs[*ei];
                *ei += 1;
                match index.entry(w) {
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(next_index);
                        lowlink.insert(w, next_index);
                        next_index += 1;
                        tarjan_stack.push(w);
                        on_stack.insert(w);
                        call_stack.push((w, 0));
                    }
                    std::collections::hash_map::Entry::Occupied(e) => {
                        if on_stack.contains(&w) {
                            let wi = *e.get();
                            let lv = lowlink.get_mut(&v).unwrap();
                            *lv = (*lv).min(wi);
                        }
                    }
                }
            } else {
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last() {
                    let lv = lowlink[&v];
                    let lp = lowlink.get_mut(&parent).unwrap();
                    *lp = (*lp).min(lv);
                }
                if lowlink[&v] == index[&v] {
                    let mut comp = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack.remove(&w);
                        comp.push(w);
                        if w == v {
                            break;
                        }
                    }
                    if comp.len() > 1 {
                        for u in comp {
                            if can_reach_final(nfa, u, stop_check)? {
                                return Some(Ok(true));
                            }
                        }
                    }
                }
            }
        }
    }
    Some(Ok(false))
}

/// Returns `Some(true)` if any final state is reachable from `start` via any arc, or `None` if stopped.
fn can_reach_final(
    nfa: &SurfaceNfa,
    start: u32,
    stop_check: &mut dyn FnMut() -> bool,
) -> Option<bool> {
    if nfa.is_final(start) {
        return Some(true);
    }
    let mut visited: FxHashSet<u32> = FxHashSet::default();
    let mut stack = vec![start];
    visited.insert(start);
    let mut ticks = 0usize;
    while let Some(u) = stack.pop() {
        if (ticks & INTERRUPT_POLL_MASK) == 0 && stop_check() {
            return None;
        }
        ticks += 1;
        let (_, tos) = nfa.row_arcs(u);
        for &to in tos {
            if nfa.is_final(to) {
                return Some(true);
            }
            if visited.insert(to) {
                stack.push(to);
            }
        }
    }
    Some(false)
}
