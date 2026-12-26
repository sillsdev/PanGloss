//! Screen-backed `Single` pin readout over eager edit-0 layers (#1171, #1173).
//!
//! Computes backward reduced `TokenNfa` pre-images `U_k` via [`Screen::trace`], checks emptiness at
//! layer 0, then walks forward across `0..=last_tagged` with reduced `F_k = reduce(post_k(F_{k-1}) ∩ U_k)`.
//! On each active tagged layer `k`, intersects `(F_k, layer[k], U_{k+1})`, trims backward, and
//! collects every `Tag` on surviving arcs into one [`PinGroup`].

use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use pg_grammar::model::{LexEntryId, MRuleId};
use rustc_hash::{FxHashMap, FxHasher};

use super::ball_run::{determinise_nfa, Halt, DETERMINISE_MIN_STATES};
use super::trace::UTrace;
use super::{key, top_writes_into, Screen, ScreenCaps, ScreenReason, ScreenStats, MAX_UNIT};
use crate::layer::{
    BadTag, LabelTable, Layer, LayerScratch, SetArc, SetOut, Tag, TagKind, Token, TokenNfa,
    NO_INPUT,
};
use crate::readout::PinGroup;

/// Accounted bytes per state node in the single-layer `(layer, F_k, U_{k+1})` product.
const NODE_BYTES: u64 = 80;

/// Outcome of [`PinScreen::read_out`] / [`pin_readout`].
#[derive(Debug, PartialEq, Eq)]
pub enum PinReadout {
    Empty,
    Complete(PinGroup),
    BadTag(BadTag),
    Incomplete(ScreenReason),
}

enum StepOut {
    Empty,
    Done,
    Next(TokenNfa),
}

enum StepErr {
    Cap(ScreenReason),
    BadTag(BadTag),
}

#[derive(Default)]
struct PinScratch {
    lscr: LayerScratch,
    nodes: Vec<(u32, u32, u32)>,
    ids: FxHashMap<(u32, u32, u32), u32>,
    layer_arcs: Vec<(SetArc, u32, u32)>,
    layer_tags: Vec<Tag>,
    layer_states: FxHashMap<u32, (bool, u32, u32)>,
    tagged_edges: Vec<(u32, u32, u32, u32)>,
    live: Vec<bool>,
    rev_off: Vec<u32>,
    rev_fill: Vec<u32>,
    rev_adj: Vec<u32>,
    stack: Vec<u32>,
    sf_hits: Vec<u32>,
    su_hits: Vec<(u32, u32)>,
}

/// Reusable screen + tag metadata for [`PinScreen::read_out`].
pub struct PinScreen {
    screen: Screen,
    tagged_ids: Arc<Vec<usize>>,
    has_tags: Arc<Vec<bool>>,
    last_tagged: Option<usize>,
    pin_scratch: PinScratch,
}

impl PinScreen {
    /// Builds the screen tables and per-layer tag metadata once for an eager edit-0 layer stack.
    pub fn new(layers: &[&dyn Layer], caps: ScreenCaps) -> Self {
        let screen = Screen::new(layers, caps);
        if screen.refusal().is_some() {
            return PinScreen {
                screen,
                tagged_ids: Arc::new(Vec::new()),
                has_tags: Arc::new(Vec::new()),
                last_tagged: None,
                pin_scratch: PinScratch::default(),
            };
        }
        let mut by_ptr: FxHashMap<*const (), bool> = FxHashMap::default();
        let has_tags: Vec<bool> = layers
            .iter()
            .map(|&l| {
                let ptr = l as *const dyn Layer as *const ();
                *by_ptr.entry(ptr).or_insert_with(|| layer_has_tags(l))
            })
            .collect();
        let last_tagged = has_tags.iter().rposition(|&b| b);
        let tagged_ids = match last_tagged {
            Some(last) => assign_tagged_ids(layers, &screen.ids, &has_tags, last),
            None => Vec::new(),
        };
        PinScreen {
            screen,
            tagged_ids: Arc::new(tagged_ids),
            has_tags: Arc::new(has_tags),
            last_tagged,
            pin_scratch: PinScratch::default(),
        }
    }

