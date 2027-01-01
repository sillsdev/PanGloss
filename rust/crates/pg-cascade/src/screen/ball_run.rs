//! The ball screen: a backward pre-image pass then a forward image pass, giving exactly `ball ∩ Range(L0 .. Ln)`.

use std::rc::Rc;
use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::ball::Ball;
#[cfg(test)]
use super::Mutation;
use super::{ReduceStop, Scratch, Screen, ScreenCaps, ScreenReason, Table, TopMode, EPS};
use crate::layer::{LabelTable, SetOut, TokenNfa};

/// Smallest automaton worth determinising; tests determinise every one.
pub(super) const DETERMINISE_MIN_STATES: usize = if cfg!(test) { 0 } else { 24 };

/// A determinised automaton may have this many subset states per state of the original, plus a fixed allowance.
const DETERMINISE_GROWTH: usize = 2;
const DETERMINISE_ALLOWANCE: usize = 64;

/// A ball spends this many times the per-word step cap: it stands for thousands of words.
const BALL_STEP_FACTOR: u64 = 8;

/// Nodes the forward product visits between two polls of the stop test.
const POLL_NODES: usize = 256;

/// Phase of a ball screen run where a cap or stop occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BallPhase {
    Load,
    Backward,
    BackwardDet,
    Forward,
    ForwardDet,
}

/// What a ball screen found.
pub enum BallOutcome {
    /// `ball ∩ range`, possibly empty; empty is a proven `no` for every candidate.
    Survivors(Ball),
    /// A cap or a refusal stopped the screen before it proved anything; no candidate is excluded.
    Undecided(ScreenReason),
    /// The caller's stop test ended the run.
    Stopped,
}

/// Why a ball run ended early.
pub(super) enum Halt {
    Reason(ScreenReason),
    Stopped,
}

impl From<ScreenReason> for Halt {
    fn from(r: ScreenReason) -> Self {
        Halt::Reason(r)
    }
}

impl Screen {
    /// The candidates of `ball` the layers write; a cap gives `Undecided` for the whole ball, `stop(steps)` ends it, nothing is kept.
    pub fn screen_ball(&mut self, ball: &Ball, stop: &mut dyn FnMut(u64) -> bool) -> BallOutcome {
        self.screen_ball_with_phase(ball, stop).0
    }

