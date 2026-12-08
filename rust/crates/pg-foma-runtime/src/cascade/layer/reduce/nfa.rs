//! A token NFA with epsilon arcs, reduced by the passes that reduce a layer: `live_states` and `refine`.

use super::{live_states, mutated, refine, Mutation, Pair, ReduceMutation, NOSYM};

/// Which cap stopped a reduction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReduceStop {
    Steps,
    Bytes,
}

/// Bytes one epsilon-closed row entry costs.
const ENTRY_BYTES: u64 = 12;

/// An NFA over tokens; state 0 is the start and the empty language has no states.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct TokenNfa {
    pub(crate) finals: Vec<bool>,
    pub(crate) eps: Vec<Vec<u32>>,
    pub(crate) arcs: Vec<Vec<(u32, u32)>>,
}

impl TokenNfa {
    pub(crate) fn empty() -> TokenNfa {
        TokenNfa {
            finals: Vec::new(),
            eps: Vec::new(),
            arcs: Vec::new(),
        }
    }

    /// The language holding only `w`.
    pub(crate) fn word(w: &[u32]) -> TokenNfa {
        let n = w.len() + 1;
        let mut arcs = vec![Vec::new(); n];
        for (i, &t) in w.iter().enumerate() {
            arcs[i].push((t, i as u32 + 1));
        }
        let mut finals = vec![false; n];
        finals[n - 1] = true;
        TokenNfa {
            finals,
            eps: vec![Vec::new(); n],
            arcs,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.finals.is_empty()
    }

    pub(crate) fn states(&self) -> usize {
        self.finals.len()
    }

    /// Accounted bytes, an estimate of the allocation.
    pub(crate) fn bytes(&self) -> u64 {
        let arcs: usize = self.arcs.iter().map(Vec::len).sum::<usize>() * 8
            + self.eps.iter().map(Vec::len).sum::<usize>() * 4;
        (arcs + self.finals.len() * 49) as u64
    }

    /// The same language without epsilon arcs, trimmed and bisimulation-merged; `work` counts arcs visited.
    pub(crate) fn reduced(
        &self,
        work: &mut u64,
        caps: (u64, u64),
        mutation: Mutation,
    ) -> Result<TokenNfa, ReduceStop> {
        let (max_steps, max_bytes) = caps;
        let n = self.states();
        if n == 0 {
            return Ok(TokenNfa::empty());
        }
        let mut row_bytes = 0u64;
        let lose_final = mutated(mutation, ReduceMutation::NfaEpsRemovalLosesFinal);
        let mut finals = vec![false; n];
        let mut rows: Vec<Vec<Pair>> = vec![Vec::new(); n];
        let mut mark = vec![u32::MAX; n];
        for k in 0..n {
            let mut stack = vec![k as u32];
            mark[k] = k as u32;
            while let Some(c) = stack.pop() {
                if !(lose_final && c as usize != k) {
                    finals[k] |= self.finals[c as usize];
                }
                rows[k].extend(self.arcs[c as usize].iter().map(|&(x, t)| (x, NOSYM, t)));
                let added = self.arcs[c as usize].len() as u64;
                *work += added + 1;
                row_bytes += added * ENTRY_BYTES;
                if *work > max_steps {
                    return Err(ReduceStop::Steps);
                }
                if row_bytes > max_bytes {
                    return Err(ReduceStop::Bytes);
                }
                for &m in &self.eps[c as usize] {
                    if mark[m as usize] != k as u32 {
                        mark[m as usize] = k as u32;
                        stack.push(m);
                    }
                }
            }
            rows[k].sort_unstable();
            rows[k].dedup();
        }
        let mut live = live_states(&rows, &finals);
        let mut reach = vec![false; n];
        reach[0] = true;
        let mut stack = vec![0u32];
        while let Some(c) = stack.pop() {
            for &(_, _, t) in &rows[c as usize] {
                if !reach[t as usize] {
                    reach[t as usize] = true;
                    stack.push(t);
                }
            }
        }
        for k in 0..n {
            live[k] &= reach[k];
        }
        if !live[0] {
            return Ok(TokenNfa::empty());
        }
        let split = if mutated(mutation, ReduceMutation::NfaQuotientIgnoresFinals) {
            vec![false; n]
        } else {
            finals.clone()
        };
        let (block, blocks) = refine(&rows, &split, &live, usize::MAX, work);
        let mut merged: Vec<Vec<(u32, u32)>> = vec![Vec::new(); blocks];
        let mut block_final = vec![false; blocks];
        for k in (0..n).filter(|&k| live[k]) {
            let b = block[k] as usize;
            block_final[b] |= finals[k];
            for &(x, _, t) in &rows[k] {
                if live[t as usize] {
                    merged[b].push((x, block[t as usize]));
                }
            }
        }
        for row in &mut merged {
            row.sort_unstable();
            row.dedup();
        }
        // number the blocks by a walk from the start, so equal automata built the same way compare equal
        let mut number = vec![u32::MAX; blocks];
        let mut order = vec![block[0]];
        number[block[0] as usize] = 0;
        let mut i = 0;
        while i < order.len() {
            for &(_, t) in &merged[order[i] as usize] {
                if number[t as usize] == u32::MAX {
                    number[t as usize] = order.len() as u32;
                    order.push(t);
                }
            }
            i += 1;
        }
        let mut out = TokenNfa {
            finals: Vec::with_capacity(order.len()),
            eps: vec![Vec::new(); order.len()],
            arcs: Vec::with_capacity(order.len()),
        };
        for &b in &order {
            out.finals.push(block_final[b as usize]);
            let mut row: Vec<(u32, u32)> = merged[b as usize]
                .iter()
                .map(|&(x, t)| (x, number[t as usize]))
                .collect();
            row.sort_unstable();
            out.arcs.push(row);
        }
        Ok(out)
    }
}
