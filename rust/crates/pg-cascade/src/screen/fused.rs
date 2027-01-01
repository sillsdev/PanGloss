//! The last pre-image and the top-layer test as one lazy search over `(top, last layer, word automaton)` states.

use rustc_hash::FxHashSet;

use super::table::{Table, EPS};
use super::{import, trim_vec, Halt, Scratch, ScreenCaps, ScreenReason, Stop, StopCb, PAIR_BYTES};
use crate::layer::{LabelTable, ReduceMutation, SetOut, TokenNfa};

/// Accounted bytes of one visited triple of the search.
const TRIPLE_BYTES: u64 = PAIR_BYTES + 16;

/// Buffers of top-layer emptiness checks, kept by the screen to avoid per-state allocations.
#[derive(Default)]
pub(crate) struct TopScratch {
    seen: FxHashSet<(u32, u32)>,
    stack: Vec<(u32, u32)>,
    next: Vec<(u32, u32)>,
}

impl TopScratch {
    pub(super) fn trim(&mut self, max_elems: usize) {
        self.seen.clear();
        if self.seen.capacity() > max_elems {
            self.seen.shrink_to(max_elems);
        }
        trim_vec(&mut self.stack, max_elems);
        trim_vec(&mut self.next, max_elems);
    }
}

/// Whether the top layer (a free input tape) can write some string of the epsilon-free `a`.
pub(super) fn top_writes_into(
    t: &Table,
    a: &TokenNfa,
    labels: &LabelTable,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    top: &mut TopScratch,
) -> Result<bool, Stop> {
    match top_writes_into_inner(t, None, a, labels, caps, held, steps, top, None) {
        Ok(found) => Ok(found),
        Err(Halt::Reason(r)) => Err(r),
        Err(Halt::Stopped) => unreachable!("top_writes_into passes no stop callback"),
    }
}

/// Like [`top_writes_into`], over a split `(copy0, copy1)` table (`to >= n0` enters `copy1` at `to - n0`).
#[allow(clippy::too_many_arguments)]
pub(super) fn top_writes_into_split(
    copy0: &Table,
    copy1: &Table,
    a: &TokenNfa,
    labels: &LabelTable,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    top: &mut TopScratch,
) -> Result<bool, Stop> {
    match top_writes_into_inner(copy0, Some(copy1), a, labels, caps, held, steps, top, None) {
        Ok(found) => Ok(found),
        Err(Halt::Reason(r)) => Err(r),
        Err(Halt::Stopped) => unreachable!("top_writes_into_split passes no stop callback"),
    }
}

/// Like `top_writes_into`, polling `stop(steps)` every 256 pops and returning `Err(Halt::Stopped)` when it fires.
#[allow(clippy::too_many_arguments)]
pub(super) fn top_writes_into_with_stop(
    t: &Table,
    a: &TokenNfa,
    labels: &LabelTable,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    top: &mut TopScratch,
    stop: StopCb<'_, '_>,
) -> Result<bool, Halt> {
    top_writes_into_inner(t, None, a, labels, caps, held, steps, top, stop)
}