    /// Runs `screen_ball` and also returns the active phase when a cap or stop ends the run early.
    pub fn screen_ball_with_phase(
        &mut self,
        ball: &Ball,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> (BallOutcome, Option<BallPhase>) {
        if let Some(r) = self.refusal {
            self.stats.undecided += 1;
            return (BallOutcome::Undecided(r), None);
        }
        if ball
            .max_token()
            .is_some_and(|t| t as usize >= self.universe)
        {
            self.stats.undecided += 1;
            return (
                BallOutcome::Undecided(ScreenReason::TokenOutsideAlphabet),
                None,
            );
        }
        let mut steps = 0u64;
        let mut phase = None;
        let word_steps = self.caps.max_steps;
        self.caps.max_steps = word_steps.saturating_mul(BALL_STEP_FACTOR);
        let out = self.ball_run(ball, &mut steps, &mut phase, stop);
        self.scratch.trim_excess(self.caps.max_bytes);
        self.caps.max_steps = word_steps;
        self.stats.steps += steps;
        match out {
            Ok(survivors) => (BallOutcome::Survivors(survivors), None),
            Err(Halt::Reason(r)) => {
                self.stats.undecided += 1;
                (BallOutcome::Undecided(r), phase)
            }
            Err(Halt::Stopped) => (BallOutcome::Stopped, phase),
        }
    }

    fn ball_run(
        &mut self,
        ball: &Ball,
        steps: &mut u64,
        phase: &mut Option<BallPhase>,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> Result<Ball, Halt> {
        let empty = || Ball {
            finals: Vec::new(),
            arcs: Vec::new(),
        };
        if ball.finals.is_empty() {
            return Ok(empty());
        }
        self.scratch.labels.begin_word(self.universe as u32, None);
        *phase = Some(BallPhase::Load);
        let ball = self.load_ball(ball, steps, stop)?;
        if ball.is_empty() {
            return Ok(empty());
        }
        let layers = self.ids.len();
        // `kept[j]` is the language the layers below tape `j` may write and the ball still reaches.
        let mut kept: Vec<Option<Rc<TokenNfa>>> = vec![None; layers + 1];
        let top = Rc::new(ball);
        let mut kept_bytes = top.bytes() + self.top_mode.extra_bytes();
        kept[layers] = Some(Rc::clone(&top));
        let mut a = top;
        let mut k = layers - 1;
        let plan = Arc::clone(&self.plan);
        for b in plan.iter() {
            a = self.ball_block(
                &b.unit,
                a,
                b.reps,
                k,
                &mut kept,
                &mut kept_bytes,
                steps,
                phase,
                stop,
            )?;
            k -= b.unit.len() * b.reps;
            if a.is_empty() {
                return Ok(empty());
            }
        }
        #[cfg(test)]
        if self.mutation == Some(Mutation::BallSkipsForward) {
            let top = kept[layers].as_ref().expect("the ball is the top language");
            return Ok(self.dump(top));
        }
        let mut f = universal(&mut self.scratch.labels, self.universe as u32);
        for j in 0..layers {
            *phase = Some(BallPhase::Forward);
            if stop(*steps) {
                return Err(Halt::Stopped);
            }
            let above = kept[j + 1]
                .as_ref()
                .expect("every tape above layer 0 has a backward language");
            let tables = Arc::clone(&self.tables);
            let top_mode = self.top_mode.clone();
            let base = tables[self.ids[j]].as_ref();
            // Only the top layer `Lex` has an overlay: the backward pass never reads it.
            let writers: Vec<&Table> = match &top_mode {
                TopMode::Union(extra) if j == 0 => {
                    #[cfg(test)]
                    if self.mutation == Some(Mutation::SkipExtraTop) {
                        vec![base]
                    } else {
                        vec![base, extra.table.as_ref()]
                    }
                    #[cfg(not(test))]
                    vec![base, extra.table.as_ref()]
                }
                TopMode::Replace(extra) if j == 0 => vec![extra.table.as_ref()],
                _ => vec![base],
            };
            f = self.image(&writers, &f, above, kept_bytes, steps, stop)?;
            if f.states() > DETERMINISE_MIN_STATES {
                *phase = Some(BallPhase::ForwardDet);
                f = self
                    .determinise(Rc::new(f), kept_bytes, steps, stop)?
                    .as_ref()
                    .clone();
            }
            if f.is_empty() {
                return Ok(empty());
            }
        }
        Ok(self.dump(&f))
    }

    /// The ball as a reduced automaton over this word's labels: one arc per target, labelled with the union of its tokens.
    fn load_ball(
        &mut self,
        ball: &Ball,
        steps: &mut u64,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> Result<TokenNfa, Halt> {
        let caps = self.caps;
        let Scratch { reduce, labels, .. } = &mut self.scratch;
        reduce.begin();
        for (s, row) in ball.arcs.iter().enumerate() {
            if s.is_multiple_of(POLL_NODES) && stop(*steps) {
                return Err(Halt::Stopped);
            }
            let (eps_from, arcs_from) = (reduce.eps.len(), reduce.arcs.len());
            let mut row = row.clone();
            row.sort_unstable_by_key(|&(tok, to)| (to, tok));
            let mut k = 0;
            while k < row.len() {
                let to = row[k].1;
                let mut e = k + 1;
                while e < row.len() && row[e].1 == to {
                    e += 1;
                }
                labels.acc_clear();
                for &(tok, _) in &row[k..e] {
                    labels.acc_add(tok);
                }
                reduce.arcs.push((labels.acc_finish(), to));
                k = e;
            }
            reduce.close_node(ball.finals[s], eps_from, arcs_from);
        }
        let cur_steps = *steps;
        let mut stop_now = || stop(cur_steps);
        reduce
            .reduce_with_stop(
                steps,
                (caps.max_steps, caps.max_bytes),
                None,
                labels,
                Some(&mut stop_now),
            )
            .map_err(halt_of)
    }

    /// `f` as plain token arcs, so it outlives this word's labels.
    fn dump(&self, f: &TokenNfa) -> Ball {
        let labels = &self.scratch.labels;
        let arcs = (0..f.states() as u32)
            .map(|s| {
                f.row(s)
                    .iter()
                    .flat_map(|&(label, to)| labels.members(label).map(move |tok| (tok, to)))
                    .collect()
            })
            .collect();
        Ball {
            finals: f.finals.clone(),
            arcs,
        }
    }

    /// One block of the backward pass; the language after each layer goes to `kept`. `k` is the top layer index.
    #[allow(clippy::too_many_arguments)]
    fn ball_block(
        &mut self,
        unit: &[usize],
        a: Rc<TokenNfa>,
        reps: usize,
        k: usize,
        kept: &mut [Option<Rc<TokenNfa>>],
        kept_bytes: &mut u64,
        steps: &mut u64,
        phase: &mut Option<BallPhase>,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> Result<Rc<TokenNfa>, Halt> {
        let u = unit.len();
        let layer_at = |rep: usize, m: usize| k - rep * u - m;
        let mut seen: Vec<Rc<TokenNfa>> = vec![Rc::clone(&a)];
        let mut recs: Vec<Vec<Rc<TokenNfa>>> = Vec::new();
        let mut index: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        index.entry(super::key(&a)).or_default().push(0);
        let mut bytes = self.stats.table_bytes + *kept_bytes;
        loop {
            let t = seen.len();
            let mut cur = Rc::clone(&seen[t - 1]);
            let mut inter = Vec::with_capacity(u);
            for (m, &id) in unit.iter().enumerate() {
                *phase = Some(BallPhase::Backward);
                if stop(*steps) {
                    return Err(Halt::Stopped);
                }
                let mut next = Rc::new(self.step_stoppable(id, &cur, steps, Some(stop))?);
                if next.states() > DETERMINISE_MIN_STATES {
                    *phase = Some(BallPhase::BackwardDet);
                    next = self.determinise(next, *kept_bytes, steps, stop)?;
                }
                *phase = Some(BallPhase::Backward);
                kept[layer_at(t - 1, m)] = Some(Rc::clone(&next));
                *kept_bytes += next.bytes();
                if self.stats.table_bytes + *kept_bytes > self.caps.max_bytes {
                    return Err(ScreenReason::ByteCap.into());
                }
                inter.push(Rc::clone(&next));
                cur = next;
                if cur.is_empty() {
                    return Ok(cur);
                }
            }
            recs.push(inter);
            if t == reps {
                return Ok(cur);
            }
            let h = super::key(&cur);
            if let Some(i) = index
                .get(&h)
                .and_then(|v| v.iter().copied().find(|&i| *seen[i] == *cur))
            {
                // the block repeats with period `p` from copy `i`: later copies reuse the recorded languages
                let p = t - i;
                self.stats.cycle_skips += 1;
                #[cfg(test)]
                let lag = usize::from(self.mutation == Some(Mutation::BallWrongPhase));
                #[cfg(not(test))]
                let lag = 0;
                let phase = |rep: usize| (rep - 1 - i + p - lag) % p;
                for rep in t + 1..=reps {
                    let src = i + 1 + phase(rep);
                    for m in 0..u {
                        kept[layer_at(rep - 1, m)] = Some(Rc::clone(&recs[src - 1][m]));
                    }
                }
                return Ok(recs[i + phase(reps)][u - 1].clone());
            }
            bytes += cur.bytes();
            if bytes > self.caps.max_bytes {
                return Err(ScreenReason::ByteCap.into());
            }
            index.entry(h).or_default().push(t);
            seen.push(cur);
        }
    }

    /// The minimal deterministic automaton of `a`; `a` itself once its subsets pass a small multiple of its states, so it never grows without bound.
    fn determinise(
        &mut self,
        a: Rc<TokenNfa>,
        kept_bytes: u64,
        steps: &mut u64,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> Result<Rc<TokenNfa>, Halt> {
        #[cfg(test)]
        let lose_final = self.mutation == Some(Mutation::BallDeterminiseLosesFinal);
        #[cfg(not(test))]
        let lose_final = false;
        determinise_nfa(
            &mut self.scratch,
            self.caps,
            self.stats.table_bytes + kept_bytes,
            a,
            lose_final,
            steps,
            stop,
        )
    }

    /// `image_t(f) ∩ b`, unioned over `tables`: the strings of `b` that any of them writes from some string of `f`.
    pub(super) fn image(
        &mut self,
        tables: &[&Table],
        f: &TokenNfa,
        b: &TokenNfa,
        kept_bytes: u64,
        steps: &mut u64,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> Result<TokenNfa, Halt> {
        if f.is_empty() || b.is_empty() {
            return Ok(TokenNfa::empty());
        }
        let caps = self.caps;
        let universe = self.universe;
        let Scratch { reduce, labels, .. } = &mut self.scratch;
        let held = self.stats.table_bytes + kept_bytes + f.bytes();
        #[cfg(test)]
        let forward_cap_is_no = self.mutation == Some(Mutation::BallForwardCapIsNo);
        #[cfg(not(test))]
        let forward_cap_is_no = false;
        let cap = |r: ScreenReason| -> Result<TokenNfa, Halt> {
            if forward_cap_is_no {
                Ok(TokenNfa::empty())
            } else {
                Err(r.into())
            }
        };
        // A node is `(table, state, f state, b state)`; with two tables node 0 is a start that moves to each one's.
        type Node = (u32, u32, u32, u32);
        const FORK: u32 = u32::MAX;
        let mut ids: FxHashMap<Node, u32> = FxHashMap::default();
        let start = |i: usize| (i as u32, tables[i].start, 0, 0);
        let first = if tables.len() == 1 {
            start(0)
        } else {
            (FORK, 0, 0, 0)
        };
        let mut nodes: Vec<Node> = vec![first];
        ids.insert(first, 0);
        reduce.begin();
        let mut entry_bytes = 0u64;
        let mut i = 0;
        let mut ev: Vec<u32> = Vec::new();
        let mut av: Vec<(u32, u32)> = Vec::new();
        let mut fidx = FIndex::new(universe);
        let mut f_hits: Vec<u32> = Vec::new();
        while i < nodes.len() {
            if *steps > caps.max_steps {
                return cap(ScreenReason::StepCap);
            }
            if nodes.len() > caps.max_states {
                return cap(ScreenReason::StateCap);
            }
            if held + labels.bytes() + nodes.len() as u64 * 80 + entry_bytes > caps.max_bytes {
                return cap(ScreenReason::ByteCap);
            }
            if i.is_multiple_of(POLL_NODES) && stop(*steps) {
                return Err(Halt::Stopped);
            }
            let (ti, q, fs, bq) = nodes[i];
            i += 1;
            ev.clear();
            av.clear();
            let mut intern = |n: Node, nodes: &mut Vec<Node>| -> u32 {
                let len = nodes.len() as u32;
                *ids.entry(n).or_insert_with(|| {
                    nodes.push(n);
                    len
                })
            };
            if ti == FORK {
                for at in 0..tables.len() {
                    ev.push(intern(start(at), &mut nodes));
                }
                *steps += ev.len() as u64 + 1;
                let (eps_from, arcs_from) = (reduce.eps.len(), reduce.arcs.len());
                reduce.eps.extend(ev.iter().copied());
                entry_bytes += reduce.close_node(false, eps_from, arcs_from);
                continue;
            }
            let t = tables[ti as usize];
            let tab = &t.labels;
            let frow = f.row(fs);
            for &(inp, to) in &t.quiet[q as usize] {
                *steps += 1;
                if inp == EPS {
                    ev.push(intern((ti, to, fs, bq), &mut nodes));
                } else {
                    fidx.ensure_loaded(fs, frow, labels);
                    fidx.each_matching(frow, labels, tab, inp, |f2| {
                        ev.push(intern((ti, to, f2, bq), &mut nodes));
                    });
                }
            }
            for &(blabel, b2) in b.row(bq) {
                let b_cost = if labels.is_set(blabel) {
                    labels.op_cost()
                } else {
                    1
                };
                *steps += b_cost;
                *steps += t.each_narrow_matching(q, labels, blabel, |o, inp, to| {
                    if inp == EPS {
                        av.push((o, intern((ti, to, fs, b2), &mut nodes)));
                    } else {
                        fidx.ensure_loaded(fs, frow, labels);
                        fidx.each_matching(frow, labels, tab, inp, |f2| {
                            av.push((o, intern((ti, to, f2, b2), &mut nodes)));
                        });
                    }
                });
                for w in &t.wide[q as usize] {
                    *steps += b_cost;
                    match w.out {
                        SetOut::Same => {
                            if w.input == EPS || !labels.meets(blabel, tab, w.input) {
                                continue;
                            }
                            fidx.ensure_loaded(fs, frow, labels);
                            if !fidx.may_overlap_two(labels, blabel, tab, w.input) {
                                continue;
                            }
                            if let Some(bw) = meet_fast(labels, blabel, tab, w.input) {
                                fidx.each_same_meet(frow, labels, bw, |out, f2| {
                                    av.push((out, intern((ti, w.to, f2, b2), &mut nodes)));
                                });
                            }
                        }
                        SetOut::Any(r) => {
                            if !labels.meets(blabel, tab, r) {
                                continue;
                            }
                            if w.input == EPS {
                                if let Some(out) = meet_fast(labels, blabel, tab, r) {
                                    av.push((out, intern((ti, w.to, fs, b2), &mut nodes)));
                                }
                            } else {
                                fidx.ensure_loaded(fs, frow, labels);
                                f_hits.clear();
                                fidx.each_matching(frow, labels, tab, w.input, |f2| {
                                    f_hits.push(f2);
                                });
                                if f_hits.is_empty() {
                                    continue;
                                }
                                if let Some(out) = meet_fast(labels, blabel, tab, r) {
                                    for &f2 in &f_hits {
                                        av.push((out, intern((ti, w.to, f2, b2), &mut nodes)));
                                    }
                                }
                            }
                        }
                        SetOut::Eps => {}
                    }
                }
            }
            *steps += (ev.len() + av.len() + frow.len()) as u64 + 1;
            let (eps_from, arcs_from) = (reduce.eps.len(), reduce.arcs.len());
            reduce.eps.extend(ev.iter().copied());
            av.sort_unstable_by_key(|&(o, id)| (id, o));
            av.dedup();
            let mut k = 0;
            while k < av.len() {
                let id = av[k].1;
                let mut e = k + 1;
                while e < av.len() && av[e].1 == id {
                    e += 1;
                }
                let label = if e == k + 1 {
                    av[k].0
                } else {
                    labels.acc_clear();
                    for &(o, _) in &av[k..e] {
                        labels.acc_add(o);
                    }
                    *steps += (e - k) as u64 * labels.op_cost();
                    labels.acc_finish()
                };
                reduce.arcs.push((label, id));
                k = e;
            }
            let fin = t.finals[q as usize] && f.finals[fs as usize] && b.finals[bq as usize];
            entry_bytes += reduce.close_node(fin, eps_from, arcs_from);
        }
        let cur_steps = *steps;
        let mut stop_now = || stop(cur_steps);
        reduce
            .reduce_with_stop(
                steps,
                (caps.max_steps, caps.max_bytes),
                None,
                labels,
                Some(&mut stop_now),
            )
            .map_err(halt_of)
    }
}

/// Cross-table set intersection avoiding heap allocation for alphabets up to 256 tokens.
fn meet_fast(labels: &mut LabelTable, a: u32, tab: &LabelTable, b: u32) -> Option<u32> {
    match (labels.is_set(a), tab.is_set(b)) {
        (false, false) => (a == b).then_some(a),
        (false, true) => tab.contains(b, a).then_some(a),
        (true, false) => labels.contains(a, b).then_some(b),
        (true, true) => {
            let aw = labels.set_words(a);
            let bw = tab.set_words(b);
            let stride = aw.len();
            if stride > 4 {
                return labels.meet(a, tab, b);
            }
            let mut tmp = [0u64; 4];
            let mut ones = 0u32;
            let mut sub_a = true;
            for i in 0..stride {
                let x = aw[i];
                let y = bw[i];
                let m = x & y;
                tmp[i] = m;
                ones += m.count_ones();
                sub_a &= x & !y == 0;
            }
            if ones == 0 {
                return None;
            }
            if sub_a {
                return Some(a);
            }
            if ones == 1 {
                for (i, &w) in tmp[..stride].iter().enumerate() {
                    if w != 0 {
                        return Some(i as u32 * 64 + w.trailing_zeros());
                    }
                }
            }
            labels.acc_clear();
            labels.acc_add_words(&tmp[..stride]);
            Some(labels.acc_finish())
        }
    }
}

#[cfg(test)]
pub(super) const F_INDEX_MIN_ROW: usize = FIndex::MIN_ROW;

/// Reusable per-state index over one row of `f` inside `image()`.
struct FIndex {
    universe: usize,
    can_index: bool,
    empty: bool,
    indexed: bool,
    loaded_fs: u32,
    union: Vec<u64>,
    singles: Vec<(u32, u32)>,
    sets: Vec<(u32, u32)>,
    gen: u32,
    stamp: Vec<u32>,
    head: Vec<u32>,
    chain: Vec<(u32, u32)>,
}

impl FIndex {
    /// Alphabets above this size skip the per-token array and scan `frow` directly.
    const MAX_UNIVERSE: usize = 4096;
    /// Rows shorter than this are faster to scan directly than to index.
    const MIN_ROW: usize = 5;

    fn new(universe: usize) -> Self {
        Self {
            universe,
            can_index: universe <= Self::MAX_UNIVERSE,
            empty: false,
            indexed: false,
            loaded_fs: u32::MAX,
            union: Vec::new(),
            singles: Vec::new(),
            sets: Vec::new(),
            gen: 0,
            stamp: Vec::new(),
            head: Vec::new(),
            chain: Vec::new(),
        }
    }

    fn ensure_loaded(&mut self, fs: u32, frow: &[(u32, u32)], labels: &LabelTable) {
        if self.loaded_fs == fs {
            return;
        }
        self.loaded_fs = fs;
        if frow.is_empty() {
            self.empty = true;
            self.indexed = false;
            return;
        }
        self.empty = false;
        if !self.can_index || frow.len() < Self::MIN_ROW {
            self.indexed = false;
            return;
        }
        self.indexed = true;
        if self.union.is_empty() {
            let stride = self.universe.div_ceil(64);
            self.union.resize(stride, 0);
            self.stamp.resize(self.universe, 0);
            self.head.resize(self.universe, 0);
        } else {
            self.union.fill(0);
        }
        self.singles.clear();
        self.sets.clear();
        self.chain.clear();
        self.gen = self.gen.wrapping_add(1);
        if self.gen == 0 {
            self.stamp.fill(0);
            self.gen = 1;
        }
        for &(flabel, f2) in frow {
            if labels.is_set(flabel) {
                for (u, &w) in self.union.iter_mut().zip(labels.set_words(flabel)) {
                    *u |= w;
                }
                self.sets.push((flabel, f2));
            } else {
                let idx = flabel as usize;
                self.union[idx / 64] |= 1u64 << (idx % 64);
                self.singles.push((flabel, f2));
                let prev = if self.stamp[idx] == self.gen {
                    self.head[idx]
                } else {
                    self.stamp[idx] = self.gen;
                    u32::MAX
                };
                self.head[idx] = self.chain.len() as u32;
                self.chain.push((f2, prev));
            }
        }
    }

    fn each_tok(&self, tok: u32, mut emit: impl FnMut(u32)) {
        let idx = tok as usize;
        if idx >= self.stamp.len() || self.stamp[idx] != self.gen {
            return;
        }
        let mut at = self.head[idx];
        while at != u32::MAX {
            let (f2, next) = self.chain[at as usize];
            emit(f2);
            at = next;
        }
    }

    fn has_tok(&self, tok: u32) -> bool {
        let idx = tok as usize;
        (idx / 64) < self.union.len() && (self.union[idx / 64] >> (idx % 64)) & 1 != 0
    }

    /// Cheap necessary check that the row union intersects `a ∩ b`.
    fn may_overlap_two(&self, labels: &LabelTable, a: u32, tab: &LabelTable, b: u32) -> bool {
        if self.empty {
            return false;
        }
        if !self.indexed {
            return true;
        }
        match (labels.is_set(a), tab.is_set(b)) {
            (false, _) => self.has_tok(a),
            (true, false) => self.has_tok(b),
            (true, true) => self
                .union
                .iter()
                .zip(labels.set_words(a))
                .zip(tab.set_words(b))
                .any(|((&u, &x), &y)| u & x & y != 0),
        }
    }

    fn each_matching(
        &self,
        frow: &[(u32, u32)],
        labels: &LabelTable,
        tab: &LabelTable,
        inp: u32,
        mut emit: impl FnMut(u32),
    ) {
        if self.empty {
            return;
        }
        if !self.indexed {
            for &(flabel, f2) in frow {
                if labels.meets(flabel, tab, inp) {
                    emit(f2);
                }
            }
            return;
        }
        if !tab.is_set(inp) {
            if !self.has_tok(inp) {
                return;
            }
            self.each_tok(inp, &mut emit);
            for &(flabel, f2) in &self.sets {
                if labels.contains(flabel, inp) {
                    emit(f2);
                }
            }
        } else {
            if !self
                .union
                .iter()
                .zip(tab.set_words(inp))
                .any(|(a, b)| a & b != 0)
            {
                return;
            }
            for &(flabel, f2) in &self.sets {
                if labels.meets(flabel, tab, inp) {
                    emit(f2);
                }
            }
            if (tab.len_of(inp) as usize) < self.singles.len() {
                for tok in tab.members(inp) {
                    self.each_tok(tok, &mut emit);
                }
            } else {
                for &(tok, f2) in &self.singles {
                    if tab.contains(inp, tok) {
                        emit(f2);
                    }
                }
            }
        }
    }

    fn each_same_meet(
        &self,
        frow: &[(u32, u32)],
        labels: &mut LabelTable,
        bw: u32,
        mut emit: impl FnMut(u32, u32),
    ) {
        if self.empty {
            return;
        }
        if !self.indexed {
            for &(flabel, f2) in frow {
                if let Some(out) = labels.meet_local(bw, flabel) {
                    emit(out, f2);
                }
            }
            return;
        }
        if !labels.is_set(bw) {
            if !self.has_tok(bw) {
                return;
            }
            self.each_tok(bw, |f2| emit(bw, f2));
            for &(flabel, f2) in &self.sets {
                if labels.contains(flabel, bw) {
                    emit(bw, f2);
                }
            }
        } else {
            if !self
                .union
                .iter()
                .zip(labels.set_words(bw))
                .any(|(a, b)| a & b != 0)
            {
                return;
            }
            for &(flabel, f2) in &self.sets {
                if let Some(out) = labels.meet_local(bw, flabel) {
                    emit(out, f2);
                }
            }
            if (labels.len_of(bw) as usize) < self.singles.len() {
                for tok in labels.members(bw) {
                    self.each_tok(tok, |f2| emit(tok, f2));
                }
            } else {
                for &(tok, f2) in &self.singles {
                    if labels.contains(bw, tok) {
                        emit(tok, f2);
                    }
                }
            }
        }
    }
}

fn halt_of(stop: ReduceStop) -> Halt {
    match stop {
        ReduceStop::Steps => Halt::Reason(ScreenReason::StepCap),
        ReduceStop::Bytes => Halt::Reason(ScreenReason::ByteCap),
        ReduceStop::Stopped => Halt::Stopped,
    }
}

pub(super) fn determinise_nfa(
    scratch: &mut Scratch,
    caps: ScreenCaps,
    base_bytes: u64,
    a: Rc<TokenNfa>,
    lose_final: bool,
    steps: &mut u64,
    stop: &mut dyn FnMut(u64) -> bool,
) -> Result<Rc<TokenNfa>, Halt> {
    let limit = a.states() * DETERMINISE_GROWTH + DETERMINISE_ALLOWANCE;
    let held = base_bytes + a.bytes();
    let mut subset_bytes = 0u64;
    let Scratch { reduce, labels, .. } = scratch;
    let mut ids: FxHashMap<Vec<u32>, u32> = FxHashMap::default();
    let mut subsets: Vec<Vec<u32>> = vec![vec![0]];
    ids.insert(vec![0], 0);
    reduce.begin();
    let mut moves: Vec<(u32, u32)> = Vec::new();
    let mut by_target: Vec<(u32, u32)> = Vec::new();
    let mut i = 0;
    while i < subsets.len() {
        if subsets.len() > limit {
            return Ok(a);
        }
        if *steps > caps.max_steps {
            return Err(ScreenReason::StepCap.into());
        }
        if held + labels.bytes() + subset_bytes > caps.max_bytes {
            return Err(ScreenReason::ByteCap.into());
        }
        if i.is_multiple_of(POLL_NODES) && stop(*steps) {
            return Err(Halt::Stopped);
        }
        let sub = subsets[i].clone();
        i += 1;
        moves.clear();
        for &s in &sub {
            for &(label, to) in a.row(s) {
                for tok in labels.members(label) {
                    moves.push((tok, to));
                }
            }
        }
        *steps += moves.len() as u64 + 1;
        moves.sort_unstable();
        moves.dedup();
        let mut k = 0;
        by_target.clear();
        while k < moves.len() {
            let tok = moves[k].0;
            let mut e = k;
            while e < moves.len() && moves[e].0 == tok {
                e += 1;
            }
            let target: Vec<u32> = moves[k..e].iter().map(|&(_, to)| to).collect();
            let next = subsets.len() as u32;
            let id = *ids.entry(target.clone()).or_insert_with(|| {
                subset_bytes += target.len() as u64 * 8 + 96;
                subsets.push(target);
                next
            });
            by_target.push((id, tok));
            k = e;
        }
        by_target.sort_unstable();
        let (eps_from, arcs_from) = (reduce.eps.len(), reduce.arcs.len());
        let mut k = 0;
        while k < by_target.len() {
            let id = by_target[k].0;
            let mut e = k;
            labels.acc_clear();
            while e < by_target.len() && by_target[e].0 == id {
                labels.acc_add(by_target[e].1);
                e += 1;
            }
            reduce.arcs.push((labels.acc_finish(), id));
            k = e;
        }
        let fin = if lose_final && i > 1 {
            sub.iter().all(|&s| a.finals[s as usize])
        } else {
            sub.iter().any(|&s| a.finals[s as usize])
        };
        reduce.close_node(fin, eps_from, arcs_from);
    }
    let cur_steps = *steps;
    let mut stop_now = || stop(cur_steps);
    let out = reduce
        .reduce_with_stop(
            steps,
            (caps.max_steps, caps.max_bytes),
            None,
            labels,
            Some(&mut stop_now),
        )
        .map_err(halt_of)?;
    Ok(Rc::new(out))
}

/// Every string over the alphabet.
fn universal(labels: &mut LabelTable, universe: u32) -> TokenNfa {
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

#[cfg(test)]
mod determinise_tests {
    use super::*;
    use crate::layer::Layer;
    use crate::screen::tests::{built_stack, random_word};
    use crate::screen::ScreenCaps;
    use crate::tests::Rng;
    #[test]
    fn determinising_counts_the_languages_already_kept() {
        let mut rng = Rng(0xde7);
        let (uni, built) = built_stack(&mut rng, 3);
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let b = crate::screen::ball_tests::ball(&random_word(&mut rng, uni), uni, 2);
        let mut screen = Screen::new(&refs, ScreenCaps::default());
        screen
            .scratch
            .labels
            .begin_word(screen.universe as u32, None);
        let mut steps = 0;
        let nfa = Rc::new(
            screen
                .load_ball(&b, &mut steps, &mut |_| false)
                .ok()
                .unwrap(),
        );
        let fits = screen.determinise(Rc::clone(&nfa), 0, &mut steps, &mut |_| false);
        assert!(fits.is_ok());
        let over = screen.determinise(nfa, u64::MAX / 2, &mut steps, &mut |_| false);
        assert!(matches!(over, Err(Halt::Reason(ScreenReason::ByteCap))));
    }
}
