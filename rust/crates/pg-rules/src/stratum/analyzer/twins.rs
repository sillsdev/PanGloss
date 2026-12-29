//! Allomorph twins in a template battery: replay of the first twin's search for the others.

use super::{StratumAnalyzer, WordSink};
use crate::battery::BatteryWord;
use crate::stratum::WordBudget;
use crate::trail::{Trail, TrailStep};
use crate::word::bytes::estimate_word_bytes;
use crate::word::Word;
use rustc_hash::FxHashMap;
use std::cell::Cell;

thread_local! {
    static DISABLED: Cell<bool> = const { Cell::new(false) };
}

/// Run searches without replaying twins, for tests that hold replay to the search it replaces.
#[cfg(test)]
pub(crate) fn test_disable(disabled: bool) {
    DISABLED.with(|value| value.set(disabled));
}

#[cfg(test)]
thread_local! {
    static PLANTED: Cell<bool> = const { Cell::new(false) };
    static WEAKENED: Cell<u8> = const { Cell::new(0) };
    static REFUSED: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
}

/// How many first twins each guard clause (`guard` bit order: dedup, capped) has kept from being replayed since the last call, and how many replays ran.
#[cfg(test)]
pub(crate) fn test_take_guard_counts() -> [usize; 3] {
    REFUSED.with(|value| value.replace([0; 3]))
}

#[cfg(test)]
pub(crate) fn count_guard(slot: usize) {
    REFUSED.with(|value| {
        let mut counts = value.get();
        counts[slot] += 1;
        value.set(counts);
    });
}

#[cfg(not(test))]
pub(crate) fn count_guard(_slot: usize) {}

/// Plant a defect for the negative control: every cascade result then counts as a twin of every other.
#[cfg(test)]
pub(crate) fn test_plant_twin_defect(planted: bool) {
    PLANTED.with(|value| value.set(planted));
}

#[cfg(test)]
fn planted() -> bool {
    PLANTED.with(Cell::get)
}

#[cfg(not(test))]
fn planted() -> bool {
    false
}

/// A clause of the cascade replay's guard, for the tests that weaken one to see the replay go wrong.
pub(crate) mod guard {
    /// A first twin whose recursion had an add that deduplicated away is replayed.
    pub const DEDUP: u8 = 1;
    /// A first twin whose recursion ran into a cap or a refused memory charge is replayed.
    pub const CAPPED: u8 = 2;
    /// A replay is not charged its work units.
    pub const FREE: u8 = 4;
}

/// Weaken the guard clauses named by the `guard` bits (none by default).
#[cfg(test)]
pub(crate) fn test_weaken_guard(bits: u8) {
    WEAKENED.with(|value| value.set(bits));
}

/// Whether guard clause `bit` is weakened; never outside tests.
#[cfg(test)]
pub(crate) fn weakened(bit: u8) -> bool {
    WEAKENED.with(|value| value.get() & bit != 0)
}

#[cfg(not(test))]
pub(crate) fn weakened(_bit: u8) -> bool {
    false
}

fn disabled() -> bool {
    cfg!(test) && DISABLED.with(Cell::get)
}

/// A glibc heap chunk for a request of `bytes`.
fn chunk(bytes: usize) -> usize {
    if bytes == 0 {
        0
    } else {
        ((bytes + 8 + 15) & !15).max(32)
    }
}

struct Entry {
    word: Word,
    steps: Vec<TrailStep>,
}

/// What one twin pushed, kept to be replayed for the others of its class; its accounted bytes are held against the word's `twin_reserve`.
pub struct TwinLog<'b> {
    budget: &'b WordBudget,
    base: Trail,
    entries: Vec<Entry>,
    buffer: usize,
    held: usize,
    ok: bool,
}

impl<'b> TwinLog<'b> {
    pub fn new(budget: &'b WordBudget, base: Trail) -> Self {
        TwinLog {
            budget,
            base,
            entries: Vec::new(),
            buffer: 0,
            held: 0,
            ok: true,
        }
    }

    fn reserve(&mut self, bytes: usize) -> bool {
        if self.budget.twin_reserve(bytes) {
            self.held += bytes;
            true
        } else {
            false
        }
    }

    fn give_back(&mut self, bytes: usize) {
        self.budget.twin_release(bytes);
        self.held -= bytes;
    }

