//! Training counts in `suggest`'s order (#1341): each reply is ranked from the counts held when it is sent.

use super::{SuggestAnswer, SuggestionKind};
use crate::morpheme_stats::{Reading, Training};
use crate::verdict::WordVerdict;
use crate::Source;

/// The most readings kept for one suggestion; a word with more has its commonest reading among the first by morpheme order or not at all.
const MAX_READINGS: usize = 16;

/// The distinct readings of an accepted word, as morpheme ordinals.
pub(super) fn evidence_of(verdict: &WordVerdict) -> Vec<Reading> {
    let mut readings: Vec<Reading> = verdict
        .structured
        .iter()
        .filter(|a| !a.guessed && !a.morpheme_ids.contains(&u32::MAX))
        .map(|a| a.morpheme_ids.clone())
        .collect();
    readings.sort();
    readings.dedup();
    readings.truncate(MAX_READINGS);
    readings
}

/// The tier a suggestion is in: tiers never mix whatever the costs.
fn tier(kind: SuggestionKind, edits: u8) -> u8 {
    if kind == SuggestionKind::Script {
        0
    } else {
        1 + edits
    }
}

/// Adds each grammar suggestion's penalty to its cost, then orders the group by tier and cost, stably.
pub(super) fn rank(training: &Training, answer: &mut SuggestAnswer) {
    for group in &mut answer.results {
        if group.source != Source::Grammar {
            continue;
        }
        for s in group.suggestions.iter_mut().filter(|s| s.source.is_none()) {
            s.cost_units += training.penalty(&s.evidence);
        }
        group
            .suggestions
            .sort_by_key(|s| (tier(s.kind, s.edits), s.cost_units));
    }
}

#[cfg(test)]
#[path = "suggest_rank_tests.rs"]
mod tests;
