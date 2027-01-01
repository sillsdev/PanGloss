//! Construction of a bisimulation-reduced epsilon-free [`SurfaceNfa`] from reduced `Screen` tables.

use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::{SurfaceBuildCaps, SurfaceNfa};
use crate::layer::SetOut;
use crate::screen::table::{Table, EPS};
use crate::{Interrupt, InterruptReason};

/// `(input, output, target)` arc of a transducer layer during composition (`EPS` = empty side).
type Pair = (u32, u32, u32);
type PairRows = (u32, Vec<bool>, Vec<Vec<Pair>>);
type NfaRows = (u32, Vec<bool>, Vec<Vec<(u32, u32)>>);

impl SurfaceNfa {
    /// Builds a bisimulation-reduced epsilon-free surface NFA (`Ok(None)` when over `caps`).
    pub(super) fn build_from_tables(
        tables: &[Arc<Table>],
        ids: &[usize],
        universe: usize,
        caps: SurfaceBuildCaps,
        interrupt: &Interrupt,
    ) -> Result<Option<Self>, InterruptReason> {
        if ids.is_empty() || ids.len() > caps.max_layers {
            return Ok(None);
        }
        let Ok(universe_u32) = u32::try_from(universe) else {
            return Ok(None);
        };
        check_interrupt(interrupt)?;
        let Some((mut s, mut f, mut r)) =
            table_to_pairs(&tables[ids[0]], true, caps.max_compose_arcs, interrupt)?
        else {
            return Ok(None);
        };
        let mut last_bisim = r.len();
        for (step, &id) in ids[1..].iter().enumerate() {
            check_interrupt(interrupt)?;
            let Some((bs, bf, br)) =
                table_to_pairs(&tables[id], false, caps.max_compose_arcs, interrupt)?
            else {
                return Ok(None);
            };
            let Some((ns, nf, nr)) = compose_nfa_trimmed(
                s,
                &f,
                &r,
                bs,
                &bf,
                &br,
                caps.max_compose_states,
                caps.max_compose_arcs,
                interrupt,
            )?
            else {
                return Ok(None);
            };
            s = ns;
            f = nf;
            r = nr;
            let is_last = step + 1 == ids.len() - 1;
            let need_bisim = (r.len() > 20_000 && r.len() * 2 > last_bisim * 3)
                || r.len() > 100_000
                || (is_last && r.len() > 5_000);
            if need_bisim {
                if r.len() > caps.max_bisim_states {
                    return Ok(None);
                }
                check_interrupt(interrupt)?;
                let (bs, bf, br) = bisim_pairs(s, &f, r, interrupt)?;
                s = bs;
                f = bf;
                r = br;
                last_bisim = r.len();
            }
        }
        check_interrupt(interrupt)?;
        let Some((es, ef, er)) =
            project_eps_free_nfa(s, &f, &r, caps.max_eps_free_arcs, interrupt)?
        else {
            return Ok(None);
        };
        if ef.len() > caps.max_bisim_states {
            return Ok(None);
        }
        check_interrupt(interrupt)?;
        let (bs, bf, br) = bisim_nfa(es, &ef, er, interrupt)?;
        let n = bf.len();
        if n == 0 || n > u32::MAX as usize {
            return Ok(None);
        }
        let mut row = Vec::with_capacity(n + 1);
        let mut tok = Vec::new();
        let mut to = Vec::new();
        row.push(0);
        for arcs in br {
            for (c, x) in arcs {
                if c >= universe_u32 {
                    return Ok(None);
                }
                tok.push(c);
                to.push(x);
            }
            row.push(u32::try_from(tok.len()).unwrap_or(u32::MAX));
        }
        if tok.len() >= u32::MAX as usize {
            return Ok(None);
        }
        let alpha = tok.iter().copied().max().map_or(0, |m| m + 1);
        let nfa = Self {
            universe: universe_u32,
            start: bs,
            finals: bf,
            row,
            tok,
            to,
            alpha,
        };
        if nfa.serialized_bytes() > caps.max_bytes {
            return Ok(None);
        }
        Ok(Some(nfa))
    }
}

fn check_interrupt(interrupt: &Interrupt) -> Result<(), InterruptReason> {
    if let Some(reason) = interrupt.why() {
        return Err(reason);
    }
    Ok(())
}

fn arcs_over_cap(total: usize, row_len: usize, max_arcs: usize) -> bool {
    total.checked_add(row_len).is_none_or(|sum| sum > max_arcs)
}

