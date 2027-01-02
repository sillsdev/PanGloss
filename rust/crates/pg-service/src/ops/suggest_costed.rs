//! `suggest` with a `costTable`: edit-1 verified to the end before edit-2 is made, and ball-direct or lazy best-first edit-2.

use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization;
use web_time::Instant;

use super::{pool_cut_reason, Costing, Search, SuggestionKind};
use crate::bounds::Bounds;
use crate::candidates::{self, Alphabet, Candidate, EditOp, Kind};
use crate::cost_table::CostTable;
use crate::ops::suggest_budget::SuggestStage;
use crate::ranking::{CandidateOrigin, SuggestFeatures};
use crate::screen::BallFilter;
use crate::StopReason;

#[cfg(test)]
std::thread_local! {
    pub(super) static EDIT2_ENTRIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Exact 2-edit distances and edit-1 lowerings computed directly over `BallFilter::words`.
struct BallEdit2 {
    lowered: HashMap<String, u64>,
    promoted: Vec<Candidate>,
    edit2: Vec<Candidate>,
    stopped: bool,
}

fn push_swap(buf: &mut String, units: &[&str], i: usize) {
    buf.clear();
    for unit in &units[..i] {
        buf.push_str(unit);
    }
    buf.push_str(units[i + 1]);
    buf.push_str(units[i]);
    for unit in &units[i + 2..] {
        buf.push_str(unit);
    }
}

fn push_without(buf: &mut String, units: &[&str], i: usize) {
    buf.clear();
    for (idx, unit) in units.iter().enumerate() {
        if idx != i {
            buf.push_str(unit);
        }
    }
}

/// Computes the exact minimum 2-edit cost from `edit1.parents` to each survivor in `filter` using a delete-1 index.
#[allow(clippy::too_many_arguments)]
fn ball_costed_edit2(
    filter: &BallFilter,
    seen: &HashSet<String>,
    edit1: &candidates::CostedEdit1,
    alphabet: &Alphabet,
    table: &CostTable,
    max_cost: Option<u64>,
    may_lower_edit1: bool,
    bounds: &Bounds,
    deadline: Option<Instant>,
) -> BallEdit2 {
    let mut out = BallEdit2 {
        lowered: HashMap::new(),
        promoted: Vec::new(),
        edit2: Vec::new(),
        stopped: false,
    };
    if edit1.parents.is_empty() {
        return out;
    }
    let alphabet_set: HashSet<&str> = alphabet.unit_list().iter().map(String::as_str).collect();
    let attested_set: HashSet<&str> = alphabet
        .attested_list()
        .iter()
        .map(String::as_str)
        .collect();
    let mut parent_units: Vec<Vec<&str>> = Vec::with_capacity(edit1.parents.len());
    let mut parent_costs: Vec<u64> = Vec::with_capacity(edit1.parents.len());
    let mut parent_map: HashMap<&str, Vec<usize>> = HashMap::with_capacity(edit1.parents.len());
    let mut del1_map: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    let mut buf = String::new();
    for (p_idx, (parent, base)) in edit1.parents.iter().enumerate() {
        if p_idx % 256 == 0
            && (bounds.is_cancelled() || deadline.is_some_and(|d| Instant::now() >= d))
        {
            out.stopped = true;
            return out;
        }
        let units = candidates::units(parent);
        for j in 0..units.len() {
            push_without(&mut buf, &units, j);
            del1_map.entry(buf.clone()).or_default().push((p_idx, j));
        }
        parent_map.entry(parent.as_str()).or_default().push(p_idx);
        parent_costs.push(*base);
        parent_units.push(units);
    }
    for (idx, word) in filter.words().enumerate() {
        if idx % 256 == 0
            && (bounds.is_cancelled() || deadline.is_some_and(|d| Instant::now() >= d))
        {
            out.stopped = true;
            return out;
        }
        if seen.contains(word) {
            continue;
        }
        let existing_one = edit1.one.get(word).copied();
        if existing_one.is_some() && !may_lower_edit1 {
            continue;
        }
        let v = candidates::units(word);
        let n = v.len();
        let mut best: Option<u64> = None;
        let mut consider = |cost: u64| {
            if max_cost.is_none_or(|m| cost <= m) {
                best = Some(best.map_or(cost, |b| b.min(cost)));
            }
        };
        for i in 0..n.saturating_sub(1) {
            if v[i] == v[i + 1] {
                continue;
            }
            push_swap(&mut buf, &v, i);
            if let Some(list) = parent_map.get(buf.as_str()) {
                let op = EditOp::Transpose {
                    first: v[i + 1],
                    second: v[i],
                };
                for &p_idx in list {
                    let p = &parent_units[p_idx];
                    if p.len() == n
                        && p[..i] == v[..i]
                        && p[i] == v[i + 1]
                        && p[i + 1] == v[i]
                        && p[i + 2..] == v[i + 2..]
                    {
                        consider(parent_costs[p_idx].saturating_add(table.cost(op)));
                    }
                }
            }
        }
        for i in 0..n {
            if !alphabet_set.contains(v[i]) {
                continue;
            }
            push_without(&mut buf, &v, i);
            if let Some(list) = parent_map.get(buf.as_str()) {
                let op = EditOp::Insert { unit: v[i] };
                for &p_idx in list {
                    let p = &parent_units[p_idx];
                    if p.len() + 1 == n && p[..i] == v[..i] && p[i..] == v[i + 1..] {
                        consider(parent_costs[p_idx].saturating_add(table.cost(op)));
                    }
                }
            }
            if let Some(list) = del1_map.get(buf.as_str()) {
                let to = v[i];
                let to_attested = attested_set.contains(to);
                for &(p_idx, j) in list {
                    let p = &parent_units[p_idx];
                    if j != i || p.len() != n || p[..i] != v[..i] || p[i + 1..] != v[i + 1..] {
                        continue;
                    }
                    let from = p[i];
                    if !pg_grammar::letter_edit::may_replace(
                        to == from,
                        to_attested,
                        candidates::same_bare(to, from),
                    ) {
                        continue;
                    }
                    let op = EditOp::Substitute { from, to };
                    consider(parent_costs[p_idx].saturating_add(table.cost(op)));
                }
            }
        }
        if let Some(list) = del1_map.get(word) {
            for &(p_idx, j) in list {
                let p = &parent_units[p_idx];
                if p.len() <= 1 || p.len() != n + 1 || p[..j] != v[..j] || p[j + 1..] != v[j..] {
                    continue;
                }
                let op = EditOp::Delete { unit: p[j] };
                consider(parent_costs[p_idx].saturating_add(table.cost(op)));
            }
        }
        let Some(cost) = best else {
            continue;
        };
        if let Some(one_cost) = existing_one {
            if cost < one_cost {
                out.lowered.insert(word.to_string(), cost);
                if max_cost.is_some_and(|m| one_cost > m) {
                    out.promoted.push(Candidate {
                        word: word.to_string(),
                        kind: Kind::Edit,
                        edits: 1,
                        cost,
                    });
                }
            }
        } else {
            out.edit2.push(Candidate {
                word: word.to_string(),
                kind: Kind::Edit,
                edits: 2,
                cost,
            });
        }
    }
    out.promoted
        .sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
    out
}

impl Search<'_> {
    /// Verifies the O(L) structured d=2 fast-path without an edit-1 ball filter, recording emitted words in `seen`.
    pub(super) fn run_structured_d2(
        &mut self,
        word: &str,
        alphabet: &Alphabet,
        seen: &mut HashSet<String>,
        costing: Option<&Costing>,
        later_tiers: bool,
    ) -> bool {
        self.ball = None;
        self.confusable_words.clear();
        self.stage_now = 2;
        let prev_budget_stage = self.budget_stage;
        self.budget_stage = SuggestStage::StructuredD2;
        let table = costing.map(|c| c.table.as_ref());
        let max_cost = costing.and_then(|c| c.max_cost);
        let cands = candidates::structured_d2(word, alphabet, seen, table, max_cost);
        if cands.is_empty() {
            self.budget_stage = prev_budget_stage;
            return true;
        }
        if costing.is_some() {
            self.made += cands.len() as u64;
        }
        for c in &cands {
            seen.insert(c.word.clone());
        }
        let ok = self.run_tier(cands.into_iter(), later_tiers);
        self.budget_stage = prev_budget_stage;
        ok
    }

    /// The costed tiers after tier 0: edit-1 verified first, then ball-direct or lazy best-first edit-2 inside the time left. Returns `seen_d2` when structured d=2 ran so follow-up fallback skips re-verifying edit-1 and structured d=2 words.
    pub(super) fn run_costed(
        &mut self,
        (word, alphabet, seen): (&str, &Alphabet, &HashSet<String>),
        (costing, max_edits): (&Costing, u64),
        generation_cut: &mut dyn FnMut(u64) -> bool,
    ) -> Option<HashSet<String>> {
        if self.stop_now() {
            return None;
        }
        let mut edit1 =
            candidates::costed_edit1(word, alphabet, seen, &costing.table, costing.max_cost);
        let (bounds, deadline, verified) = (self.bounds, self.deadline(), self.verified);
        let mut stop_conf = || {
            bounds.is_cancelled()
                || deadline.is_some_and(|d| Instant::now() >= d)
                || generation_cut(verified)
        };
        let conf = candidates::confusable_candidates(
            word,
            alphabet,
            seen,
            &costing.table,
            costing.max_cost,
            Some(costing.pool_cap),
            &mut stop_conf,
        );
        self.made += edit1.generated + conf.generated;
        if conf.stopped {
            self.stop = Some(if conf.work_stopped {
                StopReason::WorkLimit
            } else if self.bounds.is_cancelled() {
                StopReason::Cancelled
            } else {
                StopReason::Deadline
            });
            return None;
        }
        self.confusable_words.clear();
        if !conf.costs.is_empty() {
            let mut changed = false;
            let mut lowered_existing = false;
            let mut newly_in_budget: Vec<(String, u64)> = Vec::new();
            for (w, c) in conf.costs {
                match edit1.one.get_mut(&w) {
                    Some(existing) => {
                        if c < *existing {
                            let was_over = costing.max_cost.is_some_and(|m| *existing > m);
                            *existing = c;
                            lowered_existing = true;
                            changed = true;
                            if was_over {
                                newly_in_budget.push((w.clone(), c));
                                edit1.candidates.push(Candidate {
                                    word: w,
                                    kind: Kind::Edit,
                                    edits: 1,
                                    cost: c,
                                });
                            }
                        }
                    }
                    None => {
                        edit1.one.insert(w.clone(), c);
                        self.confusable_words.insert(w.clone());
                        edit1.candidates.push(Candidate {
                            word: w,
                            kind: Kind::Edit,
                            edits: 1,
                            cost: c,
                        });
                        changed = true;
                    }
                }
            }
            if lowered_existing {
                for cand in &mut edit1.candidates {
                    if let Some(&c) = edit1.one.get(&cand.word) {
                        cand.cost = cand.cost.min(c);
                    }
                }
                for (parent, pc) in &mut edit1.parents {
                    if let Some(&c) = edit1.one.get(parent.as_str()) {
                        *pc = (*pc).min(c);
                    }
                }
                edit1.parents.extend(newly_in_budget);
                edit1
                    .parents
                    .sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
            }
            if changed {
                edit1.max_one_cost = edit1.one.values().copied().max().unwrap_or(0);
                edit1
                    .candidates
                    .sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
            }
        }
        let base_made = self.made;
        let cheapest = costing.table.cheapest_edit();
        // At most one confusable runs (in step 1), while step 2 always applies a table edit.
        let min_step1 = costing
            .table
            .min_confusable()
            .map_or(cheapest, |c| cheapest.min(c));
        let two_cheapest = min_step1.saturating_add(cheapest);
        let can_edit2 = max_edits >= 2
            && !edit1.parents.is_empty()
            && costing.max_cost.is_none_or(|m| two_cheapest <= m);

        let will_structured_d2 = self.requested_max_edits >= 2
            && max_edits < 2
            && costing.max_cost.is_none_or(|m| two_cheapest <= m);
        // Only non-triangle-inequality tables (or confusables) can lower an edit-1 cost via a 2-edit path.
        let may_lower_edit1 = can_edit2
            && !costing.table.obeys_triangle_inequality()
            && edit1.max_one_cost > two_cheapest;
        self.settle = may_lower_edit1.then_some(two_cheapest);
        self.stage_now = 1;
        self.budget_stage = SuggestStage::Edit1;
        let went_on = self.run_tier(
            edit1.candidates.iter().cloned(),
            can_edit2 || will_structured_d2,
        );
        self.confusable_words.clear();
        self.settle = None;
        if !went_on {
            self.scorer.sort_suggest(&mut self.found);
            self.found.truncate(self.edit1_keep_max());
            return None;
        }
        if !can_edit2 {
            if will_structured_d2
                && !self.done_before(2, true)
                && !self.tier_confidence_stops_before_edit2()
            {
                let mut seen_d2 = seen.clone();
                seen_d2.extend(edit1.one.keys().cloned());
                self.run_structured_d2(word, alphabet, &mut seen_d2, Some(costing), false);
                return Some(seen_d2);
            }
            return None;
        }
        let has_over_budget_edit1 = costing.max_cost.is_some_and(|m| edit1.max_one_cost > m);
        let max_found_raw = if may_lower_edit1 {
            self.max_edit1_raw(|w| edit1.one.get(w).copied())
        } else {
            None
        };
        let needs_edit1_settle = may_lower_edit1
            && (has_over_budget_edit1 || max_found_raw.is_some_and(|r| r > two_cheapest));
        // Skip ball screen and edit-2 generation entirely when edit-1 already settled the answer.
        if !needs_edit1_settle
            && (self.done_before(2, true) || self.tier_confidence_stops_before_edit2())
        {
            return None;
        }
        #[cfg(test)]
        EDIT2_ENTRIES.with(|c| c.set(c.get() + 1));

        let bf_outcome = self.ball_costed_screen(word, alphabet, 2, costing, &edit1, seen);
        if self.stop.is_some() {
            return None;
        }
        match bf_outcome {
            Some(crate::screen::CostedBallOutcome::BestFirst(bf)) => {
                self.budget.deactivate(SuggestStage::RootNgram);
                self.run_costed_best_first(&bf, seen, &edit1, costing, base_made, may_lower_edit1);
                return None;
            }
            Some(crate::screen::CostedBallOutcome::Filter(filter)) => {
                self.budget.deactivate(SuggestStage::RootNgram);
                self.run_costed_ball(
                    &filter,
                    seen,
                    &edit1,
                    alphabet,
                    costing,
                    base_made,
                    may_lower_edit1,
                );
                return None;
            }
            Some(crate::screen::CostedBallOutcome::Undecided(_))
            | Some(crate::screen::CostedBallOutcome::Stopped)
            | None => {}
        }

        let seen_d2 = self.run_costed_fallback_edit2(
            (word, alphabet, seen),
            edit1,
            costing,
            base_made,
            may_lower_edit1,
            two_cheapest,
            generation_cut,
        );
        if max_edits >= 2 {
            None
        } else {
            seen_d2
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_costed_fallback_edit2(
        &mut self,
        (word, alphabet, seen): (&str, &Alphabet, &HashSet<String>),
        edit1: candidates::CostedEdit1,
        costing: &Costing,
        base_made: u64,
        may_lower_edit1: bool,
        two_cheapest: u64,
        generation_cut: &mut dyn FnMut(u64) -> bool,
    ) -> Option<HashSet<String>> {
        if self.ball_limited && !may_lower_edit1 {
            // Settle edit-1 and run structured d=2 before constructing CostedTier2 when the ball was limited.
            let full = self.settle_edit1(&edit1.candidates, &HashMap::new(), true, Vec::new);
            if (full && self.policy.stages_strictly_ordered)
                || self.done_before(2, true)
                || self.tier_confidence_stops_before_edit2()
            {
                return None;
            }
            let mut seen_d2 = seen.clone();
            seen_d2.extend(edit1.one.keys().cloned());
            if !self.run_structured_d2(word, alphabet, &mut seen_d2, Some(costing), true) {
                return Some(seen_d2);
            }
            let locale = super::casing_locale(self.bounds.text_policy(), self.language.as_deref())
                .map(str::to_string);
            let rn = self.maybe_run_root_ngram_deferred(
                (word, locale.as_deref(), &mut seen_d2),
                self.requested_max_edits,
                Some(costing),
                true,
                true,
            );
            if rn.stopped || rn.filled || self.stop.is_some() {
                self.finish_deferred_root_ngram(rn, false);
                return Some(seen_d2);
            }
            let tier2_base_made = self.made;
            let (bounds, deadline, verified) = (self.bounds, self.deadline(), self.verified);
            let mut stop = || {
                bounds.is_cancelled()
                    || deadline.is_some_and(|d| Instant::now() >= d)
                    || generation_cut(verified)
            };
            let mut tier2 = candidates::CostedTier2::new(
                alphabet,
                &costing.table,
                &seen_d2,
                edit1.one,
                edit1.parents,
                costing.max_cost,
                costing.pool_cap,
                self.work,
                &mut stop,
            );
            let has_next = tier2.peek_has_next();
            self.budget_stage = SuggestStage::Edit2;
            let exhausted = if has_next {
                self.run_tier(tier2.by_ref(), false)
            } else {
                true
            };
            self.made = tier2_base_made + tier2.generated;
            self.note_tier2(&tier2);
            let tier2_complete = (!has_next || exhausted)
                && !tier2.capped
                && !tier2.stopped
                && !tier2.work_stopped
                && self.stop.is_none()
                && !self.more_after_full;
            self.finish_deferred_root_ngram(rn, tier2_complete);
            return Some(seen_d2);
        }

        let mut structured_seen = if self.ball_limited {
            let mut s = seen.clone();
            s.extend(edit1.one.keys().cloned());
            Some(s)
        } else {
            None
        };
        let (bounds, deadline, verified) = (self.bounds, self.deadline(), self.verified);
        let mut stop = || {
            bounds.is_cancelled()
                || deadline.is_some_and(|d| Instant::now() >= d)
                || generation_cut(verified)
        };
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
        let settle_bound = if may_lower_edit1 {
            let max_found_raw = self.max_edit1_raw(|w| tier2.one_cost(w));
            match (max_found_raw, costing.max_cost) {
                (Some(r), Some(m)) if tier2.has_unverified_one() => {
                    Some(r.max(m.saturating_add(1)))
                }
                (None, Some(m)) if tier2.has_unverified_one() => Some(m.saturating_add(1)),
                (Some(r), _) if r > two_cheapest => Some(r),
                _ => None,
            }
        } else {
            None
        };
        if let Some(bound) = settle_bound {
            tier2.settle_below(bound);
        }
        let promoted = tier2.take_promoted();
        if !self.verify_promoted(promoted, &tier2.lowered, false, |w| tier2.one_cost(w)) {
            self.made = base_made + tier2.generated;
            self.note_tier2(&tier2);
            return None;
        }

        // Unless the weights keep the stages in order, a two-edit word may still rank among the first `max`, so edit-2 runs even with `max` edit-1 words in hand.
        let has_next = tier2.peek_has_next();
        let full = self.settle_edit1(&edit1.candidates, &tier2.lowered, has_next, || {
            tier2
                .settled_edit1_order()
                .into_iter()
                .map(|(c, w)| (c, w.to_string()))
                .collect()
        });
        if (full && self.policy.stages_strictly_ordered)
            || self.done_before(2, true)
            || self.tier_confidence_stops_before_edit2()
        {
            self.made = base_made + tier2.generated;
            self.note_tier2(&tier2);
            return None;
        }
        if let Some(seen_d2) = structured_seen.as_mut() {
            let prev_made = self.made;
            let went_on = self.run_structured_d2(word, alphabet, seen_d2, Some(costing), has_next);
            let structured_made = self.made.saturating_sub(prev_made);
            let mut rn = super::root_ngram::RootNgramRun::default();
            let mut run_after_d2 = went_on;
            let mut exhausted = false;
            let before_rn = self.found.len();
            if run_after_d2 && (has_next || tier2.capped || tier2.stopped || tier2.work_stopped) {
                let locale =
                    super::casing_locale(self.bounds.text_policy(), self.language.as_deref())
                        .map(str::to_string);
                rn = self.maybe_run_root_ngram_deferred(
                    (word, locale.as_deref(), seen_d2),
                    self.requested_max_edits,
                    Some(costing),
                    has_next,
                    !may_lower_edit1,
                );
                if rn.stopped || rn.filled || self.stop.is_some() {
                    run_after_d2 = false;
                }
            }
            if run_after_d2 && has_next {
                // Hold deferred hits aside under non-metric tables so cheaper tier-2 paths replace them without wasting max slots.
                let deferred_rn = if may_lower_edit1 && before_rn < self.found.len() {
                    self.found.drain(before_rn..).collect()
                } else {
                    Vec::new()
                };
                self.budget_stage = SuggestStage::Edit2;
                exhausted =
                    self.run_tier(tier2.by_ref().filter(|c| !seen_d2.contains(&c.word)), false);
                for entry in deferred_rn {
                    if let Some(existing) = self.found.iter_mut().find(|s| s.word == entry.word) {
                        if entry.cost_units < existing.cost_units {
                            *existing = entry;
                        }
                    } else {
                        self.found.push(entry);
                    }
                }
            }
            self.made = base_made + structured_made + tier2.generated;
            self.note_tier2(&tier2);
            let tier2_complete = (!has_next || exhausted)
                && !rn.stopped
                && !tier2.capped
                && !tier2.stopped
                && !tier2.work_stopped
                && self.stop.is_none()
                && !self.more_after_full;
            self.finish_deferred_root_ngram(rn, tier2_complete);
            return structured_seen;
        }
        if !has_next {
            self.made = base_made + tier2.generated;
            self.note_tier2(&tier2);
            return None;
        }
        self.budget_stage = SuggestStage::Edit2;
        self.run_tier(tier2.by_ref(), false);
        self.made = base_made + tier2.generated;
        self.note_tier2(&tier2);
        None
    }

    fn ball_costed_screen(
        &mut self,
        word: &str,
        alphabet: &Alphabet,
        edits: u8,
        costing: &Costing,
        edit1: &candidates::CostedEdit1,
        seen: &HashSet<String>,
    ) -> Option<crate::screen::CostedBallOutcome> {
        use crate::screen::{CostedBallOutcome, Undecided};
        self.ball = None;
        self.ball_limited = false;
        if !self.use_ball
            || self.screen != crate::ops::suggest_screen::ScreenState::Used
            || self.stop_now()
        {
            return None;
        }
        let budget = self.edit2_ball_limit().min(self.remaining());
        let exact_d2 =
            crate::ops::suggest_ball_cost::is_exact_d2_table(&costing.table, alphabet, word);
        let request = crate::ops::suggest_ball_cost::BestFirstBallRequest {
            table: &costing.table,
            max_cost: costing.max_cost.unwrap_or(u64::MAX),
            max_results: seen
                .len()
                .saturating_add(edit1.one.len())
                .saturating_add(costing.pool_cap)
                .saturating_add(16),
            max_pops: crate::ops::suggest_ball_cost::MAX_BEST_FIRST_POPS,
            exact_d2,
            prefer_best_first: exact_d2 && costing.max_cost.is_some(),
        };
        let (outcome, detail) = crate::ops::suggest_screen::ball_costed_with_detail_for_words(
            self.session,
            self.slot_idx,
            word,
            edits,
            alphabet,
            self.bounds,
            budget,
            &request,
        )?;
        match &outcome {
            CostedBallOutcome::BestFirst(_) | CostedBallOutcome::Filter(_) => Some(outcome),
            CostedBallOutcome::Undecided(why) => {
                if matches!(why, Undecided::Capped) {
                    self.ball_limited = true;
                }
                self.note(why.limit_code().to_string());
                if matches!(why, Undecided::Capped) {
                    if let Some(detail) = detail {
                        self.note(detail.limit_code().to_string());
                    }
                }
                Some(outcome)
            }
            CostedBallOutcome::Stopped => {
                if self.bounds.is_cancelled() {
                    self.stop = Some(StopReason::Cancelled);
                } else if self.remaining().is_zero() {
                    self.stop = Some(StopReason::Deadline);
                } else {
                    self.ball_limited = true;
                    self.note("ball_stopped".to_string());
                    if let Some(detail) = detail {
                        self.note(detail.limit_code().to_string());
                    }
                }
                Some(outcome)
            }
        }
    }

    pub(super) fn run_costed_best_first(
        &mut self,
        bf: &crate::screen::CostedBallWords,
        seen: &HashSet<String>,
        edit1: &candidates::CostedEdit1,
        costing: &Costing,
        base_made: u64,
        may_lower_edit1: bool,
    ) {
        debug_assert!(bf
            .words
            .windows(2)
            .all(|w| (w[0].1, w[0].0.as_str()) <= (w[1].1, w[1].0.as_str())));
        let mut lowered: HashMap<String, u64> = HashMap::new();
        let mut promoted: Vec<Candidate> = Vec::new();
        let mut edit2: Vec<Candidate> = Vec::new();
        let mut edit2_capped = false;
        for (word, cost) in &bf.words {
            if seen.contains(word) {
                continue;
            }
            if let Some(&one_cost) = edit1.one.get(word) {
                if may_lower_edit1 && *cost < one_cost {
                    lowered.insert(word.clone(), *cost);
                    if costing.max_cost.is_some_and(|m| one_cost > m) {
                        promoted.push(Candidate {
                            word: word.clone(),
                            kind: Kind::Edit,
                            edits: 1,
                            cost: *cost,
                        });
                    }
                }
                continue;
            }
            if edit2.len() >= costing.pool_cap {
                edit2_capped = true;
                continue;
            }
            edit2.push(Candidate {
                word: word.clone(),
                kind: Kind::Edit,
                edits: 2,
                cost: *cost,
            });
        }
        edit2_capped |= bf.capped_results;
        promoted.sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
        self.finish_costed_ball_edit2(
            BallEdit2 {
                lowered,
                promoted,
                edit2,
                stopped: false,
            },
            edit2_capped,
            edit1,
            costing,
            base_made,
            true,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_costed_ball(
        &mut self,
        filter: &BallFilter,
        seen: &HashSet<String>,
        edit1: &candidates::CostedEdit1,
        alphabet: &Alphabet,
        costing: &Costing,
        base_made: u64,
        may_lower_edit1: bool,
    ) {
        let ball = ball_costed_edit2(
            filter,
            seen,
            edit1,
            alphabet,
            &costing.table,
            costing.max_cost,
            may_lower_edit1,
            self.bounds,
            self.deadline(),
        );
        if ball.stopped {
            self.stop = Some(if self.bounds.is_cancelled() {
                StopReason::Cancelled
            } else {
                StopReason::Deadline
            });
            return;
        }
        self.finish_costed_ball_edit2(ball, false, edit1, costing, base_made, false);
    }

    fn finish_costed_ball_edit2(
        &mut self,
        mut ball: BallEdit2,
        mut edit2_capped: bool,
        edit1: &candidates::CostedEdit1,
        costing: &Costing,
        base_made: u64,
        already_sorted: bool,
    ) {
        let one_cost = |w: &str| ball.lowered.get(w).or_else(|| edit1.one.get(w)).copied();
        if !self.verify_promoted(ball.promoted, &ball.lowered, true, one_cost) {
            return;
        }
        let full = self.settle_edit1(
            &edit1.candidates,
            &ball.lowered,
            !ball.edit2.is_empty() || edit2_capped,
            || {
                let mut settled: Vec<(u64, String)> = edit1
                    .one
                    .iter()
                    .map(|(w, c)| (ball.lowered.get(w).copied().unwrap_or(*c), w.clone()))
                    .filter(|(_, w)| {
                        !costing
                            .max_cost
                            .is_some_and(|m| one_cost(w).is_some_and(|c| c > m))
                    })
                    .collect();
                settled.sort_unstable();
                settled
            },
        );
        if (full && self.policy.stages_strictly_ordered)
            || self.done_before(2, true)
            || self.tier_confidence_stops_before_edit2()
            || ball.edit2.is_empty()
        {
            return;
        }
        let cmp = |a: &Candidate, b: &Candidate| (a.cost, &a.word).cmp(&(b.cost, &b.word));
        if ball.edit2.len() > costing.pool_cap {
            if costing.pool_cap > 0 {
                ball.edit2.select_nth_unstable_by(costing.pool_cap - 1, cmp);
            }
            ball.edit2.truncate(costing.pool_cap);
            edit2_capped = true;
        }
        if edit2_capped {
            self.note("cost_candidates_capped".to_string());
            self.pool_cut = Some(StopReason::WorkLimit);
        }
        self.made = base_made + ball.edit2.len() as u64;
        self.budget_stage = SuggestStage::Edit2;
        if !self.policy.has_dynamic_signals {
            if !already_sorted {
                ball.edit2.sort_by(cmp);
            }
            self.run_tier_inner(ball.edit2.into_iter(), false, true, None);
            return;
        }
        let (sorted, remaining_floors) =
            self.sort_prior_first(ball.edit2, |c| c.word.as_str(), |c| c.cost);
        self.run_tier_with_floors(
            sorted.into_iter(),
            false,
            true,
            remaining_floors.as_deref(),
            None,
        );
    }

    fn verify_promoted(
        &mut self,
        mut promoted: Vec<Candidate>,
        lowered: &HashMap<String, u64>,
        prescreened: bool,
        one_cost: impl Fn(&str) -> Option<u64>,
    ) -> bool {
        if promoted.is_empty() {
            return true;
        }
        self.apply_lowered_edit1(lowered);
        let mut skipped_promoted = false;
        let target_max = self.edit1_target_max();
        if self.policy.stages_strictly_ordered
            && !self.policy.has_dynamic_signals
            && self.found.len() >= target_max
        {
            if let Some(kth_raw) = self
                .found
                .get(target_max - 1)
                .filter(|s| !s.from_override && s.edits == 1)
                .and_then(|s| one_cost(&s.word.nfd().collect::<String>()))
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
        if promoted.is_empty() {
            return true;
        }
        // Verify promoted edit-1 words without stopping mid-list on `may_stop`, then sort before any truncation.
        self.settle = Some(0);
        let ok = self.run_tier_inner(promoted.into_iter(), true, prescreened, None);
        self.settle = None;
        if !ok {
            if self.policy.stages_strictly_ordered {
                self.sort_edit1_found();
            } else {
                self.scorer.sort_suggest(&mut self.found);
            }
            let keep_max = self.edit1_keep_max();
            if self.found.len() > keep_max {
                self.found.truncate(keep_max);
                self.more_after_full = true;
            }
            return false;
        }
        true
    }

    fn max_edit1_raw(&self, one_cost: impl Fn(&str) -> Option<u64>) -> Option<u64> {
        self.found
            .iter()
            .filter(|s| !s.from_override && s.edits == 1)
            .filter_map(|s| {
                let nfd: String = s.word.nfd().collect();
                one_cost(&nfd)
            })
            .max()
    }

    fn apply_lowered_edit1(&mut self, lowered: &HashMap<String, u64>) {
        if lowered.is_empty() {
            return;
        }
        let Some(start) = self
            .found
            .iter()
            .position(|s| !s.from_override && s.edits == 1)
        else {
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
        let Some(start) = self
            .found
            .iter()
            .position(|s| !s.from_override && s.edits == 1)
        else {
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
        let tier2_cut = if tier2.work_stopped {
            Some(StopReason::WorkLimit)
        } else {
            pool_cut_reason(tier2.capped, tier2.stopped, self.bounds.is_cancelled())
        };
        // Preserve an earlier Tier-0 cap unless edit-2 stopped for cancellation or deadline.
        self.pool_cut = match (tier2_cut, self.pool_cut) {
            (Some(StopReason::Cancelled), _) | (Some(StopReason::Deadline), _) => tier2_cut,
            (Some(cut), None) => Some(cut),
            (_, prev) => prev,
        };
    }

    /// Puts the edit-1 suggestions in the settled order with lowered costs, and cuts them to `max` when stages are strictly ordered. `true` when `max` is reached with candidates left.
    fn settle_edit1(
        &mut self,
        edit1: &[Candidate],
        lowered: &HashMap<String, u64>,
        has_more_edit2: bool,
        settled_edit1_order: impl FnOnce() -> Vec<(u64, String)>,
    ) -> bool {
        let Some(start) = self
            .found
            .iter()
            .position(|s| !s.from_override && s.edits == 1)
        else {
            return false;
        };
        let nfd = |word: &str| -> String { word.nfd().collect() };
        let swapped = !self.swaps.is_empty();
        let mut tail = self.found.split_off(start);
        if !lowered.is_empty() || self.policy.has_dynamic_signals {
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
        }
        // Always sort before truncating because word splits precede run_costed at edit-1 distance.
        self.scorer.sort_costed_edit1(&mut tail);
        if !self.policy.stages_strictly_ordered {
            self.found.extend(tail);
            return false;
        }
        let base_room = self.max.saturating_sub(start);
        let room = self.edit1_keep_max().saturating_sub(start);
        let more = if tail.len() > room {
            tail.truncate(room);
            true
        } else if tail.len() > base_room {
            true
        } else if tail.len() == base_room {
            let kept: HashSet<String> = tail.iter().map(|s| nfd(&s.word)).collect();
            let more_edit1 = if lowered.is_empty() {
                edit1
                    .iter()
                    .rposition(|c| kept.contains(&c.word))
                    .is_some_and(|at| at + 1 < edit1.len())
            } else {
                let settled = settled_edit1_order();
                settled
                    .iter()
                    .rposition(|(_, w)| kept.contains(w))
                    .is_some_and(|at| at + 1 < settled.len())
            };
            more_edit1 || has_more_edit2
        } else {
            false
        };
        self.found.extend(tail);
        self.more_after_full |= more;
        more
    }
}
