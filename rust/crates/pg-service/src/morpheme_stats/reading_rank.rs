//! Opt-in ordering of one word's readings by their word-shape probability (`#2139`).
//!
//! The score is [`Shape::reading_probability`] of the reading's roots and affixes under the
//! loaded counts. Ordering never adds or removes a reading: a reading the counts cannot score
//! (guessed, or one that names a morpheme the counts do not know) keeps its place relative to the
//! others, after every scored reading.

use pg_parse::WordAnalysis;

use super::shape::ShapeReading;
use super::training::Training;

/// The probability of each of `analyses` under `training`, index-aligned with `analyses`.
///
/// `None` marks a reading with no score: a guessed root has no counts (the convention of
/// `ranking::signals`), a reading with no root or an unmapped morpheme cannot be mapped, and a
/// probability that is not finite is never written. No lexicon is attached, so no stem is added.
pub fn shape_scores(training: &Training, analyses: &[WordAnalysis]) -> Vec<Option<f64>> {
    analyses
        .iter()
        .map(|analysis| {
            if analysis.guessed {
                return None;
            }
            let (roots, affixes) = training.mapper().reading_of(analysis)?;
            let score = training.shape().reading_probability(
                ShapeReading {
                    roots: &roots,
                    affixes: &affixes,
                },
                &[],
            );
            kept_score(score)
        })
        .collect()
}

/// A probability worth listing: finite and not negative, so an underflowed `0.0` of a valid reading still counts as a score.
fn kept_score(score: f64) -> Option<f64> {
    (score.is_finite() && score >= 0.0).then_some(score)
}

/// The original indices of `scores` in the order readings are listed: highest score first, equal scores in their original order, unscored readings last in their original order.
pub fn rank_order(scores: &[Option<f64>]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..scores.len()).collect();
    order.sort_by(|&a, &b| match (scores[a], scores[b]) {
        (Some(x), Some(y)) => y.total_cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_underflowed_zero_is_a_score_and_a_non_finite_or_negative_one_is_not() {
        assert_eq!(kept_score(0.0), Some(0.0));
        assert_eq!(kept_score(0.5), Some(0.5));
        assert_eq!(kept_score(f64::NAN), None);
        assert_eq!(kept_score(f64::INFINITY), None);
        assert_eq!(kept_score(-1.0), None);
    }

    #[test]
    fn highest_score_first_and_ties_keep_the_original_order() {
        let scores = [Some(0.25), Some(0.5), Some(0.25), Some(0.5), Some(0.75)];
        assert_eq!(rank_order(&scores), vec![4, 1, 3, 0, 2]);
    }

    #[test]
    fn unscored_readings_come_last_in_their_original_order() {
        let scores = [None, Some(0.1), None, Some(0.2)];
        assert_eq!(rank_order(&scores), vec![3, 1, 0, 2]);
    }

    #[test]
    fn nothing_to_rank_is_an_empty_order() {
        assert!(rank_order(&[]).is_empty());
        assert_eq!(rank_order(&[None]), vec![0]);
    }

    #[test]
    fn the_order_is_a_permutation_even_with_zero_scores() {
        let scores = [Some(0.0), Some(0.0), Some(f64::MIN_POSITIVE)];
        let order = rank_order(&scores);
        assert_eq!(order, vec![2, 0, 1]);
    }
}