    /// Keep a copy of `w` with its trail steps past the log's base trail; a word that cannot be kept ends the log.
    pub fn push(&mut self, w: &Word) {
        if !self.ok {
            return;
        }
        let Some(steps) = w.trail.steps_since(&self.base) else {
            self.ok = false;
            return;
        };
        let mut word = w.clone();
        word.trail = Trail::default();
        let passed_over: usize = word
            .morphs
            .iter()
            .map(|m| {
                chunk(
                    m.passed_over
                        .as_ref()
                        .map_or(0, |p| std::mem::size_of_val(&**p)),
                )
            })
            .sum();
        let own = estimate_word_bytes(&word)
            + passed_over
            + chunk(steps.capacity() * std::mem::size_of::<TrailStep>());
        if self.entries.len() == self.entries.capacity() {
            let capacity = (self.entries.capacity() * 2).max(4);
            let buffer = chunk(capacity * std::mem::size_of::<Entry>());
            // The old buffer and the new one coexist while the vector grows.
            if !self.reserve(buffer) {
                self.fail();
                return;
            }
            self.entries.reserve_exact(capacity - self.entries.len());
            let old = std::mem::replace(&mut self.buffer, buffer);
            self.give_back(old);
        }
        if !self.reserve(own) {
            self.fail();
            return;
        }
        self.entries.push(Entry { word, steps });
    }

    /// Whether every word pushed so far is kept.
    pub fn is_whole(&self) -> bool {
        self.ok
    }

    fn fail(&mut self) {
        self.ok = false;
        self.entries = Vec::new();
        let held = self.held;
        self.give_back(held);
        self.buffer = 0;
    }
}

impl Drop for TwinLog<'_> {
    fn drop(&mut self) {
        let held = self.held;
        self.budget.twin_release(held);
    }
}

enum State<'b> {
    /// No twin of the class has run yet.
    Fresh,
    Ready {
        log: TwinLog<'b>,
        charge: usize,
    },
    /// Its log could not be kept or the first twin was stopped.
    Dead,
}

/// The classes of a battery's twins, by battery position.
///
/// Twins are battery words that differ only in the allomorph ids of their trail's slots. The search below a twin gives the first twin's words with the twin's own trail, so later twins replay a log of what the first pushed, charged `1 + words` units and never more than the first's search cost.
/// The log is bounded in real heap bytes, lives while its battery's loop runs and is dropped when the first run was stopped.
/// Under an observer the twin searches for real with its reservations suspended, bounded to a multiple of the work cap.
pub(crate) struct Twins<'b> {
    of: Vec<Option<usize>>,
    states: Vec<State<'b>>,
}

impl<'b> Twins<'b> {
    /// The twin classes of `batch`; a class of one word is no class.
    pub(super) fn of(
        batch: &[BatteryWord],
        cooc: Option<&crate::exclude_anywhere::ExcludeAnywhereIndex>,
    ) -> Option<Self> {
        if batch.len() < 2 || disabled() {
            return None;
        }
        let mut by_hash: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        // (position of the first member, members)
        let mut classes: Vec<(usize, usize)> = Vec::new();
        let mut of = vec![None; batch.len()];
        for (at, word) in batch.iter().enumerate() {
            let Some(delta) = word.as_delta() else {
                continue;
            };
            let candidates = by_hash.entry(delta.twin_hash_with_cooc(cooc)).or_default();
            let found = candidates.iter().copied().find(|&class| {
                batch[classes[class].0]
                    .as_delta()
                    .is_some_and(|first| delta.is_twin_of_with_cooc(first, cooc))
            });
            let class = found.unwrap_or_else(|| {
                classes.push((at, 0));
                candidates.push(classes.len() - 1);
                classes.len() - 1
            });
            classes[class].1 += 1;
            of[at] = Some(class);
        }
        if classes.iter().all(|&(_, members)| members < 2) {
            return None;
        }
        for class in &mut of {
            if class.is_some_and(|c| classes[c].1 < 2) {
                *class = None;
            }
        }
        let states = classes.iter().map(|_| State::Fresh).collect();
        Some(Twins { of, states })
    }
}

/// What to do about one battery word.
impl<'g, 'f, 'r, 'c, 'b, 't> StratumAnalyzer<'g, 'f, 'r, 'c, 'b, 't> {
    /// Whether an observer must see every event of the real search.
    pub(in crate::stratum) fn observed(&self) -> bool {
        self.stats.is_some()
            || !matches!(self.trace_mode, crate::trace::TraceMode::Off)
            || super::frontier_profile::enabled()
    }

