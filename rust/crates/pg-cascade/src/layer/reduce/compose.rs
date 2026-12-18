//! `A o B` over pair-alphabet tables, and the planner that composes the runs of a stack.

use std::collections::HashMap;

use std::sync::Arc;

use super::{
    minimise_pairs, mutated, LayerPool, Pair, ReduceCaps, ReduceMutation, ReducedLayer, TableLayer,
    NOSYM,
};
use crate::screen::MAX_UNIT;
use crate::{Interrupt, InterruptReason};

/// Filter state: the last move was matched (or none yet).
const MATCHED: u8 = 0;
/// The last move was a `B` move that reads nothing.
const B_MOVED: u8 = 1;
/// The last move was an `A` move that writes nothing (only the mutation looks at this state).
const A_MOVED: u8 = 2;

impl TableLayer {
    /// `self o other`, reduced; `None` past a compose cap or a reduction cap.
    pub(super) fn compose(
        &self,
        other: &TableLayer,
        caps: ReduceCaps,
        mutation: super::Mutation,
    ) -> Option<TableLayer> {
        if self.universe != other.universe {
            return None;
        }
        let a_free_eps_moves = !mutated(mutation, ReduceMutation::ComposeSkipsEpsilonOutput);
        let filter_blocks_b = mutated(
            mutation,
            ReduceMutation::ComposeBlocksEpsilonInputAfterEpsilonOutput,
        );
        let mut work = caps.max_compose_work;
        let mut arc_count = 0usize;
        let start = (self.start, other.start, MATCHED);
        let mut ids: HashMap<(u32, u32, u8), u32> = HashMap::new();
        let mut order = vec![start];
        ids.insert(start, 0);
        let mut rows: Vec<Vec<Pair>> = Vec::new();
        let mut i = 0;
        while i < order.len() {
            let (qa, qb, filter) = order[i];
            i += 1;
            let mut row: Vec<Pair> = Vec::new();
            let mut go = |key: (u32, u32, u8), x: u32, z: u32, order: &mut Vec<(u32, u32, u8)>| {
                let next = ids.len() as u32;
                let to = *ids.entry(key).or_insert_with(|| {
                    order.push(key);
                    next
                });
                row.push((x, z, to));
            };
            let a_row = &self.arcs[qa as usize];
            work = work.checked_sub(a_row.len() as u64 + 1)?;
            for &(x, y, ta) in a_row {
                if y == NOSYM {
                    let allowed = if filter_blocks_b {
                        filter != B_MOVED
                    } else {
                        filter == MATCHED
                    };
                    if a_free_eps_moves && allowed {
                        let next = if filter_blocks_b { A_MOVED } else { MATCHED };
                        go((ta, qb, next), x, NOSYM, &mut order);
                    }
                    continue;
                }
                let b_row = &other.arcs[qb as usize];
                let lo = b_row.partition_point(|&(bx, _, _)| bx < y);
                for &(bx, z, tb) in &b_row[lo..] {
                    if bx != y {
                        break;
                    }
                    work = work.checked_sub(1)?;
                    go((ta, tb, MATCHED), x, z, &mut order);
                }
            }
            let b_row = &other.arcs[qb as usize];
            let b_eps_ok = !(filter_blocks_b && filter == A_MOVED);
            if b_eps_ok {
                let lo = b_row.partition_point(|&(bx, _, _)| bx < NOSYM);
                for &(_, z, tb) in &b_row[lo..] {
                    work = work.checked_sub(1)?;
                    go((qa, tb, B_MOVED), NOSYM, z, &mut order);
                }
            }
            row.sort_unstable();
            row.dedup();
            arc_count += row.len();
            if order.len() > caps.max_compose_states || arc_count > caps.max_compose_arcs {
                return None;
            }
            rows.push(row);
        }
        let finals: Vec<bool> = order
            .iter()
            .map(|&(qa, qb, _)| {
                if mutated(mutation, ReduceMutation::ComposeFinalsFromFirstOnly) {
                    return self.finals[qa as usize];
                }
                self.finals[qa as usize] && other.finals[qb as usize]
            })
            .collect();
        minimise_pairs(self.universe, 0, rows, &finals, caps, mutation)
    }
}

impl TableLayer {
    /// What the keep rule weighs: states plus arcs.
    pub(super) fn size(&self) -> usize {
        self.state_count() + self.arc_count()
    }

    /// Whether the table has more than `per_state` arcs per state.
    fn dense(&self, per_state: usize) -> bool {
        self.arc_count() > self.state_count().saturating_mul(per_state)
    }

    pub(super) fn same_table(&self, other: &TableLayer) -> bool {
        self.start == other.start && self.finals == other.finals && self.arcs == other.arcs
    }
}

/// Times the kept size a determinised step may reach before it is abandoned.
const DETERMINISE_SLACK: usize = 4;

