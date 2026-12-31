//! O(L) space-joined and orthography-gated compound word-split candidates for run-together words in `suggest`.

use std::collections::{HashMap, HashSet};

use pg_analyzer::intake::CaseEval;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

use super::{Costing, ScreenState, Search, Suggestion, SuggestionKind};
use crate::candidates::{self, EditOp};
use crate::cost_table;
use crate::ops::suggest_budget::SuggestStage;
use crate::ops::{check, suggest_screen};
use crate::ranking::{CandidateOrigin, SuggestFeatures};
use crate::verdict::{judge_marked_with_case_eval, Status};
use crate::StopReason;

/// Minimum unit length before testing word splits.
pub(super) const MIN_SPLIT_UNITS: usize = 4;

/// Orthography-gated compound joiners: hyphens (`-`, U+2010, U+2011) and apostrophes (`'`, U+2019, U+02BC), excluding U+200C/U+200D and en/em dashes.
const COMPOUND_SEPARATORS: [&str; 6] = [
    "\u{2d}",   // '-'
    "\u{2010}", // '‐'
    "\u{2011}", // '‑'
    "\u{27}",   // '\''
    "\u{2019}", // '’'
    "\u{02bc}", // 'ʼ'
];

/// Splits an NFD string into extended grapheme clusters so splits never break combining marks, viramas, or Indic spacing vowel signs.
pub(super) fn split_units(nfd: &str) -> Vec<&str> {
    nfd.graphemes(true).collect()
}

