//! Edit-2 ball survivor verification and uncosted edit-2 orchestration for `suggest`.

use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;

use super::root_ngram::RootNgramRun;
use super::Search;
use crate::candidates::{Alphabet, Candidate, Kind, Tier2};
use crate::cost_table;
use crate::ops::suggest_budget::SuggestStage;
use crate::StopReason;

impl<'a> Search<'a> {
    /// Runs uncosted edit-2 via the ball filter when available, or structured d=2 then root n-gram then `Tier2` when ball-limited.
    pub(super) fn run_uncosted_edit2(
        &mut self,
        word: &str,
        alphabet: &Alphabet,
        edit1: &[String],
        seen: &mut HashSet<String>,
        as_edit2: impl Fn(String) -> Candidate,
    ) {
        self.budget_stage = SuggestStage::Edit2;
        self.ball_screen(word, alphabet, 2, self.edit2_ball_limit());
        if let Some(filter) = self.ball.take() {
            self.run_ball_edit2(&filter, seen);
            return;
        }
        if self.stop.is_some() {
            return;
        }
        self.run_uncosted_fallback_edit2(word, alphabet, edit1, seen, as_edit2);
    }

    /// Runs the uncosted edit-2 fallback after `ball_screen` produced no filter.
    pub(super) fn run_uncosted_fallback_edit2(
        &mut self,
        word: &str,
        alphabet: &Alphabet,
        edit1: &[String],
        seen: &mut HashSet<String>,
        as_edit2: impl Fn(String) -> Candidate,
    ) {
        if self.ball_limited {
            if !self.run_structured_d2(word, alphabet, seen, None, true) {
                return;
            }
            let locale = super::casing_locale(self.bounds.text_policy(), self.language.as_deref())
                .map(str::to_string);
            let rn = self.maybe_run_root_ngram_deferred(
                (word, locale.as_deref(), seen),
                self.requested_max_edits,
                None,
                true,
                true,
            );
            if rn.stopped || rn.filled {
                self.finish_deferred_root_ngram(rn, false);
                return;
            }
            let exhausted = self.run_tier(
                Tier2::new(edit1, alphabet, std::mem::take(seen)).map(as_edit2),
                false,
            );
            self.finish_deferred_root_ngram(
                rn,
                exhausted && self.stop.is_none() && !self.more_after_full,
            );
        } else {
            self.run_tier(
                Tier2::new(edit1, alphabet, std::mem::take(seen)).map(as_edit2),
                false,
            );
        }
    }

    /// Emits `root_ngram_capped` when a deferred root n-gram run was capped and the following edit-2 tier did not finish exhaustively.
    pub(super) fn finish_deferred_root_ngram(&mut self, run: RootNgramRun, tier2_complete: bool) {
        if run.capped && !tier2_complete {
            self.note("root_ngram_capped".to_string());
            if self.pool_cut.is_none() && !self.more_after_full {
                self.pool_cut = Some(StopReason::WorkLimit);
            }
        }
    }

    /// Verifies uncosted edit-2 ball survivors in deterministic prior-first NFD order without enumerating `Tier2`.
    pub(super) fn run_ball_edit2(
        &mut self,
        filter: &crate::screen::BallFilter,
        seen: &HashSet<String>,
    ) -> bool {
        let mut raw_survivors: Vec<&str> = Vec::new();
        for (idx, word) in filter.words().enumerate() {
            if idx % 256 == 0 && self.stop_now() {
                return false;
            }
            if !seen.contains(word) {
                raw_survivors.push(word);
            }
        }
        let (sorted, remaining_floors) =
            self.sort_prior_first(raw_survivors, |word| *word, |_| 2 * cost_table::UNIT);
        let candidates = sorted.into_iter().map(|word| Candidate {
            word: word.to_string(),
            kind: Kind::Edit,
            edits: 2,
            cost: 2 * cost_table::UNIT,
        });
        self.run_tier_with_floors(candidates, false, true, remaining_floors.as_deref(), None)
    }

