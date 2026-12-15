//! The costed edit-2 candidates one at a time, in the order `costed` sorts them, without making the whole pool first.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

use super::{edit1_with, units, Alphabet, Candidate, Kind};
use crate::cost_table::CostTable;

/// Edit-2 candidates by (cost, form), cheapest first, each at its lowest cost.
///
/// Parents (the edit-1 words) are expanded cheapest first. A child costs its parent's cost plus one edit, which is at least the cheapest edit, so once the next parent to expand could not make a child as cheap, every pending child below that is final and is handed out. The order is exactly the sorted pool's.
pub(crate) struct CostedStream<'a, F: FnMut() -> bool> {
    alphabet: &'a Alphabet,
    seen: &'a HashSet<String>,
    table: &'a CostTable,
    stop: F,
    cheapest: u64,
    cap: usize,
    parents: Vec<(String, u64)>,
    next: usize,
    /// The edit-1 words at their lowest cost so far; a child that is one of them lowers it instead of being a candidate.
    one: HashMap<String, u64>,
    /// Edit-2 words not yet handed out, at their lowest cost so far.
    pending: HashMap<String, u64>,
    heap: BinaryHeap<Reverse<(u64, String)>>,
    /// Handed out, so a later and dearer derivation is not offered again.
    given: HashSet<String>,
    capped: bool,
    stopped: bool,
    done: bool,
}

impl<'a, F: FnMut() -> bool> CostedStream<'a, F> {
    /// `one` is the edit-1 pool with its costs; `stop` is asked before each parent is expanded.
    pub(crate) fn new(
        one: HashMap<String, u64>,
        (alphabet, seen, table): (&'a Alphabet, &'a HashSet<String>, &'a CostTable),
        cap: usize,
        stop: F,
    ) -> Self {
        let mut parents: Vec<(String, u64)> = one.iter().map(|(w, c)| (w.clone(), *c)).collect();
        parents.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        Self {
            alphabet,
            seen,
            table,
            stop,
            cheapest: table.cheapest_edit(),
            cap,
            parents,
            next: 0,
            one,
            pending: HashMap::new(),
            heap: BinaryHeap::new(),
            given: HashSet::new(),
            capped: false,
            stopped: false,
            done: false,
        }
    }

    /// The edit-2 list was cut to the cheapest `cap`.
    pub(crate) fn capped(&self) -> bool {
        self.capped
    }

    /// `stop` ended generation early.
    pub(crate) fn stopped(&self) -> bool {
        self.stopped
    }

    /// The lowest cost found so far for an edit-1 word, with any two-edit path expanded yet.
    pub(crate) fn edit1_cost(&self, word: &str) -> Option<u64> {
        self.one.get(word).copied()
    }

    /// Expands every parent that could still make a child cheaper than `cost`, so an edit-1 word costing `cost` has its final cost. `false` when `stop` cut it short.
    pub(crate) fn settle_below(&mut self, cost: u64) -> bool {
        while self
            .parents
            .get(self.next)
            .is_some_and(|(_, base)| base + self.cheapest < cost)
        {
            if !self.expand() {
                return false;
            }
        }
        true
    }

    /// Expands the next parent; `false` when `stop` says to end.
    fn expand(&mut self) -> bool {
        if (self.stop)() {
            self.stopped = true;
            self.done = true;
            return false;
        }
        let (parent, base) = self.parents[self.next].clone();
        self.next += 1;
        let row = units(&parent);
        let (seen, table) = (self.seen, self.table);
        let (one, pending, heap, given) = (
            &mut self.one,
            &mut self.pending,
            &mut self.heap,
            &self.given,
        );
        edit1_with(&row, self.alphabet, &mut |w, op| {
            let cost = base + table.cost(op);
            if seen.contains(&w) || given.contains(&w) {
                return;
            }
            if let Some(best) = one.get_mut(&w) {
                *best = (*best).min(cost);
            } else if pending.get(&w).is_none_or(|held| cost < *held) {
                pending.insert(w.clone(), cost);
                heap.push(Reverse((cost, w)));
            }
        });
        true
    }

    /// The cheapest pending word, dropping heap entries a lower cost has replaced.
    fn cheapest_pending(&mut self) -> Option<(u64, &String)> {
        while let Some(Reverse((cost, word))) = self.heap.peek() {
            if self.pending.get(word) == Some(cost) {
                break;
            }
            self.heap.pop();
        }
        self.heap.peek().map(|Reverse((cost, word))| (*cost, word))
    }
}

impl<F: FnMut() -> bool> Iterator for CostedStream<'_, F> {
    type Item = Candidate;

    fn next(&mut self) -> Option<Candidate> {
        loop {
            if self.done {
                return None;
            }
            let floor = self
                .parents
                .get(self.next)
                .map_or(u64::MAX, |(_, base)| base + self.cheapest);
            let final_cost = self
                .cheapest_pending()
                .map(|(c, _)| c)
                .filter(|c| *c < floor);
            let Some(cost) = final_cost else {
                if self.next >= self.parents.len() {
                    self.done = true;
                    return None;
                }
                self.expand();
                continue;
            };
            if self.given.len() >= self.cap {
                // The cap is full; one more distinct word means the list was cut.
                self.capped = true;
                self.done = true;
                return None;
            }
            let Reverse((_, word)) = self.heap.pop().expect("peeked");
            self.pending.remove(&word);
            self.given.insert(word.clone());
            return Some(Candidate {
                word,
                kind: Kind::Edit,
                edits: 2,
                cost,
            });
        }
    }
}