    /// Forks this pin screen for concurrent or per-word use, sharing immutable tables.
    pub fn fork(&self) -> Self {
        PinScreen {
            screen: self.screen.fork(),
            tagged_ids: Arc::clone(&self.tagged_ids),
            has_tags: Arc::clone(&self.has_tags),
            last_tagged: self.last_tagged,
            pin_scratch: PinScratch::default(),
        }
    }

    pub fn refusal(&self) -> Option<ScreenReason> {
        self.screen.refusal()
    }

    pub fn stats(&self) -> ScreenStats {
        self.screen.stats()
    }

    /// Runs backward `Screen::trace` and forward trimmed pin collection for `word`.
    pub fn read_out(&mut self, layers: &[&dyn Layer], word: &[Token]) -> PinReadout {
        if let Some(r) = self.screen.refusal() {
            self.screen.stats.undecided += 1;
            return PinReadout::Incomplete(r);
        }
        assert_eq!(
            layers.len(),
            self.screen.ids.len(),
            "layer count mismatch in PinScreen::read_out"
        );
        if word.iter().any(|&t| t as usize >= self.screen.universe) {
            self.screen.stats.undecided += 1;
            return PinReadout::Incomplete(ScreenReason::TokenOutsideAlphabet);
        }
        let steps_before = self.screen.stats.steps;
        let tr = self.screen.trace(word, 0);
        let trace_steps = self.screen.stats.steps - steps_before;
        if let Some(r) = tr.stop_reason() {
            self.screen.stats.undecided += 1;
            return PinReadout::Incomplete(r);
        }
        let mut steps = trace_steps;
        let held_base = self.screen.stats.table_bytes + tr.kept_bytes();
        let u1 = match tr.fed_to(0) {
            Ok(u) => u,
            Err(r) => {
                self.screen.stats.undecided += 1;
                return PinReadout::Incomplete(r);
            }
        };
        if u1.is_empty() {
            self.screen.stats.no += 1;
            return PinReadout::Empty;
        }
        match top_writes_into(
            &self.screen.tables[self.screen.ids[0]],
            u1,
            &tr.labels,
            self.screen.caps,
            held_base,
            &mut steps,
            &mut self.screen.scratch.top,
        ) {
            Ok(true) => {}
            Ok(false) => {
                self.screen.scratch.trim_excess(self.screen.caps.max_bytes);
                self.screen.stats.steps += steps - trace_steps;
                self.screen.stats.no += 1;
                return PinReadout::Empty;
            }
            Err(r) => {
                self.screen.scratch.trim_excess(self.screen.caps.max_bytes);
                self.screen.stats.steps += steps - trace_steps;
                self.screen.stats.undecided += 1;
                return PinReadout::Incomplete(r);
            }
        }
        let Some(last) = self.last_tagged else {
            self.screen.scratch.trim_excess(self.screen.caps.max_bytes);
            self.screen.stats.steps += steps - trace_steps;
            self.screen.stats.yes += 1;
            return PinReadout::Complete(PinGroup::default());
        };
        // `Screen::trace` trims `scratch.labels` after copying into `tr.labels`; restore it for `forward_collect`.
        self.screen.scratch.labels.clone_from(&tr.labels);
        let out = self.forward_collect(layers, &tr, last, held_base, &mut steps);
        self.screen.scratch.trim_excess(self.screen.caps.max_bytes);
        self.screen.stats.steps += steps - trace_steps;
        match &out {
            PinReadout::Empty => self.screen.stats.no += 1,
            PinReadout::Complete(_) => self.screen.stats.yes += 1,
            PinReadout::BadTag(_) | PinReadout::Incomplete(_) => self.screen.stats.undecided += 1,
        }
        out
    }

