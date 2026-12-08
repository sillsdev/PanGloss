//! The runtime budget and the evaluation measured against it.

use super::word_evidence::{
    DEFAULT_ORACLE_LIVENESS_NET, DEFAULT_ORACLE_MEMORY_CEILING_BYTES, DEFAULT_ORACLE_WORK_CAP,
};
use super::*;

#[derive(Debug, Clone, Copy, Default)]
pub struct RuntimeBudget {
    pub states: Option<u64>,
    pub arcs: Option<u64>,
    pub build: Option<u64>,
    pub apply: Option<u64>,
    pub proposals: Option<u64>,
    pub confirmation: Option<u64>,
    /// Ground-truth oracle work cap. UNLIKE every field above, `None` here does NOT mean
    /// "unbounded" — it means "caller did not override the default", because unbounded is exactly
    /// the defect this field exists to close (an unbounded oracle `Morpher` call is what hung the
    /// deep-truncation-chain grammar's pilot indefinitely). `evaluate_plans` resolves `None`
    /// to `DEFAULT_ORACLE_WORK_CAP`. A caller that genuinely wants the old unbounded behavior must
    /// say so explicitly with `Some(usize::MAX)`.
    pub oracle_work_cap: Option<usize>,
    /// Ground-truth oracle wall-clock LIVENESS NET — not a classifier. Same "`None` = use the
    /// default, not unbounded" convention as `oracle_work_cap` immediately above; resolves to
    /// `DEFAULT_ORACLE_LIVENESS_NET`. Tripping it aborts preparation with
    /// `OraclePreparationFault::LivenessNetTripped`.
    pub oracle_liveness_net: Option<Duration>,
    /// Declared resident-memory ceiling for oracle preparation, in bytes. Same `None` convention;
    /// resolves to `DEFAULT_ORACLE_MEMORY_CEILING_BYTES`. `Some(u64::MAX)` declares no ceiling
    /// (and is recorded as such in the evidence, so "unbounded" is a stated choice, not a silence).
    pub oracle_memory_ceiling: Option<u64>,
    /// CANDIDATE-side per-word raw `apply_up` path ceiling. Same "`None` = caller did not override
    /// the default, NOT unbounded" convention as `oracle_work_cap` above, and for the same reason in
    /// the mirror-image direction: the oracle field exists because an unbounded ORACLE hung the run,
    /// and this one exists because an unbounded CANDIDATE PROPOSE killed the process outright
    /// (see `crate::compose_budget::DEFAULT_EVALUATION_APPLY_PATH_BUDGET`
    /// for the full measurement and the calibration argument). Resolves to that constant. A caller
    /// that genuinely wants the old unbounded behavior must say so explicitly with `Some(usize::MAX)`.
    pub apply_path_budget: Option<usize>,
    /// CANDIDATE-side per-word distinct-candidate ceiling; same `None` convention, resolving to
    /// `crate::compose_budget::DEFAULT_EVALUATION_APPLY_CANDIDATE_BUDGET`.
    pub apply_candidate_budget: Option<usize>,
}

impl RuntimeBudget {
    /// The per-word apply-path envelope this budget puts in force, resolved.
    ///
    /// `Some(usize::MAX)` on either field is honoured as `None` on the `ApplyBudget` — i.e. genuinely
    /// unbounded — because that is the explicit opt-out the two field docs name, and
    /// `ApplyBudget`'s own caps are `Option`s where `None` already means unbounded. Anything else,
    /// including the ordinary `None`, resolves to the calibrated default.
    pub fn resolved_apply_budget(&self) -> ApplyBudget {
        fn resolve(declared: Option<usize>, default: usize) -> Option<usize> {
            match declared {
                Some(usize::MAX) => None,
                Some(limit) => Some(limit),
                None => Some(default),
            }
        }
        ApplyBudget::with_caps(
            resolve(
                self.apply_path_budget,
                crate::compose_budget::DEFAULT_EVALUATION_APPLY_PATH_BUDGET,
            ),
            resolve(
                self.apply_candidate_budget,
                crate::compose_budget::DEFAULT_EVALUATION_APPLY_CANDIDATE_BUDGET,
            ),
        )
    }

    pub fn resolved_oracle_work_cap(&self) -> usize {
        self.oracle_work_cap.unwrap_or(DEFAULT_ORACLE_WORK_CAP)
    }

    pub fn resolved_oracle_liveness_net(&self) -> Duration {
        self.oracle_liveness_net
            .unwrap_or(DEFAULT_ORACLE_LIVENESS_NET)
    }

    pub fn resolved_oracle_memory_ceiling(&self) -> u64 {
        self.oracle_memory_ceiling
            .unwrap_or(DEFAULT_ORACLE_MEMORY_CEILING_BYTES)
    }

    /// The three bounds, resolved, exactly as they are bound into the eligibility evidence.
    pub fn oracle_eligibility_config(&self) -> OracleEligibilityConfig {
        OracleEligibilityConfig {
            work_cap: self.resolved_oracle_work_cap() as u64,
            memory_ceiling_bytes: self.resolved_oracle_memory_ceiling(),
            liveness_net_ns: u64::try_from(self.resolved_oracle_liveness_net().as_nanos())
                .unwrap_or(u64::MAX),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeEvaluation {
    pub certification: Certification,
    pub score: Score,
    /// Which compiler ACTUALLY produced the measured network, as opposed to which one the candidate
    /// declared.
    ///
    /// These can differ, and the difference is invisible without this field. Anything attributing a
    /// measurement -- a report field, diagram caption, or comparison -- must read THIS, not the
    /// declared strategy.
    pub realized_strategy: EmissionStrategy,
    /// This candidate's counted `crate::parity::IdentityDivergence` over its own corpus pass.
    ///
    /// Exposed here -- rather than discarded at the `evaluate_plans_with_cache` /
    /// `evaluate_plans_observed_with_cache` boundary, as it used to be -- because
    /// `IdentityDivergence` is the one place in this crate that separates a recall failure
    /// (`oracle_only_identities`, ADR-0001's "never miss") from a surviving over-generation
    /// (`candidate_only_identities`, a soundness defect) with typed fields, and every caller of
    /// those two entry points is exactly who needs to see the split. `IdentityDivergence::not_compared`
    /// whenever this evaluation short-circuited before any occurrence could be compared (a
    /// resource breach, an excluded corpus, a per-word apply-budget refusal) -- see that
    /// constructor's own doc for why "nothing compared" must never read as a clean zero.
    pub divergence: IdentityDivergence,
    /// `grammar_admission::assess_completed_fst`'s verdict on THIS candidate,
    /// orthogonal to `certification`: `certification` answers accuracy/parity against the oracle,
    /// this answers publishability of the compiled artifact, and neither stands in for the other
    /// -- a candidate can be accurate but unpublishable (a partial-bearing grammar), or compile
    /// cleanly for production while still failing to reproduce the oracle.
    pub production_health: HealthReport,
}

impl RuntimeEvaluation {
    /// Selection needs BOTH answers: an accurate candidate that may not be published is not selectable.
    pub fn selectable(&self) -> bool {
        self.certification.selectable() && !self.production_blocks_publication()
    }

    /// The one place this candidate's `production_health` is turned into a publication verdict, so
    /// every caller (this type's own `selectable`, and anything threading the fact onward into a
    /// `ConfirmationEvidence`/`CandidateReport`) reads the SAME comparison rather than each
    /// re-deriving it against `Severity::NotProductionReady` by hand.
    pub fn production_blocks_publication(&self) -> bool {
        crate::grammar_admission::health_blocks_publication(&self.production_health)
    }
}
