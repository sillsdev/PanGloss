//! Expectation-maximisation division of an ambiguous word's units over its readings.

use super::count::{credit_reading, shares, ParsedWord, ReadingShape, WeightingReport};
use super::document::SPLIT_SCALE;
use super::shape::{Shape, ShapeCounts, ShapeLexicon, ShapeReading, ShapeRoot};
use crate::morpheme_stats::CountError;

/// The units moved by a round, over all units, below which the counts are taken as settled.
const SETTLED: f64 = 1e-4;

/// Starts from the uniform division, then at most `max_rounds` times re-divides every word over its readings in proportion to each reading's probability under the counts of the round before, the probability ranking scores with.
pub(super) fn reweight(
    lexicon: &ShapeLexicon,
    words: &[ParsedWord],
    max_rounds: u32,
) -> Result<(ShapeCounts, WeightingReport), CountError> {
    let mut units: Vec<Vec<u64>> = words
        .iter()
        .map(|w| shares(w.readings.len()).collect())
        .collect();
    let mut counts = tally(words, &units);
    let all_units = words
        .iter()
        .map(|w| u128::from(w.types) * u128::from(SPLIT_SCALE))
        .sum::<u128>() as f64;
    let mut report = WeightingReport {
        rounds: 0,
        converged: false,
    };
    if words.is_empty() {
        report.converged = true;
        return Ok((counts, report));
    }
    for _ in 0..max_rounds {
        let shape = Shape::new(&counts, lexicon.clone())
            .map_err(|e| CountError::Inventory(e.to_string()))?;
        let mut moved = 0u64;
        for (word, current) in words.iter().zip(units.iter_mut()) {
            let next = divide(&shape, word);
            moved += word.types
                * current
                    .iter()
                    .zip(&next)
                    .map(|(a, b)| a.abs_diff(*b))
                    .sum::<u64>();
            *current = next;
        }
        counts = tally(words, &units);
        report.rounds += 1;
        if (moved as f64) < SETTLED * all_units {
            report.converged = true;
            break;
        }
    }
    Ok((counts, report))
}

fn tally(words: &[ParsedWord], units: &[Vec<u64>]) -> ShapeCounts {
    let mut counts = ShapeCounts::new();
    for (word, shares) in words.iter().zip(units) {
        for (reading, share) in word.readings.iter().zip(shares) {
            credit_reading(&mut counts, reading, word.types * share);
        }
    }
    counts
}

/// The roots of a counted reading, as ranking names them.
fn roots_of(reading: &ReadingShape) -> Option<(Vec<ShapeRoot>, &[u32])> {
    let (roots, affixes): (&[(Option<u32>, u32)], &[u32]) = match reading {
        ReadingShape::Empty => return None,
        ReadingShape::Single {
            class,
            root,
            affixes,
        } => {
            return Some((vec![shape_root(*root, *class)], affixes));
        }
        ReadingShape::Compound { roots, affixes } => (roots, affixes),
    };
    Some((
        roots.iter().map(|&(r, c)| shape_root(r, c)).collect(),
        affixes,
    ))
}

fn shape_root(root: Option<u32>, class: u32) -> ShapeRoot {
    root.map_or(ShapeRoot::Added { class }, ShapeRoot::Lexical)
}

/// `SPLIT_SCALE` units over `word`'s readings in proportion to their probabilities under `shape`; the uniform division when none of them has one.
fn divide(shape: &Shape, word: &ParsedWord) -> Vec<u64> {
    let weights: Vec<f64> = word
        .readings
        .iter()
        .map(|reading| {
            roots_of(reading).map_or(0.0, |(roots, affixes)| {
                shape.reading_probability(
                    ShapeReading {
                        roots: &roots,
                        affixes,
                    },
                    &[],
                )
            })
        })
        .collect();
    split(&weights)
}

