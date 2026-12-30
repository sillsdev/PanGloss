//! Fixed Unicode edge-case fuzz suite for `speller-bench`.

use serde::Serialize;

/// One fixed fuzz input and whether accepting it constitutes an unexpected accept.
pub(crate) struct FuzzCase {
    pub(crate) word: &'static str,
    pub(crate) allow_accept: bool,
}

/// Summary metrics for the Unicode edge-case fuzz suite.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FuzzReport {
    pub cases: usize,
    pub crashes: u64,
    pub timeouts: u64,
    pub unexpected_accepts: u64,
    pub max_ms: f64,
}

/// Fixed Unicode edge-case corpus covering empty, combining marks, ZWJ/ZWNJ, RTL/mixed scripts, overlong strings, punctuation/digits, and NFD vs NFC.
pub(crate) const FUZZ_CASES: &[FuzzCase] = &[
    // Empty and whitespace.
    FuzzCase {
        word: "",
        allow_accept: false,
    },
    FuzzCase {
        word: " ",
        allow_accept: false,
    },
    // Combining marks and stacked diacritics.
    FuzzCase {
        word: "\u{0301}",
        allow_accept: false,
    },
    FuzzCase {
        word: "a\u{0301}\u{0302}\u{0303}\u{0304}\u{0308}\u{0323}",
        allow_accept: false,
    },
    // ZWJ and ZWNJ joiners.
    FuzzCase {
        word: "\u{200C}",
        allow_accept: false,
    },
    FuzzCase {
        word: "\u{200D}",
        allow_accept: false,
    },
    FuzzCase {
        word: "k\u{200C}a\u{200D}t",
        allow_accept: false,
    },
    // RTL and mixed scripts.
    FuzzCase {
        word: "\u{0643}\u{062A}\u{0627}\u{0628}",
        allow_accept: false,
    },
    FuzzCase {
        word: "abc\u{0430}\u{0431}\u{0432}\u{0B95}\u{0BB2}",
        allow_accept: false,
    },
    FuzzCase {
        word: "\u{202E}tac\u{202C}",
        allow_accept: false,
    },
    // Overlong strings (65 chars and 128 chars).
    FuzzCase {
        word: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        allow_accept: false,
    },
    FuzzCase {
        word: "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        allow_accept: false,
    },
    // Punctuation and digits.
    FuzzCase {
        word: "12345",
        allow_accept: false,
    },
    FuzzCase {
        word: "!@#$%^&*()_+-=[]{}|;:',.<>?/",
        allow_accept: false,
    },
    // NFD vs NFC equivalence cases may be legitimately accepted by grammars/dictionaries that contain the word.
    FuzzCase {
        word: "cafe\u{0301}",
        allow_accept: true,
    },
    FuzzCase {
        word: "caf\u{00E9}",
        allow_accept: true,
    },
];

/// Runs `eval` over the fixed fuzz corpus and records crashes, timeouts, unexpected accepts, and max latency.
pub(crate) fn run_fuzz<F>(mut eval: F) -> FuzzReport
where
    F: FnMut(&str) -> Result<(bool, bool), ()>,
{
    let mut crashes = 0u64;
    let mut timeouts = 0u64;
    let mut unexpected_accepts = 0u64;
    let mut max_ms = 0.0f64;
    for case in FUZZ_CASES {
        let started = std::time::Instant::now();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| eval(case.word)));
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        if elapsed_ms > max_ms {
            max_ms = elapsed_ms;
        }
        match outcome {
            Err(_) | Ok(Err(())) => crashes += 1,
            Ok(Ok((accepted, timed_out))) => {
                if timed_out {
                    timeouts += 1;
                }
                if accepted && !case.allow_accept {
                    unexpected_accepts += 1;
                }
            }
        }
    }
    FuzzReport {
        cases: FUZZ_CASES.len(),
        crashes,
        timeouts,
        unexpected_accepts,
        max_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzz_counts_crashes_timeouts_and_unexpected_accepts() {
        let report = run_fuzz(|word| {
            if word.is_empty() {
                return Ok((false, false));
            }
            if word == " " {
                return Ok((true, false));
            }
            if word == "\u{0301}" {
                return Ok((false, true));
            }
            if word == "\u{200C}" {
                return Err(());
            }
            Ok((false, false))
        });
        assert_eq!(report.cases, FUZZ_CASES.len());
        assert_eq!(report.crashes, 1);
        assert_eq!(report.timeouts, 1);
        assert_eq!(report.unexpected_accepts, 1);
        assert!(report.max_ms >= 0.0);
    }
}
