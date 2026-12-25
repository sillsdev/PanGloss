//! `suggest` with a `costTable`: edit-1 verified to the end before edit-2 is made, and lazy best-first edit-2.

use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::{pool_cut_reason, Costing, Search, SuggestionKind};
use crate::candidates::{self, Alphabet, Candidate};
use crate::ranking::{CandidateOrigin, SuggestFeatures};
use crate::StopReason;

impl Search<'_> {
    /// The costed tiers after tier 0: edit-1 verified first, then lazy best-first edit-2 inside the time left.
    pub(super) fn run_costed(
        &mut self,
        (word, alphabet, seen): (&str, &Alphabet, &HashSet<String>),
        (costing, max_edits): (&Costing, u64),
        generation_cut: &mut dyn FnMut(u64) -> bool,
    ) {
        if self.stop_now() {
            return;
        }
        let edit1 =
            candidates::costed_edit1(word, alphabet, seen, &costing.table, costing.max_cost);
        self.made += edit1.generated;
        let base_made = self.made;
        let cheapest = costing.table.cheapest_edit();
        let two_cheapest = 2u64.saturating_mul(cheapest);
        let can_edit2 = max_edits >= 2
            && !edit1.parents.is_empty()
            && costing.max_cost.is_none_or(|m| two_cheapest <= m);

        // A two-edit path can lower an edit-1 word's cost only when an edit-1 candidate costs more than twice the cheapest edit.
        let may_lower_edit1 = can_edit2 && edit1.max_one_cost > two_cheapest;
        self.settle = may_lower_edit1.then_some(two_cheapest);
        self.stage_now = 1;
        let went_on = self.run_tier(edit1.candidates.iter().cloned(), can_edit2);
        self.settle = None;
        if !went_on {
            self.scorer.sort_suggest(&mut self.found);
            self.found.truncate(self.max);
            return;
        }
        if !can_edit2 {
            return;
        }

        let (bounds, deadline, verified) =
            (self.bounds, self.started + self.timeout, self.verified);
        let mut stop =
            || bounds.is_cancelled() || Instant::now() >= deadline || generation_cut(verified);
        let mut tier2 = candidates::CostedTier2::new(
            alphabet,
            &costing.table,
            seen,
            edit1.one,
            edit1.parents,
            costing.max_cost,
            costing.pool_cap,
            self.work,
            &mut stop,
        );

        // Expand only the parents cheap enough to undercut an accepted edit-1 word or bring an over-`maxCost` edit-1 word into budget.
        let max_found_raw = self.max_edit1_raw(&tier2);
        let settle_bound = match (max_found_raw, costing.max_cost) {
            (Some(r), Some(m)) if tier2.has_unverified_one() => Some(r.max(m.saturating_add(1))),
            (None, Some(m)) if tier2.has_unverified_one() => Some(m.saturating_add(1)),
            (Some(r), _) if r > two_cheapest => Some(r),
            _ => None,
        };
        if let Some(bound) = settle_bound {
            tier2.settle_below(bound);
        }
        let mut promoted = tier2.take_promoted();
        if !promoted.is_empty() {
            self.apply_lowered_edit1(&tier2.lowered);
            let mut skipped_promoted = false;
            if self.policy.stages_strictly_ordered
                && !self.policy.has_dynamic_signals
                && self.found.len() >= self.max
            {
                if let Some(kth_raw) = self
                    .found
                    .get(self.max - 1)
                    .filter(|s| s.edits == 1)
                    .and_then(|s| tier2.one_cost(&s.word.nfd().collect::<String>()))
                {
                    let keep = promoted.partition_point(|c| c.cost <= kth_raw);
                    if keep < promoted.len() {
                        promoted.truncate(keep);
                        skipped_promoted = true;
                    }
                }
            }
            if skipped_promoted {
                self.more_after_full = true;
            }
            if !promoted.is_empty() {
                // Verify promoted edit-1 words without stopping mid-list on `may_stop`, then sort before any truncation.
                self.settle = Some(0);
                let ok = self.run_tier(promoted.into_iter(), true);
                self.settle = None;
                if !ok {
                    if self.policy.stages_strictly_ordered {
                        self.sort_edit1_found();
                    } else {
                        self.scorer.sort_suggest(&mut self.found);
                    }
                    if self.found.len() > self.max {
                        self.found.truncate(self.max);
                        self.more_after_full = true;
                    }
                    self.made = base_made + tier2.generated;
                    self.note_tier2(&tier2);
                    return;
                }
            }
        }

        // Unless the weights keep the stages in order, a two-edit word may still rank among the first `max`, so edit-2 runs even with `max` edit-1 words in hand.
        let full = self.settle_edit1(&edit1.candidates, &mut tier2);
        if (full && self.policy.stages_strictly_ordered)
            || self.done_before(2, true)
            || !tier2.peek_has_next()
        {
            self.made = base_made + tier2.generated;
            self.note_tier2(&tier2);
            return;
        }
        self.ball_screen(word, alphabet, 2, Duration::MAX);
        self.run_tier(tier2.by_ref(), false);
        self.made = base_made + tier2.generated;
        self.note_tier2(&tier2);
    }

    fn max_edit1_raw(&self, tier2: &candidates::CostedTier2<'_>) -> Option<u64> {
        self.found
            .iter()
            .filter(|s| s.edits == 1)
            .filter_map(|s| {
                let nfd: String = s.word.nfd().collect();
                tier2.one_cost(&nfd)
            })
            .max()
    }

    fn apply_lowered_edit1(&mut self, lowered: &HashMap<String, u64>) {
        if lowered.is_empty() {
            return;
        }
        let Some(start) = self.found.iter().position(|s| s.edits == 1) else {
            return;
        };
        let nfd = |word: &str| -> String { word.nfd().collect() };
        let swapped = !self.swaps.is_empty();
        let mut tail = self.found.split_off(start);
        for s in &mut tail {
            if let Some(&c) = lowered.get(&nfd(&s.word)) {
                let score = self.scorer.rescore_suggest_with_penalty(
                    &SuggestFeatures {
                        word: &s.word,
                        kind: SuggestionKind::Edit,
                        edits: 1,
                        raw_edit_cost_units: c,
                        script_swapped: swapped,
                        origin: CandidateOrigin::Grammar,
                        readings: &[],
                    },
                    s.penalty_units,
                    self.signals,
                );
                s.base_cost_units = score.base_cost_units;
                s.cost_units = score.cost_units;
            }
        }
        self.scorer.sort_costed_edit1(&mut tail);
        self.found.extend(tail);
    }

    fn sort_edit1_found(&mut self) {
        let Some(start) = self.found.iter().position(|s| s.edits == 1) else {
            return;
        };
        let mut tail = self.found.split_off(start);
        self.scorer.sort_costed_edit1(&mut tail);
        self.found.extend(tail);
    }

    fn note_tier2(&mut self, tier2: &candidates::CostedTier2<'_>) {
        if tier2.capped {
            self.note("cost_candidates_capped".to_string());
        }
        if tier2.stopped {
            self.note("cost_generation_stopped".to_string());
        }
        self.pool_cut = if tier2.work_stopped {
            Some(StopReason::WorkLimit)
        } else {
            pool_cut_reason(tier2.capped, tier2.stopped, self.bounds.is_cancelled())
        };
    }

    /// Puts the edit-1 suggestions in the settled order with lowered costs, and cuts them to `max` when stages are strictly ordered. `true` when `max` is reached with candidates left.
    fn settle_edit1(
        &mut self,
        edit1: &[Candidate],
        tier2: &mut candidates::CostedTier2<'_>,
    ) -> bool {
        let Some(start) = self.found.iter().position(|s| s.edits == 1) else {
            return false;
        };
        let nfd = |word: &str| -> String { word.nfd().collect() };
        let swapped = !self.swaps.is_empty();
        let mut tail = self.found.split_off(start);
        if !tier2.lowered.is_empty() || self.policy.has_dynamic_signals {
            for s in &mut tail {
                if let Some(&c) = tier2.lowered.get(&nfd(&s.word)) {
                    let score = self.scorer.rescore_suggest_with_penalty(
                        &SuggestFeatures {
                            word: &s.word,
                            kind: SuggestionKind::Edit,
                            edits: 1,
                            raw_edit_cost_units: c,
                            script_swapped: swapped,
                            origin: CandidateOrigin::Grammar,
                            readings: &[],
                        },
                        s.penalty_units,
                        self.signals,
                    );
                    s.base_cost_units = score.base_cost_units;
                    s.cost_units = score.cost_units;
                }
            }
            self.scorer.sort_costed_edit1(&mut tail);
        }
        if !self.policy.stages_strictly_ordered {
            self.found.extend(tail);
            return false;
        }
        let room = self.max.saturating_sub(start);
        let more = if tail.len() > room {
            tail.truncate(room);
            true
        } else if tail.len() == room {
            let kept: HashSet<String> = tail.iter().map(|s| nfd(&s.word)).collect();
            let more_edit1 = if tier2.lowered.is_empty() {
                edit1
                    .iter()
                    .rposition(|c| kept.contains(&c.word))
                    .is_some_and(|at| at + 1 < edit1.len())
            } else {
                let settled = tier2.settled_edit1_order();
                settled
                    .iter()
                    .rposition(|(_, w)| kept.contains(*w))
                    .is_some_and(|at| at + 1 < settled.len())
            };
            more_edit1 || tier2.peek_has_next()
        } else {
            false
        };
        self.found.extend(tail);
        self.more_after_full |= more;
        more
    }
}