    /// Reorders `items` by `(vouched desc, prior_hint desc, cost asc, word asc)` and returns stage-2 remaining floors when sound.
    pub(super) fn sort_prior_first<T>(
        &self,
        items: Vec<T>,
        word_of: impl Fn(&T) -> &str,
        cost_of: impl Fn(&T) -> u64,
    ) -> (Vec<T>, Option<Vec<u64>>) {
        let lists = self
            .signals
            .word_lists()
            .unwrap_or_else(|| self.bounds.lists());
        let marks = self
            .signals
            .spelling_marks()
            .unwrap_or_else(|| self.bounds.marks());
        let check_vouched = !lists.is_empty() || !marks.is_empty();
        let lang = self.language.as_deref();
        let mut saw_non_finite_hint = false;
        let mut keyed: Vec<(bool, f64, u64, T)> = items
            .into_iter()
            .map(|item| {
                let word = word_of(&item);
                let cost = cost_of(&item);
                let vouched = check_vouched
                    && (marks
                        .mark_of(lang, word, false, None)
                        .is_some_and(|(m, _)| {
                            matches!(m, crate::spelling_overlay::SpellingMark::Approved)
                        })
                        || lists
                            .lookup_with_locale(lang, word, false, None)
                            .is_some_and(|(l, _)| {
                                matches!(l, crate::held_word_lists::Listed::Accepted)
                            }));
                let word_nfc: std::borrow::Cow<'_, str> = if word.is_ascii() {
                    std::borrow::Cow::Borrowed(word)
                } else {
                    std::borrow::Cow::Owned(word.nfc().collect())
                };
                let raw_hint = self
                    .scorer
                    .surface_prior_hint(word_nfc.as_ref(), self.signals);
                if !raw_hint.is_finite() {
                    saw_non_finite_hint = true;
                }
                // Canonicalize NaN so non-finite unknown priors sort ahead of finite hints without losing total order.
                let hint = if raw_hint.is_nan() {
                    f64::NAN
                } else {
                    raw_hint
                };
                (vouched, hint, cost, item)
            })
            .collect();
        keyed.sort_unstable_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.total_cmp(&a.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| word_of(&a.3).cmp(word_of(&b.3)))
        });
        let remaining_floors = self
            .ball_edit2_floor_bounds_active(saw_non_finite_hint)
            .then(|| {
                let max_bonus = self.scorer.max_prior_bonus(self.signals);
                let base_floor = self.policy.stage_floors[2];
                keyed
                    .iter()
                    .map(|&(vouched, hint, _, _)| {
                        Self::ball_edit2_floor_for(base_floor, max_bonus, vouched, hint)
                    })
                    .collect()
            });
        let sorted = keyed.into_iter().map(|(_, _, _, item)| item).collect();
        (sorted, remaining_floors)
    }

    /// True when dynamic stage-2 remaining-floor bounds are sound for the active scorer and signals.
    pub(super) fn ball_edit2_floor_bounds_active(&self, saw_non_finite_hint: bool) -> bool {
        if !self.policy.has_dynamic_signals || saw_non_finite_hint {
            return false;
        }
        let max_swing = self.scorer.max_frequency_swing(self.signals);
        let max_bonus = self.scorer.max_prior_bonus(self.signals);
        max_swing.is_finite()
            && max_swing >= 0.0
            && max_bonus.is_finite()
            && max_bonus >= 0.0
            && !(self.scorer.uses_word_shape_signals() && self.signals.has_word_shape_counts())
    }

    /// Lower-bound score for one prior-sorted edit-2 survivor, tightened only by `max_prior_bonus`.
    pub(super) fn ball_edit2_floor_for(
        base_floor: u64,
        max_bonus: f64,
        vouched: bool,
        hint: f64,
    ) -> u64 {
        if vouched {
            base_floor
        } else {
            let bonus_ub = hint.max(0.0).ceil();
            let shift_lb = (max_bonus - bonus_ub).max(0.0).floor() as u64;
            base_floor.saturating_add(shift_lb)
        }
    }

    /// Lower-bound score for each unverified tail of prior-sorted edit-2 survivors, tightened only by `max_prior_bonus`.
    #[cfg(test)]
    pub(super) fn ball_edit2_remaining_floors(
        &self,
        survivors: &[(bool, f64, &str)],
        saw_non_finite_hint: bool,
    ) -> Option<Vec<u64>> {
        if !self.ball_edit2_floor_bounds_active(saw_non_finite_hint) {
            return None;
        }
        let max_bonus = self.scorer.max_prior_bonus(self.signals);
        let base_floor = self.policy.stage_floors[2];
        Some(
            survivors
                .iter()
                .map(|&(vouched, hint, _)| {
                    Self::ball_edit2_floor_for(base_floor, max_bonus, vouched, hint)
                })
                .collect(),
        )
    }
}
