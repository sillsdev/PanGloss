//! The proposal-ratio check over an evaluated plan.

use super::word_evidence::WordEvidence;
use super::*;

/// Read-only evidence returned by the opt-in observed evaluator. `None` means evaluation failed
/// before a complete evidence vector existed; `Some(empty)` is a real, observed empty corpus.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeEvaluationObservation {
    pub requested_strategy: EmissionStrategy,
    pub evaluation: RuntimeEvaluation,
    pub words: Option<Vec<WordEvidence>>,
}

/// `Clone` so `RunEvaluationCache` can serve one candidate's whole measurement to the next candidate compiling to the identical network; the clone is bounded by the distinct-net count, not the plan count. No separate `divergence` field: `RuntimeEvaluation::divergence` is this candidate's divergence, and a second copy here would only invite drift.
#[derive(Debug, Clone)]
pub struct EvaluatedPlan {
    pub(super) evaluation: RuntimeEvaluation,
    pub(super) words: Option<Vec<WordEvidence>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalRatioViolation {
    pub strategy: EmissionStrategy,
    pub numerator: u64,
    pub denominator: u64,
    pub threshold: u64,
}

impl std::fmt::Display for ProposalRatioViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "proposal ratio violation: strategy={:?} numerator={} denominator={} threshold={}",
            self.strategy, self.numerator, self.denominator, self.threshold
        )
    }
}

impl std::error::Error for ProposalRatioViolation {}

pub fn check_proposal_ratio(
    strategy: EmissionStrategy,
    numerator: u64,
    denominator: u64,
    threshold: u64,
) -> Result<(), ProposalRatioViolation> {
    if numerator > denominator.saturating_mul(threshold) {
        Err(ProposalRatioViolation {
            strategy,
            numerator,
            denominator,
            threshold,
        })
    } else {
        Ok(())
    }
}
