//! `A o B` over pair-alphabet tables, ready for the reducer.

use std::collections::HashMap;

use super::{minimise_pairs, mutated, Pair, ReduceCaps, ReduceMutation, TableLayer, NOSYM};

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