/// Returns the `L - 1` non-empty `(left, right)` splits of NFD text when it has at least `MIN_SPLIT_UNITS` clusters.
pub(super) fn split_pairs(nfd: &str) -> Vec<(&str, &str)> {
    let units = split_units(nfd);
    if units.len() < MIN_SPLIT_UNITS {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(units.len() - 1);
    let mut offset = 0usize;
    for unit in &units[..units.len() - 1] {
        offset += unit.len();
        out.push((&nfd[..offset], &nfd[offset..]));
    }
    out
}

/// Returns allowed `(separator, raw_cost_units)` pairs in canonical order (`" "` first), keeping orthography-allowed joiners within `max_cost`.
pub(super) fn allowed_separators(
    alphabet: &crate::candidates::Alphabet,
    policy: &crate::text_policy::TextPolicySnapshot,
    costing: Option<&Costing>,
) -> Vec<(&'static str, u64)> {
    let cost_of = |sep: &str| match costing {
        Some(c) => c.table.cost(EditOp::Insert { unit: sep }),
        None => cost_table::UNIT,
    };
    let within_max = |cost: u64| !costing.and_then(|c| c.max_cost).is_some_and(|m| cost > m);
    let units = alphabet.unit_list();
    let mut out = Vec::with_capacity(1 + COMPOUND_SEPARATORS.len());
    let space_cost = cost_of(" ");
    if within_max(space_cost) {
        out.push((" ", space_cost));
    }
    for sep in COMPOUND_SEPARATORS {
        let ch = sep.chars().next().expect("non-empty separator");
        let orthography_allows =
            units.iter().any(|u| u == sep) || policy.effective.segmentation.has_joiner(ch);
        if !orthography_allows {
            continue;
        }
        let cost = cost_of(sep);
        if within_max(cost) {
            out.push((sep, cost));
        }
    }
    out
}

/// Splits NFD text at each internal compound separator, yielding `(left, right, typed_sep)` so a mistyped joiner can be offered as `"u v"`.
pub(super) fn internal_separator_pairs(nfd: &str) -> Vec<(&str, &str, &str)> {
    let mut out = Vec::new();
    for (start, ch) in nfd.char_indices() {
        let end = start + ch.len_utf8();
        if start == 0 || end == nfd.len() {
            continue;
        }
        let slice = &nfd[start..end];
        if COMPOUND_SEPARATORS.contains(&slice) {
            out.push((&nfd[..start], &nfd[end..], slice));
        }
    }
    out
}

impl Search<'_> {
    /// Emits valid space-joined and orthography-gated compound split candidates at edit-1 cost, returning `false` only if the search stopped.
    pub(super) fn run_word_split(
        &mut self,
        word: &str,
        case_eval: CaseEval<'_>,
        seen: &mut HashSet<String>,
        costing: Option<&Costing>,
    ) -> bool {
        let prev_budget_stage = self.budget_stage;
        self.budget_stage = SuggestStage::WordSplit;
        let ok = self.run_word_split_inner(word, case_eval, seen, costing);
        self.budget_stage = prev_budget_stage;
        ok
    }

    fn run_word_split_inner(
        &mut self,
        word: &str,
        case_eval: CaseEval<'_>,
        seen: &mut HashSet<String>,
        costing: Option<&Costing>,
    ) -> bool {
        if self.stop_now() {
            return false;
        }
        let alphabet = self
            .session
            .alphabet_of(self.slot_idx)
            .read_with(case_eval.locale);
        let policy = self.bounds.text_policy_of(self.slot_idx);
        let separators = allowed_separators(alphabet.as_ref(), policy, costing);
        let readings = candidates::readings(word, case_eval.locale);
        let max_cost = costing.and_then(|c| c.max_cost);
        let mut insert_pairs: Vec<(usize, usize)> = Vec::new();
        let mut insert_seen: HashSet<(usize, usize)> = HashSet::new();
        let mut replace_pairs: Vec<(usize, usize, u64)> = Vec::new();
        let mut replace_seen: HashSet<(usize, usize)> = HashSet::new();
        let mut parts: Vec<String> = Vec::new();
        let mut part_ids: HashMap<String, usize> = HashMap::new();
        let mut intern = |text: &str| {
            *part_ids.entry(text.to_string()).or_insert_with(|| {
                let id = parts.len();
                parts.push(text.to_string());
                id
            })
        };
        for reading in &readings {
            if !separators.is_empty() {
                for (left, right) in split_pairs(reading) {
                    let u = intern(left);
                    let v = intern(right);
                    if insert_seen.insert((u, v)) {
                        insert_pairs.push((u, v));
                    }
                }
            }
            for (left, right, typed_sep) in internal_separator_pairs(reading) {
                let sub_cost = match costing {
                    Some(c) => c.table.cost(EditOp::Substitute {
                        from: typed_sep,
                        to: " ",
                    }),
                    None => cost_table::UNIT,
                };
                if max_cost.is_some_and(|m| sub_cost > m) {
                    continue;
                }
                let u = intern(left);
                let v = intern(right);
                if replace_seen.insert((u, v)) {
                    replace_pairs.push((u, v, sub_cost));
                }
            }
        }
        if insert_pairs.is_empty() && replace_pairs.is_empty() {
            return true;
        }

        // Deduplicate validation across split halves, checking person marks/lists before screen and grammar.
        let mut valid = vec![false; parts.len()];
        let mut need_check: Vec<usize> = Vec::new();
        let mut marked = HashSet::new();
        for (idx, part) in parts.iter().enumerate() {
            if check::never_offered(self.bounds, self.language.as_deref(), part) {
                continue;
            }
            if let Some(judged) = judge_marked_with_case_eval(
                self.bounds.marks(),
                self.bounds.lists(),
                self.language.as_deref(),
                &mut marked,
                part,
                case_eval,
            ) {
                valid[idx] = judged.status == Status::Accepted;
            } else {
                need_check.push(idx);
            }
        }

        let mark_needed = |needed: &mut [bool], alive: &[bool]| {
            needed.fill(false);
            for &(u, v) in &insert_pairs {
                if alive[u] && alive[v] {
                    needed[u] = true;
                    needed[v] = true;
                }
            }
            for &(u, v, _) in &replace_pairs {
                if alive[u] && alive[v] {
                    needed[u] = true;
                    needed[v] = true;
                }
            }
        };

        if !need_check.is_empty() {
            if self.stop_now() {
                return false;
            }
            let rejected = if self.screen == ScreenState::Used {
                let res = suggest_screen::screen_rejects_words(
                    self.session,
                    self.slot_idx,
                    self.bounds,
                    need_check.iter().map(|&idx| parts[idx].as_str()),
                    need_check.len(),
                    || self.bounds.is_cancelled() || self.remaining().is_zero(),
                );
                let _ = self
                    .budget
                    .try_charge_screen(self.budget_stage, need_check.len() as u64);
                res
            } else {
                vec![false; need_check.len()]
            };
            // Keep only halves that still have at least one pair whose other half is not already ruled out.
            let mut alive = valid.clone();
            for (pos, &idx) in need_check.iter().enumerate() {
                if rejected[pos] {
                    self.screened_out += 1;
                    if self.ball.is_none() && self.screened_out >= self.fallback_screen_cap {
                        self.stop = Some(StopReason::WorkLimit);
                        return false;
                    }
                } else {
                    alive[idx] = true;
                }
            }
            let mut needed = vec![false; parts.len()];
            mark_needed(&mut needed, &alive);
            for &idx in &need_check {
                if !alive[idx] || !needed[idx] || valid[idx] {
                    continue;
                }
                if self.stop_now() {
                    return false;
                }
                let bounds = self.bounds.within(self.remaining());
                let verdict =
                    self.session
                        .check_word_bounded_of(self.slot_idx, &parts[idx], &bounds);
                self.verified += 1;
                if !self.charge_parse() {
                    return self.stop.is_none();
                }
                if verdict.cancelled {
                    self.stop = Some(StopReason::Cancelled);
                    return false;
                }
                if verdict.timed_out && self.remaining().is_zero() {
                    self.stop = Some(StopReason::Deadline);
                    return false;
                }
                if verdict.status == Status::Accepted {
                    valid[idx] = true;
                } else {
                    for reason in verdict.limits() {
                        if reason != pg_analyzer::LimitReason::InvalidShape {
                            self.note(super::limit_code(reason));
                        }
                    }
                    alive[idx] = false;
                    mark_needed(&mut needed, &alive);
                }
            }
        }

        let mut added = false;
        for (u, v) in insert_pairs {
            if !valid[u] || !valid[v] {
                continue;
            }
            for &(sep, raw_cost) in &separators {
                // Inserting non-space joins into `seen` avoids re-emitting them in tier 1 while keeping validation O(L).
                added |= self.emit_split_candidate(seen, &parts[u], sep, &parts[v], raw_cost);
            }
        }
        for (u, v, sub_cost) in replace_pairs {
            if !valid[u] || !valid[v] {
                continue;
            }
            added |= self.emit_split_candidate(seen, &parts[u], " ", &parts[v], sub_cost);
        }
        if added {
            self.publish();
        }
        true
    }

    fn emit_split_candidate(
        &mut self,
        seen: &mut HashSet<String>,
        left: &str,
        sep: &str,
        right: &str,
        raw_cost: u64,
    ) -> bool {
        let joined_nfd = format!("{left}{sep}{right}");
        if !seen.insert(joined_nfd.clone()) {
            return false;
        }
        let joined_nfc: String = joined_nfd.nfc().collect();
        if check::never_offered(self.bounds, self.language.as_deref(), &joined_nfc)
            || self.found.iter().any(|s| s.word == joined_nfc)
        {
            return false;
        }
        let score = self.scorer.score_suggest(
            &SuggestFeatures {
                word: &joined_nfc,
                kind: SuggestionKind::Edit,
                edits: 1,
                raw_edit_cost_units: raw_cost,
                script_swapped: !self.swaps.is_empty(),
                origin: CandidateOrigin::Grammar,
                readings: &[],
            },
            self.signals,
        );
        self.found.push(Suggestion {
            word: joined_nfc,
            kind: SuggestionKind::Edit,
            edits: 1,
            changes: self.swaps.clone(),
            source: None,
            cost_units: score.cost_units,
            base_cost_units: score.base_cost_units,
            penalty_units: score.penalty_units,
            search_index: 0,
            from_grammar: false,
            from_override: false,
            log_prob: None,
            analyses: None,
            has_verdict: false,
        });
        true
    }
}

#[cfg(test)]
#[path = "suggest_split_tests.rs"]
mod tests;