/// Caps of one step, so a product that could not be kept stops early.
fn step_caps(caps: ReduceCaps, weighed: usize) -> ReduceCaps {
    let kept = weighed.saturating_mul(caps.compose_keep_percent) / 100;
    let room = kept.saturating_mul(DETERMINISE_SLACK).max(MIN_STEP_ROOM);
    ReduceCaps {
        max_states: caps.max_states.min(room),
        max_arcs: caps.max_arcs.min(room),
        max_subset_work: caps.max_subset_work.min((room as u64).saturating_mul(16)),
        ..caps
    }
}

/// Smallest state and arc room a step gets, so tiny layers are never starved.
const MIN_STEP_ROOM: usize = 4096;

/// The order with its runs composed, and the (first, last) positions of the composed runs.
pub(crate) type ComposedOrder = (Vec<usize>, Vec<(usize, usize)>);

/// Most copies of one repeating unit that still compose; a longer block stays apart for the screen's cycle detection.
const MAX_COMPOSED_COPIES: usize = 3;

/// Layers in a repeated block (a unit of at most `MAX_UNIT` layers repeating back to back more than `MAX_COMPOSED_COPIES` times).
pub(super) fn in_repeated_block(tables: &[Option<&TableLayer>]) -> Vec<bool> {
    let n = tables.len();
    let mut ids: Vec<usize> = (0..n).collect();
    for i in 0..n {
        let Some(t) = tables[i] else { continue };
        if let Some(j) = (0..i).find(|&j| tables[j].is_some_and(|u| u.same_table(t))) {
            ids[i] = ids[j];
        }
    }
    let mut marked = vec![false; n];
    for unit in 1..=MAX_UNIT {
        let mut j = 0;
        while j + unit < n {
            if ids[j] != ids[j + unit] {
                j += 1;
                continue;
            }
            let first = j;
            while j + unit < n && ids[j] == ids[j + unit] {
                j += 1;
            }
            if j - first >= unit && (j - first + unit) / unit > MAX_COMPOSED_COPIES {
                marked[first..j + unit].iter_mut().for_each(|m| *m = true);
            }
        }
    }
    marked
}

impl<'l> LayerPool<'l> {
    /// `order` with each eligible run composed, and the composed runs' positions; a pinned position never joins a run. `interrupt` is asked before every join, so a cancel or deadline waits for one composition step at most.
    pub(crate) fn compose_order(
        &mut self,
        order: &[usize],
        pinned: &[bool],
        interrupt: &Interrupt,
    ) -> Result<ComposedOrder, InterruptReason> {
        let n = order.len();
        if self.caps.max_compose_states == 0 {
            return Ok((order.to_vec(), Vec::new()));
        }
        let tables: Vec<Option<&TableLayer>> = order
            .iter()
            .map(|&id| match &*self.reduced[id] {
                ReducedLayer::Minimal(t) => Some(t),
                _ => None,
            })
            .collect();
        let repeated = in_repeated_block(&tables);
        let eligible: Vec<bool> = (0..n)
            .map(|i| {
                i > 0
                    && self.eligible[order[i]]
                    && !repeated[i]
                    && !pinned.get(i).copied().unwrap_or(false)
            })
            .collect();
        let mut out = Vec::with_capacity(n);
        let mut composed = Vec::new();
        let mut i = 0;
        while i < n {
            let mut acc = order[i];
            let mut end = i;
            while eligible[i] && end + 1 < n && eligible[end + 1] {
                if let Some(reason) = interrupt.why() {
                    return Err(reason);
                }
                match self.join(acc, order[end + 1]) {
                    Some(id) => {
                        acc = id;
                        end += 1;
                    }
                    None => break,
                }
            }
            if end > i {
                composed.push((i, end));
            }
            out.push(acc);
            i = end + 1;
        }
        Ok((out, composed))
    }

    /// The pool id of `a` composed with `b`, or `None` when refused; each pair is composed once.
    fn join(&mut self, a: usize, b: usize) -> Option<usize> {
        if let Some(&done) = self.joined.get(&(a, b)) {
            return done;
        }
        let made = self.compose_pair(a, b);
        self.joined.insert((a, b), made);
        made
    }

    fn compose_pair(&mut self, a: usize, b: usize) -> Option<usize> {
        let (ReducedLayer::Minimal(first), ReducedLayer::Minimal(next)) =
            (&*self.reduced[a], &*self.reduced[b])
        else {
            return None;
        };
        let weighed = self.weight[a] + self.weight[b];
        let table = compose_tables(first, next, weighed, self.caps, self.mutation)?;
        let id = self.reduced.len();
        self.reduced.push(Arc::new(ReducedLayer::Minimal(table)));
        self.eligible.push(false);
        self.weight.push(weighed);
        Some(id)
    }
}

/// Composes `first o next` and checks size and density caps against `weighed`.
pub(super) fn compose_tables(
    first: &TableLayer,
    next: &TableLayer,
    weighed: usize,
    caps: ReduceCaps,
    mutation: super::Mutation,
) -> Option<TableLayer> {
    let per_state = caps.compose_max_arcs_per_state;
    if first.dense(per_state) || next.dense(per_state) {
        return None;
    }
    let table = first.compose(next, step_caps(caps, weighed), mutation)?;
    if table.size() * 100 > weighed * caps.compose_keep_percent || table.dense(per_state) {
        return None;
    }
    Some(table)
}