    fn forward_collect(
        &mut self,
        layers: &[&dyn Layer],
        tr: &UTrace,
        last: usize,
        held_base: u64,
        steps: &mut u64,
    ) -> PinReadout {
        let mut f = universal(&mut self.screen.scratch.labels, self.screen.universe as u32);
        if held_base + f.bytes() + self.screen.scratch.labels.bytes() > self.screen.caps.max_bytes {
            return PinReadout::Incomplete(ScreenReason::ByteCap);
        }
        let mut u_det: FxHashMap<*const TokenNfa, Rc<TokenNfa>> = FxHashMap::default();
        let mut det_bytes = 0u64;
        let mut group = PinGroup::default();
        let mut k = 0usize;
        while k <= last {
            let (unit, reps) = self.fwd_repeat_at(k, last);
            if reps == 1 {
                let u_out = match tr.fed_to(k) {
                    Ok(u) => u,
                    Err(r) => return PinReadout::Incomplete(r),
                };
                let u_rc = match self.det_u(
                    u_out,
                    held_base + det_bytes,
                    &mut u_det,
                    &mut det_bytes,
                    steps,
                ) {
                    Ok(u) => u,
                    Err(r) => return PinReadout::Incomplete(r),
                };
                match self.step_layer(
                    k,
                    layers[k],
                    &f,
                    &u_rc,
                    k < last,
                    held_base + det_bytes,
                    steps,
                    &mut group,
                ) {
                    Ok(StepOut::Next(next)) => f = next,
                    Ok(StepOut::Done) => return PinReadout::Complete(group),
                    Ok(StepOut::Empty) => return PinReadout::Empty,
                    Err(StepErr::Cap(r)) => return PinReadout::Incomplete(r),
                    Err(StepErr::BadTag(b)) => return PinReadout::BadTag(b),
                }
                k += 1;
                continue;
            }
            let mut u_refs = Vec::with_capacity(unit * reps);
            for idx in k..k + unit * reps {
                match tr.fed_to(idx) {
                    Ok(u) => u_refs.push(u),
                    Err(r) => return PinReadout::Incomplete(r),
                }
            }
            let mut seen = vec![std::mem::replace(&mut f, TokenNfa::empty())];
            let mut seen_bytes = seen[0].bytes();
            let mut index: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
            index.entry(key(&seen[0])).or_default().push(0);
            for r in 0..reps {
                let mut cur = seen[r].clone();
                for j in 0..unit {
                    let layer_idx = k + r * unit + j;
                    let is_very_last = layer_idx == last && r + 1 == reps && j + 1 == unit;
                    let u_out = u_refs[r * unit + j];
                    let u_rc = match self.det_u(
                        u_out,
                        held_base + det_bytes + seen_bytes,
                        &mut u_det,
                        &mut det_bytes,
                        steps,
                    ) {
                        Ok(u) => u,
                        Err(r) => return PinReadout::Incomplete(r),
                    };
                    match self.step_layer(
                        layer_idx,
                        layers[layer_idx],
                        &cur,
                        &u_rc,
                        !is_very_last,
                        held_base + det_bytes + seen_bytes,
                        steps,
                        &mut group,
                    ) {
                        Ok(StepOut::Next(next)) => cur = next,
                        Ok(StepOut::Done) => return PinReadout::Complete(group),
                        Ok(StepOut::Empty) => return PinReadout::Empty,
                        Err(StepErr::Cap(reason)) => return PinReadout::Incomplete(reason),
                        Err(StepErr::BadTag(b)) => return PinReadout::BadTag(b),
                    }
                }
                let t = r + 1;
                if t == reps {
                    f = cur;
                    break;
                }
                let h = key(&cur);
                if let Some(i) = index.get(&h).and_then(|v| {
                    v.iter().copied().find(|&i| {
                        let p = t - i;
                        seen[i] == cur
                            && (t..reps).all(|m| {
                                let src = i + (m - i) % p;
                                (0..unit).all(|j| {
                                    let ua = u_refs[m * unit + j];
                                    let ub = u_refs[src * unit + j];
                                    std::ptr::eq(ua, ub) || ua == ub
                                })
                            })
                    })
                }) {
                    let p = t - i;
                    self.screen.stats.cycle_skips += 1;
                    let phase = (reps - i) % p;
                    f = seen.swap_remove(i + phase);
                    break;
                }
                seen_bytes += cur.bytes();
                if held_base + seen_bytes + self.screen.scratch.labels.bytes()
                    > self.screen.caps.max_bytes
                {
                    return PinReadout::Incomplete(ScreenReason::ByteCap);
                }
                index.entry(h).or_default().push(t);
                seen.push(cur);
            }
            k += unit * reps;
        }
        PinReadout::Complete(group)
    }