/// Expands a reduced `Table` into sorted `(input, output, to)` rows; `drop_input` sets input to `EPS` for layer 0.
fn table_to_pairs(
    t: &Table,
    drop_input: bool,
    max_arcs: usize,
    interrupt: &Interrupt,
) -> Result<Option<PairRows>, InterruptReason> {
    let n = t.finals.len();
    let mut rows = Vec::with_capacity(n);
    let mut total = 0usize;
    for q in 0..n {
        if (q & 255) == 0 {
            check_interrupt(interrupt)?;
        }
        let mut r: Vec<Pair> = Vec::new();
        for &(inp, to) in &t.quiet[q] {
            if drop_input || inp == EPS {
                r.push((EPS, EPS, to));
            } else {
                for x in t.labels.members(inp) {
                    r.push((x, EPS, to));
                    if arcs_over_cap(total, r.len(), max_arcs) {
                        return Ok(None);
                    }
                }
            }
            if arcs_over_cap(total, r.len(), max_arcs) {
                return Ok(None);
            }
        }
        for &(out, inp, to) in &t.narrow[q] {
            if drop_input || inp == EPS {
                r.push((EPS, out, to));
            } else {
                for x in t.labels.members(inp) {
                    r.push((x, out, to));
                    if arcs_over_cap(total, r.len(), max_arcs) {
                        return Ok(None);
                    }
                }
            }
            if arcs_over_cap(total, r.len(), max_arcs) {
                return Ok(None);
            }
        }
        for a in &t.wide[q] {
            match a.out {
                SetOut::Eps => {
                    if drop_input || a.input == EPS {
                        r.push((EPS, EPS, a.to));
                    } else {
                        for x in t.labels.members(a.input) {
                            r.push((x, EPS, a.to));
                            if arcs_over_cap(total, r.len(), max_arcs) {
                                return Ok(None);
                            }
                        }
                    }
                }
                SetOut::Same => {
                    for x in t.labels.members(a.input) {
                        r.push((if drop_input { EPS } else { x }, x, a.to));
                        if arcs_over_cap(total, r.len(), max_arcs) {
                            return Ok(None);
                        }
                    }
                }
                SetOut::Any(out_lbl) => {
                    if drop_input || a.input == EPS {
                        for y in t.labels.members(out_lbl) {
                            r.push((EPS, y, a.to));
                            if arcs_over_cap(total, r.len(), max_arcs) {
                                return Ok(None);
                            }
                        }
                    } else {
                        for x in t.labels.members(a.input) {
                            for y in t.labels.members(out_lbl) {
                                r.push((x, y, a.to));
                                if (r.len() & 1023) == 0 {
                                    check_interrupt(interrupt)?;
                                }
                                if arcs_over_cap(total, r.len(), max_arcs) {
                                    return Ok(None);
                                }
                            }
                        }
                    }
                }
            }
            if arcs_over_cap(total, r.len(), max_arcs) {
                return Ok(None);
            }
        }
        r.sort_unstable();
        r.dedup();
        total = match total.checked_add(r.len()) {
            Some(sum) if sum <= max_arcs => sum,
            _ => return Ok(None),
        };
        rows.push(r);
    }
    Ok(Some((t.start, t.finals.clone(), rows)))
}

