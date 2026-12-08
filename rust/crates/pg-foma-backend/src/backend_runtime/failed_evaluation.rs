//! Builders for the evaluation recorded when a plan fails to build or run.

use super::*;

/// Shared constructor for every evaluation outcome whose `Score` is zeroed except `build`, so every future `Score` field addition has exactly one place to account for it instead of drifting across re-inlined literals.
pub(super) fn failed_evaluation(
    realized_strategy: EmissionStrategy,
    certification: Certification,
    build: u64,
    divergence: IdentityDivergence,
    production_health: HealthReport,
) -> RuntimeEvaluation {
    RuntimeEvaluation {
        realized_strategy,
        certification,
        score: Score {
            states: 0,
            arcs: 0,
            build,
            apply: 0,
            proposals: 0,
            confirmation: 0,
            confirmation_work: 0,
            raw_paths: 0,
        },
        divergence,
        production_health,
    }
}

/// A failure that happened before any occurrence could be compared, recorded as `not_compared` so this run cannot report the clean zero of one that actually compared. No completed FST was ever produced, so `production_health` is always the fail-closed verdict, never the grammar's own admission.
pub(super) fn failed_evaluated_over(
    realized_strategy: EmissionStrategy,
    certification: Certification,
    build: u64,
    occurrences: u64,
    production_health: HealthReport,
) -> EvaluatedPlan {
    let divergence = IdentityDivergence::not_compared(occurrences);
    EvaluatedPlan {
        evaluation: failed_evaluation(
            realized_strategy,
            certification,
            build,
            divergence,
            production_health,
        ),
        words: None,
    }
}

pub(super) fn build_failed_evaluated(
    realized_strategy: EmissionStrategy,
    reason: String,
    build: u64,
    occurrences: u64,
) -> EvaluatedPlan {
    let production_health = unassessed_production_health(reason.clone());
    failed_evaluated_over(
        realized_strategy,
        Certification::BuildFailed { reason },
        build,
        occurrences,
        production_health,
    )
}
