//! Oracle outcomes per word and the fault raised when a corpus cannot be prepared.

use super::*;

/// What the ground-truth oracle concluded about ONE corpus occurrence: deliberately no `TimedOut`/`MemoryCapped` variant, since a wall-clock outcome is unreproducible under load and can mask a real work-cap exhaustion, so both become whole-run `OraclePreparationFault`s instead of per-word exclusions.
#[derive(Debug, Clone)]
pub(super) enum OracleOutcome {
    /// The oracle finished this occurrence within its work cap. The analyses are the ground truth.
    Complete(Vec<WordAnalysis>),
    /// The oracle exhausted its work cap on this occurrence — the only eligibility classifier, deterministic per (grammar, word, cap).
    WorkCapped,
}

#[derive(Debug, Clone)]
pub(super) struct PreparedWord {
    pub(super) word: String,
    pub(super) outcome: OracleOutcome,
}

/// A liveness/resource bound tripped while preparing the ground truth, so eligibility could NOT be
/// determined for the requested corpus.
///
/// Every variant is a whole-run abort. None of them is, or may become, a per-word exclusion — see
/// `OracleOutcome` for why that is a type-level guarantee rather than a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OraclePreparationFault {
    /// The wall-clock liveness net tripped before the work cap could classify this word, so the honest report is "could not determine", never "excluded".
    LivenessNetTripped {
        word: String,
        requested_ordinal: u64,
        net: Duration,
    },
    /// The declared resident-memory ceiling was exceeded during preparation — reported explicitly rather than left as a silent kill with no row emitted.
    MemoryCeilingExceeded {
        word: String,
        requested_ordinal: u64,
        ceiling_bytes: u64,
        observed_bytes: u64,
    },
    /// A memory ceiling was declared but this build cannot read the process's resident set; refusing rather than silently ignoring the ceiling.
    MemoryCeilingUnobservable { ceiling_bytes: u64 },
}

impl std::fmt::Display for OraclePreparationFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LivenessNetTripped {
                word,
                requested_ordinal,
                net,
            } => write!(
                f,
                "oracle liveness net tripped on word {word:?} (requested ordinal \
                 {requested_ordinal}) after {net:?} -- eligibility could not be determined"
            ),
            Self::MemoryCeilingExceeded {
                word,
                requested_ordinal,
                ceiling_bytes,
                observed_bytes,
            } => write!(
                f,
                "oracle memory ceiling exceeded on word {word:?} (requested ordinal \
                 {requested_ordinal}): {observed_bytes} bytes resident against a declared ceiling \
                 of {ceiling_bytes} -- eligibility could not be determined"
            ),
            Self::MemoryCeilingUnobservable { ceiling_bytes } => write!(
                f,
                "an oracle memory ceiling of {ceiling_bytes} bytes was declared but this build \
                 cannot sample resident memory -- eligibility could not be determined"
            ),
        }
    }
}

impl std::error::Error for OraclePreparationFault {}