/// Composes transducer `A` with `B`, pruning pairs that cannot synchronize or reach acceptance.
#[allow(clippy::too_many_arguments)]
fn compose_nfa_trimmed(
    start_a: u32,
    finals_a: &[bool],
    rows_a: &[Vec<Pair>],
    start_b: u32,
    finals_b: &[bool],
    rows_b: &[Vec<Pair>],
    max_states: usize,
    max_arcs: usize,
    interrupt: &Interrupt,
) -> Result<Option<PairRows>, InterruptReason> {
    let na = rows_a.len();
    let nb = rows_b.len();
    let mut a_eps_rev: Vec<Vec<u32>> = vec![Vec::new(); na];
    let mut a_rev: Vec<Vec<u32>> = vec![Vec::new(); na];
    let mut a_can_write = vec![false; na];
    for (u, r) in rows_a.iter().enumerate() {
        for &(_, y, v) in r {
            a_rev[v as usize].push(u as u32);
            if y == EPS {
                a_eps_rev[v as usize].push(u as u32);
            } else {
                a_can_write[u] = true;
            }
        }
    }
    let mut a_eps_final = finals_a.to_vec();
    let mut st: Vec<u32> = (0..na as u32)
        .filter(|&q| a_eps_final[q as usize])
        .collect();
    while let Some(v) = st.pop() {
        for &u in &a_eps_rev[v as usize] {
            if !a_eps_final[u as usize] {
                a_eps_final[u as usize] = true;
                st.push(u);
            }
        }
    }
    let mut b_eps_rev: Vec<Vec<u32>> = vec![Vec::new(); nb];
    let mut b_rev: Vec<Vec<u32>> = vec![Vec::new(); nb];
    let mut b_can_read = vec![false; nb];
    for (u, r) in rows_b.iter().enumerate() {
        for &(x, _, v) in r {
            b_rev[v as usize].push(u as u32);
            if x == EPS {
                b_eps_rev[v as usize].push(u as u32);
            } else {
                b_can_read[u] = true;
            }
        }
    }
    let mut b_eps_final = finals_b.to_vec();
    let mut st: Vec<u32> = (0..nb as u32)
        .filter(|&q| b_eps_final[q as usize])
        .collect();
    while let Some(v) = st.pop() {
        for &u in &b_eps_rev[v as usize] {
            if !b_eps_final[u as usize] {
                b_eps_final[u as usize] = true;
                st.push(u);
            }
        }
    }
    let mut st: Vec<u32> = (0..nb as u32).filter(|&q| b_can_read[q as usize]).collect();
    while let Some(v) = st.pop() {
        for &u in &b_rev[v as usize] {
            if !b_can_read[u as usize] {
                b_can_read[u as usize] = true;
                st.push(u);
            }
        }
    }
    let mut st: Vec<u32> = (0..na as u32)
        .filter(|&q| a_can_write[q as usize])
        .collect();
    while let Some(v) = st.pop() {
        for &u in &a_rev[v as usize] {
            if !a_can_write[u as usize] {
                a_can_write[u as usize] = true;
                st.push(u);
            }
        }
    }
    let alive = |qa: u32, qb: u32| {
        (b_can_read[qb as usize] || a_eps_final[qa as usize])
            && (a_can_write[qa as usize] || b_eps_final[qb as usize])
    };
    let start = (start_a, start_b);
    if !alive(start.0, start.1) {
        return Ok(Some((0, vec![false], vec![Vec::new()])));
    }
    let mut ids: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    let mut order = vec![start];
    ids.insert(start, 0);
    let mut rows: Vec<Vec<Pair>> = Vec::new();
    let mut raw_arcs = 0usize;
    let mut i = 0usize;
    while i < order.len() {
        if (i & 255) == 0 {
            check_interrupt(interrupt)?;
        }
        let (qa, qb) = order[i];
        i += 1;
        let mut row: Vec<Pair> = Vec::new();
        let a_row = &rows_a[qa as usize];
        let b_row = &rows_b[qb as usize];
        for &(x, y, ta) in a_row {
            if y == EPS {
                if !alive(ta, qb) {
                    continue;
                }
                let next = ids.len() as u32;
                let to = *ids.entry((ta, qb)).or_insert_with(|| {
                    order.push((ta, qb));
                    next
                });
                row.push((x, EPS, to));
                if order.len() > max_states || arcs_over_cap(raw_arcs, row.len(), max_arcs) {
                    return Ok(None);
                }
                continue;
            }
            let lo = b_row.partition_point(|&(bx, _, _)| bx < y);
            for &(bx, z, tb) in &b_row[lo..] {
                if bx != y {
                    break;
                }
                if !alive(ta, tb) {
                    continue;
                }
                let next = ids.len() as u32;
                let to = *ids.entry((ta, tb)).or_insert_with(|| {
                    order.push((ta, tb));
                    next
                });
                row.push((x, z, to));
                if order.len() > max_states || arcs_over_cap(raw_arcs, row.len(), max_arcs) {
                    return Ok(None);
                }
            }
        }
        let lo = b_row.partition_point(|&(bx, _, _)| bx < EPS);
        for &(_, z, tb) in &b_row[lo..] {
            if !alive(qa, tb) {
                continue;
            }
            let next = ids.len() as u32;
            let to = *ids.entry((qa, tb)).or_insert_with(|| {
                order.push((qa, tb));
                next
            });
            row.push((EPS, z, to));
            if order.len() > max_states || arcs_over_cap(raw_arcs, row.len(), max_arcs) {
                return Ok(None);
            }
        }
        row.sort_unstable();
        row.dedup();
        raw_arcs = match raw_arcs.checked_add(row.len()) {
            Some(sum) if sum <= max_arcs => sum,
            _ => return Ok(None),
        };
        if order.len() > max_states {
            return Ok(None);
        }
        rows.push(row);
    }
    let finals: Vec<bool> = order
        .iter()
        .map(|&(qa, qb)| finals_a[qa as usize] && finals_b[qb as usize])
        .collect();
    Ok(Some(trim_pairs(0, &finals, &rows)))
}

