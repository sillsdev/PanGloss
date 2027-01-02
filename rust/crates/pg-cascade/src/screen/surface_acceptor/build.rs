//! Construction of a bisimulation-reduced epsilon-free [`SurfaceNfa`] from reduced `Screen` tables.

use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::{SurfaceBuildCaps, SurfaceNfa};
use crate::layer::SetOut;
use crate::screen::table::{Table, EPS};
use crate::{Interrupt, InterruptReason};

/// Single-tape NFA: `(start, finals, sorted_deduped (token_or_EPS, target) rows)`.
type NfaRows = (u32, Vec<bool>, Vec<Vec<(u32, u32)>>);

const WIDE_EXPAND_LIMIT: u32 = 64;
const WIDE_ANY_EXPAND_LIMIT: u64 = 256;

#[derive(Clone, Copy)]
enum WideOut {
    Eps,
    Same,
    Tok(u32),
    Set(u32),
}

#[derive(Clone, Copy)]
struct WideArc {
    input: u32,
    out: WideOut,
    to: u32,
}

struct TableInput {
    eps_out: Vec<Vec<(u32, u32)>>,
    sym_out: Vec<Vec<(u32, u32, u32)>>,
    wide: Vec<Vec<WideArc>>,
}

impl SurfaceNfa {
    /// Builds a bisimulation-reduced epsilon-free surface NFA (`Ok(None)` when over `caps`).
    pub(super) fn build_from_tables(
        tables: &[Arc<Table>],
        ids: &[usize],
        universe: usize,
        caps: SurfaceBuildCaps,
        interrupt: &Interrupt,
    ) -> Result<Option<Self>, InterruptReason> {
        let Some((&first, tail)) = ids.split_first() else {
            return Ok(None);
        };
        Self::build_from_top(&tables[first], tables, tail, universe, caps, interrupt)
    }

