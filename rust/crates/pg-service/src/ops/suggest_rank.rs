//! Training counts in `suggest`'s order (#1341): each candidate carries what its morphemes add, and a reply is ranked by it.

use super::{SuggestAnswer, SuggestionKind};
use crate::morpheme_stats::Training;
use crate::verdict::WordVerdict;
use crate::Source;

/// What `training` adds to the cost of the word `verdict` accepted: its commonest reading's, ignoring guessed readings.
pub(super) fn penalty_of(training: &Training, verdict: &WordVerdict) -> u64 {
    training.penalty(
        verdict
            .structured
            .iter()
            .filter(|a| !a.guessed && !a.morpheme_ids.contains(&u32::MAX))
            .map(|a| a.morpheme_ids.as_slice()),
    )
}

/// The tier a suggestion is in: the script swap, then by edits.
fn tier(kind: SuggestionKind, edits: u8) -> u8 {
    if kind == SuggestionKind::Script {
        0
    } else {
        1 + edits
    }
}

/// `rank` on an answer, returned.
pub(super) fn ranked(mut answer: SuggestAnswer, max_cost: Option<u64>) -> SuggestAnswer {
    rank(&mut answer, max_cost);
    answer
}

/// Adds each grammar suggestion's penalty to its cost without letting it reach the next distinct cost in the response or pass `max_cost`, then orders the group by tier and the new cost, stably; a count never moves a candidate across a tier.
pub(super) fn rank(answer: &mut SuggestAnswer, max_cost: Option<u64>) {
    for group in &mut answer.results {
        if group.source != Source::Grammar || group.suggestions.iter().all(|s| s.penalty_units == 0)
        {
            continue;
        }
        let mut bases: Vec<u64> = group.suggestions.iter().map(|s| s.cost_units).collect();
        bases.sort_unstable();
        bases.dedup();
        // The cheapest base in each higher tier: a penalty never lifts a candidate past it (the tier floor makes it at least this tier's top base).
        let mut above = [u64::MAX; 8];
        for s in &group.suggestions {
            let t = usize::from(tier(s.kind, s.edits)).min(7);
            above[t] = above[t].min(s.cost_units);
        }
        for t in (0..7).rev() {
            above[t] = above[t].min(above[t + 1]);
        }
        for s in &mut group.suggestions {
            if s.kind == SuggestionKind::Script {
                continue;
            }
            let next = bases.partition_point(|&b| b <= s.cost_units);
            let room = bases
                .get(next)
                .map_or(u64::MAX, |&b| b.saturating_sub(1))
                .min(max_cost.unwrap_or(u64::MAX))
                .min(above[(usize::from(tier(s.kind, s.edits)) + 1).min(7)]);
            s.cost_units = s
                .cost_units
                .saturating_add(s.penalty_units)
                .min(room.max(s.cost_units));
        }
        group
            .suggestions
            .sort_by_key(|s| (tier(s.kind, s.edits), s.cost_units));
    }
}

#[cfg(test)]
#[path = "suggest_rank_tests.rs"]
mod tests;