fn trim_pairs(start: u32, finals: &[bool], rows: &[Vec<Pair>]) -> PairRows {
    let n = rows.len();
    let mut rev: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (u, r) in rows.iter().enumerate() {
        for &(_, _, v) in r {
            rev[v as usize].push(u as u32);
        }
    }
    let mut co = finals.to_vec();
    let mut stack: Vec<u32> = (0..n as u32).filter(|&q| co[q as usize]).collect();
    while let Some(v) = stack.pop() {
        for &u in &rev[v as usize] {
            if !co[u as usize] {
                co[u as usize] = true;
                stack.push(u);
            }
        }
    }
    if !co[start as usize] {
        return (0, vec![false], vec![Vec::new()]);
    }
    let mut map = vec![u32::MAX; n];
    let mut nf = Vec::new();
    let mut nr = Vec::new();
    let mut order = Vec::new();
    map[start as usize] = 0;
    order.push(start);
    let mut i = 0usize;
    while i < order.len() {
        let u = order[i];
        i += 1;
        nf.push(finals[u as usize]);
        let mut out = Vec::new();
        for &(x, y, v) in &rows[u as usize] {
            if !co[v as usize] {
                continue;
            }
            if map[v as usize] == u32::MAX {
                map[v as usize] = order.len() as u32;
                order.push(v);
            }
            out.push((x, y, map[v as usize]));
        }
        out.sort_unstable();
        out.dedup();
        nr.push(out);
    }
    (0, nf, nr)
}

/// Removes output-epsilon transitions and projects onto the output tape as a single-tape NFA.
fn project_eps_free_nfa(
    start: u32,
    finals: &[bool],
    rows: &[Vec<Pair>],
    max_arcs: usize,
    interrupt: &Interrupt,
) -> Result<Option<NfaRows>, InterruptReason> {
    let n = rows.len();
    let mut nfin = finals.to_vec();
    let mut out: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n];
    let mut seen = vec![u32::MAX; n];
    let mut stack = Vec::new();
    let mut total_arcs = 0usize;
    for q in 0..n {
        if (q & 255) == 0 {
            check_interrupt(interrupt)?;
        }
        let mut r = Vec::new();
        seen[q] = q as u32;
        stack.push(q as u32);
        while let Some(p) = stack.pop() {
            nfin[q] |= finals[p as usize];
            for &(_, y, to) in &rows[p as usize] {
                if y == EPS {
                    if seen[to as usize] != q as u32 {
                        seen[to as usize] = q as u32;
                        stack.push(to);
                    }
                } else {
                    r.push((y, to));
                    if arcs_over_cap(total_arcs, r.len(), max_arcs) {
                        return Ok(None);
                    }
                }
            }
        }
        r.sort_unstable();
        r.dedup();
        total_arcs = match total_arcs.checked_add(r.len()) {
            Some(sum) if sum <= max_arcs => sum,
            _ => return Ok(None),
        };
        out[q] = r;
    }
    let mut map = vec![u32::MAX; n];
    let mut order = vec![start];
    map[start as usize] = 0;
    let mut ffin = Vec::new();
    let mut frows = Vec::new();
    let mut i = 0usize;
    while i < order.len() {
        let u = order[i];
        i += 1;
        ffin.push(nfin[u as usize]);
        let mut r = Vec::with_capacity(out[u as usize].len());
        for &(tok, to) in &out[u as usize] {
            if map[to as usize] == u32::MAX {
                map[to as usize] = order.len() as u32;
                order.push(to);
            }
            r.push((tok, map[to as usize]));
        }
        r.sort_unstable();
        r.dedup();
        frows.push(r);
    }
    Ok(Some((0, ffin, frows)))
}