#[allow(clippy::too_many_arguments)]
fn top_writes_into_inner(
    t: &Table,
    copy1: Option<&Table>,
    a: &TokenNfa,
    labels: &LabelTable,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    top: &mut TopScratch,
    mut stop: StopCb<'_, '_>,
) -> Result<bool, Halt> {
    if a.is_empty() {
        return Ok(false);
    }
    let n0 = t.finals.len() as u32;
    let held = held + a.bytes() + labels.bytes();
    let TopScratch { seen, stack, next } = top;
    seen.clear();
    stack.clear();
    stack.push((t.start, 0u32));
    seen.insert((t.start, 0));
    let mut iters = 0usize;
    while let Some((q, s)) = stack.pop() {
        if (iters & 255) == 0 && stop.as_deref_mut().is_some_and(|f| f(*steps)) {
            return Err(Halt::Stopped);
        }
        iters += 1;
        let (cur_t, cur_q, cur_off, cur_final) = match copy1 {
            Some(t1) if q >= n0 => {
                let q1 = q - n0;
                (t1, q1, n0, t1.finals[q1 as usize])
            }
            Some(_) => (t, q, 0u32, false),
            None => (t, q, 0u32, t.finals[q as usize]),
        };
        if cur_final && a.finals[s as usize] {
            return Ok(true);
        }
        if *steps > caps.max_steps {
            return Err(ScreenReason::StepCap.into());
        }
        if held + seen.len() as u64 * (PAIR_BYTES + 8) > caps.max_bytes {
            return Err(ScreenReason::ByteCap.into());
        }
        next.clear();
        cur_t.each_quiet_to(cur_q, |to| next.push((to + cur_off, s)));
        for &(label, s2) in a.row(s) {
            *steps += if labels.is_set(label) {
                labels.op_cost()
            } else {
                1
            };
            *steps += cur_t.each_target(cur_q, labels, label, |to| next.push((to + cur_off, s2)));
        }
        *steps += next.len() as u64 + 1;
        for &nn in next.iter() {
            if seen.insert(nn) {
                stack.push(nn);
            }
        }
    }
    Ok(false)
}

/// Buffers of one search, kept by the screen so a word allocates nothing once they are grown.
#[derive(Default)]
pub(super) struct FusedScratch {
    seen: FxHashSet<(u32, u32, u32)>,
    stack: Vec<(u32, u32, u32)>,
    next: Vec<(u32, u32, u32)>,
}

impl FusedScratch {
    pub(super) fn trim(&mut self, max_elems: usize) {
        self.seen.clear();
        if self.seen.capacity() > max_elems {
            self.seen.shrink_to(max_elems);
        }
        trim_vec(&mut self.stack, max_elems);
        trim_vec(&mut self.next, max_elems);
    }
}

/// A planted fault of the search; each must turn a comparison red.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FusedMutation {
    /// The top layer's moves that write nothing are not followed.
    DropsTopQuiet,
    /// The last layer's moves that write nothing are not followed.
    DropsLastQuiet,
    /// The last layer's moves that read nothing are not followed.
    DropsLastEpsilonInput,
    /// A triple is accepted whatever its top state.
    IgnoresTopFinal,
    /// A triple is accepted whatever its last-layer state.
    IgnoresLastFinal,
    /// A triple is accepted whatever its word state.
    IgnoresWordFinal,
    /// A set label of the word is looked up as if it were one token.
    SetLabelAsToken,
    /// A triple counts as seen when its last-layer and word states were, whatever the top state.
    SeenIgnoresTop,
}

pub(super) type Fault = Option<FusedMutation>;

fn planted(fault: Fault, m: FusedMutation) -> bool {
    cfg!(test) && fault == Some(m)
}

/// Whether `top` can write some string that `last` reads from a string of `a`, the word's automaton.
#[allow(clippy::too_many_arguments)]
pub(super) fn search<const PRUNE: bool>(
    top: &Table,
    last: &Table,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    fault: Fault,
    scratch: &mut Scratch,
    live: Option<&super::coreach::CoReach>,
) -> Result<bool, Stop> {
    match search_with_stop::<PRUNE>(top, last, a, caps, held, steps, fault, scratch, live, None) {
        Ok(found) => Ok(found),
        Err(Halt::Reason(r)) => Err(r),
        Err(Halt::Stopped) => unreachable!("search passes no stop callback"),
    }
}

