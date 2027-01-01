//! The query chain: the backward screen carrying a plain and a marked automaton up one layer stack (#1023).
//!
//! `U_k` is the pre-image of the word through layers `k..n`; `M_k` is the union, over carriers `c >= k`, of
//! the pre-image through those layers with `c` marked. So `U_k = pre_k(U_{k+1})` and
//! `M_k = pre_k(M_{k+1}) union pre_sites_k(pre_marked_k(U_{k+1}))`, the second term only at a carrier.
//! The word is `Maybe` when the top layer writes into `M_1`, or layer 0 is a carrier and its marked copy writes into `U_1`.
//! A cap hit on either automaton is `Undecided`, never `No`. Repeats are detected on the pair `(U, M)`.
//! Pinned by `the_one_chain_equals_one_screen_per_carrier_on_random_stacks`; design: docs/research/optimization/screen-query-one-chain.md

use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::fused::top_writes_into_split;
use super::table::Table;
use super::trace::UTrace;
use super::{key, top_writes_into, ReduceStop, Screen, ScreenReason, Screened, Stop};
use crate::layer::{LabelTable, Layer, ReduceMutation, ReduceScratch, Token, TokenNfa};

/// The tables of one carrier layer, as indices into the screen's table list.
#[derive(Clone)]
pub(super) struct Mark {
    /// The marked copy of the layer (or, when `copy0` is `Some`, the shared copy-1 base table).
    pub(super) marked: usize,
    /// For a tag-only `Quotient`/`Raw` carrier sharing its base table as copy 1, the trimmed copy-0 prefix table.
    pub(super) copy0: Option<Arc<Table>>,
    /// The sites layer applied after the marked copy, for a changed-layer query.
    pub(super) sites: Option<usize>,
}

fn same_mark(a: Option<&Mark>, b: Option<&Mark>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.marked == b.marked
                && a.sites == b.sites
                && match (&a.copy0, &b.copy0) {
                    (None, None) => true,
                    (Some(x), Some(y)) => Arc::ptr_eq(x, y),
                    _ => false,
                }
        }
        _ => false,
    }
}

/// The marked copy of one layer, and the sites layer a changed-layer query puts above it.
pub struct CarrierLayers<'l> {
    /// Index of the carrier in the screen's layer list.
    pub layer: usize,
    pub marked: &'l dyn Layer,
    pub sites: Option<&'l dyn Layer>,
}

/// One position of the chain: the plain table and whether it carries a mark.
#[derive(Clone, Copy)]
pub(super) struct Position {
    layer: usize,
    id: usize,
    has_mark: bool,
}

// Test-only counts of the fused last-layer search of the marked chain: searches run, found nothing, hit a cap.
#[cfg(test)]
thread_local! {
    pub(super) static FUSED_MARKED: std::cell::Cell<[u64; 3]> = const { std::cell::Cell::new([0; 3]) };
}

#[cfg(test)]
fn count_fused_marked(at: usize) {
    FUSED_MARKED.with(|c| {
        let mut v = c.get();
        v[at] += 1;
        c.set(v);
    });
}

/// The union of two epsilon-free automata, reduced.
fn union(
    a: &TokenNfa,
    b: &TokenNfa,
    caps: super::ScreenCaps,
    steps: &mut u64,
    fault: Option<ReduceMutation>,
    labels: &mut LabelTable,
    raw: &mut ReduceScratch,
) -> Result<TokenNfa, Stop> {
    if a.is_empty() {
        return Ok(b.clone());
    }
    if b.is_empty() {
        return Ok(a.clone());
    }
    let off_a = 1u32;
    let off_b = 1 + a.states() as u32;
    raw.begin();
    // The new start state reaches both starts by epsilon; each side's states follow, shifted.
    raw.eps.extend([off_a, off_b]);
    raw.close_node(a.finals[0] || b.finals[0], 0, 0);
    for (n, off) in [(a, off_a), (b, off_b)] {
        for s in 0..n.states() as u32 {
            let arcs_from = raw.arcs.len();
            raw.arcs.extend(n.row(s).iter().map(|&(i, t)| (i, t + off)));
            let fin = n.finals[s as usize];
            raw.close_node(fin, raw.eps.len(), arcs_from);
        }
    }
    raw.reduce(steps, (caps.max_steps, caps.max_bytes), fault, labels)
        .map_err(|stop| match stop {
            ReduceStop::Steps => ScreenReason::StepCap,
            ReduceStop::Bytes => ScreenReason::ByteCap,
            ReduceStop::Stopped => unreachable!("chain reduce passes no stop callback"),
        })
}