    fn fwd_repeat_at(&self, k: usize, last: usize) -> (usize, usize) {
        let rem = last + 1 - k;
        let mut best = (1, 1);
        for unit in 1..=MAX_UNIT.min(rem / 2) {
            let mut reps = 1;
            while (reps + 1) * unit <= rem
                && (0..unit).all(|j| self.tagged_ids[k + j] == self.tagged_ids[k + reps * unit + j])
            {
                reps += 1;
            }
            if reps > 1 && unit * reps > best.0 * best.1 {
                best = (unit, reps);
            }
        }
        best
    }

    #[allow(clippy::too_many_arguments)]
    fn step_layer(
        &mut self,
        layer_idx: usize,
        layer: &dyn Layer,
        f_in: &TokenNfa,
        u_out: &TokenNfa,
        need_next: bool,
        held: u64,
        steps: &mut u64,
        group: &mut PinGroup,
    ) -> Result<StepOut, StepErr> {
        if f_in.is_empty() || u_out.is_empty() {
            return Ok(StepOut::Empty);
        }
        let caps = self.screen.caps;
        let collect_tags = self.has_tags[layer_idx];
        let held = held + f_in.bytes();
        let reduce = &mut self.screen.scratch.reduce;
        let labels = &mut self.screen.scratch.labels;
        let parts = &mut self.screen.scratch.parts;
        let ps = &mut self.pin_scratch;
        ps.nodes.clear();
        ps.ids.clear();
        ps.layer_arcs.clear();
        ps.layer_tags.clear();
        ps.layer_states.clear();
        ps.tagged_edges.clear();
        let q0 = layer.start(&mut ps.lscr);
        ps.nodes.push((q0, 0, 0));
        ps.ids.insert((q0, 0, 0), 0);
        reduce.begin();
        let mut entry_bytes = 0u64;
        let mut i = 0usize;
        while i < ps.nodes.len() {
            if *steps > caps.max_steps {
                return Err(StepErr::Cap(ScreenReason::StepCap));
            }
            if ps.nodes.len() > caps.max_states {
                return Err(StepErr::Cap(ScreenReason::StateCap));
            }
            let cache_bytes = ps.layer_arcs.len() as u64 * 24 + ps.layer_tags.len() as u64 * 4;
            if held
                + labels.bytes()
                + ps.nodes.len() as u64 * NODE_BYTES
                + entry_bytes
                + ps.tagged_edges.len() as u64 * 16
                + cache_bytes
                > caps.max_bytes
            {
                return Err(StepErr::Cap(ScreenReason::ByteCap));
            }
            let src_id = i as u32;
            let (q, sf, su) = ps.nodes[i];
            i += 1;
            let (q_fin, arc_start, arc_end) = match ps.layer_states.get(&q).copied() {
                Some(entry) => entry,
                None => {
                    let start = ps.layer_arcs.len() as u32;
                    let la = &mut ps.layer_arcs;
                    let lt = &mut ps.layer_tags;
                    layer.each_tagged_set_arc(&mut ps.lscr, q, labels, &mut |arc, tags| {
                        let ts = lt.len() as u32;
                        if collect_tags && !tags.is_empty() {
                            lt.extend_from_slice(tags);
                        }
                        la.push((arc, ts, (lt.len() as u32) - ts));
                    });
                    let end = ps.layer_arcs.len() as u32;
                    *steps += (end - start) as u64 + 1;
                    let entry = (layer.is_final(&ps.lscr, q), start, end);
                    ps.layer_states.insert(q, entry);
                    entry
                }
            };
            let (eps_from, arcs_from) = (reduce.eps.len(), reduce.arcs.len());
            parts.clear();
            let nodes = &mut ps.nodes;
            let ids = &mut ps.ids;
            let tagged_edges = &mut ps.tagged_edges;
            let sf_hits = &mut ps.sf_hits;
            let su_hits = &mut ps.su_hits;
            let mut intern = |key: (u32, u32, u32)| -> u32 {
                let n = nodes.len() as u32;
                *ids.entry(key).or_insert_with(|| {
                    nodes.push(key);
                    n
                })
            };
            let frow = f_in.row(sf);
            let urow = u_out.row(su);
            for &(arc, ts, tl) in &ps.layer_arcs[arc_start as usize..arc_end as usize] {
                let mut emit = |to_q: u32, sf2: u32, su2: u32, out_lbl: u32| {
                    let dst = intern((to_q, sf2, su2));
                    if out_lbl == NO_INPUT {
                        reduce.eps.push(dst);
                    } else {
                        parts.push((dst, out_lbl));
                    }
                    if tl > 0 {
                        tagged_edges.push((src_id, dst, ts, tl));
                    }
                };
                if arc.input == NO_INPUT {
                    match arc.out {
                        SetOut::Eps => {
                            *steps += 1;
                            emit(arc.to, sf, su, NO_INPUT);
                        }
                        SetOut::Any(o) => {
                            for &(ul, su2) in urow {
                                if let Some(out_lbl) = meet_step(labels, o, ul, steps) {
                                    emit(arc.to, sf, su2, out_lbl);
                                }
                            }
                        }
                        SetOut::Same => {}
                    }
                    continue;
                }
                match arc.out {
                    SetOut::Eps => {
                        for &(fl, sf2) in frow {
                            if meet_step(labels, fl, arc.input, steps).is_some() {
                                *steps += 1;
                                emit(arc.to, sf2, su, NO_INPUT);
                            }
                        }
                    }
                    SetOut::Any(o) => {
                        sf_hits.clear();
                        for &(fl, sf2) in frow {
                            if meet_step(labels, fl, arc.input, steps).is_some() {
                                sf_hits.push(sf2);
                            }
                        }
                        if sf_hits.is_empty() {
                            continue;
                        }
                        su_hits.clear();
                        for &(ul, su2) in urow {
                            if let Some(out_lbl) = meet_step(labels, o, ul, steps) {
                                su_hits.push((su2, out_lbl));
                            }
                        }
                        for &sf2 in sf_hits.iter() {
                            for &(su2, out_lbl) in su_hits.iter() {
                                emit(arc.to, sf2, su2, out_lbl);
                            }
                        }
                    }
                    SetOut::Same => {
                        for &(fl, sf2) in frow {
                            let Some(matched_in) = meet_step(labels, fl, arc.input, steps) else {
                                continue;
                            };
                            for &(ul, su2) in urow {
                                if let Some(out_lbl) = meet_step(labels, matched_in, ul, steps) {
                                    emit(arc.to, sf2, su2, out_lbl);
                                }
                            }
                        }
                    }
                }
            }
            *steps += parts.len() as u64 + 1;
            merge_parts(parts, labels, &mut reduce.arcs, steps);
            let fin = q_fin && f_in.finals[sf as usize] && u_out.finals[su as usize];
            entry_bytes += reduce.close_node(fin, eps_from, arcs_from);
        }
        if !trim_collect(ps, reduce, collect_tags, steps, group)? {
            return Ok(StepOut::Empty);
        }
        if !need_next {
            return Ok(StepOut::Done);
        }
        #[cfg(test)]
        let fault = match self.screen.mutation {
            Some(super::Mutation::Reduce(m)) => Some(m),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        let mut next = reduce
            .reduce(
                steps,
                (caps.max_steps, caps.max_bytes.saturating_sub(held)),
                fault,
                labels,
            )
            .map_err(|stop| match stop {
                crate::layer::ReduceStop::Steps => StepErr::Cap(ScreenReason::StepCap),
                crate::layer::ReduceStop::Bytes => StepErr::Cap(ScreenReason::ByteCap),
                crate::layer::ReduceStop::Stopped => {
                    unreachable!("pin readout reduce passes no stop callback")
                }
            })?;
        if next.states() > DETERMINISE_MIN_STATES {
            let det = determinise_nfa(
                &mut self.screen.scratch,
                caps,
                held,
                Rc::new(next),
                false,
                steps,
                &mut |_| false,
            )
            .map_err(|halt| match halt {
                Halt::Reason(r) => StepErr::Cap(r),
                Halt::Stopped => unreachable!(),
            })?;
            next = Rc::try_unwrap(det).unwrap_or_else(|r| (*r).clone());
        }
        self.screen.stats.peak_states = self.screen.stats.peak_states.max(next.states());
        if next.is_empty() {
            Ok(StepOut::Empty)
        } else {
            Ok(StepOut::Next(next))
        }
    }

    fn det_u(
        &mut self,
        u: &TokenNfa,
        held: u64,
        cache: &mut FxHashMap<*const TokenNfa, Rc<TokenNfa>>,
        det_bytes: &mut u64,
        steps: &mut u64,
    ) -> Result<Rc<TokenNfa>, ScreenReason> {
        let ptr = u as *const TokenNfa;
        if let Some(hit) = cache.get(&ptr) {
            return Ok(Rc::clone(hit));
        }
        let rc = if u.states() > DETERMINISE_MIN_STATES {
            let det = determinise_nfa(
                &mut self.screen.scratch,
                self.screen.caps,
                held,
                Rc::new(u.clone()),
                false,
                steps,
                &mut |_| false,
            )
            .map_err(|halt| match halt {
                Halt::Reason(r) => r,
                Halt::Stopped => unreachable!(),
            })?;
            *det_bytes += det.bytes();
            det
        } else {
            Rc::new(u.clone())
        };
        cache.insert(ptr, Rc::clone(&rc));
        Ok(rc)
    }
}

/// Runs `pin_readout` once over `layers` for `word` within `caps`.
pub fn pin_readout(layers: &[&dyn Layer], word: &[Token], caps: ScreenCaps) -> PinReadout {
    PinScreen::new(layers, caps).read_out(layers, word)
}

#[inline]
fn meet_step(labels: &mut LabelTable, a: u32, b: u32, steps: &mut u64) -> Option<u32> {
    *steps += if labels.is_set(a) || labels.is_set(b) {
        labels.op_cost()
    } else {
        1
    };
    labels.meet_local(a, b)
}

fn merge_parts(
    parts: &mut Vec<(u32, u32)>,
    labels: &mut LabelTable,
    out: &mut Vec<(u32, u32)>,
    steps: &mut u64,
) {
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
        out.push((label, id));
        k = e;
    }
}

