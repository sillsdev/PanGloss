//! The plain pre-image chain of one word, shared by every query screen over the same layer stack (#1078).
//!
//! `U_k` is the pre-image of the word through layers `k..n`. It does not depend on the query, so one word's chain
//! is computed once and each query screen reads, at its carrier layers, the automaton the layer is fed. A trace
//! belongs to one word: [`Screen::trace`] builds it, the queries read it, and it is dropped before the next word.
//! Nothing here survives past a word.
//!
//! A block of identical layers keeps the automata its iterations were fed, up to the first repeat; an iteration past
//! the stored ones reads the stored iteration the cycle maps it to. A cap hit while building the trace is kept with the
//! layer it stopped at: a query that reads below that layer is `Undecided`, never `No`; one that reads above it is unaffected.

use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::{key, Screen, ScreenReason, Stop};
use crate::layer::{LabelTable, Token, TokenNfa};

/// The iterations of one block of identical layers.
struct TraceBlock {
    /// The layer the block starts at (its highest).
    top: usize,
    unit: usize,
    len: usize,
    /// Per stored iteration, the automaton fed to each of the unit's layers, highest layer first.
    inputs: Vec<Vec<TokenNfa>>,
    /// `(i, p)`: the automaton after the last stored iteration equals the one fed to iteration `i`, so period `p`.
    cycle: Option<(usize, usize)>,
    /// The automaton after the block, fed to layer `top - unit * len`.
    out: TokenNfa,
}

/// `U_k` of one word for the layers from the top down to `reached`.
pub struct UTrace {
    word: TokenNfa,
    top: usize,
    blocks: Vec<TraceBlock>,
    /// The lowest layer whose input is known; below it `stopped` says why not.
    reached: usize,
    stopped: Option<Stop>,
    empty: TokenNfa,
    /// The set labels of the word's automata; each query starts from a copy.
    pub(super) labels: LabelTable,
    /// The built layer of each source layer a query carries, when the chain was built over composed layers.
    positions: Option<Arc<[Option<usize>]>>,
}

impl UTrace {
    /// A trace nothing may read: for queries that answer without the plain chain.
    pub fn unused() -> UTrace {
        UTrace {
            word: TokenNfa::empty(),
            top: 0,
            blocks: Vec::new(),
            reached: 1,
            stopped: Some(ScreenReason::StepCap),
            empty: TokenNfa::empty(),
            labels: LabelTable::default(),
            positions: None,
        }
    }

    /// Accounted bytes of the automata kept by this trace.
    pub(super) fn kept_bytes(&self) -> u64 {
        self.word.bytes()
            + self
                .blocks
                .iter()
                .map(|b| {
                    b.inputs.iter().flatten().map(TokenNfa::bytes).sum::<u64>() + b.out.bytes()
                })
                .sum::<u64>()
    }

    /// Why this trace stopped before reaching `down_to`, if a cap or refusal fired.
    pub(super) fn stop_reason(&self) -> Option<Stop> {
        self.stopped
    }

    /// Reads this trace by source layer: `positions[s]` is the built layer of carrier layer `s`, and no other layer is read.
    pub fn by_source(&mut self, positions: Arc<[Option<usize>]>) {
        self.positions = Some(positions);
    }

    /// The automaton fed to source layer `k` (`k == 0` is the result after layer 1), or why it is unknown.
    pub(super) fn fed_to(&self, k: usize) -> Result<&TokenNfa, Stop> {
        let k = match &self.positions {
            Some(p) => p
                .get(k)
                .copied()
                .flatten()
                .expect("the chain is read only at a carrier layer"),
            None => k,
        };
        if k == self.top {
            return Ok(&self.word);
        }
        if k < self.reached {
            return Err(self.stopped.unwrap_or(ScreenReason::StepCap));
        }
        for b in &self.blocks {
            let from = b.top - b.unit * b.len;
            if k == from {
                return Ok(&b.out);
            }
            if k > from && k <= b.top {
                let at = b.top - k;
                let (t, j) = (at / b.unit, at % b.unit);
                let t = if t < b.inputs.len() {
                    t
                } else {
                    match b.cycle {
                        Some((i, p)) => i + (t - i) % p,
                        None => return Ok(&self.empty),
                    }
                };
                return Ok(&b.inputs[t][j]);
            }
        }
        // below the last block: the chain ended empty
        Ok(&self.empty)
    }
}

