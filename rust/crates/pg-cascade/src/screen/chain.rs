//! The query chain: the backward screen carrying a plain and a marked automaton up one layer stack (#1023).
//!
//! `U_k` is the pre-image of the word through layers `k..n`; `M_k` is the union, over carriers `c >= k`, of
//! the pre-image through those layers with `c` marked. So `U_k = pre_k(U_{k+1})` and
//! `M_k = pre_k(M_{k+1}) union pre_sites_k(pre_marked_k(U_{k+1}))`, the second term only at a carrier.
//! The word is `Maybe` when the top layer writes into `M_1`, or layer 0 is a carrier and its marked copy writes into `U_1`.
//! A cap hit on either automaton is `Undecided`, never `No`. Repeats are detected on the pair `(U, M)`.
//! Pinned by `the_one_chain_equals_one_screen_per_carrier_on_random_stacks`; design: docs/research/optimization/screen-query-one-chain.md

use rustc_hash::FxHashMap;

use super::{key, top_writes_into, ReduceStop, Screen, ScreenReason, Screened, Stop};
use crate::layer::{LabelTable, Layer, ReduceMutation, ReduceScratch, Token, TokenNfa};

/// The tables of one carrier layer, as indices into the screen's table list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Mark {
    /// The marked copy of the layer.
    pub(super) marked: usize,
    /// The sites layer applied after the marked copy, for a changed-layer query.
    pub(super) sites: Option<usize>,
}

/// The marked copy of one layer, and the sites layer a changed-layer query puts above it.
pub struct CarrierLayers<'l> {
    /// Index of the carrier in the screen's layer list.
    pub layer: usize,
    pub marked: &'l dyn Layer,
    pub sites: Option<&'l dyn Layer>,
}

/// One position of the chain: the plain table and the carrier tables, if any.
#[derive(Clone, Copy)]
pub(super) struct Position {
    id: usize,
    mark: Option<Mark>,
}