fn trim_collect(
    ps: &mut PinScratch,
    reduce: &crate::layer::ReduceScratch,
    collect_tags: bool,
    steps: &mut u64,
    group: &mut PinGroup,
) -> Result<bool, StepErr> {
    let n = reduce.finals.len();
    if n == 0 {
        return Ok(false);
    }
    ps.rev_off.clear();
    ps.rev_off.resize(n + 1, 0);
    for &dst in &reduce.eps {
        ps.rev_off[dst as usize + 1] += 1;
    }
    for &(_, dst) in &reduce.arcs {
        ps.rev_off[dst as usize + 1] += 1;
    }
    for i in 0..n {
        ps.rev_off[i + 1] += ps.rev_off[i];
    }
    ps.rev_fill.clear();
    ps.rev_fill.extend_from_slice(&ps.rev_off);
    ps.rev_adj.clear();
    ps.rev_adj.resize(ps.rev_off[n] as usize, 0);
    for s in 0..n {
        for &dst in &reduce.eps[reduce.eps_off[s] as usize..reduce.eps_off[s + 1] as usize] {
            ps.rev_adj[ps.rev_fill[dst as usize] as usize] = s as u32;
            ps.rev_fill[dst as usize] += 1;
        }
        for &(_, dst) in &reduce.arcs[reduce.arc_off[s] as usize..reduce.arc_off[s + 1] as usize] {
            ps.rev_adj[ps.rev_fill[dst as usize] as usize] = s as u32;
            ps.rev_fill[dst as usize] += 1;
        }
    }
    ps.live.clear();
    ps.live.extend_from_slice(&reduce.finals);
    ps.stack.clear();
    ps.stack
        .extend((0..n as u32).filter(|&s| ps.live[s as usize]));
    while let Some(t) = ps.stack.pop() {
        for &p in &ps.rev_adj[ps.rev_off[t as usize] as usize..ps.rev_off[t as usize + 1] as usize]
        {
            if !ps.live[p as usize] {
                ps.live[p as usize] = true;
                ps.stack.push(p);
            }
        }
    }
    *steps += ps.rev_adj.len() as u64 + 1;
    if !ps.live[0] {
        return Ok(false);
    }
    if collect_tags {
        for &(_, dst, ts, tl) in &ps.tagged_edges {
            if ps.live[dst as usize] {
                let slice = &ps.layer_tags[ts as usize..(ts + tl) as usize];
                for &tag in slice {
                    match tag.kind() {
                        Ok(TagKind::Root(id)) => {
                            group.roots.insert(LexEntryId(id));
                        }
                        Ok(TagKind::Rule(id)) => {
                            group.rules.insert(MRuleId(id));
                        }
                        Ok(TagKind::NonHead(_)) => {}
                        Err(bad) => return Err(StepErr::BadTag(bad)),
                    }
                }
            }
        }
    }
    Ok(true)
}

