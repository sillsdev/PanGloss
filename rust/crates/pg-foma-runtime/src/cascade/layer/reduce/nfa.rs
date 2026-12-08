//! A token NFA with epsilon arcs, reduced by the passes that reduce a layer: `live_states` and `refine`.

use super::{mutated, Mutation, ReduceMutation};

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
        // co-reachable states, by a reverse walk over epsilon and token arcs
        let mut start_of = vec![0u32; n + 1];
        for c in 0..n {
            for &t in &self.eps[c] {
                start_of[t as usize + 1] += 1;
            }
            for &(_, t) in &self.arcs[c] {
                start_of[t as usize + 1] += 1;
            }
        }
        for i in 0..n {
            start_of[i + 1] += start_of[i];
        }
        let mut fill = start_of.clone();
        let mut rev = vec![0u32; start_of[n] as usize];
        for c in 0..n {
            for &t in self.eps[c]
                .iter()
                .chain(self.arcs[c].iter().map(|(_, t)| t))
            {
                rev[fill[t as usize] as usize] = c as u32;
                fill[t as usize] += 1;
            }
        }
        let mut live: Vec<bool> = self.finals.clone();
        let mut stack: Vec<u32> = (0..n as u32).filter(|&q| live[q as usize]).collect();
        while let Some(t) = stack.pop() {
            for &f in &rev[start_of[t as usize] as usize..start_of[t as usize + 1] as usize] {
                if !live[f as usize] {
                    live[f as usize] = true;
                    stack.push(f);
                }
            }
        }
        *work += rev.len() as u64 + 1;
        if !live[0] {
            return Ok(TokenNfa::empty());
        }
        // only the start and the targets of token arcs survive epsilon removal
        let mut idx = vec![u32::MAX; n];
        let mut order: Vec<u32> = vec![0];
        idx[0] = 0;
        let mut finals: Vec<bool> = Vec::new();
        let mut rows: Vec<Vec<(u32, u32)>> = Vec::new();
        let mut mark = vec![u32::MAX; n];
        let mut i = 0;
        while i < order.len() {
            let k = order[i];
            i += 1;
            let mut fin = false;
            let mut row: Vec<(u32, u32)> = Vec::new();
            let mut stack = vec![k];
            mark[k as usize] = k;
            while let Some(c) = stack.pop() {
                if !(lose_final && c != k) {
                    fin |= self.finals[c as usize];
                }
                for &(x, t) in &self.arcs[c as usize] {
                    if live[t as usize] {
                        if idx[t as usize] == u32::MAX {
                            idx[t as usize] = order.len() as u32;
                            order.push(t);
                        }
                        row.push((x, idx[t as usize]));
                    }
                }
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
                    if live[m as usize] && mark[m as usize] != k {
                        mark[m as usize] = k;
                        stack.push(m);
                    }
                }
            }
            row.sort_unstable();
            row.dedup();
            *work += row.len() as u64 + 1;
            finals.push(fin);
            rows.push(row);
        }
        let m = rows.len();
        let split: Vec<bool> = if mutated(mutation, ReduceMutation::NfaQuotientIgnoresFinals) {
            vec![false; m]
        } else {
            finals.clone()
        };
        let (block, blocks) = refine_flat(&rows, &split, work);
        let mut merged: Vec<Vec<(u32, u32)>> = vec![Vec::new(); blocks];
        let mut block_final = vec![false; blocks];
        for k in 0..m {
            let b = block[k] as usize;
            block_final[b] |= finals[k];
            for &(x, t) in &rows[k] {
                merged[b].push((x, block[t as usize]));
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

/// Moore refinement with block ids ranked by sorted signature, so isomorphic automata match.
fn refine_flat(rows: &[Vec<(u32, u32)>], split: &[bool], work: &mut u64) -> (Vec<u32>, usize) {
    let m = rows.len();
    let mut block: Vec<u32> = split.iter().map(|&f| u32::from(f)).collect();
    let mut count = {
        let (mut a, mut b) = (false, false);
        for &x in &block {
            if x == 0 {
                a = true;
            } else {
                b = true;
            }
        }
        usize::from(a) + usize::from(b)
    };
    let mut buf: Vec<(u32, u32)> = Vec::new();
    let mut span: Vec<(u32, u32)> = vec![(0, 0); m];
    let mut sorted: Vec<u32> = Vec::new();
    loop {
        buf.clear();
        for q in 0..m {
            *work += rows[q].len() as u64 + 1;
            let s = buf.len();
            buf.extend(rows[q].iter().map(|&(x, t)| (x, block[t as usize])));
            buf[s..].sort_unstable();
            let mut w = s;
            for r in s..buf.len() {
                if r == s || buf[r] != buf[w - 1] {
                    buf[w] = buf[r];
                    w += 1;
                }
            }
            buf.truncate(w);
            span[q] = (s as u32, w as u32);
        }
        sorted.clear();
        sorted.extend(0..m as u32);
        let sig = |q: u32| &buf[span[q as usize].0 as usize..span[q as usize].1 as usize];
        sorted.sort_unstable_by(|&x, &y| {
            block[x as usize]
                .cmp(&block[y as usize])
                .then_with(|| sig(x).cmp(sig(y)))
        });
        let mut next = vec![0u32; m];
        let mut distinct = 0u32;
        for i in 0..m {
            if i > 0 {
                let (p, q) = (sorted[i - 1], sorted[i]);
                if block[p as usize] != block[q as usize] || sig(p) != sig(q) {
                    distinct += 1;
                }
            }
            next[sorted[i] as usize] = distinct;
        }
        let c = distinct as usize + 1;
        block = next;
        if c == count {
            return (block, c);
        }
        count = c;
    }
}
