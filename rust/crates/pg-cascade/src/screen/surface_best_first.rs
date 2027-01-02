//! Lazy weighted best-first edit search directly on `SurfaceNfa` without eager edit-ball construction.

use std::sync::atomic::Ordering as AtomicOrdering;

use rustc_hash::{FxHashMap, FxHashSet};

use super::best_first::{BestFirstLimits, BestFirstOutcome, BestFirstStopReason, WeightedEditCost};
use super::best_first_core::{self, EditAutomaton, ZeroInsertAction, INTERRUPT_POLL_MASK};
use super::surface_acceptor::SurfaceNfa;
use crate::layer::Token;

struct SurfaceNfaAdapter<'a, C> {
    nfa: &'a SurfaceNfa,
    cost: &'a C,
    track_edits: bool,
    min_ins_cost: Option<u64>,
}

impl<C: WeightedEditCost> EditAutomaton for SurfaceNfaAdapter<'_, C> {
    #[inline]
    fn start_state(&self) -> u32 {
        self.nfa.start_state()
    }

    #[inline]
    fn is_final(&self, state: u32) -> bool {
        self.nfa.is_final(state)
    }

    #[inline]
    fn is_live(&self, state: u32) -> bool {
        self.nfa.is_live(state)
    }

    #[inline]
    fn track_edits(&self) -> bool {
        self.track_edits
    }

    fn heuristic(
        &self,
        state: u32,
        q_pos: usize,
        q_len: usize,
        edits_used: u8,
        max_edits: Option<u8>,
    ) -> Option<u64> {
        let min_l = self.nfa.min_len_to_final(state);
        if min_l == u32::MAX {
            return None;
        }
        let rem_q = (q_len - q_pos) as u32;
        if let Some(m) = max_edits {
            let rem_edits = u32::from(m.saturating_sub(edits_used));
            if min_l > rem_q.saturating_add(rem_edits) {
                return None;
            }
        }
        if min_l > rem_q {
            if let Some(ins) = self.min_ins_cost {
                return Some(u64::from(min_l - rem_q).saturating_mul(ins));
            }
        }
        Some(0)
    }

    #[inline]
    fn for_each_live_arc(&self, state: u32, mut f: impl FnMut(Token, u32) -> bool) -> bool {
        let (toks, tos) = self.nfa.row_arcs(state);
        for (&tok, &to) in toks.iter().zip(tos.iter()) {
            if self.nfa.is_live(to) && !f(tok, to) {
                return false;
            }
        }
        true
    }

    #[inline]
    fn for_each_live_target(&self, state: u32, tok: Token, mut f: impl FnMut(u32)) {
        for &to in self.nfa.targets_for(state, tok) {
            if self.nfa.is_live(to) {
                f(to);
            }
        }
    }

    fn check_zero_cost_insert(
        &self,
        to: u32,
        zero_safe: &mut FxHashSet<u32>,
        stop_check: &mut dyn FnMut() -> bool,
    ) -> ZeroInsertAction {
        if zero_safe.contains(&to) {
            return ZeroInsertAction::Allow;
        }
        match has_live_zero_insert_cycle(self.nfa, to, self.cost, zero_safe, stop_check) {
            Ok(true) => ZeroInsertAction::ZeroCostCycle,
            Ok(false) => ZeroInsertAction::Allow,
            Err(()) => ZeroInsertAction::Interrupted,
        }
    }
}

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
        let adapter = SurfaceNfaAdapter {
            nfa: self,
            cost,
            track_edits: max_edits.is_some(),
            min_ins_cost: cost.min_insert_cost(),
        };
        best_first_core::run_best_first(&adapter, query, cost, max_edits, limits, &mut stop_check)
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

/// Checks whether any live state reachable from `start` via live zero-cost-insert arcs lies on a cycle.
fn has_live_zero_insert_cycle<C: WeightedEditCost>(
    nfa: &SurfaceNfa,
    start: u32,
    cost: &C,
    zero_safe: &mut FxHashSet<u32>,
    stop_check: &mut dyn FnMut() -> bool,
) -> Result<bool, ()> {
    if !nfa.is_live(start) || zero_safe.contains(&start) {
        return Ok(false);
    }
    let mut adj: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
    let mut ins_cache: FxHashMap<Token, Option<u64>> = FxHashMap::default();
    let mut stack = vec![start];
    let mut ticks = 0usize;
    while let Some(u) = stack.pop() {
        if (ticks & INTERRUPT_POLL_MASK) == 0 && stop_check() {
            return Err(());
        }
        ticks += 1;
        if adj.contains_key(&u) || zero_safe.contains(&u) {
            continue;
        }
        let mut out = Vec::new();
        let (toks, tos) = nfa.row_arcs(u);
        for (&tok, &to) in toks.iter().zip(tos.iter()) {
            if !nfa.is_live(to) {
                continue;
            }
            let ins = *ins_cache.entry(tok).or_insert_with(|| cost.insert(tok));
            if ins == Some(0) {
                if to == u {
                    return Ok(true);
                }
                out.push(to);
                if !adj.contains_key(&to) && !zero_safe.contains(&to) {
                    stack.push(to);
                }
            }
        }
        adj.insert(u, out);
    }
    // Iterative Tarjan SCC over the reachable live zero-cost-insert subgraph.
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
                return Err(());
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
                    let mut size = 0usize;
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack.remove(&w);
                        size += 1;
                        if w == v {
                            break;
                        }
                    }
                    if size > 1 {
                        return Ok(true);
                    }
                }
            }
        }
    }
    zero_safe.extend(adj.into_keys());
    Ok(false)
}