/// Coarsest partition stable under arc signatures, refining only blocks whose successors moved.
fn refine_blocks<A: Copy + Ord>(
    finals: &[bool],
    rows: &[Vec<A>],
    to: impl Fn(A) -> u32,
    retarget: impl Fn(A, u32) -> A,
    interrupt: &Interrupt,
) -> Result<(Vec<u32>, usize), InterruptReason> {
    let n = rows.len();
    let mut block: Vec<u32> = finals.iter().map(|&f| u32::from(f)).collect();
    let mut members: Vec<Vec<u32>> = vec![Vec::new(), Vec::new()];
    for (s, &b) in block.iter().enumerate() {
        members[b as usize].push(s as u32);
    }
    let mut pred_off = vec![0u32; n + 1];
    for row in rows {
        for &a in row {
            pred_off[to(a) as usize + 1] += 1;
        }
    }
    for i in 0..n {
        pred_off[i + 1] += pred_off[i];
    }
    let mut fill = pred_off.clone();
    let mut preds = vec![0u32; pred_off[n] as usize];
    for (s, row) in rows.iter().enumerate() {
        for &a in row {
            let slot = &mut fill[to(a) as usize];
            preds[*slot as usize] = s as u32;
            *slot += 1;
        }
    }
    drop(fill);
    let mut queued = vec![true, true];
    let mut queue: std::collections::VecDeque<u32> = (0..2).collect();
    let mut arena: Vec<A> = Vec::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut iters = 0usize;
    while let Some(b) = queue.pop_front() {
        iters += 1;
        if (iters & 1023) == 0 {
            check_interrupt(interrupt)?;
        }
        queued[b as usize] = false;
        let mem = std::mem::take(&mut members[b as usize]);
        if mem.len() < 2 {
            members[b as usize] = mem;
            continue;
        }
        arena.clear();
        spans.clear();
        for (si, &s) in mem.iter().enumerate() {
            if (si & 1023) == 0 {
                check_interrupt(interrupt)?;
            }
            let st = arena.len();
            arena.extend(
                rows[s as usize]
                    .iter()
                    .map(|&a| retarget(a, block[to(a) as usize])),
            );
            arena[st..].sort_unstable();
            let mut w = st;
            for r in st..arena.len() {
                if w == st || arena[r] != arena[w - 1] {
                    arena[w] = arena[r];
                    w += 1;
                }
            }
            arena.truncate(w);
            spans.push((st, w));
        }
        let sig = |i: u32| {
            let (a, z) = spans[i as usize];
            &arena[a..z]
        };
        let mut idx: Vec<u32> = (0..mem.len() as u32).collect();
        idx.sort_unstable_by(|&i, &j| sig(i).cmp(sig(j)));
        let mut groups: Vec<Vec<u32>> = vec![vec![mem[idx[0] as usize]]];
        for w in 1..idx.len() {
            let fresh = sig(idx[w - 1]) != sig(idx[w]);
            let s = mem[idx[w] as usize];
            if fresh {
                groups.push(vec![s]);
            } else {
                groups.last_mut().expect("group").push(s);
            }
        }
        if groups.len() == 1 {
            members[b as usize] = mem;
            continue;
        }
        // Keep the largest group in `b` so each state moves (and re-queues predecessors) O(log n) times.
        let keep = groups
            .iter()
            .enumerate()
            .max_by_key(|(_, g)| g.len())
            .map_or(0, |(i, _)| i);
        let mut moved: Vec<u32> = Vec::new();
        for (i, g) in groups.into_iter().enumerate() {
            if i == keep {
                members[b as usize] = g;
                continue;
            }
            let id = members.len() as u32;
            for &s in &g {
                block[s as usize] = id;
            }
            moved.extend_from_slice(&g);
            members.push(g);
            queued.push(false);
        }
        for (mi, &s) in moved.iter().enumerate() {
            if (mi & 1023) == 0 {
                check_interrupt(interrupt)?;
            }
            for &p in &preds[pred_off[s as usize] as usize..pred_off[s as usize + 1] as usize] {
                let pb = block[p as usize];
                if !queued[pb as usize] && members[pb as usize].len() > 1 {
                    queued[pb as usize] = true;
                    queue.push_back(pb);
                }
            }
        }
    }
    let mut renumber = vec![u32::MAX; members.len()];
    let mut count = 0usize;
    for b in &mut block {
        let slot = &mut renumber[*b as usize];
        if *slot == u32::MAX {
            *slot = count as u32;
            count += 1;
        }
        *b = *slot;
    }
    Ok((block, count))
}

