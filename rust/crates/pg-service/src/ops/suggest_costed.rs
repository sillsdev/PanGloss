//! `suggest` with a `costTable`: edit-1 verified to the end before edit-2 is made, and what that keeps exact.

use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::{pool_cut_reason, Costing, Search, SuggestionKind};
use crate::candidates::{self, Alphabet, Candidate};
use crate::StopReason;

impl Search<'_> {
    /// The costed tiers after tier 0: edit-1 verified to the end and kept, then edit-2 inside the time left. Edit-1 is made from its own pool so a slow edit-2 generation cannot cost it its time.
    pub(super) fn run_costed(
        &mut self,
        (word, alphabet, seen): (&str, &Alphabet, &HashSet<String>),
        (costing, max_edits): (&Costing, u64),
        generation_cut: &mut dyn FnMut(u64) -> bool,
    ) {
        let work = self.work;
        let limits = |edits: u8| candidates::CostLimits {
            max_cost: costing.max_cost,
            max_edits: edits,
            cap: costing.pool_cap,
            work,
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
        let (edit1, edit2): (Vec<Candidate>, Vec<Candidate>) = if split {
            self.made += first.generated;
            (first.candidates, Vec::new())
        } else {
            self.note_pool(&first);
            first.candidates.into_iter().partition(|c| c.edits == 1)
        };
        if !split {
            self.stage_now = 1;
            if !self.run_tier(edit1.into_iter(), !edit2.is_empty())
                || edit2.is_empty()
                || self.done_before(2, true)
            {
                return;
            }
            self.ball_screen(word, alphabet, 2, Duration::MAX);
            self.run_tier(edit2.into_iter(), false);
            return;
        }
        // A two-edit path can lower an edit-1 word's cost, so the order is final only once edit-2 is made; a stop at `max` before then is safe only below twice the cheapest edit.
        self.settle = Some(2 * costing.table.cheapest_edit());
        self.stage_now = 1;
        let went_on = self.run_tier(edit1.into_iter(), true);
        self.settle = None;
        if !went_on {
            self.found.truncate(self.max);
            return;
        }
        let (bounds, generation_ends, verified) = (
            self.bounds,
            Instant::now() + self.remaining() / 2,
            self.verified,
        );
        let first_made = self.made;
        let pool = candidates::costed(
            word,
            alphabet,
            seen,
            &costing.table,
            limits(max_edits as u8),
            &mut || {
                bounds.is_cancelled()
                    || Instant::now() >= generation_ends
                    || generation_cut(verified)
            },
        );
        // The pool made edit-1 again; `made` already has it from the first pool.
        self.made = self.made.saturating_sub(first_made);
        self.note_pool(&pool);
        let (edit1, edit2): (Vec<Candidate>, Vec<Candidate>) =
            pool.candidates.into_iter().partition(|c| c.edits == 1);
        // Unless the weights keep the stages in order, a two-edit word may still rank among the first `max`, so edit-2 runs even with `max` edit-1 words in hand.
        let full = self.settle_edit1(&edit1, !edit2.is_empty());
        if (full && self.ordered) || edit2.is_empty() || self.done_before(2, true) {
            return;
        }
        self.ball_screen(word, alphabet, 2, Duration::MAX);
        self.run_tier(edit2.into_iter(), false);
    }

    fn note_pool(&mut self, pool: &candidates::CostedPool) {
        self.made += pool.generated;
        if pool.capped {
            self.note("cost_candidates_capped".to_string());
        }
        if pool.stopped {
            self.note("cost_generation_stopped".to_string());
        }
        self.pool_cut = if pool.work_stopped {
            Some(StopReason::WorkLimit)
        } else {
            pool_cut_reason(pool.capped, pool.stopped, self.bounds.is_cancelled())
        };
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
                s.base_cost_units = self.score(SuggestionKind::Edit, 1, c);
                s.cost_units = self.scored(SuggestionKind::Edit, 1, c, s.penalty_units);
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
