//! Training counts in `suggest`'s order (#1341): each candidate carries what its morphemes add, and a reply is ranked by it.

use super::{SuggestAnswer, SuggestionKind};
use crate::morpheme_stats::Training;
use crate::suggest_weights::{Frequency, Weights};
use crate::verdict::WordVerdict;
use crate::Source;

/// What `training` adds to the cost of the word `verdict` accepted: its commonest reading's, ignoring guessed readings.
pub(super) fn penalty_of(training: &Training, verdict: &WordVerdict, weights: &Frequency) -> u64 {
    training.penalty(
        verdict
            .structured
            .iter()
            .filter(|a| !a.guessed && !a.morpheme_ids.contains(&u32::MAX))
            .map(|a| a.morpheme_ids.as_slice()),
        weights,
    )
}

/// `rank` on an answer, returned.
pub(super) fn ranked(
    mut answer: SuggestAnswer,
    max_cost: Option<u64>,
    weights: &Weights,
) -> SuggestAnswer {
    rank(&mut answer, max_cost, weights);
    answer
}

/// Adds each grammar suggestion's penalty to its `cost` (its score) and orders the group by the new cost, stably, so a tie keeps the search's order. A penalty never passes `max_cost`, and with the weights' `stays_inside_cost_step` it never reaches the next distinct cost in the group, so counts break ties between scores and nothing more. The edit offsets keep a one-edit word ahead of a two-edit one with no rule of their own.
pub(super) fn rank(answer: &mut SuggestAnswer, max_cost: Option<u64>, weights: &Weights) {
    for group in &mut answer.results {
        if group.source != Source::Grammar || group.suggestions.iter().all(|s| s.penalty_units == 0)
        {
            continue;
        }
        let weights = weights.for_language(group.language.as_deref());
        let mut bases: Vec<u64> = group.suggestions.iter().map(|s| s.cost_units).collect();
        bases.sort_unstable();
        bases.dedup();
        for s in &mut group.suggestions {
            if s.kind == SuggestionKind::Script {
                continue;
            }
            let gap = if weights.frequency.stays_inside_cost_step {
                let next = bases.partition_point(|&b| b <= s.cost_units);
                bases.get(next).map_or(u64::MAX, |&b| b.saturating_sub(1))
            } else {
                u64::MAX
            };
            let ceiling = max_cost.map_or(u64::MAX, |m| {
                weights.ceiling(s.kind, s.edits, m, !s.changes.is_empty())
            });
            s.cost_units = s
                .cost_units
                .saturating_add(s.penalty_units)
                .min(gap.min(ceiling).max(s.cost_units));
        }
        group.suggestions.sort_by_key(|s| s.cost_units);
    }
}

#[cfg(test)]
#[path = "suggest_rank_tests.rs"]
mod tests;