impl Screen {
    /// The plain chain of `word` down to layer `down_to`; `steps` is charged for every pre-image.
    pub fn trace(&mut self, word: &[Token], down_to: usize) -> UTrace {
        let mut steps = 0u64;
        let mut tr = UTrace {
            word: TokenNfa::word(word),
            top: self.ids.len() - 1,
            blocks: Vec::new(),
            reached: self.ids.len() - 1,
            stopped: None,
            empty: TokenNfa::empty(),
            labels: LabelTable::default(),
            positions: None,
        };
        if let Some(r) = self.refusal {
            tr.stopped = Some(r);
            tr.reached = tr.top + 1;
            return tr;
        }
        if word.iter().any(|&t| t as usize >= self.universe) {
            tr.stopped = Some(ScreenReason::TokenOutsideAlphabet);
            tr.reached = tr.top + 1;
            return tr;
        }
        #[cfg(test)]
        let fault = match self.mutation {
            Some(super::Mutation::Reduce(m)) => Some(m),
            _ => None,
        };
        #[cfg(not(test))]
        let fault = None;
        self.scratch.labels.begin_word(self.universe as u32, fault);
        let mut u = tr.word.clone();
        let mut kept = 0u64;
        let mut k = tr.top;
        while k > down_to && k >= 1 {
            if u.is_empty() {
                // nothing is left to pull up: every lower layer is fed the empty automaton
                tr.reached = 0;
                break;
            }
            let (unit, reps) = self.repeat_at(k);
            let from = k - unit * reps;
            let layers: Vec<usize> = (from + 1..=k)
                .rev()
                .take(unit)
                .map(|j| self.ids[j])
                .collect();
            match self.trace_block(k, &layers, u, reps, kept, &mut steps) {
                Ok(block) => {
                    kept += block
                        .inputs
                        .iter()
                        .flatten()
                        .map(TokenNfa::bytes)
                        .sum::<u64>()
                        + block.out.bytes();
                    u = block.out.clone();
                    tr.blocks.push(block);
                    tr.reached = from;
                }
                Err(r) => {
                    tr.stopped = Some(r);
                    break;
                }
            }
            k = from;
        }
        self.stats.steps += steps;
        tr.labels.clone_from(&self.scratch.labels);
        self.scratch.trim_excess(self.caps.max_bytes);
        tr
    }

    /// [`Screen::block`] that keeps what each iteration was fed.
    fn trace_block(
        &mut self,
        top: usize,
        unit: &[usize],
        a: TokenNfa,
        len: usize,
        kept: u64,
        steps: &mut u64,
    ) -> Result<TraceBlock, Stop> {
        // the tables, the blocks above and every automaton this block keeps count against the byte cap
        let mut bytes = self.stats.table_bytes + kept;
        let mut index: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        index.entry(key(&a)).or_default().push(0);
        let mut inputs: Vec<Vec<TokenNfa>> = Vec::new();
        let mut cur = a;
        loop {
            let mut fed = Vec::with_capacity(unit.len());
            let mut next = cur;
            for &id in unit {
                let after = self.step(id, &next, steps)?;
                fed.push(std::mem::replace(&mut next, after));
            }
            bytes += fed.iter().map(TokenNfa::bytes).sum::<u64>();
            if bytes > self.caps.max_bytes {
                return Err(ScreenReason::ByteCap);
            }
            inputs.push(fed);
            let t = inputs.len();
            let block = |inputs, cycle, out| TraceBlock {
                top,
                unit: unit.len(),
                len,
                inputs,
                cycle,
                out,
            };
            if next.is_empty() || t == len {
                return Ok(block(inputs, None, next));
            }
            let h = key(&next);
            if let Some(i) = index
                .get(&h)
                .and_then(|v| v.iter().copied().find(|&i| inputs[i][0] == next))
            {
                let p = t - i;
                self.stats.cycle_skips += 1;
                let out = inputs[i + (len - i) % p][0].clone();
                return Ok(block(inputs, Some((i, p)), out));
            }
            if bytes + next.bytes() > self.caps.max_bytes {
                return Err(ScreenReason::ByteCap);
            }
            index.entry(h).or_default().push(t);
            cur = next;
        }
    }
}