    /// Builds a bisimulation-reduced epsilon-free surface NFA for `top ∘ tail` (`Ok(None)` when over `caps`).
    pub(in crate::screen) fn build_from_top(
        top: &Table,
        tables: &[Arc<Table>],
        tail: &[usize],
        universe: usize,
        caps: SurfaceBuildCaps,
        interrupt: &Interrupt,
    ) -> Result<Option<Self>, InterruptReason> {
        if tail.len() >= caps.max_layers {
            return Ok(None);
        }
        let Ok(universe_u32) = u32::try_from(universe) else {
            return Ok(None);
        };
        check_interrupt(interrupt)?;
        let Some((s0, f0, r0)) = table_output_nfa(top, caps.max_compose_arcs, interrupt)? else {
            return Ok(None);
        };
        let Some((mut s, mut f, mut r)) = reduce_layer_nfa(s0, &f0, r0, caps, interrupt)? else {
            return Ok(None);
        };
        for &id in tail {
            // The empty language is a fixed point under any transducer image.
            if f.len() == 1 && !f[0] && r[0].is_empty() {
                break;
            }
            check_interrupt(interrupt)?;
            let Some((ns, nf, nr)) = image_nfa_trimmed(
                s,
                &f,
                &r,
                &tables[id],
                caps.max_compose_states,
                caps.max_compose_arcs,
                interrupt,
            )?
            else {
                return Ok(None);
            };
            let Some((rs, rf, rr)) = reduce_layer_nfa(ns, &nf, nr, caps, interrupt)? else {
                return Ok(None);
            };
            s = rs;
            f = rf;
            r = rr;
        }
        let n = f.len();
        if n == 0 || n > u32::MAX as usize {
            return Ok(None);
        }
        let mut row = Vec::with_capacity(n + 1);
        let mut tok = Vec::new();
        let mut to = Vec::new();
        row.push(0);
        for arcs in r {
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
        let min_len_to_final = super::compute_min_len_to_final(&f, &row, &to);
        let nfa = Self {
            universe: universe_u32,
            start: s,
            finals: f,
            row,
            tok,
            to,
            alpha,
            min_len_to_final,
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

fn over_cap_after_dedup(
    row: &mut Vec<(u32, u32)>,
    raw_arcs: usize,
    max_arcs: usize,
    next_dedup: &mut usize,
) -> bool {
    if !arcs_over_cap(raw_arcs, row.len(), max_arcs) || row.len() < *next_dedup {
        return false;
    }
    row.sort_unstable();
    row.dedup();
    *next_dedup = row
        .len()
        .saturating_mul(2)
        .max(1024)
        .min(row.len().saturating_add(16_384));
    arcs_over_cap(raw_arcs, row.len(), max_arcs)
}

/// Trims, removes output epsilons, and bisimulation-minimizes a single-tape NFA.
fn reduce_layer_nfa(
    start: u32,
    finals: &[bool],
    rows: Vec<Vec<(u32, u32)>>,
    caps: SurfaceBuildCaps,
    interrupt: &Interrupt,
) -> Result<Option<NfaRows>, InterruptReason> {
    let (ts, tf, tr) = trim_nfa(start, finals, &rows, interrupt)?;
    drop(rows);
    // Exact strong bisimulation on Σ ∪ {EPS} shrinks large trimmed products before epsilon closure.
    let (pre_s, pre_f, pre_r) = if tf.len() > 20_000 && tf.len() <= caps.max_bisim_states {
        bisim_nfa(ts, &tf, tr, interrupt)?
    } else {
        (ts, tf, tr)
    };
    let Some((es, ef, er)) = eps_free_nfa(pre_s, &pre_f, pre_r, caps.max_eps_free_arcs, interrupt)?
    else {
        return Ok(None);
    };
    if ef.len() > caps.max_bisim_states {
        return Ok(None);
    }
    check_interrupt(interrupt)?;
    bisim_nfa(es, &ef, er, interrupt).map(Some)
}

/// Projects layer 0 directly onto its output tape without materializing the dead input tape.
fn table_output_nfa(
    t: &Table,
    max_arcs: usize,
    interrupt: &Interrupt,
) -> Result<Option<NfaRows>, InterruptReason> {
    let n = t.finals.len();
    let mut rows = Vec::with_capacity(n);
    let mut total = 0usize;
    for q in 0..n {
        if (q & 255) == 0 {
            check_interrupt(interrupt)?;
        }
        let mut r: Vec<(u32, u32)> = Vec::new();
        for &(_, to) in &t.quiet[q] {
            r.push((EPS, to));
            if arcs_over_cap(total, r.len(), max_arcs) {
                return Ok(None);
            }
        }
        for &(out, _, to) in &t.narrow[q] {
            r.push((out, to));
            if arcs_over_cap(total, r.len(), max_arcs) {
                return Ok(None);
            }
        }
        for a in &t.wide[q] {
            match a.out {
                SetOut::Eps => {
                    r.push((EPS, a.to));
                }
                SetOut::Same => {
                    if a.input == EPS {
                        r.push((EPS, a.to));
                    } else {
                        for x in t.labels.members(a.input) {
                            r.push((x, a.to));
                            if (r.len() & 1023) == 0 {
                                check_interrupt(interrupt)?;
                            }
                            if arcs_over_cap(total, r.len(), max_arcs) {
                                return Ok(None);
                            }
                        }
                    }
                }
                SetOut::Any(out_lbl) => {
                    for y in t.labels.members(out_lbl) {
                        r.push((y, a.to));
                        if (r.len() & 1023) == 0 {
                            check_interrupt(interrupt)?;
                        }
                        if arcs_over_cap(total, r.len(), max_arcs) {
                            return Ok(None);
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

/// Indexes a `Table` by input while keeping large set-level transitions unexpanded.
fn index_table_input(
    t: &Table,
    max_arcs: usize,
    interrupt: &Interrupt,
) -> Result<Option<TableInput>, InterruptReason> {
    let n = t.finals.len();
    let mut eps_out = Vec::with_capacity(n);
    let mut sym_out = Vec::with_capacity(n);
    let mut wide = Vec::with_capacity(n);
    let mut total = 0usize;
    for q in 0..n {
        if (q & 255) == 0 {
            check_interrupt(interrupt)?;
        }
        let mut eps = Vec::new();
        let mut sym = Vec::new();
        let mut wv = Vec::new();
        for &(inp, to) in &t.quiet[q] {
            if inp == EPS {
                eps.push((EPS, to));
            } else if t.labels.len_of(inp) <= WIDE_EXPAND_LIMIT {
                for x in t.labels.members(inp) {
                    sym.push((x, EPS, to));
                    if arcs_over_cap(total, eps.len() + sym.len(), max_arcs) {
                        return Ok(None);
                    }
                }
            } else {
                wv.push(WideArc {
                    input: inp,
                    out: WideOut::Eps,
                    to,
                });
            }
        }
        for &(out, inp, to) in &t.narrow[q] {
            if inp == EPS {
                eps.push((out, to));
            } else if t.labels.len_of(inp) <= WIDE_EXPAND_LIMIT {
                for x in t.labels.members(inp) {
                    sym.push((x, out, to));
                    if arcs_over_cap(total, eps.len() + sym.len(), max_arcs) {
                        return Ok(None);
                    }
                }
            } else {
                wv.push(WideArc {
                    input: inp,
                    out: WideOut::Tok(out),
                    to,
                });
            }
        }
        for a in &t.wide[q] {
            match a.out {
                SetOut::Eps => {
                    if a.input == EPS {
                        eps.push((EPS, a.to));
                    } else if t.labels.len_of(a.input) <= WIDE_EXPAND_LIMIT {
                        for x in t.labels.members(a.input) {
                            sym.push((x, EPS, a.to));
                            if arcs_over_cap(total, eps.len() + sym.len(), max_arcs) {
                                return Ok(None);
                            }
                        }
                    } else {
                        wv.push(WideArc {
                            input: a.input,
                            out: WideOut::Eps,
                            to: a.to,
                        });
                    }
                }
                SetOut::Same => {
                    if a.input == EPS {
                        eps.push((EPS, a.to));
                    } else if t.labels.len_of(a.input) <= WIDE_EXPAND_LIMIT {
                        for x in t.labels.members(a.input) {
                            sym.push((x, x, a.to));
                            if arcs_over_cap(total, eps.len() + sym.len(), max_arcs) {
                                return Ok(None);
                            }
                        }
                    } else {
                        wv.push(WideArc {
                            input: a.input,
                            out: WideOut::Same,
                            to: a.to,
                        });
                    }
                }
                SetOut::Any(out_lbl) => {
                    if a.input == EPS {
                        for y in t.labels.members(out_lbl) {
                            eps.push((y, a.to));
                            if (eps.len() & 1023) == 0 {
                                check_interrupt(interrupt)?;
                            }
                            if arcs_over_cap(total, eps.len() + sym.len(), max_arcs) {
                                return Ok(None);
                            }
                        }
                    } else {
                        let pairs = u64::from(t.labels.len_of(a.input))
                            .saturating_mul(u64::from(t.labels.len_of(out_lbl)));
                        if pairs <= WIDE_ANY_EXPAND_LIMIT {
                            for x in t.labels.members(a.input) {
                                for y in t.labels.members(out_lbl) {
                                    sym.push((x, y, a.to));
                                    if (sym.len() & 1023) == 0 {
                                        check_interrupt(interrupt)?;
                                    }
                                    if arcs_over_cap(total, eps.len() + sym.len(), max_arcs) {
                                        return Ok(None);
                                    }
                                }
                            }
                        } else {
                            wv.push(WideArc {
                                input: a.input,
                                out: WideOut::Set(out_lbl),
                                to: a.to,
                            });
                        }
                    }
                }
            }
            if arcs_over_cap(total, eps.len() + sym.len(), max_arcs) {
                return Ok(None);
            }
        }
        eps.sort_unstable();
        eps.dedup();
        sym.sort_unstable();
        sym.dedup();
        total = match total.checked_add(eps.len() + sym.len() + wv.len()) {
            Some(sum) if sum <= max_arcs => sum,
            _ => return Ok(None),
        };
        eps_out.push(eps);
        sym_out.push(sym);
        wide.push(wv);
    }
    Ok(Some(TableInput {
        eps_out,
        sym_out,
        wide,
    }))
}

/// Computes `Image_t(L(A))` for an epsilon-free NFA `A`, projecting directly onto `t`'s output tape.
fn image_nfa_trimmed(
    start_a: u32,
    finals_a: &[bool],
    rows_a: &[Vec<(u32, u32)>],
    t: &Table,
    max_states: usize,
    max_arcs: usize,
    interrupt: &Interrupt,
) -> Result<Option<NfaRows>, InterruptReason> {
    let Some(inp) = index_table_input(t, max_arcs, interrupt)? else {
        return Ok(None);
    };
    let nb = t.finals.len();
    let mut b_eps_rev: Vec<Vec<u32>> = vec![Vec::new(); nb];
    let mut b_rev: Vec<Vec<u32>> = vec![Vec::new(); nb];
    let mut b_can_read = vec![false; nb];
    for (u, can_read) in b_can_read.iter_mut().enumerate() {
        for &(_, tb) in &inp.eps_out[u] {
            b_rev[tb as usize].push(u as u32);
            b_eps_rev[tb as usize].push(u as u32);
        }
        for &(_, _, tb) in &inp.sym_out[u] {
            b_rev[tb as usize].push(u as u32);
            *can_read = true;
        }
        for w in &inp.wide[u] {
            b_rev[w.to as usize].push(u as u32);
            *can_read = true;
        }
    }
    let mut b_eps_final = t.finals.clone();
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
    // States of `t` that can never read input depend on `A` only through `finals_a`, so merge them.
    const DEAD_A: u32 = u32::MAX;
    let alive = |qa: u32, qb: u32| {
        if qa == DEAD_A {
            b_eps_final[qb as usize]
        } else if b_can_read[qb as usize] {
            !rows_a[qa as usize].is_empty() || b_eps_final[qb as usize]
        } else {
            finals_a[qa as usize] && b_eps_final[qb as usize]
        }
    };
    let canon = |qa: u32, qb: u32| {
        if b_can_read[qb as usize] {
            (qa, qb)
        } else {
            (DEAD_A, qb)
        }
    };
    if !alive(start_a, t.start) {
        return Ok(Some((0, vec![false], vec![Vec::new()])));
    }
    let start = canon(start_a, t.start);
    let mut ids: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    let mut order = vec![start];
    ids.insert(start, 0);
    let mut rows: Vec<Vec<(u32, u32)>> = Vec::new();
    let mut raw_arcs = 0usize;
    let mut i = 0usize;
    let mut checks = 0u32;
    while i < order.len() {
        if (i & 255) == 0 {
            check_interrupt(interrupt)?;
        }
        let (qa, qb) = order[i];
        i += 1;
        let mut row: Vec<(u32, u32)> = Vec::new();
        let mut next_dedup = 0usize;
        let a_row: &[(u32, u32)] = if qa == DEAD_A {
            &[]
        } else {
            &rows_a[qa as usize]
        };
        let b_sym = &inp.sym_out[qb as usize];
        let b_wide = &inp.wide[qb as usize];
        let b_eps = &inp.eps_out[qb as usize];

        if !b_sym.is_empty() {
            let mut ai = 0usize;
            while ai < a_row.len() {
                let y = a_row[ai].0;
                let mut a_end = ai + 1;
                while a_end < a_row.len() && a_row[a_end].0 == y {
                    a_end += 1;
                }
                let lo = b_sym.partition_point(|&(bx, _, _)| bx < y);
                let mut bi = lo;
                while bi < b_sym.len() && b_sym[bi].0 == y {
                    let (_, z, tb) = b_sym[bi];
                    bi += 1;
                    for &(_, ta) in &a_row[ai..a_end] {
                        if !alive(ta, tb) {
                            continue;
                        }
                        let key = canon(ta, tb);
                        let next = ids.len() as u32;
                        let to = *ids.entry(key).or_insert_with(|| {
                            order.push(key);
                            next
                        });
                        row.push((z, to));
                        checks = checks.wrapping_add(1);
                        if (checks & 1023) == 0 {
                            check_interrupt(interrupt)?;
                        }
                        if order.len() > max_states {
                            return Ok(None);
                        }
                        if over_cap_after_dedup(&mut row, raw_arcs, max_arcs, &mut next_dedup) {
                            return Ok(None);
                        }
                    }
                }
                ai = a_end;
            }
        }
        if !b_wide.is_empty() {
            for &(y, ta) in a_row {
                for w in b_wide {
                    if !alive(ta, w.to) || !t.labels.contains(w.input, y) {
                        continue;
                    }
                    let key = canon(ta, w.to);
                    let next = ids.len() as u32;
                    let to = *ids.entry(key).or_insert_with(|| {
                        order.push(key);
                        next
                    });
                    match w.out {
                        WideOut::Eps => row.push((EPS, to)),
                        WideOut::Same => row.push((y, to)),
                        WideOut::Tok(z) => row.push((z, to)),
                        WideOut::Set(lbl) => {
                            for z in t.labels.members(lbl) {
                                row.push((z, to));
                                checks = checks.wrapping_add(1);
                                if (checks & 1023) == 0 {
                                    check_interrupt(interrupt)?;
                                }
                                if over_cap_after_dedup(
                                    &mut row,
                                    raw_arcs,
                                    max_arcs,
                                    &mut next_dedup,
                                ) {
                                    return Ok(None);
                                }
                            }
                        }
                    }
                    checks = checks.wrapping_add(1);
                    if (checks & 1023) == 0 {
                        check_interrupt(interrupt)?;
                    }
                    if order.len() > max_states {
                        return Ok(None);
                    }
                    if over_cap_after_dedup(&mut row, raw_arcs, max_arcs, &mut next_dedup) {
                        return Ok(None);
                    }
                }
            }
        }
        for &(z, tb) in b_eps {
            if !alive(qa, tb) {
                continue;
            }
            let key = canon(qa, tb);
            let next = ids.len() as u32;
            let to = *ids.entry(key).or_insert_with(|| {
                order.push(key);
                next
            });
            row.push((z, to));
            checks = checks.wrapping_add(1);
            if (checks & 1023) == 0 {
                check_interrupt(interrupt)?;
            }
            if order.len() > max_states {
                return Ok(None);
            }
            if over_cap_after_dedup(&mut row, raw_arcs, max_arcs, &mut next_dedup) {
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
        .map(|&(qa, qb)| (qa == DEAD_A || finals_a[qa as usize]) && t.finals[qb as usize])
        .collect();
    Ok(Some((0, finals, rows)))
}

fn trim_nfa(
    start: u32,
    finals: &[bool],
    rows: &[Vec<(u32, u32)>],
    interrupt: &Interrupt,
) -> Result<NfaRows, InterruptReason> {
    let n = rows.len();
    let mut rev: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (u, r) in rows.iter().enumerate() {
        if (u & 1023) == 0 {
            check_interrupt(interrupt)?;
        }
        for &(_, v) in r {
            rev[v as usize].push(u as u32);
        }
    }
    let mut co = finals.to_vec();
    let mut stack: Vec<u32> = (0..n as u32).filter(|&q| co[q as usize]).collect();
    let mut visits = 0u32;
    while let Some(v) = stack.pop() {
        visits = visits.wrapping_add(1);
        if (visits & 1023) == 0 {
            check_interrupt(interrupt)?;
        }
        for &u in &rev[v as usize] {
            if !co[u as usize] {
                co[u as usize] = true;
                stack.push(u);
            }
        }
    }
    if !co[start as usize] {
        return Ok((0, vec![false], vec![Vec::new()]));
    }
    let mut map = vec![u32::MAX; n];
    let mut nf = Vec::new();
    let mut nr = Vec::new();
    let mut order = Vec::new();
    map[start as usize] = 0;
    order.push(start);
    let mut i = 0usize;
    while i < order.len() {
        if (i & 1023) == 0 {
            check_interrupt(interrupt)?;
        }
        let u = order[i];
        i += 1;
        nf.push(finals[u as usize]);
        let mut out = Vec::new();
        for &(y, v) in &rows[u as usize] {
            if !co[v as usize] {
                continue;
            }
            if map[v as usize] == u32::MAX {
                map[v as usize] = order.len() as u32;
                order.push(v);
            }
            out.push((y, map[v as usize]));
        }
        out.sort_unstable();
        out.dedup();
        nr.push(out);
    }
    Ok((0, nf, nr))
}

/// Removes `EPS` transitions from a trimmed single-tape NFA and compacts states reachable from `start`.
fn eps_free_nfa(
    start: u32,
    finals: &[bool],
    rows: Vec<Vec<(u32, u32)>>,
    max_arcs: usize,
    interrupt: &Interrupt,
) -> Result<Option<NfaRows>, InterruptReason> {
    let has_eps = rows.iter().any(|r| r.iter().any(|&(y, _)| y == EPS));
    if !has_eps {
        return Ok(Some((start, finals.to_vec(), rows)));
    }
    let n = rows.len();
    let mut nfin = finals.to_vec();
    let mut out: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n];
    let mut seen = vec![u32::MAX; n];
    let mut stack = Vec::new();
    let mut total_arcs = 0usize;
    let mut steps = 0u32;
    for q in 0..n {
        if (q & 255) == 0 {
            check_interrupt(interrupt)?;
        }
        let mut r = Vec::new();
        let mut next_dedup = 1024usize;
        seen[q] = q as u32;
        stack.push(q as u32);
        while let Some(p) = stack.pop() {
            nfin[q] |= finals[p as usize];
            for &(y, to) in &rows[p as usize] {
                steps = steps.wrapping_add(1);
                if (steps & 1023) == 0 {
                    check_interrupt(interrupt)?;
                }
                if y == EPS {
                    if seen[to as usize] != q as u32 {
                        seen[to as usize] = q as u32;
                        stack.push(to);
                    }
                } else {
                    r.push((y, to));
                    if r.len() >= next_dedup {
                        r.sort_unstable();
                        r.dedup();
                        next_dedup = r.len().saturating_mul(2).max(1024);
                        if arcs_over_cap(total_arcs, r.len(), max_arcs) {
                            return Ok(None);
                        }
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
    drop(rows);
    let mut map = vec![u32::MAX; n];
    let mut order = vec![start];
    map[start as usize] = 0;
    let mut ffin = Vec::new();
    let mut frows = Vec::new();
    let mut i = 0usize;
    while i < order.len() {
        if (i & 1023) == 0 {
            check_interrupt(interrupt)?;
        }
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
