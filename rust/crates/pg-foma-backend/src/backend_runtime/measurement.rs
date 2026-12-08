//! Measuring one plan and certifying it, with budget-breach reporting.

use super::certify::certify_corpus_with_execution_evidence;
use super::identity::corpus_hash;
use super::word_evidence::WordEvidence;
use super::*;

/// Runs `words` through `analyzer`, scores, budget-checks, and certifies against `expected` — shared by every evaluation strategy so only the network-acquisition step can differ between them. The ordinary (unobserved) measurement; `words` is always `None` in `EvaluatedPlan`.
#[allow(clippy::too_many_arguments)]
pub(super) fn measure_and_certify(
    realized_strategy: EmissionStrategy,
    grammar: &Grammar,
    analyzer: &mut FomaAnalyzer,
    words: &[String],
    expected: &[(String, Vec<WordAnalysis>)],
    budget: RuntimeBudget,
    states: u64,
    arcs: u64,
    build: u64,
) -> EvaluatedPlan {
    measure_and_certify_inner::<false>(
        realized_strategy,
        grammar,
        analyzer,
        words,
        expected,
        budget,
        states,
        arcs,
        build,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn measure_and_certify_observed(
    realized_strategy: EmissionStrategy,
    grammar: &Grammar,
    analyzer: &mut FomaAnalyzer,
    words: &[String],
    expected: &[(String, Vec<WordAnalysis>)],
    budget: RuntimeBudget,
    states: u64,
    arcs: u64,
    build: u64,
) -> EvaluatedPlan {
    measure_and_certify_inner::<true>(
        realized_strategy,
        grammar,
        analyzer,
        words,
        expected,
        budget,
        states,
        arcs,
        build,
    )
}

/// The first declared resource limit `score` exceeds, in the fixed dimension order below, or `None` — kept as one function rather than two inline copies, since a net-level dedup hit re-decides this on its own `build` time, and two copies would risk drifting in the ORDER, which decides which dimension a breach names.
pub(super) fn budget_breach(
    score: &Score,
    budget: RuntimeBudget,
) -> Option<(&'static str, u64, u64)> {
    [
        ("states", score.states, budget.states),
        ("arcs", score.arcs, budget.arcs),
        ("build", score.build, budget.build),
        ("apply", score.apply, budget.apply),
        ("proposals", score.proposals, budget.proposals),
        ("confirmation", score.confirmation, budget.confirmation),
    ]
    .into_iter()
    .find_map(|(dimension, value, limit)| {
        limit
            .filter(|limit| value > *limit)
            .map(|limit| (dimension, value, limit))
    })
}

/// Fail-closed health for a candidate that never reached a completed FST to assess -- "could not look" must never read as "everything is fine".
pub(super) fn unassessed_production_health(detail: String) -> HealthReport {
    HealthReport::new(vec![HealthFinding::new(
        FindingCode::BuildProcessFailed,
        Severity::NotProductionReady,
        Phase::Compile,
        Metric::UnknownUnboundedWork,
        MetricValue::Unbounded,
        ValueProvenance::Observed,
        detail,
    )])
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn measure_and_certify_inner<const OBSERVE: bool>(
    realized_strategy: EmissionStrategy,
    grammar: &Grammar,
    analyzer: &mut FomaAnalyzer,
    words: &[String],
    expected: &[(String, Vec<WordAnalysis>)],
    budget: RuntimeBudget,
    states: u64,
    arcs: u64,
    build: u64,
) -> EvaluatedPlan {
    // Computed once and shared by every return below: a pure function of (grammar, strategy), not of `words`.
    let production_health = match assess_completed_fst(grammar, realized_strategy) {
        Ok(admission) => admission.health().clone(),
        Err(e) => {
            unassessed_production_health(format!("production admission assessment failed: {e}"))
        }
    };
    let mut actual = Vec::new();
    let mut observed_proposals = OBSERVE.then(|| Vec::with_capacity(words.len()));
    let mut apply: u64 = 0;
    let mut proposals: u64 = 0;
    let mut confirmation: u64 = 0;
    let mut confirmation_work: u64 = 0;
    let mut raw_paths: u64 = 0;
    // The per-word apply-path envelope, declared and never unbounded by default — see DEFAULT_EVALUATION_APPLY_PATH_BUDGET for the measurement behind the default.
    let apply_budget = budget.resolved_apply_budget();
    for w in words {
        let t = Instant::now();
        // One call for both evidence modes: the non-observed arm just drops the candidate vector, so a refusal can't depend on which mode is active by construction, not by keeping two call sites in sync.
        let budgeted =
            analyzer.analyze_word_with_diagnostics_budgeted_with_candidates(w, &apply_budget);
        let (outcome, diagnostics, proposals_for_word) = match budgeted {
            ProfiledFomaApplyOutcomeWithCandidates::Complete(profiled) => (
                profiled.outcome,
                profiled.diagnostics,
                OBSERVE.then_some(profiled.candidates),
            ),
            // A refusal, not a truncation: the word proposed more than the declared envelope, so no partial proposal set is ever compared against the oracle, and the divergence is "nothing compared" rather than a clean zero.
            ProfiledFomaApplyOutcomeWithCandidates::Incomplete {
                dimension,
                value,
                limit,
                diagnostics,
            } => {
                let apply = apply.saturating_add(elapsed_ns(t).max(1));
                return EvaluatedPlan {
                    evaluation: RuntimeEvaluation {
                        certification: Certification::ResourceBreach {
                            dimension: format!("per-word apply {} ({w})", dimension.label()),
                            value: value as u64,
                            limit: limit as u64,
                        },
                        score: Score {
                            states,
                            arcs,
                            build,
                            apply,
                            proposals,
                            confirmation,
                            confirmation_work,
                            raw_paths: raw_paths.saturating_add(diagnostics.raw_paths as u64),
                        },
                        realized_strategy,
                        divergence: IdentityDivergence::not_compared(expected.len() as u64),
                        production_health: production_health.clone(),
                    },
                    words: None,
                };
            }
        };
        apply = apply.saturating_add(elapsed_ns(t).max(1));
        proposals = proposals.saturating_add(outcome.candidates_generated as u64);
        confirmation = confirmation.saturating_add(diagnostics.confirmation_calls as u64);
        confirmation_work = confirmation_work.saturating_add(diagnostics.confirmation_work as u64);
        raw_paths = raw_paths.saturating_add(diagnostics.raw_paths as u64);
        actual.push((w.clone(), outcome.structured));
        if let Some(proposals_for_word) = proposals_for_word {
            observed_proposals
                .as_mut()
                .expect("observed mode must initialize proposal evidence")
                .push(proposals_for_word);
        }
    }
    let score = Score {
        states,
        arcs,
        build,
        apply,
        proposals,
        confirmation,
        confirmation_work,
        raw_paths,
    };
    let breach = budget_breach(&score, budget);
    let (certification, divergence) = match breach {
        // A breach short-circuits before any comparison happens, so the honest divergence is "nothing compared", never a clean zero.
        Some((dimension, value, limit)) => (
            Certification::ResourceBreach {
                dimension: dimension.into(),
                value,
                limit,
            },
            IdentityDivergence::not_compared(expected.len() as u64),
        ),
        _ => {
            // Reaching here already proves a real backend built a network and evaluated every word in `words` -- that execution is the evidence, independent of how many raw candidates it happened to generate.
            let (verdict, divergence) = certify_corpus_with_execution_evidence(
                grammar,
                expected,
                &actual,
                !words.is_empty(),
            );
            let verdict = match verdict {
                Certification::FullHcConfirmed {
                    words: word_count, ..
                } => Certification::FullHcConfirmed {
                    words: word_count,
                    corpus_hash: corpus_hash(words),
                },
                failure => failure,
            };
            (verdict, divergence)
        }
    };
    let words = observed_proposals.map(|proposals| {
        expected
            .iter()
            .zip(actual)
            .zip(proposals)
            .map(|(((word, expected), (_, actual)), proposals)| {
                // Re-projected here (opt-in observed path only) rather than threaded out of certify_corpus, keeping the certification path free of an evidence out-parameter; `.ok()` is correct since a projection failing here failed there too, and the certification already carries the typed fault.
                let expected_identities = OccurrenceIdentities::project(expected, grammar).ok();
                let actual_identities = OccurrenceIdentities::project(&actual, grammar).ok();
                WordEvidence {
                    word: word.clone(),
                    expected: expected.clone(),
                    actual,
                    proposals,
                    expected_identities,
                    actual_identities,
                }
            })
            .collect()
    });
    EvaluatedPlan {
        evaluation: RuntimeEvaluation {
            certification,
            score,
            realized_strategy,
            divergence,
            production_health,
        },
        words,
    }
}
