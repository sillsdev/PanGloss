//! The screen's token automaton (epsilon-free, flat rows, one set-labelled arc per target state) and the scratch that reduces a raw pre-image with epsilon arcs into one: `live_states` and `refine` passes over reused buffers.

use super::{
    mutated, refine, trim_vec, LabelTable, Mutation, ReduceMutation, RefineBufs, RefineStop,
};

/// Which cap or signal stopped a reduction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReduceStop {
    Steps,
    Bytes,
    Stopped,
}

/// Bitmasks controlling how often reduction loops poll the caller's stop callback.
const POLL_MASK_COARSE: usize = 1023;
const POLL_MASK_FINE: usize = 255;

/// Bytes one epsilon-closed row entry costs.
const ENTRY_BYTES: u64 = 12;

/// An epsilon-free NFA over tokens in flat rows; state 0 is the start and the empty language has no states.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct TokenNfa {
    pub(crate) finals: Vec<bool>,
    /// `off[s]..off[s + 1]` is the row of `arcs` that belongs to state `s`; empty for the empty language.
    pub(crate) off: Vec<u32>,
    /// `(label, to)`, one arc per target in a row, sorted by `(to, label)`; a label is a token or a set of the word's `LabelTable`.
    pub(crate) arcs: Vec<(u32, u32)>,
}

impl TokenNfa {
    pub(crate) fn empty() -> TokenNfa {
        TokenNfa {
            finals: Vec::new(),
            off: Vec::new(),
            arcs: Vec::new(),
        }
    }

