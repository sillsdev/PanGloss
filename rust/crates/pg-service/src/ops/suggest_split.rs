//! O(L) space-joined word-split candidates for run-together words in `suggest`.

use std::collections::{HashMap, HashSet};

use pg_analyzer::intake::CaseEval;
use unicode_normalization::UnicodeNormalization;

use super::{Costing, ScreenState, Search, Suggestion, SuggestionKind};
use crate::candidates::{self, EditOp};
use crate::cost_table;
use crate::ops::{check, suggest_screen};
use crate::ranking::{CandidateOrigin, SuggestFeatures};
use crate::verdict::{judge_marked_with_case_eval, Status};
use crate::StopReason;

/// Minimum unit length before testing word splits.
pub(super) const MIN_SPLIT_UNITS: usize = 4;

/// Splits an NFD string into base+mark clusters, keeping virama marks attached so splits never start with a combining mark.
pub(super) fn split_units(nfd: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    let mut start = 0usize;
    let mut end = 0usize;
    for unit in candidates::units(nfd) {
        let starts_with_mark = unit.chars().next().is_some_and(candidates::is_mark);
        if starts_with_mark && !out.is_empty() {
            end += unit.len();
            out.pop();
            out.push(&nfd[start..end]);
        } else {
            start = end;
            end += unit.len();
            out.push(&nfd[start..end]);
        }
    }
    out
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

impl Search<'_> {
    /// Emits valid space-joined `"u v"` split candidates of `word` at edit-1 cost, returning `false` only if the search stopped.
    pub(super) fn run_word_split(
        &mut self,
        word: &str,
        case_eval: CaseEval<'_>,
        seen: &mut HashSet<String>,
        costing: Option<&Costing>,
    ) -> bool {
        let raw_cost = match costing {
            Some(c) => c.table.cost(EditOp::Insert { unit: " " }),
            None => cost_table::UNIT,
        };
        if costing
            .and_then(|c| c.max_cost)
            .is_some_and(|m| raw_cost > m)
        {
            return true;
        }
        let readings = candidates::readings(word, case_eval.locale);
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        let mut pair_seen: HashSet<(usize, usize)> = HashSet::new();
        let mut parts: Vec<String> = Vec::new();
        let mut part_ids: HashMap<String, usize> = HashMap::new();
        for reading in &readings {
            for (left, right) in split_pairs(reading) {
                let u = *part_ids.entry(left.to_string()).or_insert_with(|| {
                    let id = parts.len();
                    parts.push(left.to_string());
                    id
                });
                let v = *part_ids.entry(right.to_string()).or_insert_with(|| {
                    let id = parts.len();
                    parts.push(right.to_string());
                    id
                });
                if pair_seen.insert((u, v)) {
                    pairs.push((u, v));
                }
            }
        }
        if pairs.is_empty() {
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

        if !need_check.is_empty() {
            if self.stop_now() {
                return false;
            }
            let rejected = if self.screen == ScreenState::Used {
                suggest_screen::screen_rejects_words(
                    self.session,
                    self.slot_idx,
                    self.bounds,
                    need_check.iter().map(|&idx| parts[idx].as_str()),
                    need_check.len(),
                    || self.bounds.is_cancelled() || self.remaining().is_zero(),
                )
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
            for &(u, v) in &pairs {
                if alive[u] && alive[v] {
                    needed[u] = true;
                    needed[v] = true;
                }
            }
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
                self.tried += 1;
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
                    alive[idx] = false;
                    needed.fill(false);
                    for &(u, v) in &pairs {
                        if alive[u] && alive[v] {
                            needed[u] = true;
                            needed[v] = true;
                        }
                    }
                }
            }
        }

        let mut added = false;
        for (u, v) in pairs {
            if !valid[u] || !valid[v] {
                continue;
            }
            let joined_nfd = format!("{} {}", parts[u], parts[v]);
            if !seen.insert(joined_nfd.clone()) {
                continue;
            }
            let joined_nfc: String = joined_nfd.nfc().collect();
            if check::never_offered(self.bounds, self.language.as_deref(), &joined_nfc)
                || self.found.iter().any(|s| s.word == joined_nfc)
            {
                continue;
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
            });
            added = true;
        }
        if added {
            self.publish();
        }
        true
    }
}

#[cfg(test)]
#[path = "suggest_split_tests.rs"]
mod tests;