/// The union of two epsilon-free automata, reduced.
fn union(
    a: &TokenNfa,
    b: &TokenNfa,
    caps: super::ScreenCaps,
    steps: &mut u64,
    fault: Option<ReduceMutation>,
    labels: &mut LabelTable,
) -> Result<TokenNfa, Stop> {
    if a.is_empty() {
        return Ok(b.clone());
    }
    if b.is_empty() {
        return Ok(a.clone());
    }
    let off_a = 1u32;
    let off_b = 1 + a.states() as u32;
    let mut raw = ReduceScratch::default();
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
                marks[c.layer] = Some(Mark { marked, sites });
            }
            me.ids = std::sync::Arc::new(me.ids[..layers.len()].to_vec());
            me.marks = std::sync::Arc::new(marks);
        }
        me
    }

    /// How many layers carry the query.
    pub fn carrier_count(&self) -> usize {
        self.marks.iter().flatten().count()
    }

    /// Is a derivation of `word` through a marked arc possible? `Yes` is the query's `maybe`.
    pub fn query(&mut self, word: &[Token]) -> Screened {
        if let Some(r) = self.refusal {
            self.stats.undecided += 1;
            return Screened::Undecided(r);
        }
        if word.iter().any(|&t| t as usize >= self.universe) {
            self.stats.undecided += 1;
            return Screened::Undecided(ScreenReason::TokenOutsideAlphabet);
        }
        let mut steps = 0u64;
        let out = self.run_pair(word, &mut steps);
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
            id: self.ids[k],
            mark: self.marks.get(k).copied().flatten(),
        }
    }

    fn same_position(&self, a: usize, b: usize) -> bool {
        self.ids[a] == self.ids[b] && self.marks.get(a) == self.marks.get(b)
    }

    fn run_pair(&mut self, word: &[Token], steps: &mut u64) -> Result<bool, Stop> {
        let top = match self.marks.iter().position(Option::is_some) {
            Some(top) => top,
            None => return Ok(false),
        };
        #[cfg(test)]
        let fault = match self.mutation {
            Some(super::Mutation::Reduce(m)) => Some(m),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        self.scratch.labels.begin_word(self.universe as u32, fault);
        let mut u = TokenNfa::word(word);
        let mut m = TokenNfa::empty();
        let mut k = self.ids.len() - 1;
        while k >= 1 {
            if top > k {
                // no carrier is left above: only `m` can still be accepted
                u = TokenNfa::empty();
                if m.is_empty() {
                    return Ok(false);
                }
            }
            if u.is_empty() && m.is_empty() {
                return Ok(false);
            }
            let (unit, reps) = self.pair_repeat_at(k);
            let from = k - unit * reps;
            let positions: Vec<Position> = (from + 1..=k)
                .rev()
                .take(unit)
                .map(|j| self.position(j))
                .collect();
            (u, m) = self.pair_block(&positions, u, m, reps, steps)?;
            k = from;
        }
        let held = self.stats.table_bytes;
        if top_writes_into(
            &self.tables[self.ids[0]],
            &m,
            &self.scratch.labels,
            self.caps,
            held,
            steps,
        )? {
            return Ok(true);
        }
        let Some(mark) = self.marks[0] else {
            return Ok(false);
        };
        if u.is_empty() {
            return Ok(false);
        }
        match mark.sites {
            None => top_writes_into(
                &self.tables[mark.marked],
                &u,
                &self.scratch.labels,
                self.caps,
                held,
                steps,
            ),
            Some(sites) => {
                let through = self.step(mark.marked, &u, steps)?;
                top_writes_into(
                    &self.tables[sites],
                    &through,
                    &self.scratch.labels,
                    self.caps,
                    held,
                    steps,
                )
            }
        }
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

    /// One layer of the chain: `(pre(u), pre(m) union carrier term of u)`.
    fn pair_step(
        &mut self,
        at: Position,
        u: &TokenNfa,
        m: &TokenNfa,
        steps: &mut u64,
    ) -> Result<(TokenNfa, TokenNfa), Stop> {
        let next_u = if u.is_empty() {
            TokenNfa::empty()
        } else {
            self.step(at.id, u, steps)?
        };
        let mut next_m = if m.is_empty() {
            TokenNfa::empty()
        } else {
            self.step(at.id, m, steps)?
        };
        #[cfg(test)]
        let at = Position {
            mark: at
                .mark
                .filter(|_| self.mutation != Some(super::Mutation::ChainDropsMarked)),
            ..at
        };
        if let Some(mark) = at.mark.filter(|_| !u.is_empty()) {
            let mut term = self.step(mark.marked, u, steps)?;
            if let Some(sites) = mark.sites {
                term = self.step(sites, &term, steps)?;
            }
            next_m = self.union_of(&next_m, &term, steps)?;
        }
        Ok((next_u, next_m))
    }

    fn union_of(&mut self, a: &TokenNfa, b: &TokenNfa, steps: &mut u64) -> Result<TokenNfa, Stop> {
        #[cfg(test)]
        let fault = match self.mutation {
            Some(super::Mutation::Reduce(m)) => Some(m),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        let out = union(a, b, self.caps, steps, fault, &mut self.scratch.labels)?;
        if *steps > self.caps.max_steps {
            return Err(ScreenReason::StepCap);
        }
        self.stats.peak_states = self.stats.peak_states.max(out.states());
        Ok(out)
    }

    fn pair_unit(
        &mut self,
        unit: &[Position],
        u: &TokenNfa,
        m: &TokenNfa,
        steps: &mut u64,
    ) -> Result<(TokenNfa, TokenNfa), Stop> {
        let (mut u, mut m) = self.pair_step(unit[0], u, m, steps)?;
        for &at in &unit[1..] {
            (u, m) = self.pair_step(at, &u, &m, steps)?;
        }
        Ok((u, m))
    }

    /// [`Screen::block`] on the pair: the repeat is the first pair `(u, m)` seen twice.
    fn pair_block(
        &mut self,
        unit: &[Position],
        u: TokenNfa,
        m: TokenNfa,
        len: usize,
        steps: &mut u64,
    ) -> Result<(TokenNfa, TokenNfa), Stop> {
        if len == 1 {
            return self.pair_unit(unit, &u, &m, steps);
        }
        let pair_key = |u: &TokenNfa, m: &TokenNfa| key(u).rotate_left(1) ^ key(m);
        let mut bytes = self.stats.table_bytes + u.bytes() + m.bytes();
        let mut index: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        index.entry(pair_key(&u, &m)).or_default().push(0);
        let mut seen: Vec<(TokenNfa, TokenNfa)> = vec![(u, m)];
        loop {
            let t = seen.len();
            let (nu, nm) = {
                let (u, m) = &seen[t - 1];
                let (u, m) = (u.clone(), m.clone());
                self.pair_unit(unit, &u, &m, steps)?
            };
            if (nu.is_empty() && nm.is_empty()) || t == len {
                return Ok((nu, nm));
            }
            let h = pair_key(&nu, &nm);
            if let Some(i) = index.get(&h).and_then(|v| {
                v.iter()
                    .copied()
                    .find(|&i| seen[i].0 == nu && seen[i].1 == nm)
            }) {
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
            bytes += nu.bytes() + nm.bytes();
            if bytes > self.caps.max_bytes {
                return Err(ScreenReason::ByteCap);
            }
            index.entry(h).or_default().push(t);
            seen.push((nu, nm));
        }
    }
}
