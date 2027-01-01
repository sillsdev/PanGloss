//! Backward pre-image product for single and split `(copy0, copy1)` layer tables.

use super::dense::DenseIndex;
use super::table::{Table, EPS};
use super::{
    import, Halt, Scratch, ScreenCaps, ScreenReason, Stop, StopCb, NODE_BYTES, PAIR_BYTES,
};
use crate::layer::{ReduceMutation, ReduceStop, SetOut, TokenNfa};

/// `{ x : (x, y) in t, y in a }` as a trimmed NFA over `(layer state, a state)`.
pub(super) fn preimage(
    t: &Table,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    fault: Option<ReduceMutation>,
    scratch: &mut Scratch,
) -> Result<TokenNfa, Stop> {
    match preimage_with_stop(t, a, caps, held, steps, fault, scratch, None) {
        Ok(out) => Ok(out),
        Err(Halt::Reason(r)) => Err(r),
        Err(Halt::Stopped) => unreachable!("preimage passes no stop callback"),
    }
}

/// Like [`preimage`], over a split `(copy0, copy1)` table sharing its base `Table` as copy 1.
#[allow(clippy::too_many_arguments)]
pub(super) fn preimage_split(
    copy0: &Table,
    copy1: &Table,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    fault: Option<ReduceMutation>,
    scratch: &mut Scratch,
) -> Result<TokenNfa, Stop> {
    if a.is_empty() {
        return Ok(TokenNfa::empty());
    }
    let (nq, na) = (copy0.finals.len() + copy1.finals.len(), a.states());
    let dense_cells = scratch.dense.cells_for(nq, na);
    if dense_cells > 0 {
        scratch.dense.begin(dense_cells);
    }
    match product::<true>(
        copy0,
        Some(copy1),
        a,
        caps,
        held,
        steps,
        fault,
        scratch,
        dense_cells,
        None,
    ) {
        Ok(out) => Ok(out),
        Err(Halt::Reason(r)) => Err(r),
        Err(Halt::Stopped) => unreachable!("preimage_split passes no stop callback"),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn preimage_with_stop(
    t: &Table,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    fault: Option<ReduceMutation>,
    scratch: &mut Scratch,
    stop: StopCb<'_, '_>,
) -> Result<TokenNfa, Halt> {
    if a.is_empty() {
        return Ok(TokenNfa::empty());
    }
    let (nq, na) = (t.finals.len(), a.states());
    let dense_cells = scratch.dense.cells_for(nq, na);
    if dense_cells > 0 {
        scratch.dense.begin(dense_cells);
    }
    product::<false>(
        t,
        None,
        a,
        caps,
        held,
        steps,
        fault,
        scratch,
        dense_cells,
        stop,
    )
}

#[allow(clippy::too_many_arguments)]
fn product<const SPLIT: bool>(
    t: &Table,
    copy1: Option<&Table>,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    fault: Option<ReduceMutation>,
    scratch: &mut Scratch,
    dense_cells: usize,
    mut stop: StopCb<'_, '_>,
) -> Result<TokenNfa, Halt> {
    let n0 = t.finals.len() as u32;
    let na = a.states();
    let held = held + a.bytes();
    scratch.tcache.clear();
    scratch.tcache.resize(t.labels.set_count(), u32::MAX);
    if SPLIT {
        let t1 = copy1.expect("split product requires copy1");
        scratch.tcache1.clear();
        scratch.tcache1.resize(t1.labels.set_count(), u32::MAX);
    }
    let Scratch {
        reduce,
        labels,
        parts,
        members,
        tcache,
        tcache1,
        dense,
        nodes,
        ids,
        ..
    } = scratch;
    let use_dense = dense_cells > 0;
    let node_bytes = NODE_BYTES + if use_dense { 0 } else { PAIR_BYTES };
    let fixed = held + dense_cells as u64 * DenseIndex::CELL_BYTES;
    let mut entry_bytes = 0u64;
    ids.clear();
    nodes.clear();
    nodes.push((t.start, 0));
    if use_dense {
        let inserted = dense.get_or_insert(t.start as usize * na, || 0);
        debug_assert_eq!(inserted, 0);
    } else {
        ids.insert((t.start, 0), 0);
    }
    reduce.begin();
    let mut i = 0;
    while i < nodes.len() {
        if *steps > caps.max_steps {
            return Err(ScreenReason::StepCap.into());
        }
        if nodes.len() > caps.max_states {
            return Err(ScreenReason::StateCap.into());
        }
        if fixed + labels.bytes() + nodes.len() as u64 * node_bytes + entry_bytes > caps.max_bytes {
            return Err(ScreenReason::ByteCap.into());
        }
        if (i & 255) == 0 && stop.as_deref_mut().is_some_and(|f| f(*steps)) {
            return Err(Halt::Stopped);
        }
        let (q, s) = nodes[i];
        i += 1;
        let (cur_t, cur_q, cur_off, cur_tcache, cur_final) = if SPLIT && q >= n0 {
            let t1 = copy1.expect("split product requires copy1");
            let q1 = q - n0;
            (t1, q1, n0, &mut *tcache1, t1.finals[q1 as usize])
        } else if SPLIT {
            (t, q, 0u32, &mut *tcache, false)
        } else {
            (t, q, 0u32, &mut *tcache, t.finals[q as usize])
        };
        let tab = &cur_t.labels;
        let (eps_from, arcs_from) = (reduce.eps.len(), reduce.arcs.len());
        parts.clear();
        let mut node = |to: u32, s: u32, nodes: &mut Vec<(u32, u32)>| -> u32 {
            let n = nodes.len() as u32;
            let nn = (to, s);
            if use_dense {
                dense.get_or_insert(to as usize * na + s as usize, || {
                    nodes.push(nn);
                    n
                })
            } else {
                *ids.entry(nn).or_insert_with(|| {
                    nodes.push(nn);
                    n
                })
            }
        };
        // a move of the table: its input (a table label or EPS) goes to node `(to, s2)`
        macro_rules! emit {
            ($inp:expr, $to:expr, $s2:expr) => {{
                let id = node($to + cur_off, $s2, nodes);
                if $inp == EPS {
                    reduce.eps.push(id);
                } else {
                    let l = import(labels, cur_tcache, tab, steps, $inp);
                    parts.push((id, l));
                }
            }};
        }
        for &(inp, to) in &cur_t.quiet[cur_q as usize] {
            *steps += 1;
            emit!(inp, to, s);
        }
        let narrow = &cur_t.narrow[cur_q as usize];
        for &(label, s2) in a.row(s) {
            let one = !labels.is_set(label);
            let cost = if one { 1 } else { labels.op_cost() };
            *steps += cost;
            if one {
                let lo = narrow.partition_point(|&(k, _, _)| k < label);
                for &(k, inp, to) in &narrow[lo..] {
                    if k != label {
                        break;
                    }
                    *steps += 1;
                    emit!(inp, to, s2);
                }
            } else if narrow.len() as u32 <= labels.len_of(label) {
                for &(k, inp, to) in narrow {
                    *steps += 1;
                    if labels.contains(label, k) {
                        emit!(inp, to, s2);
                    }
                }
            } else {
                members.clear();
                members.extend(labels.members(label));
                for &o in members.iter() {
                    let lo = narrow.partition_point(|&(k, _, _)| k < o);
                    for &(k, inp, to) in &narrow[lo..] {
                        if k != o {
                            break;
                        }
                        *steps += 1;
                        emit!(inp, to, s2);
                    }
                }
            }
            for w in &cur_t.wide[cur_q as usize] {
                if labels.faulted(ReduceMutation::ProductSkipsSetInputArcs) && tab.is_set(w.input) {
                    continue;
                }
                *steps += cost;
                match w.out {
                    SetOut::Same => {
                        if let Some(x) = labels.meet(label, tab, w.input) {
                            let id = node(w.to + cur_off, s2, nodes);
                            parts.push((id, x));
                        }
                    }
                    SetOut::Any(r) => {
                        if labels.meets(label, tab, r) {
                            emit!(w.input, w.to, s2);
                        }
                    }
                    SetOut::Eps => {}
                }
            }
        }
        *steps += parts.len() as u64 + 1;
        // one arc per target node, labelled with the union of the labels that reach it
        parts.sort_unstable();
        parts.dedup();
        let mut k = 0;
        while k < parts.len() {
            let id = parts[k].0;
            let mut e = k + 1;
            while e < parts.len() && parts[e].0 == id {
                e += 1;
            }
            let label = if e == k + 1 {
                parts[k].1
            } else {
                labels.acc_clear();
                for &(_, l) in &parts[k..e] {
                    labels.acc_add(l);
                }
                *steps += (e - k) as u64 * labels.op_cost();
                labels.acc_finish()
            };
            reduce.arcs.push((label, id));
            k = e;
        }
        let fin = cur_final && a.finals[s as usize];
        entry_bytes += reduce.close_node(fin, eps_from, arcs_from);
    }
    if fixed + labels.bytes() + nodes.len() as u64 * node_bytes + entry_bytes > caps.max_bytes {
        return Err(ScreenReason::ByteCap.into());
    }
    let cur_steps = *steps;
    let out = if let Some(stop) = stop {
        let mut reduce_stop = || stop(cur_steps);
        reduce.reduce_with_stop(
            steps,
            (caps.max_steps, caps.max_bytes),
            fault,
            labels,
            Some(&mut reduce_stop),
        )
    } else {
        reduce.reduce_with_stop(steps, (caps.max_steps, caps.max_bytes), fault, labels, None)
    };
    out.map_err(|stop| match stop {
        ReduceStop::Steps => Halt::Reason(ScreenReason::StepCap),
        ReduceStop::Bytes => Halt::Reason(ScreenReason::ByteCap),
        ReduceStop::Stopped => Halt::Stopped,
    })
}