impl Screen {
    /// A query screen over `layers` whose `carriers` hold the marked copies; equal tables are shared.
    pub fn with_carriers(
        layers: &[&dyn Layer],
        carriers: &[CarrierLayers<'_>],
        caps: super::ScreenCaps,
    ) -> Screen {
        let extra: Vec<&dyn Layer> = carriers
            .iter()
            .flat_map(|c| std::iter::once(c.marked).chain(c.sites))
            .collect();
        let mut all: Vec<&dyn Layer> = layers.to_vec();
        all.extend(extra.iter().copied());
        let mut me = Screen::new_over(layers, &all, caps);
        if me.refusal.is_none() {
            let mut marks: Vec<Option<Mark>> = vec![None; layers.len()];
            let mut at = layers.len();
            for c in carriers {
                let marked = me.ids[at];
                let sites = c.sites.map(|_| me.ids[at + 1]);
                at += 1 + usize::from(sites.is_some());
                marks[c.layer] = Some(Mark {
                    marked,
                    copy0: None,
                    sites,
                });
            }
            me.ids = std::sync::Arc::new(me.ids[..layers.len()].to_vec());
            me.marks = std::sync::Arc::new(marks);
        }
        me
    }

    /// How many layers carry the query.
    pub fn carrier_count(&self) -> usize {
        self.marks.iter().flatten().count() + usize::from(self.extra_mark.is_some())
    }

    /// Reads the plain chain by source layer: `tops[k]` is the highest source layer built layer `k` stands for.
    pub fn with_source_layers(mut self, tops: Vec<usize>) -> Screen {
        self.source = std::sync::Arc::new(tops);
        self
    }

    /// The source layer whose input is the input of built layer `k`.
    fn source_of(&self, k: usize) -> usize {
        self.source.get(k).copied().unwrap_or(k)
    }

    /// The lowest layer that carries the query.
    pub fn first_carrier(&self) -> Option<usize> {
        if self.extra_mark.is_some() {
            return Some(0);
        }
        self.marks.iter().position(Option::is_some)
    }

    /// The source layer of each carrier: the layers whose input the query reads from the plain chain.
    pub fn carrier_sources(&self) -> Vec<usize> {
        let mut sources: Vec<usize> = self
            .marks
            .iter()
            .enumerate()
            .filter(|(_, m)| m.is_some())
            .map(|(k, _)| self.source_of(k))
            .collect();
        if self.extra_mark.is_some() {
            let s0 = self.source_of(0);
            if !sources.contains(&s0) {
                sources.push(s0);
            }
        }
        sources
    }

    /// The source layer the plain chain must reach for this query.
    pub fn trace_depth(&self) -> Option<usize> {
        self.first_carrier().map(|k| self.source_of(k))
    }

    /// Is a derivation of `word` through a marked arc possible? `Yes` is the query's `maybe`.
    /// `trace` is the plain chain of this word, built down to [`Screen::first_carrier`].
    pub fn query(&mut self, word: &[Token], trace: &UTrace) -> Screened {
        let mut scratch = std::mem::take(&mut self.scratch);
        let out = self.query_with_scratch(word, trace, &mut scratch);
        self.scratch = scratch;
        out
    }

    /// Like [`Screen::query`], reusing caller-owned `scratch` so a [`QuerySet`](crate::QuerySet)
    /// keeps one arena per worker instead of one per `(worker, query)` pair.
    pub(crate) fn query_with_scratch(
        &mut self,
        word: &[Token],
        trace: &UTrace,
        scratch: &mut super::Scratch,
    ) -> Screened {
        if let Some(r) = self.refusal {
            self.stats.undecided += 1;
            return Screened::Undecided(r);
        }
        if !self.top_mode.is_base() {
            self.stats.undecided += 1;
            return Screened::Undecided(ScreenReason::SuppliedRoots);
        }
        if word.iter().any(|&t| t as usize >= self.universe) {
            self.stats.undecided += 1;
            return Screened::Undecided(ScreenReason::TokenOutsideAlphabet);
        }
        let mut steps = 0u64;
        let out = self.run_marked(trace, &mut steps, scratch);
        scratch.trim_excess(self.caps.max_bytes);
        self.stats.steps += steps;
        match out {
            Ok(true) => {
                self.stats.yes += 1;
                Screened::Yes
            }
            Ok(false) => {
                self.stats.no += 1;
                Screened::No
            }
            Err(r) => {
                #[cfg(test)]
                if self.mutation == Some(super::Mutation::CapAnswersNo) {
                    self.stats.no += 1;
                    return Screened::No;
                }
                self.stats.undecided += 1;
                Screened::Undecided(r)
            }
        }
    }

    fn position(&self, k: usize) -> Position {
        Position {
            layer: k,
            id: self.ids[k],
            has_mark: self.marks.get(k).is_some_and(Option::is_some),
        }
    }

    fn same_position(&self, a: usize, b: usize) -> bool {
        self.ids[a] == self.ids[b]
            && same_mark(
                self.marks.get(a).and_then(Option::as_ref),
                self.marks.get(b).and_then(Option::as_ref),
            )
    }

    /// The marked automaton `M` up the stack, reading the plain one from the word's `trace`.
    fn run_marked(
        &mut self,
        trace: &UTrace,
        steps: &mut u64,
        scratch: &mut super::Scratch,
    ) -> Result<bool, Stop> {
        let Some(top) = self.first_carrier() else {
            return Ok(false);
        };
        scratch.labels.clone_from(&trace.labels);
        let mut m = TokenNfa::empty();
        let mut k = self.ids.len() - 1;
        let mut top_found = false;
        while k >= 1 {
            if top > k && m.is_empty() {
                // no carrier is left below: only `m` can still be accepted
                return Ok(false);
            }
            if k == 1 && self.fuses_marked_last() {
                // the layer next to the top is not a carrier: its pre-image of `m` is searched with the top, never built
                top_found = self.fused_marked_last(&m, steps, scratch)?;
                break;
            }
            let (unit, reps) = self.pair_repeat_at(k);
            let from = k - unit * reps;
            let positions: Vec<Position> = (from + 1..=k)
                .rev()
                .take(unit)
                .map(|j| self.position(j))
                .collect();
            m = self.marked_block(trace, &positions, m, reps, steps, scratch)?;
            k = from;
        }
        let held = self.stats.table_bytes;
        if k == 0 && !m.is_empty() {
            if top_writes_into(
                &self.tables[self.ids[0]],
                &m,
                &scratch.labels,
                self.caps,
                held,
                steps,
                &mut scratch.top,
            )? {
                return Ok(true);
            }
            if let Some(extra_top_id) = self.extra_top {
                #[cfg(test)]
                let skip = self.mutation == Some(super::Mutation::SkipExtraTopMarked);
                #[cfg(not(test))]
                let skip = false;
                if !skip
                    && top_writes_into(
                        &self.tables[extra_top_id],
                        &m,
                        &scratch.labels,
                        self.caps,
                        held,
                        steps,
                        &mut scratch.top,
                    )?
                {
                    return Ok(true);
                }
            }
        }
        if top_found {
            return Ok(true);
        }
        let mark0 = self.marks.first().and_then(Option::as_ref).cloned();
        let extra_mark = self.extra_mark;
        if mark0.is_none() && extra_mark.is_none() {
            return Ok(false);
        }
        let u = trace.fed_to(self.source_of(0))?;
        if u.is_empty() {
            return Ok(false);
        }
        if let Some(mark) = mark0 {
            let hit = match (&mark.copy0, mark.sites) {
                (Some(copy0), None) => top_writes_into_split(
                    copy0,
                    &self.tables[mark.marked],
                    u,
                    &scratch.labels,
                    self.caps,
                    held,
                    steps,
                    &mut scratch.top,
                )?,
                (None, None) => top_writes_into(
                    &self.tables[mark.marked],
                    u,
                    &scratch.labels,
                    self.caps,
                    held,
                    steps,
                    &mut scratch.top,
                )?,
                (None, Some(sites)) => {
                    let through = self.step_with_scratch(mark.marked, u, steps, scratch)?;
                    top_writes_into(
                        &self.tables[sites],
                        &through,
                        &scratch.labels,
                        self.caps,
                        held,
                        steps,
                        &mut scratch.top,
                    )?
                }
                (Some(_), Some(_)) => unreachable!("split carriers never carry sites"),
            };
            if hit {
                return Ok(true);
            }
        }
        if let Some(extra_mark_id) = extra_mark {
            #[cfg(test)]
            if self.mutation == Some(super::Mutation::SkipExtraMark) {
                return Ok(false);
            }
            return top_writes_into(
                &self.tables[extra_mark_id],
                u,
                &scratch.labels,
                self.caps,
                held,
                steps,
                &mut scratch.top,
            );
        }
        Ok(false)
    }

    /// Whether layer 1 carries nothing, so its pre-image of `m` can be fused with the top-layer test.
    fn fuses_marked_last(&self) -> bool {
        #[cfg(test)]
        if self.mutation == Some(super::Mutation::Unfused) {
            return false;
        }
        self.marks.get(1).is_none_or(Option::is_none)
    }

    /// Whether the top layer can write a string layer 1 reads from a string of `m`, without building `pre_1(m)`.
    fn fused_marked_last(
        &mut self,
        m: &TokenNfa,
        steps: &mut u64,
        scratch: &mut super::Scratch,
    ) -> Result<bool, Stop> {
        #[cfg(test)]
        let fault = match self.mutation {
            Some(super::Mutation::Fused(f)) => Some(f),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        let tables = std::sync::Arc::clone(&self.tables);
        let held = self.stats.table_bytes;
        // the same guard as the plain screen's `fused_last`: the table, built for `Lex` and `Last`, only when attached
        let coreach = std::sync::Arc::clone(&self.coreach);
        let found = match (*coreach).as_ref() {
            Some(live) => super::fused::search::<true>(
                &tables[self.ids[0]],
                &tables[self.ids[1]],
                m,
                self.caps,
                held,
                steps,
                fault,
                scratch,
                Some(live),
            ),
            None => super::fused::search::<false>(
                &tables[self.ids[0]],
                &tables[self.ids[1]],
                m,
                self.caps,
                held,
                steps,
                fault,
                scratch,
                None,
            ),
        };
        #[cfg(test)]
        match found {
            Ok(false) => count_fused_marked(1),
            Err(_) => count_fused_marked(2),
            Ok(true) => {}
        }
        #[cfg(test)]
        count_fused_marked(0);
        let found = found?;
        // like the plain screen's last layer, one search counts as one pre-image
        self.stats.preimages += 1;
        if found {
            return Ok(true);
        }
        if !m.is_empty() {
            if let Some(extra_top_id) = self.extra_top {
                #[cfg(test)]
                if self.mutation == Some(super::Mutation::SkipExtraTopMarked) {
                    return Ok(false);
                }
                // Never pass `self.coreach` when searching from `extra_top` (#1582).
                let extra_found = super::fused::search::<false>(
                    &tables[extra_top_id],
                    &tables[self.ids[1]],
                    m,
                    self.caps,
                    held,
                    steps,
                    fault,
                    scratch,
                    None,
                )?;
                self.stats.preimages += 1;
                return Ok(extra_found);
            }
        }
        Ok(false)
    }

    /// [`Screen::repeat_at`] over positions: equal plain tables and equal carrier tables.
    fn pair_repeat_at(&self, k: usize) -> (usize, usize) {
        let mut best = (1, 1);
        for unit in 1..=super::MAX_UNIT.min(k) {
            let mut reps = 1;
            while k >= (reps + 1) * unit
                && (0..unit).all(|j| self.same_position(k - j, k - j - reps * unit))
            {
                reps += 1;
            }
            if reps > 1 && unit * reps > best.0 * best.1 {
                best = (unit, reps);
            }
        }
        best
    }

    /// One layer of the chain: `pre(m)` union the carrier term of the plain automaton `layer` is fed.
    fn marked_step(
        &mut self,
        trace: &UTrace,
        at: Position,
        layer: usize,
        m: &TokenNfa,
        steps: &mut u64,
        scratch: &mut super::Scratch,
    ) -> Result<TokenNfa, Stop> {
        let mut next_m = if m.is_empty() {
            TokenNfa::empty()
        } else {
            self.step_with_scratch(at.id, m, steps, scratch)?
        };
        #[cfg(test)]
        let has_mark = at.has_mark && self.mutation != Some(super::Mutation::ChainDropsMarked);
        #[cfg(not(test))]
        let has_mark = at.has_mark;
        if has_mark {
            if let Some(mark) = self.marks.get(at.layer).and_then(Option::as_ref).cloned() {
                let u = trace.fed_to(self.source_of(layer))?;
                if !u.is_empty() {
                    let mut term = match &mark.copy0 {
                        Some(copy0) => {
                            self.step_split_with_scratch(copy0, mark.marked, u, steps, scratch)?
                        }
                        None => self.step_with_scratch(mark.marked, u, steps, scratch)?,
                    };
                    if let Some(sites) = mark.sites {
                        term = self.step_with_scratch(sites, &term, steps, scratch)?;
                    }
                    next_m = self.union_of(&next_m, &term, steps, scratch)?;
                }
            }
        }
        Ok(next_m)
    }

    fn union_of(
        &mut self,
        a: &TokenNfa,
        b: &TokenNfa,
        steps: &mut u64,
        scratch: &mut super::Scratch,
    ) -> Result<TokenNfa, Stop> {
        #[cfg(test)]
        let fault = match self.mutation {
            Some(super::Mutation::Reduce(m)) => Some(m),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        let super::Scratch { reduce, labels, .. } = scratch;
        let out = union(a, b, self.caps, steps, fault, labels, reduce)?;
        if *steps > self.caps.max_steps {
            return Err(ScreenReason::StepCap);
        }
        self.stats.peak_states = self.stats.peak_states.max(out.states());
        Ok(out)
    }

    /// The unit's layers (highest first) of iteration `t` of a block whose first iteration is `unit`.
    fn marked_unit(
        &mut self,
        trace: &UTrace,
        unit: &[Position],
        t: usize,
        m: &TokenNfa,
        steps: &mut u64,
        scratch: &mut super::Scratch,
    ) -> Result<TokenNfa, Stop> {
        let down = t * unit.len();
        let mut m = self.marked_step(trace, unit[0], unit[0].layer - down, m, steps, scratch)?;
        for &at in &unit[1..] {
            m = self.marked_step(trace, at, at.layer - down, &m, steps, scratch)?;
        }
        Ok(m)
    }

    /// [`Screen::block`] on `m`: the repeat is the first pair `(plain, m)` seen twice, the plain one read from the trace.
    fn marked_block(
        &mut self,
        trace: &UTrace,
        unit: &[Position],
        m: TokenNfa,
        len: usize,
        steps: &mut u64,
        scratch: &mut super::Scratch,
    ) -> Result<TokenNfa, Stop> {
        if m.is_empty() && unit.iter().all(|p| !p.has_mark) {
            return Ok(m);
        }
        if len == 1 {
            return self.marked_unit(trace, unit, 0, &m, steps, scratch);
        }
        let unit_len = unit.len();
        // One carrier's plain input decides the unit's next one and every later carrier's, so it and `m` decide all that follows; only carriers are in the trace.
        let read_at = unit.iter().find(|p| p.has_mark).map(|p| p.layer);
        let source = std::sync::Arc::clone(&self.source);
        let u_at = |t: usize| -> Result<Option<&TokenNfa>, Stop> {
            let Some(layer) = read_at.map(|l| l - t * unit_len) else {
                return Ok(None);
            };
            trace
                .fed_to(source.get(layer).copied().unwrap_or(layer))
                .map(Some)
        };
        let pair_key = |t: usize, m: &TokenNfa| -> Result<u64, Stop> {
            Ok(u_at(t)?.map_or(0, key).rotate_left(1) ^ key(m))
        };
        let mut bytes = self.stats.table_bytes + m.bytes();
        let mut index: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        index.entry(pair_key(0, &m)?).or_default().push(0);
        let mut seen: Vec<TokenNfa> = vec![m];
        loop {
            let t = seen.len();
            let nm = {
                let m = seen[t - 1].clone();
                self.marked_unit(trace, unit, t - 1, &m, steps, scratch)?
            };
            if t == len {
                return Ok(nm);
            }
            let h = pair_key(t, &nm)?;
            let u = u_at(t)?;
            let hit = match index.get(&h) {
                #[cfg(test)]
                _ if self.mutation == Some(super::Mutation::NoMarkedSkip) => None,
                Some(v) => {
                    let mut found = None;
                    for &i in v {
                        if seen[i] == nm && u_at(i)? == u {
                            found = Some(i);
                            break;
                        }
                    }
                    found
                }
                None => None,
            };
            if let Some(i) = hit {
                let p = t - i;
                #[allow(unused_mut)]
                let mut phase = (len - i) % p;
                #[cfg(test)]
                if self.mutation == Some(super::Mutation::CycleWrongPhase) {
                    phase = (phase + p - 1) % p;
                }
                self.stats.cycle_skips += 1;
                return Ok(seen.swap_remove(i + phase));
            }
            bytes += nm.bytes();
            if bytes > self.caps.max_bytes {
                return Err(ScreenReason::ByteCap);
            }
            index.entry(h).or_default().push(t);
            seen.push(nm);
        }
    }
}