/// Like [`search`], polling `stop(steps)` every 256 pops and returning `Err(Halt::Stopped)` when it fires.
#[allow(clippy::too_many_arguments)]
pub(super) fn search_with_stop<const PRUNE: bool>(
    top: &Table,
    last: &Table,
    a: &TokenNfa,
    caps: ScreenCaps,
    held: u64,
    steps: &mut u64,
    fault: Fault,
    scratch: &mut Scratch,
    live: Option<&super::coreach::CoReach>,
    mut stop: StopCb<'_, '_>,
) -> Result<bool, Halt> {
    if a.is_empty() {
        return Ok(false);
    }
    let Scratch {
        labels,
        members,
        tcache,
        fused,
        ..
    } = scratch;
    let FusedScratch { seen, stack, next } = fused;
    let tab = &last.labels;
    tcache.clear();
    tcache.resize(tab.set_count(), u32::MAX);
    let held = held + a.bytes();
    seen.clear();
    stack.clear();
    if PRUNE && live.is_some_and(|c| !c.is_live(top.start, last.start)) {
        return Ok(false);
    }
    let start = (top.start, last.start, 0);
    seen.insert(start);
    stack.push(start);
    let mut iters = 0usize;
    while let Some((q0, q1, s)) = stack.pop() {
        if (iters & 255) == 0 && stop.as_deref_mut().is_some_and(|f| f(*steps)) {
            return Err(Halt::Stopped);
        }
        iters += 1;
        if (planted(fault, FusedMutation::IgnoresTopFinal) || top.finals[q0 as usize])
            && (planted(fault, FusedMutation::IgnoresLastFinal) || last.finals[q1 as usize])
            && (planted(fault, FusedMutation::IgnoresWordFinal) || a.finals[s as usize])
        {
            return Ok(true);
        }
        if *steps > caps.max_steps {
            return Err(ScreenReason::StepCap.into());
        }
        if held + labels.bytes() + seen.len() as u64 * TRIPLE_BYTES > caps.max_bytes {
            return Err(ScreenReason::ByteCap.into());
        }
        next.clear();
        if !planted(fault, FusedMutation::DropsTopQuiet) {
            top.each_quiet_to(q0, |to| next.push((to, q1, s)));
        }
        // a move of the last layer reading `inp` (a label of its own table, or EPS) and arriving at `(to, s2)`: the top layer must write what it read
        macro_rules! emit {
            ($inp:expr, $to:expr, $s2:expr) => {{
                let (inp, to1, s2) = ($inp, $to, $s2);
                if inp == EPS {
                    if !planted(fault, FusedMutation::DropsLastEpsilonInput) {
                        next.push((q0, to1, s2));
                    }
                } else {
                    let l = import(labels, tcache, tab, steps, inp);
                    *steps += top.each_target(q0, labels, l, |to0| next.push((to0, to1, s2)));
                }
            }};
        }
        if !planted(fault, FusedMutation::DropsLastQuiet) {
            for &(inp, to) in &last.quiet[q1 as usize] {
                *steps += 1;
                emit!(inp, to, s);
            }
        }
        let narrow = &last.narrow[q1 as usize];
        for &(label, s2) in a.row(s) {
            let one = !labels.is_set(label) || planted(fault, FusedMutation::SetLabelAsToken);
            let cost = if labels.is_set(label) {
                labels.op_cost()
            } else {
                1
            };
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
            for w in &last.wide[q1 as usize] {
                if labels.faulted(ReduceMutation::ProductSkipsSetInputArcs) && tab.is_set(w.input) {
                    continue;
                }
                *steps += cost;
                match w.out {
                    SetOut::Same => {
                        if let Some(x) = labels.meet(label, tab, w.input) {
                            *steps +=
                                top.each_target(q0, labels, x, |to0| next.push((to0, w.to, s2)));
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
        *steps += next.len() as u64 + 1;
        if PRUNE {
            if let Some(c) = live {
                next.retain(|n| c.is_live(n.0, n.1));
            }
        }
        for &n in next.iter() {
            let key = if planted(fault, FusedMutation::SeenIgnoresTop) {
                (0, n.1, n.2)
            } else {
                n
            };
            if seen.insert(key) {
                stack.push(n);
            }
        }
    }
    Ok(false)
}