    /// Run battery word `t` (the `at`th), replaying its class's first twin when it has one. Returns false when the work stopped before the twin was done.
    pub(super) fn run_battery_word(
        &self,
        twins: &mut Option<Twins<'b>>,
        at: usize,
        t: &Word,
        changed: bool,
        sink: &mut WordSink<'_>,
    ) -> bool {
        let Some(twins) = twins.as_mut() else {
            self.run_member(t, changed, sink);
            return true;
        };
        let Some(class) = twins.of[at] else {
            self.run_member(t, changed, sink);
            return true;
        };
        match &twins.states[class] {
            State::Dead => {
                self.run_member(t, changed, sink);
                true
            }
            State::Fresh => {
                let spent = self.budget.work_steps();
                let mut log = TwinLog::new(self.budget, t.trail.clone());
                {
                    let remaining = sink.remaining;
                    let mut tap = |w: Word| {
                        log.push(&w);
                        sink.push(w);
                    };
                    let mut tapped = WordSink {
                        push: &mut tap,
                        remaining,
                    };
                    self.run_member(t, changed, &mut tapped);
                }
                let complete = log.is_whole()
                    && !sink.done()
                    && !self.over_budget()
                    && !self.budget.word_capped()
                    && !pg_fst::work::stopped();
                twins.states[class] = if complete {
                    let charge = (1 + log.entries.len()).min(self.budget.work_steps() - spent);
                    State::Ready { log, charge }
                } else {
                    State::Dead
                };
                true
            }
            State::Ready { log, charge } => {
                let mut charged = 0u64;
                for _ in 0..*charge {
                    if !pg_fst::work::consume() {
                        if crate::branch_census::enabled() {
                            crate::branch_census::record_twin_replay(charged);
                        }
                        self.cut(t);
                        return false;
                    }
                    charged += 1;
                }
                if crate::branch_census::enabled() {
                    crate::branch_census::record_twin_replay(charged);
                }
                if self.observed() {
                    let _free =
                        pg_fst::work::active_budget().map(|budget| budget.suspend_counted());
                    self.run_member(t, changed, sink);
                } else {
                    for entry in &log.entries {
                        if sink.done() {
                            break;
                        }
                        let mut word = entry.word.clone();
                        word.trail = t.trail.clone();
                        word.trail.push_steps(&entry.steps);
                        sink.push(word);
                    }
                }
                true
            }
        }
    }
}

/// How a free-rule cascade replays twins: the budget that holds its logs, whether an observer must see every event, and any allomorph `Exclude + Anywhere` index.
#[derive(Clone, Copy)]
pub(crate) struct CascadeTwins<'b> {
    pub budget: &'b WordBudget,
    pub observed: bool,
    pub cooc: Option<&'b crate::exclude_anywhere::ExcludeAnywhereIndex>,
}

/// What to do about one twin class of a cascade group.
pub(crate) enum CascadeState {
    Fresh,
    Ready {
        /// The first twin's result trail, the base of what its recursion added.
        base: Trail,
        /// What the first twin's recursion put in the accumulator, as a range of its items.
        items: std::ops::Range<usize>,
        charge: usize,
        steps: usize,
    },
    Dead,
}

/// The twin classes among the results of one `apply_rule(i, input)` call.
///
/// Results of one call are twins when they differ only in the allomorph ids of their trails' slots (the battery's rule, `DeltaWord::is_twin_of`, taken against the shared input). What the cascade adds below a twin is what it adds below the first twin, under the twin's own trail, so later twins replay the first's items from the accumulator; see exception 5.
pub(crate) struct CascadeGroup {
    pub(crate) of: Vec<Option<usize>>,
    pub(crate) states: Vec<CascadeState>,
}

impl CascadeTwins<'_> {
    /// The twin classes of `results`; a class of one is no class, and `None` when nothing is a twin.
    pub(crate) fn group<T: 'static>(&self, input: &T, results: &[T]) -> Option<CascadeGroup> {
        use std::any::Any;
        if results.len() < 2 || disabled() {
            return None;
        }
        let input = (input as &dyn Any).downcast_ref::<Word>()?;
        let deltas: Vec<Option<crate::battery::DeltaWord>> = results
            .iter()
            .map(|r| {
                (r as &dyn Any)
                    .downcast_ref::<Word>()
                    .and_then(|w| crate::battery::DeltaWord::of(w, input))
            })
            .collect();
        let mut by_hash: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        let mut classes: Vec<(usize, usize)> = Vec::new();
        let mut of = vec![None; results.len()];
        for (at, delta) in deltas.iter().enumerate() {
            let Some(delta) = delta else { continue };
            let hash = if planted() {
                0
            } else {
                delta.twin_hash_with_cooc(self.cooc)
            };
            let candidates = by_hash.entry(hash).or_default();
            let found = candidates.iter().copied().find(|&class| {
                deltas[classes[class].0]
                    .as_ref()
                    .is_some_and(|first| planted() || delta.is_twin_of_with_cooc(first, self.cooc))
            });
            let class = found.unwrap_or_else(|| {
                classes.push((at, 0));
                candidates.push(classes.len() - 1);
                classes.len() - 1
            });
            classes[class].1 += 1;
            of[at] = Some(class);
        }
        if classes.iter().all(|&(_, members)| members < 2) {
            return None;
        }
        for class in &mut of {
            if class.is_some_and(|c| classes[c].1 < 2) {
                *class = None;
            }
        }
        let states = classes.iter().map(|_| CascadeState::Fresh).collect();
        Some(CascadeGroup { of, states })
    }
}