/// `SPLIT_SCALE` units in proportion to `weights`; a NaN, infinite or non-positive weight counts as none so one bad reading cannot void the rest, and the uniform division when none is left.
fn split(weights: &[f64]) -> Vec<u64> {
    let weights: Vec<f64> = weights
        .iter()
        .map(|&w| if w.is_finite() && w > 0.0 { w } else { 0.0 })
        .collect();
    let sum: f64 = weights.iter().sum();
    if !(sum.is_finite() && sum > 0.0) {
        return shares(weights.len()).collect();
    }
    // Rounded cumulative shares, so the units always add to exactly SPLIT_SCALE and are never negative.
    let last = weights.len() - 1;
    let (mut cumulative, mut given) = (0.0f64, 0u64);
    weights
        .iter()
        .enumerate()
        .map(|(i, w)| {
            cumulative += w / sum;
            let upto = if i == last {
                SPLIT_SCALE
            } else {
                ((cumulative * SPLIT_SCALE as f64).round() as u64).clamp(given, SPLIT_SCALE)
            };
            let unit = upto - given;
            given = upto;
            unit
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT_R0: u32 = 0;
    const ROOT_R1: u32 = 1;

    fn lexicon() -> ShapeLexicon {
        ShapeLexicon::new(vec![3], vec![0, 0, 0], vec![1]).unwrap()
    }

    fn single(root: u32, affixes: &[u32]) -> ReadingShape {
        ReadingShape::Single {
            class: 0,
            root: Some(root),
            affixes: affixes.to_vec(),
        }
    }

    fn word(readings: Vec<ReadingShape>) -> ParsedWord {
        ParsedWord { types: 1, readings }
    }

    /// Ten words only `r0` explains, and one word `r0` and `r1` both explain.
    fn corpus() -> Vec<ParsedWord> {
        let mut words: Vec<ParsedWord> =
            (0..10).map(|_| word(vec![single(ROOT_R0, &[0])])).collect();
        words.push(word(vec![single(ROOT_R0, &[0]), single(ROOT_R1, &[0])]));
        words
    }

    fn root_total(counts: &ShapeCounts, root: u32) -> u64 {
        counts
            .root_totals()
            .find(|&(r, _)| r == root)
            .map_or(0, |(_, n)| n)
    }

    #[test]
    fn a_rare_split_gives_its_mass_to_the_common_root() {
        let words = corpus();
        let (uniform, none) = reweight(&lexicon(), &words, 0).unwrap();
        assert_eq!(none.rounds, 0);
        assert_eq!(root_total(&uniform, ROOT_R1), SPLIT_SCALE / 2);
        let (em, report) = reweight(&lexicon(), &words, 10).unwrap();
        assert!(report.rounds >= 1);
        assert!(
            root_total(&em, ROOT_R1) < SPLIT_SCALE / 10,
            "{}",
            root_total(&em, ROOT_R1)
        );
        assert_eq!(
            root_total(&em, ROOT_R0) + root_total(&em, ROOT_R1),
            11 * SPLIT_SCALE
        );
    }

    #[test]
    fn unambiguous_words_keep_their_whole_unit() {
        let words: Vec<ParsedWord> = (0..4).map(|i| word(vec![single(i % 2, &[])])).collect();
        let (uniform, _) = reweight(&lexicon(), &words, 0).unwrap();
        let (em, report) = reweight(&lexicon(), &words, 10).unwrap();
        assert_eq!(em, uniform);
        assert!(report.converged);
        assert_eq!(report.rounds, 1);
    }

    #[test]
    fn the_same_words_give_the_same_counts_in_any_order() {
        let mut words = corpus();
        let (forward, _) = reweight(&lexicon(), &words, 10).unwrap();
        words.reverse();
        let (backward, _) = reweight(&lexicon(), &words, 10).unwrap();
        assert_eq!(forward, backward);
    }

    #[test]
    fn more_rounds_than_needed_change_nothing_once_settled() {
        let (few, _) = reweight(&lexicon(), &corpus(), 30).unwrap();
        let (many, report) = reweight(&lexicon(), &corpus(), 100).unwrap();
        assert!(report.converged && report.rounds < 100);
        assert_eq!(few, many);
    }

    #[test]
    fn a_nan_infinite_or_non_positive_weight_counts_as_none() {
        let bad = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 0.0];
        for b in bad {
            assert_eq!(
                split(&[b, 3.0, 1.0]),
                vec![0, SPLIT_SCALE * 3 / 4, SPLIT_SCALE / 4]
            );
        }
        assert_eq!(split(&bad), vec![SPLIT_SCALE / 5; 5]);
    }

    #[test]
    fn no_words_is_no_counts_and_settled() {
        let (counts, report) = reweight(&lexicon(), &[], 10).unwrap();
        assert!(counts.is_empty());
        assert_eq!((report.rounds, report.converged), (0, true));
    }

    #[test]
    fn a_word_no_reading_of_which_has_a_probability_keeps_the_even_split() {
        let only_empty = word(vec![ReadingShape::Empty, ReadingShape::Empty]);
        let shape = Shape::new(&ShapeCounts::new(), lexicon()).unwrap();
        assert_eq!(divide(&shape, &only_empty), vec![SPLIT_SCALE / 2; 2]);
    }

    #[test]
    fn the_division_always_adds_to_the_whole_unit() {
        let (counts, _) = reweight(&lexicon(), &corpus(), 10).unwrap();
        let shape = Shape::new(&counts, lexicon()).unwrap();
        let three = word(vec![
            single(ROOT_R0, &[]),
            single(ROOT_R1, &[]),
            single(2, &[0]),
        ]);
        let units = divide(&shape, &three);
        assert_eq!(units.iter().sum::<u64>(), SPLIT_SCALE);
    }
}
