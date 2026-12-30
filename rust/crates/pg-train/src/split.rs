//! Deterministic, platform-independent held-out corpus splitter using SHA-256 bucketing.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Default fraction of non-blank lines routed to the held-out split (`10%`); duplicate lines are retained and grouped in the same partition.
pub const DEFAULT_HELD_OUT_RATIO: f64 = 0.10;
/// Default deterministic seed (`"PGTRAIN1"` in ASCII).
pub const DEFAULT_SPLIT_SEED: u64 = 0x5047_5452_4149_4E31;

/// Invalid split configuration rejected before reading corpus lines.
#[derive(Debug, Error, PartialEq)]
pub enum SplitError {
    #[error("held_out_ratio must be finite and strictly between 0.0 and 1.0 (got {ratio})")]
    InvalidRatio { ratio: f64 },
}

/// Partition of non-blank input lines into training and held-out sets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorpusSplit {
    pub train: Vec<String>,
    pub held_out: Vec<String>,
}

fn bucket_for_line(seed: u64, line: &str) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(seed.to_le_bytes());
    hasher.update(b"\0");
    hasher.update(line.as_bytes());
    let digest = hasher.finalize();
    u64::from_le_bytes(digest[..8].try_into().expect("SHA-256 digest is 32 bytes"))
}

fn ratio_threshold(held_out_ratio: f64) -> Result<u128, SplitError> {
    if !held_out_ratio.is_finite() || held_out_ratio <= 0.0 || held_out_ratio >= 1.0 {
        return Err(SplitError::InvalidRatio {
            ratio: held_out_ratio,
        });
    }
    const SPACE: f64 = (1u128 << 64) as f64;
    Ok((held_out_ratio * SPACE) as u128)
}

/// Splits UTF-8 lines deterministically into [`CorpusSplit`] using SHA-256 of `(seed, line)`, skipping blank lines.
/// Identical verses always land on the same side, avoiding platform-dependent `HashMap` or `RandomState` order.
pub fn split_corpus_lines(
    input: &str,
    held_out_ratio: f64,
    seed: u64,
) -> Result<CorpusSplit, SplitError> {
    let threshold = ratio_threshold(held_out_ratio)?;
    let mut train = Vec::new();
    let mut held_out = Vec::new();

    for line in input.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let bucket = u128::from(bucket_for_line(seed, line));
        if bucket < threshold {
            held_out.push(line.to_string());
        } else {
            train.push(line.to_string());
        }
    }

    Ok(CorpusSplit { train, held_out })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_is_deterministic_and_seed_sensitive() {
        let corpus: String = (0..500)
            .map(|i| format!("verse-{i:04}: sample text\n"))
            .collect();
        let a = split_corpus_lines(&corpus, DEFAULT_HELD_OUT_RATIO, DEFAULT_SPLIT_SEED).unwrap();
        let b = split_corpus_lines(&corpus, DEFAULT_HELD_OUT_RATIO, DEFAULT_SPLIT_SEED).unwrap();
        let c =
            split_corpus_lines(&corpus, DEFAULT_HELD_OUT_RATIO, DEFAULT_SPLIT_SEED + 1).unwrap();

        assert_eq!(a, b);
        assert_ne!(a.held_out, c.held_out);
        assert_eq!(a.train.len() + a.held_out.len(), 500);
        // Roughly 10% held out on 500 lines (loose statistical band to stay rock-solid).
        assert!(
            (25..=80).contains(&a.held_out.len()),
            "unexpected held-out count {}",
            a.held_out.len()
        );
    }

    #[test]
    fn skips_blank_lines_and_keeps_duplicate_verses_together() {
        let corpus = "\n  \t \r\nalpha\nbeta\nalpha\n\ngamma\n";
        let split = split_corpus_lines(corpus, 0.5, 42).unwrap();
        assert_eq!(split.train.len() + split.held_out.len(), 4);

        let alpha_in_train = split.train.iter().filter(|l| l.as_str() == "alpha").count();
        let alpha_in_held = split
            .held_out
            .iter()
            .filter(|l| l.as_str() == "alpha")
            .count();
        assert!(
            (alpha_in_train == 2 && alpha_in_held == 0)
                || (alpha_in_train == 0 && alpha_in_held == 2)
        );
    }

    #[test]
    fn handles_empty_and_single_line_inputs() {
        let empty = split_corpus_lines("  \n\t\n", DEFAULT_HELD_OUT_RATIO, 7).unwrap();
        assert!(empty.train.is_empty());
        assert!(empty.held_out.is_empty());

        let one = split_corpus_lines("only one verse\n", DEFAULT_HELD_OUT_RATIO, 7).unwrap();
        assert_eq!(one.train.len() + one.held_out.len(), 1);
    }

    #[test]
    fn rejects_invalid_ratios() {
        for bad in [0.0, 1.0, -0.1, 1.2, f64::NAN, f64::INFINITY] {
            let err = split_corpus_lines("a\nb\n", bad, DEFAULT_SPLIT_SEED).unwrap_err();
            match err {
                SplitError::InvalidRatio { ratio } => {
                    assert!(
                        (ratio.is_nan() && bad.is_nan()) || ratio == bad,
                        "expected {bad}, got {ratio}"
                    );
                }
            }
        }
    }
}
