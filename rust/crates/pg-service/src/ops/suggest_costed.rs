//! `suggest` with a `costTable`: edit-1 verified to the end before edit-2 is made, and what that keeps exact.

use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::{pool_cut_reason, Costing, Search};
use crate::candidates::{self, Alphabet, Candidate};

impl Search<'_> {
    /// The costed tiers after tier 0: edit-1 verified to the end and kept, then edit-2 inside the time left. Edit-1 is made from its own pool so a slow edit-2 generation cannot cost it its time.
    pub(super) fn run_costed(
        &mut self,
        (word, alphabet, seen): (&str, &Alphabet, &HashSet<String>),
        (costing, max_edits): (&Costing, u64),
        generation_cut: &mut dyn FnMut(u64) -> bool,
    ) {
        let limits = |edits: u8| candidates::CostLimits {
            max_cost: costing.max_cost,
            max_edits: edits,
            cap: costing.pool_cap,
        };
        let split = max_edits >= 2 && costing.max_cost.is_none();
        let (bounds, started_ends) = (self.bounds, self.started + self.timeout / 2);
        let first = candidates::costed(
            word,
            alphabet,
            seen,
            &costing.table,
            limits(if split { 1 } else { max_edits as u8 }),
            // Edit-1 alone is cheap and whole; with edit-2 in the same pool, its generation keeps the request's deadline and cancel.
            &mut || {
                !split
                    && (bounds.is_cancelled()
                        || Instant::now() >= started_ends
                        || generation_cut(0))
            },
        );
        let one: HashMap<String, u64> = if split {
            first
                .candidates
                .iter()
                .map(|c| (c.word.clone(), c.cost))
                .collect()
        } else {
            HashMap::new()
        };
        let (edit1, edit2): (Vec<Candidate>, Vec<Candidate>) = if split {
            (first.candidates, Vec::new())
        } else {
            self.note_pool(&first);
            first.candidates.into_iter().partition(|c| c.edits == 1)
        };
        if !split {
            if !self.run_tier(edit1.into_iter(), !edit2.is_empty()) || edit2.is_empty() {
                return;
            }
            self.ball_screen(word, alphabet, 2, Duration::MAX);
            self.run_tier(edit2.into_iter(), false);
            return;
        }
        // A two-edit path can lower an edit-1 word's cost, so the order is final only once edit-2 is made; a stop at `max` before then is safe only below twice the cheapest edit.
        self.settle = Some(2 * costing.table.cheapest_edit());
        let went_on = self.run_tier(edit1.into_iter(), true);
        self.settle = None;
        if !went_on {
            self.found.truncate(self.max);
            return;
        }
        if self.found.len() >= self.max {
            // Edit-1 alone fills the list: its order and the `max` cut need every edit-1 cost final, so the pool is made whole.
            self.settled_pool(word, alphabet, seen, (costing, max_edits), generation_cut);
            return;
        }
        let (verified, started_ends) = (self.verified, self.started + self.timeout);
        let bounds = self.bounds;
        let mut stream = candidates::CostedStream::new(
            one,
            (alphabet, seen, &costing.table),
            costing.pool_cap,
            || bounds.is_cancelled() || Instant::now() >= started_ends || generation_cut(verified),
        );
        self.ball_screen(word, alphabet, 2, Duration::MAX);
        self.run_tier(stream.by_ref(), false);
        self.settle_edit1_costs(&mut stream);
        self.note_pool_cut(stream.capped(), stream.stopped());
    }

    /// Edit-1 and edit-2 in one pool, as the whole pool decides the edit-1 cut; edit-2 is verified only if edit-1 leaves room.
    fn settled_pool(
        &mut self,
        word: &str,
        alphabet: &Alphabet,
        seen: &HashSet<String>,
        (costing, max_edits): (&Costing, u64),
        generation_cut: &mut dyn FnMut(u64) -> bool,
    ) {
        let (bounds, generation_ends, verified) = (
            self.bounds,
            Instant::now() + self.remaining() / 2,
            self.verified,
        );
        let pool = candidates::costed(
            word,
            alphabet,
            seen,
            &costing.table,
            candidates::CostLimits {
                max_cost: costing.max_cost,
                max_edits: max_edits as u8,
                cap: costing.pool_cap,
            },
            &mut || {
                bounds.is_cancelled()
                    || Instant::now() >= generation_ends
                    || generation_cut(verified)
            },
        );
        self.note_pool(&pool);
        let (edit1, edit2): (Vec<Candidate>, Vec<Candidate>) =
            pool.candidates.into_iter().partition(|c| c.edits == 1);
        if self.settle_edit1(&edit1, !edit2.is_empty()) || edit2.is_empty() {
            return;
        }
        self.ball_screen(word, alphabet, 2, Duration::MAX);
        self.run_tier(edit2.into_iter(), false);
    }

    /// Gives the edit-1 answers the cost a two-edit path leaves them and puts them in that order. A word at or under twice the cheapest edit cannot be undercut, so the stream is only run on for a dearer one.
    fn settle_edit1_costs<F: FnMut() -> bool>(
        &mut self,
        stream: &mut candidates::CostedStream<'_, F>,
    ) {
        let Some(start) = self.found.iter().position(|s| s.edits == 1) else {
            return;
        };
        let end = start
            + self.found[start..]
                .iter()
                .take_while(|s| s.edits == 1)
                .count();
        let nfd = |word: &str| -> String { word.nfd().collect() };
        if let Some(dearest) = self.found[start..end].iter().map(|s| s.cost_units).max() {
            stream.settle_below(dearest);
        }
        for s in &mut self.found[start..end] {
            if let Some(c) = stream.edit1_cost(&nfd(&s.word)) {
                s.cost_units = c;
            }
        }
        self.found[start..end].sort_by_cached_key(|a| (a.cost_units, nfd(&a.word)));
    }

    fn note_pool(&mut self, pool: &candidates::CostedPool) {
        self.note_pool_cut(pool.capped, pool.stopped);
    }

    fn note_pool_cut(&mut self, capped: bool, stopped: bool) {
        if capped {
            self.note("cost_candidates_capped".to_string());
        }
        if stopped {
            self.note("cost_generation_stopped".to_string());
        }
        self.pool_cut = pool_cut_reason(capped, stopped, self.bounds.is_cancelled());
    }

    /// Puts the edit-1 suggestions in the order the finished pool gives them, with its costs, and cuts them to `max`. `true` when `max` is reached with candidates left.
    fn settle_edit1(&mut self, pool: &[Candidate], edit2_left: bool) -> bool {
        let Some(start) = self.found.iter().position(|s| s.edits == 1) else {
            return false;
        };
        let nfd = |word: &str| -> String { word.nfd().collect() };
        let cost: HashMap<String, u64> = pool.iter().map(|c| (c.word.clone(), c.cost)).collect();
        let mut tail = self.found.split_off(start);
        for s in &mut tail {
            if let Some(&c) = cost.get(&nfd(&s.word)) {
                s.cost_units = c;
            }
        }
        tail.sort_by_key(|a| (a.cost_units, nfd(&a.word)));
        let room = self.max.saturating_sub(start);
        let more = if tail.len() > room {
            tail.truncate(room);
            true
        } else if tail.len() == room {
            let kept: HashSet<String> = tail.iter().map(|s| nfd(&s.word)).collect();
            let at = pool.iter().rposition(|c| kept.contains(&c.word));
            at.is_some_and(|at| at + 1 < pool.len()) || edit2_left
        } else {
            false
        };
        self.found.extend(tail);
        self.more_after_full |= more;
        more
    }
}