fn universal(labels: &mut LabelTable, universe: u32) -> TokenNfa {
    if universe == 0 {
        return TokenNfa {
            finals: vec![true],
            off: vec![0, 0],
            arcs: Vec::new(),
        };
    }
    labels.acc_clear();
    for t in 0..universe {
        labels.acc_add(t);
    }
    TokenNfa {
        finals: vec![true],
        off: vec![0, 1],
        arcs: vec![(labels.acc_finish(), 0)],
    }
}

fn layer_has_tags(layer: &dyn Layer) -> bool {
    let mut lscr = LayerScratch::default();
    let s0 = layer.start(&mut lscr);
    let mut seen: FxHashMap<u32, ()> = FxHashMap::default();
    let mut stack = vec![s0];
    seen.insert(s0, ());
    let mut found = false;
    while let Some(s) = stack.pop() {
        layer.arcs_free(&mut lscr, s, &mut |a| {
            if !a.tags.is_empty() {
                found = true;
            }
            if !found && seen.insert(a.to, ()).is_none() {
                stack.push(a.to);
            }
        });
        if found {
            return true;
        }
    }
    false
}

fn assign_tagged_ids(
    layers: &[&dyn Layer],
    ids: &[usize],
    has_tags: &[bool],
    last: usize,
) -> Vec<usize> {
    let mut counts: FxHashMap<usize, usize> = FxHashMap::default();
    for &id in &ids[..=last] {
        *counts.entry(id).or_default() += 1;
    }
    let mut out = Vec::with_capacity(last + 1);
    let mut untagged_rep: FxHashMap<usize, usize> = FxHashMap::default();
    let mut tagged_reps: FxHashMap<usize, Vec<(usize, usize, u64)>> = FxHashMap::default();
    let mut next_id = 0usize;
    for k in 0..=last {
        let base = ids[k];
        if counts[&base] == 1 {
            out.push(next_id);
            next_id += 1;
        } else if !has_tags[k] {
            let tid = *untagged_rep.entry(base).or_insert_with(|| {
                let id = next_id;
                next_id += 1;
                id
            });
            out.push(tid);
        } else {
            let h = tagged_layer_hash(layers[k]);
            let bucket = tagged_reps.entry(base).or_default();
            let hit = bucket.iter().find_map(|&(rep_k, tid, rep_h)| {
                (rep_h == h
                    && (std::ptr::eq(
                        layers[k] as *const dyn Layer as *const (),
                        layers[rep_k] as *const dyn Layer as *const (),
                    ) || tagged_layers_eq(layers[k], layers[rep_k])))
                .then_some(tid)
            });
            let tid = match hit {
                Some(tid) => tid,
                None => {
                    let tid = next_id;
                    next_id += 1;
                    bucket.push((k, tid, h));
                    tid
                }
            };
            out.push(tid);
        }
    }
    out
}

