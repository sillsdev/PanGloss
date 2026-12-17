//! Training counts in `suggest`'s order: each candidate's score carries the surprise of its word.

use crate::morpheme_stats::Training;
use crate::suggest_weights::Frequency;
use crate::verdict::WordVerdict;

/// What `training` adds to the score of the word `verdict` accepted: the surprise of all its readings together, ignoring guessed ones; a supplied root is scored as an Added stem.
pub(super) fn penalty_of(training: &Training, verdict: &WordVerdict, weights: &Frequency) -> u64 {
    training.penalty(
        verdict
            .structured
            .iter()
            .filter(|a| !a.guessed)
            .map(|a| a.morpheme_ids.as_slice()),
        weights,
    )
}

#[cfg(test)]
#[path = "suggest_rank_tests.rs"]
mod tests;