fn bisim_pairs(
    start: u32,
    finals: &[bool],
    rows: Vec<Vec<Pair>>,
    interrupt: &Interrupt,
) -> Result<PairRows, InterruptReason> {
    if rows.is_empty() {
        return Ok((0, Vec::new(), Vec::new()));
    }
    let (block, count) = refine_blocks(
        finals,
        &rows,
        |(_, _, t)| t,
        |(x, y, _), b| (x, y, b),
        interrupt,
    )?;
    let mut rep = vec![u32::MAX; count];
    for (s, &b) in block.iter().enumerate() {
        if rep[b as usize] == u32::MAX {
            rep[b as usize] = s as u32;
        }
    }
    let mut bf = vec![false; count];
    let mut br = vec![Vec::new(); count];
    for b in 0..count {
        let s = rep[b] as usize;
        bf[b] = finals[s];
        let mut r: Vec<Pair> = rows[s]
            .iter()
            .map(|&(x, y, to)| (x, y, block[to as usize]))
            .collect();
        r.sort_unstable();
        r.dedup();
        br[b] = r;
    }
    Ok((block[start as usize], bf, br))
}

fn bisim_nfa(
    start: u32,
    finals: &[bool],
    rows: Vec<Vec<(u32, u32)>>,
    interrupt: &Interrupt,
) -> Result<NfaRows, InterruptReason> {
    if rows.is_empty() {
        return Ok((0, Vec::new(), Vec::new()));
    }
    let (block, count) = refine_blocks(finals, &rows, |(_, t)| t, |(c, _), b| (c, b), interrupt)?;
    let mut rep = vec![u32::MAX; count];
    for (s, &b) in block.iter().enumerate() {
        if rep[b as usize] == u32::MAX {
            rep[b as usize] = s as u32;
        }
    }
    let mut bf = vec![false; count];
    let mut br = vec![Vec::new(); count];
    for b in 0..count {
        let s = rep[b] as usize;
        bf[b] = finals[s];
        let mut r: Vec<(u32, u32)> = rows[s]
            .iter()
            .map(|&(c, to)| (c, block[to as usize]))
            .collect();
        r.sort_unstable();
        r.dedup();
        br[b] = r;
    }
    Ok((block[start as usize], bf, br))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg(seed: &mut u64) -> u32 {
        *seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (*seed >> 33) as u32
    }

    fn moore(finals: &[bool], rows: &[Vec<(u32, u32)>]) -> Vec<u32> {
        let mut block: Vec<u32> = finals.iter().map(|&f| u32::from(f)).collect();
        loop {
            let mut ids: FxHashMap<(u32, Vec<(u32, u32)>), u32> = FxHashMap::default();
            let next: Vec<u32> = (0..rows.len())
                .map(|s| {
                    let mut sig: Vec<(u32, u32)> = rows[s]
                        .iter()
                        .map(|&(c, t)| (c, block[t as usize]))
                        .collect();
                    sig.sort_unstable();
                    sig.dedup();
                    let fresh = ids.len() as u32;
                    *ids.entry((block[s], sig)).or_insert(fresh)
                })
                .collect();
            let stable = ids.len()
                == block
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len();
            block = next;
            if stable {
                return block;
            }
        }
    }

    #[test]
    fn worklist_refinement_matches_moore_partition() {
        let mut seed = 7u64;
        for case in 0..200 {
            let n = 2 + (lcg(&mut seed) % 40) as usize;
            let finals: Vec<bool> = (0..n).map(|_| lcg(&mut seed).is_multiple_of(4)).collect();
            let rows: Vec<Vec<(u32, u32)>> = (0..n)
                .map(|_| {
                    (0..lcg(&mut seed) % 4)
                        .map(|_| (lcg(&mut seed) % 3, lcg(&mut seed) % n as u32))
                        .collect()
                })
                .collect();
            let want = moore(&finals, &rows);
            let (got, count) = refine_blocks(
                &finals,
                &rows,
                |(_, t)| t,
                |(c, _), b| (c, b),
                &Interrupt::never(),
            )
            .expect("not interrupted");
            let classes = want.iter().collect::<std::collections::BTreeSet<_>>().len();
            assert_eq!(count, classes, "case {case}: class count");
            for a in 0..n {
                for b in 0..n {
                    assert_eq!(want[a] == want[b], got[a] == got[b], "case {case}: {a}~{b}");
                }
            }
        }
    }

    #[test]
    fn refine_blocks_stops_when_cancelled() {
        let finals = vec![false, false, true];
        let rows = vec![vec![(0u32, 1u32)], vec![(0, 2)], vec![]];
        let cancel = Interrupt::from_poll(|| Some(InterruptReason::Cancelled));
        let err = refine_blocks(&finals, &rows, |(_, t)| t, |(c, _), b| (c, b), &cancel)
            .expect_err("cancelled interrupt stops refine_blocks");
        assert_eq!(err, InterruptReason::Cancelled);
    }
}