type TaggedArcSig = (u32, SetOut, u32, Vec<Tag>);
type TaggedLayerSig = Vec<(bool, Vec<TaggedArcSig>)>;

fn tagged_layer_sig(layer: &dyn Layer, labels: &mut LabelTable) -> TaggedLayerSig {
    let mut lscr = LayerScratch::default();
    let mut ids: FxHashMap<u32, u32> = FxHashMap::default();
    let mut order: Vec<u32> = Vec::new();
    let s0 = layer.start(&mut lscr);
    ids.insert(s0, 0);
    order.push(s0);
    let mut states = Vec::new();
    let mut i = 0;
    let mut raw = Vec::new();
    while i < order.len() {
        let s = order[i];
        i += 1;
        raw.clear();
        layer.each_tagged_set_arc(&mut lscr, s, labels, &mut |arc, tags| {
            let mut tv = tags.to_vec();
            tv.sort_unstable();
            tv.dedup();
            raw.push((arc.input, arc.out, arc.to, tv));
        });
        for a in &mut raw {
            let n = ids.len() as u32;
            a.2 = *ids.entry(a.2).or_insert_with(|| {
                order.push(a.2);
                n
            });
        }
        raw.sort_unstable();
        states.push((layer.is_final(&lscr, s), raw.clone()));
    }
    states
}

fn tagged_layer_hash(layer: &dyn Layer) -> u64 {
    let mut labels = LabelTable::default();
    labels.begin_word(layer.universe(), None);
    let sig = tagged_layer_sig(layer, &mut labels);
    let mut h = FxHasher::default();
    sig.len().hash(&mut h);
    for (fin, arcs) in &sig {
        fin.hash(&mut h);
        arcs.len().hash(&mut h);
        for (inp, out, to, tags) in arcs {
            (inp == &NO_INPUT).hash(&mut h);
            if *inp != NO_INPUT {
                labels.len_of(*inp).hash(&mut h);
            }
            std::mem::discriminant(out).hash(&mut h);
            to.hash(&mut h);
            tags.hash(&mut h);
        }
    }
    h.finish()
}

fn tagged_layers_eq(a: &dyn Layer, b: &dyn Layer) -> bool {
    if a.universe() != b.universe() {
        return false;
    }
    let mut labels = LabelTable::default();
    labels.begin_word(a.universe(), None);
    let sa = tagged_layer_sig(a, &mut labels);
    let sb = tagged_layer_sig(b, &mut labels);
    sa == sb
}