    /// The language holding only `w`.
    pub(crate) fn word(w: &[u32]) -> TokenNfa {
        let n = w.len() + 1;
        let mut finals = vec![false; n];
        finals[n - 1] = true;
        TokenNfa {
            finals,
            off: (0..=w.len() as u32).chain([w.len() as u32]).collect(),
            arcs: w
                .iter()
                .enumerate()
                .map(|(i, &t)| (t, i as u32 + 1))
                .collect(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.finals.is_empty()
    }

    pub(crate) fn states(&self) -> usize {
        self.finals.len()
    }

    /// The arcs `(label, to)` of state `s`.
    pub(crate) fn row(&self, s: u32) -> &[(u32, u32)] {
        &self.arcs[self.off[s as usize] as usize..self.off[s as usize + 1] as usize]
    }

    /// Accounted bytes, an estimate of the allocation.
    pub(crate) fn bytes(&self) -> u64 {
        (self.arcs.len() * 8 + self.finals.len() * 49) as u64
    }
}

/// A raw pre-image in flat rows plus the buffers its reduction needs; one per screen, refilled by every pre-image.
#[derive(Default)]
pub(crate) struct ReduceScratch {
    pub(crate) finals: Vec<bool>,
    /// `eps_off[s]..eps_off[s + 1]` is the row of `eps` of state `s`.
    pub(crate) eps_off: Vec<u32>,
    pub(crate) eps: Vec<u32>,
    /// `arc_off[s]..arc_off[s + 1]` is the row of `arcs` of state `s`.
    pub(crate) arc_off: Vec<u32>,
    pub(crate) arcs: Vec<(u32, u32)>,
    start_of: Vec<u32>,
    fill: Vec<u32>,
    rev: Vec<u32>,
    live: Vec<bool>,
    stack: Vec<u32>,
    idx: Vec<u32>,
    order: Vec<u32>,
    mark: Vec<u32>,
    row_finals: Vec<bool>,
    row_off: Vec<u32>,
    rows: Vec<(u32, u32)>,
    split: Vec<bool>,
    all_live: Vec<bool>,
    refine: RefineBufs,
    member_start: Vec<u32>,
    members: Vec<u32>,
    block_final: Vec<bool>,
    merged_off: Vec<u32>,
    merged: Vec<(u32, u32)>,
    number: Vec<u32>,
}

/// Sorts `v[from..]` and removes equal neighbours there.
fn sort_dedup_tail<T: Ord + Copy>(v: &mut Vec<T>, from: usize) {
    v[from..].sort_unstable();
    let mut w = from;
    for r in from..v.len() {
        if r == from || v[r] != v[w - 1] {
            v[w] = v[r];
            w += 1;
        }
    }
    v.truncate(w);
}

impl ReduceScratch {
    /// Empties the raw part for a new pre-image.
    pub(crate) fn begin(&mut self) {
        self.finals.clear();
        self.eps_off.clear();
        self.eps_off.push(0);
        self.eps.clear();
        self.arc_off.clear();
        self.arc_off.push(0);
        self.arcs.clear();
    }

    /// Clears and shrinks all reduction buffers whose capacity grew past `max_elems`.
    pub(crate) fn trim(&mut self, max_elems: usize) {
        trim_vec(&mut self.finals, max_elems);
        trim_vec(&mut self.eps_off, max_elems);
        trim_vec(&mut self.eps, max_elems);
        trim_vec(&mut self.arc_off, max_elems);
        trim_vec(&mut self.arcs, max_elems);
        trim_vec(&mut self.start_of, max_elems);
        trim_vec(&mut self.fill, max_elems);
        trim_vec(&mut self.rev, max_elems);
        trim_vec(&mut self.live, max_elems);
        trim_vec(&mut self.stack, max_elems);
        trim_vec(&mut self.idx, max_elems);
        trim_vec(&mut self.order, max_elems);
        trim_vec(&mut self.mark, max_elems);
        trim_vec(&mut self.row_finals, max_elems);
        trim_vec(&mut self.row_off, max_elems);
        trim_vec(&mut self.rows, max_elems);
        trim_vec(&mut self.split, max_elems);
        trim_vec(&mut self.all_live, max_elems);
        self.refine.trim(max_elems);
        trim_vec(&mut self.member_start, max_elems);
        trim_vec(&mut self.members, max_elems);
        trim_vec(&mut self.block_final, max_elems);
        trim_vec(&mut self.merged_off, max_elems);
        trim_vec(&mut self.merged, max_elems);
        trim_vec(&mut self.number, max_elems);
    }

    /// Closes the node just pushed, sorting its epsilon row from `eps_from`; its arcs from `arcs_from` are one per target already.
    pub(crate) fn close_node(&mut self, fin: bool, eps_from: usize, arcs_from: usize) -> u64 {
        sort_dedup_tail(&mut self.eps, eps_from);
        self.finals.push(fin);
        self.eps_off.push(self.eps.len() as u32);
        self.arc_off.push(self.arcs.len() as u32);
        (self.eps.len() - eps_from) as u64 * 4 + (self.arcs.len() - arcs_from) as u64 * 8
    }

    /// The raw part from owned rows, for tests.
    #[cfg(test)]
    pub(crate) fn load(
        &mut self,
        finals: &[bool],
        eps: &[Vec<u32>],
        arcs: &[Vec<(u32, u32)>],
        labels: &mut LabelTable,
    ) {
        self.begin();
        for k in 0..finals.len() {
            self.eps.extend(&eps[k]);
            let from = self.arcs.len();
            self.arcs.extend(&arcs[k]);
            labels.merge_arcs(&mut self.arcs, from, &mut 0);
            self.finals.push(finals[k]);
            self.eps_off.push(self.eps.len() as u32);
            self.arc_off.push(self.arcs.len() as u32);
        }
    }

    /// The same language without epsilon arcs, trimmed and bisimulation-merged; `work` counts arcs visited.
    pub(crate) fn reduce(
        &mut self,
        work: &mut u64,
        caps: (u64, u64),
        mutation: Mutation,
        labels: &mut LabelTable,
    ) -> Result<TokenNfa, ReduceStop> {
        self.reduce_with_stop(work, caps, mutation, labels, None)
    }

    /// Like [`Self::reduce`], polling `stop` periodically and returning `Err(ReduceStop::Stopped)` when it fires.
    pub(crate) fn reduce_with_stop(
        &mut self,
        work: &mut u64,
        caps: (u64, u64),
        mutation: Mutation,
        labels: &mut LabelTable,
        mut stop: Option<&mut (dyn FnMut() -> bool + '_)>,
    ) -> Result<TokenNfa, ReduceStop> {
        let (max_steps, max_bytes) = caps;
        let n = self.finals.len();
        if n == 0 {
            return Ok(TokenNfa::empty());
        }
        if stop.as_deref_mut().is_some_and(|f| f()) {
            return Err(ReduceStop::Stopped);
        }
        let ReduceScratch {
            finals,
            eps_off,
            eps,
            arc_off,
            arcs,
            start_of,
            fill,
            rev,
            live,
            stack,
            idx,
            order,
            mark,
            row_finals,
            row_off,
            rows,
            split,
            all_live,
            refine: refine_bufs,
            member_start,
            members,
            block_final,
            merged_off,
            merged,
            number,
        } = self;
        let eps_row = |c: usize| &eps[eps_off[c] as usize..eps_off[c + 1] as usize];
        let arc_row = |c: usize| &arcs[arc_off[c] as usize..arc_off[c + 1] as usize];
        let mut row_bytes = 0u64;
        let lose_final = mutated(mutation, ReduceMutation::NfaEpsRemovalLosesFinal);
        // co-reachable states, by a reverse walk over epsilon and token arcs
        start_of.clear();
        start_of.resize(n + 1, 0);
        for c in 0..n {
            if (c & POLL_MASK_COARSE) == 0 && stop.as_deref_mut().is_some_and(|f| f()) {
                return Err(ReduceStop::Stopped);
            }
            for &t in eps_row(c) {
                start_of[t as usize + 1] += 1;
            }
            for &(_, t) in arc_row(c) {
                start_of[t as usize + 1] += 1;
            }
        }
        for i in 0..n {
            start_of[i + 1] += start_of[i];
        }
        fill.clear();
        fill.extend_from_slice(start_of);
        rev.clear();
        rev.resize(start_of[n] as usize, 0);
        for c in 0..n {
            if (c & POLL_MASK_COARSE) == 0 && stop.as_deref_mut().is_some_and(|f| f()) {
                return Err(ReduceStop::Stopped);
            }
            for &t in eps_row(c).iter().chain(arc_row(c).iter().map(|(_, t)| t)) {
                rev[fill[t as usize] as usize] = c as u32;
                fill[t as usize] += 1;
            }
        }
        live.clear();
        live.extend_from_slice(finals);
        stack.clear();
        stack.extend((0..n as u32).filter(|&q| live[q as usize]));
        let mut popped = 0usize;
        while let Some(t) = stack.pop() {
            if (popped & POLL_MASK_COARSE) == 0 && stop.as_deref_mut().is_some_and(|f| f()) {
                return Err(ReduceStop::Stopped);
            }
            popped += 1;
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
        idx.clear();
        idx.resize(n, u32::MAX);
        order.clear();
        order.push(0);
        idx[0] = 0;
        row_finals.clear();
        row_off.clear();
        row_off.push(0);
        rows.clear();
        mark.clear();
        mark.resize(n, u32::MAX);
        let mut i = 0;
        let mut inner_ticks = 0usize;
        while i < order.len() {
            if (i & POLL_MASK_FINE) == 0 && stop.as_deref_mut().is_some_and(|f| f()) {
                return Err(ReduceStop::Stopped);
            }
            let k = order[i];
            i += 1;
            let mut fin = false;
            let from = rows.len();
            stack.clear();
            stack.push(k);
            mark[k as usize] = k;
            while let Some(c) = stack.pop() {
                if (inner_ticks & POLL_MASK_FINE) == 0 && stop.as_deref_mut().is_some_and(|f| f()) {
                    return Err(ReduceStop::Stopped);
                }
                inner_ticks += 1;
                if !(lose_final && c != k) {
                    fin |= finals[c as usize];
                }
                for &(x, t) in arc_row(c as usize) {
                    if live[t as usize] {
                        if idx[t as usize] == u32::MAX {
                            idx[t as usize] = order.len() as u32;
                            order.push(t);
                        }
                        rows.push((x, idx[t as usize]));
                    }
                }
                let added = arc_row(c as usize).len() as u64;
                *work += added + 1;
                row_bytes += added * ENTRY_BYTES;
                if *work > max_steps {
                    return Err(ReduceStop::Steps);
                }
                if row_bytes > max_bytes {
                    return Err(ReduceStop::Bytes);
                }
                for &m in eps_row(c as usize) {
                    if live[m as usize] && mark[m as usize] != k {
                        mark[m as usize] = k;
                        stack.push(m);
                    }
                }
            }
            labels.merge_arcs(rows, from, work);
            if labels.bytes() > max_bytes {
                return Err(ReduceStop::Bytes);
            }
            *work += (rows.len() - from) as u64 + 1;
            row_finals.push(fin);
            row_off.push(rows.len() as u32);
        }
        let m = row_finals.len();
        split.clear();
        if mutated(mutation, ReduceMutation::NfaQuotientIgnoresFinals) {
            split.resize(m, false);
        } else {
            split.extend_from_slice(row_finals);
        }
        all_live.clear();
        all_live.resize(m, true);
        let blocks = refine(
            refine_bufs,
            |q, out| {
                out.extend(
                    rows[row_off[q] as usize..row_off[q + 1] as usize]
                        .iter()
                        .map(|&(x, t)| (u64::from(x), t)),
                )
            },
            Some((&mut *labels, max_bytes)),
            split,
            all_live,
            usize::MAX,
            (work, max_steps),
            match stop.as_mut() {
                Some(f) => Some(*f),
                None => None,
            },
        )
        .map_err(|why| match why {
            RefineStop::Stopped => ReduceStop::Stopped,
            RefineStop::Cap if labels.bytes() > max_bytes => ReduceStop::Bytes,
            RefineStop::Cap => ReduceStop::Steps,
        })?;
        let block = &refine_bufs.block;
        // group the states by block, then merge each block's rows
        member_start.clear();
        member_start.resize(blocks + 1, 0);
        for k in 0..m {
            member_start[block[k] as usize + 1] += 1;
        }
        for b in 0..blocks {
            member_start[b + 1] += member_start[b];
        }
        fill.clear();
        fill.extend_from_slice(member_start);
        members.clear();
        members.resize(m, 0);
        for (k, &b) in block.iter().enumerate().take(m) {
            let b = b as usize;
            members[fill[b] as usize] = k as u32;
            fill[b] += 1;
        }
        block_final.clear();
        block_final.resize(blocks, false);
        merged_off.clear();
        merged_off.push(0);
        merged.clear();
        for b in 0..blocks {
            if (b & POLL_MASK_FINE) == 0 && stop.as_deref_mut().is_some_and(|f| f()) {
                return Err(ReduceStop::Stopped);
            }
            let from = merged.len();
            for &k in &members[member_start[b] as usize..member_start[b + 1] as usize] {
                let k = k as usize;
                block_final[b] |= row_finals[k];
                for &(x, t) in &rows[row_off[k] as usize..row_off[k + 1] as usize] {
                    merged.push((x, block[t as usize]));
                }
            }
            labels.merge_arcs(merged, from, work);
            if labels.bytes() > max_bytes {
                return Err(ReduceStop::Bytes);
            }
            merged_off.push(merged.len() as u32);
        }
        // number the blocks by a walk from the start, so equal automata built the same way compare equal
        number.clear();
        number.resize(blocks, u32::MAX);
        order.clear();
        order.push(block[0]);
        number[block[0] as usize] = 0;
        let mut i = 0;
        while i < order.len() {
            if (i & POLL_MASK_COARSE) == 0 && stop.as_deref_mut().is_some_and(|f| f()) {
                return Err(ReduceStop::Stopped);
            }
            let b = order[i] as usize;
            for &(_, t) in &merged[merged_off[b] as usize..merged_off[b + 1] as usize] {
                if number[t as usize] == u32::MAX {
                    number[t as usize] = order.len() as u32;
                    order.push(t);
                }
            }
            i += 1;
        }
        let mut out = TokenNfa {
            finals: Vec::with_capacity(order.len()),
            off: Vec::with_capacity(order.len() + 1),
            arcs: Vec::with_capacity(merged.len()),
        };
        out.off.push(0);
        for &b in order.iter() {
            let b = b as usize;
            out.finals.push(block_final[b]);
            let from = out.arcs.len();
            out.arcs.extend(
                merged[merged_off[b] as usize..merged_off[b + 1] as usize]
                    .iter()
                    .map(|&(x, t)| (x, number[t as usize])),
            );
            out.arcs[from..].sort_unstable_by_key(|&(x, t)| (t, x));
            out.off.push(out.arcs.len() as u32);
        }
        Ok(out)
    }
}
