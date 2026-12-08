//! Production evaluator for backend plans.

use crate::backend_accuracy::{AccuracyCounters, AccuracyVerdict, CandidateAccuracy};
use crate::backend_optimizer::{
    Certification, CorpusCompletenessEvidence, CorpusExclusion, OracleEligibilityConfig, Score,
};
use crate::compose_budget::{ApplyBudget, ComposeBudget};
use crate::composite::{FomaAnalyzer, ProfiledFomaApplyOutcomeWithCandidates};
use crate::enumerate::{EmissionStrategy, LoweredCandidate};
use crate::grammar_admission::assess_completed_fst;
use crate::health::{
    FindingCode, HealthFinding, HealthReport, Metric, MetricValue, Phase, Severity, ValueProvenance,
};
use crate::parity::{
    certified_occurrence, IdentityDivergence, IdentityMismatchDirection, OccurrenceIdentities,
    ParitySide,
};
use crate::tags::Candidate;
use crate::{analyzer::FomaProposer, backend::backend_for};
use pg_grammar::model::Grammar;
use pg_parse::WordAnalysis;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub mod certify;
mod failed_evaluation;
pub mod identity;
mod measurement;
pub mod oracle_outcome;
pub mod prepared_corpus;
pub mod proposal_ratio;
mod rss_sampler;
pub mod runtime_budget;
pub mod word_evidence;
use self::certify::corpus_completeness_evidence;
use self::failed_evaluation::{build_failed_evaluated, failed_evaluated_over};
use self::measurement::{
    measure_and_certify, measure_and_certify_observed, unassessed_production_health,
};
use self::oracle_outcome::OraclePreparationFault;
use self::prepared_corpus::{PreparedSelection, RunEvaluationCache};
use self::proposal_ratio::{EvaluatedPlan, RuntimeEvaluationObservation};
use self::runtime_budget::{RuntimeBudget, RuntimeEvaluation};

fn elapsed_ns(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

/// `EmissionStrategy::TunedSurfaceProbed`: the default compilation of this grammar, through `FomaProposer::new` (emit -> lexc -> foma compile).
pub(crate) fn evaluate_via_tuned_emit_mode<const OBSERVE: bool>(
    grammar: &Arc<Grammar>,
    words: &[String],
    expected: &[(String, Vec<WordAnalysis>)],
    budget: RuntimeBudget,
) -> EvaluatedPlan {
    let t = Instant::now();
    let proposer = match crate::analyzer::compile_proposer(grammar) {
        Ok(p) => p,
        Err(e) => {
            return build_failed_evaluated(
                EmissionStrategy::TunedSurfaceProbed,
                format!("tuned emit path failed to build: {e}"),
                elapsed_ns(t).max(1),
                expected.len() as u64,
            )
        }
    };
    let build = elapsed_ns(t).max(1);
    let (states, arcs) = proposer.network_counts();
    // No with_segment_query_encoder here: this net is in plain surface space, queried with plain NFD.
    let mut analyzer = FomaAnalyzer::from_precompiled_proposer(grammar, proposer);
    if OBSERVE {
        measure_and_certify_observed(
            EmissionStrategy::TunedSurfaceProbed,
            grammar,
            &mut analyzer,
            words,
            expected,
            budget,
            states.max(0) as u64,
            arcs.max(0) as u64,
            build,
        )
    } else {
        measure_and_certify(
            EmissionStrategy::TunedSurfaceProbed,
            grammar,
            &mut analyzer,
            words,
            expected,
            budget,
            states.max(0) as u64,
            arcs.max(0) as u64,
            build,
        )
    }
}

/// Evaluates every candidate through its own `EmissionStrategy`/`crate::backend::Backend` and the production
/// propose→confirm pipeline. The caller-provided order is preserved.
///
/// Each candidate is measured by the adapter it names; no candidate is rerouted to a different adapter.
///
/// # Neither positional NOR parallel-slice baseline state is used here
/// This function used to derive `is_baseline` from POSITION (`i == 0`), and a second entry point took
/// it as a parallel `&[bool]` kept honest only by a length assertion. Both are gone: the fact is
/// `crate::enumerate::LoweredCandidate::role`, carried by the candidate it is a fact about. See
/// `crate::enumerate::CandidateRole` for the two measured failures those shapes produced.
pub fn evaluate_plans(
    grammar: &Arc<Grammar>,
    plans: &[LoweredCandidate],
    words: &[String],
    budget: RuntimeBudget,
) -> Result<Vec<RuntimeEvaluation>, OraclePreparationFault> {
    let mut cache = RunEvaluationCache::prepare(grammar, words, budget)?;
    Ok(evaluate_plans_with_cache(
        grammar, plans, words, budget, &mut cache,
    ))
}

/// `evaluate_plans` against a caller-owned run cache, so one optimizer run shares a single prepared
/// oracle.
pub fn evaluate_plans_with_cache(
    grammar: &Arc<Grammar>,
    plans: &[LoweredCandidate],
    words: &[String],
    budget: RuntimeBudget,
    cache: &mut RunEvaluationCache,
) -> Vec<RuntimeEvaluation> {
    evaluate_plans_with_cache_mode::<false>(grammar, plans, words, budget, cache)
        .into_iter()
        .map(|result| result.evaluation)
        .collect()
}
/// Evaluate candidates against a caller-owned cache while retaining exact per-word oracle,
/// confirmed-analysis, and final-candidate evidence for equivalence gates.
#[doc(hidden)]
pub fn evaluate_plans_observed_with_cache(
    grammar: &Arc<Grammar>,
    plans: &[LoweredCandidate],
    words: &[String],
    budget: RuntimeBudget,
    cache: &mut RunEvaluationCache,
) -> Vec<RuntimeEvaluationObservation> {
    evaluate_plans_with_cache_mode::<true>(grammar, plans, words, budget, cache)
        .into_iter()
        .zip(plans)
        .map(|(result, plan)| RuntimeEvaluationObservation {
            requested_strategy: plan.strategy(),
            evaluation: result.evaluation,
            words: result.words,
        })
        .collect()
}

/// Per-candidate inputs to `crate::backend::Backend::evaluate_for_corpus`: the run-invariant
/// grammar, corpus and budget pieces every backend reads.
pub struct CorpusEvalContext<'g> {
    pub grammar: &'g Arc<Grammar>,
    pub words: &'g [String],
    pub expected: &'g [(String, Vec<WordAnalysis>)],
    pub budget: RuntimeBudget,
    pub observe: bool,
}

fn evaluate_plans_with_cache_mode<const OBSERVE: bool>(
    grammar: &Arc<Grammar>,
    plans: &[LoweredCandidate],
    words: &[String],
    budget: RuntimeBudget,
    cache: &mut RunEvaluationCache,
) -> Vec<EvaluatedPlan> {
    let selection = cache.select(words);
    let comparable = selection.comparable;
    let expected = selection.expected;
    let oracle_capped = selection.capped;
    let exclusions = selection.exclusions;
    let corpus_evidence =
        corpus_completeness_evidence(words, &comparable, &exclusions, cache.corpus.oracle);
    let words = &comparable[..];
    // A work-capped oracle result must never reach certify_corpus: a genuinely incomplete candidate could look right against an equally truncated ground truth and wrongly certify, so this returns before build_candidate runs for any plan in the batch. Certification is all-or-nothing over the requested corpus — refusing the whole batch rather than silently certifying a subset under the full corpus's name and hash.
    if !exclusions.is_empty() {
        let stage = if oracle_capped {
            "oracle-capped"
        } else {
            "corpus-incomplete"
        };
        let refused = plans
            .iter()
            .map(|plan| {
                // Nothing compiled since the corpus itself was refused, so the honest answer is the strategy that was requested.
                failed_evaluated_over(
                    plan.strategy(),
                    Certification::Truncated {
                        stage: stage.into(),
                        corpus: Some(corpus_evidence.clone()),
                    },
                    0,
                    corpus_evidence.requested,
                    unassessed_production_health(format!(
                        "corpus {stage}: no completed FST was built to assess"
                    )),
                )
            })
            .collect::<Vec<_>>();
        for candidate in &refused {
            cache.absorb_divergence(candidate.evaluation.divergence);
        }
        return refused;
    }
    let evaluated: Vec<EvaluatedPlan> = plans
        .iter()
        .map(|candidate| {
            let mut ctx = CorpusEvalContext {
                grammar,
                words,
                expected: expected.as_slice(),
                budget,
                observe: OBSERVE,
            };
            backend_for(candidate.adapter).evaluate_for_corpus(candidate, &mut ctx)
        })
        .collect();
    // Folded here, after the closure's mutable borrow of `cache` ends, so every path out of this function contributes its divergence exactly once.
    for candidate in &evaluated {
        cache.absorb_divergence(candidate.evaluation.divergence);
    }
    evaluated
}

/// **Assess ACCURACY — "did we undergenerate?" — with ZERO full-HC confirmation calls per
/// candidate.**
///
/// This is the fast path the whole objective turns on: a rough pass/fail over the eligible
/// vocabulary, cheap enough to run as a regression gate on every change, rather than a full
/// certification battery. Read `crate::backend_accuracy`'s module doc first — it carries the
/// soundness argument, the one hazard, and the reasons this is NOT a certification.
///
/// # What it does per candidate
/// 1. Realizes the candidate's network exactly as `evaluate_plans_with_cache` does, through the
///    same backend. A different network would make the verdict a statement about something else.
/// 2. Proposes over the corpus through `crate::composite::propose_union_peel_with_diagnostics`,
///    the same propose-UNION-peel the certification path uses.
/// 3. Checks admission-key containment against the oracle result THIS RUN already prepared once per
///    occurrence.
///
/// # What it deliberately does not do
/// - **It builds no `pg_parse::Morpher`.** That is the expensive confirm-side object
///   (`Morpher::new` runs `RuleCache::build`, compiling every matcher FST in the grammar), and there
///   is none in scope here — so "zero confirmation calls" is enforced by what this function can
///   reach, not by a counter it remembers to keep at zero. The counter is reported anyway, from the
///   same diagnostics field the certification path reads its `Score::confirmation` from, so the claim
///   is checkable rather than merely asserted.
/// - **It computes no `Score` and moves no ranking.** Containment cannot price a compilation; the
///   objective stays `confirmation_work`-led and untouched.
/// - **It never truncates a proposal set and never caps per-candidate work.** Either would be
///   indistinguishable from the recall failure this exists to find.
///
/// # Corpus eligibility is the certification path's, unchanged
/// The same all-or-nothing rule applies: if ANY requested occurrence was excluded (a work-capped
/// oracle result, an unprepared row), every candidate comes back
/// `crate::backend_accuracy::AccuracyVerdict::NotDetermined` rather than assessed over a silently
/// narrowed corpus. Assessing a subset under the requested corpus's name is the failure mode
/// `PreparedCorpus` exists to prevent, and it is no more acceptable for a cheap verdict than for
/// an expensive one.
pub fn assess_accuracy_with_cache(
    grammar: &Arc<Grammar>,
    plans: &[LoweredCandidate],
    words: &[String],
    budget: RuntimeBudget,
    cache: &mut RunEvaluationCache,
) -> Vec<CandidateAccuracy> {
    let selection = cache.select(words);
    if !selection.exclusions.is_empty() {
        let stage = if selection.capped {
            "oracle-capped"
        } else {
            "corpus-incomplete"
        };
        return plans
            .iter()
            .map(|plan| CandidateAccuracy {
                requested_strategy: plan.strategy(),
                realized_strategy: plan.strategy(),
                verdict: AccuracyVerdict::NotDetermined {
                    reason: format!(
                        "corpus eligibility refused the batch ({stage}): {} of {} requested \
                         occurrences excluded",
                        selection.exclusions.len(),
                        words.len()
                    ),
                },
                counters: AccuracyCounters::default(),
                apply_refusal_witnesses: Vec::new(),
            })
            .collect();
    }
    // Grammar-static and reusable across every candidate: the peeler is a pure function of the grammar taking &self. Note what is NOT built beside it — no morpher, no morpheme-owner map, since nothing here confirms.
    let peeler = crate::peel::ReduplicationPeeler::new(grammar);
    let peel_budget = ComposeBudget::from_env();
    let apply_budget = budget.resolved_apply_budget();
    plans
        .iter()
        .map(|candidate| {
            let realized = realize_accuracy_proposer(candidate, grammar);
            let (realized_strategy, proposer) = match realized {
                Ok(ready) => ready,
                Err((realized_strategy, reason)) => {
                    return CandidateAccuracy {
                        requested_strategy: candidate.strategy(),
                        realized_strategy,
                        verdict: AccuracyVerdict::NotDetermined { reason },
                        counters: AccuracyCounters::default(),
                        apply_refusal_witnesses: Vec::new(),
                    }
                }
            };
            assess_one(
                candidate.strategy(),
                realized_strategy,
                grammar,
                proposer,
                &peeler,
                &peel_budget,
                &apply_budget,
                &selection,
            )
        })
        .collect()
}

/// Realizes one candidate into the proposer the accuracy check will propose from — the same network the certification path measures, by construction. Dispatches through `crate::backend::Backend::realize_accuracy_proposer`.
fn realize_accuracy_proposer(
    candidate: &LoweredCandidate,
    grammar: &Arc<Grammar>,
) -> Result<(EmissionStrategy, FomaProposer), (EmissionStrategy, String)> {
    let backend = backend_for(candidate.adapter);
    backend
        .realize_accuracy_proposer(candidate, grammar)
        .map(|proposer| (backend.strategy(), proposer))
        .map_err(|reason| (backend.strategy(), reason))
}

/// `crate::backend::LexcMainline`'s own proposer realization, called through `crate::backend::Backend::realize_accuracy_proposer`.
pub(crate) fn realize_tuned_surface_proposer(g: &Arc<Grammar>) -> Result<FomaProposer, String> {
    crate::analyzer::compile_proposer(g)
        .map_err(|e| format!("tuned emit path failed to build: {e}"))
}

/// Proposes over the eligible corpus and checks containment; no confirmation engine is reachable from here, deliberately.
// Two strategies, a grammar, a proposer and three budgets: each is read independently, so a bundle would only rename them.
#[allow(clippy::too_many_arguments)]
fn assess_one(
    requested_strategy: EmissionStrategy,
    realized_strategy: EmissionStrategy,
    grammar: &Grammar,
    mut proposer: FomaProposer,
    peeler: &crate::peel::ReduplicationPeeler,
    peel_budget: &ComposeBudget,
    apply_budget: &ApplyBudget,
    selection: &PreparedSelection,
) -> CandidateAccuracy {
    let mut counters = AccuracyCounters::default();
    let mut misses = Vec::new();
    let mut apply_refusal_witnesses = Vec::new();
    for (occurrence_ordinal, (word, oracle)) in selection.expected.iter().enumerate() {
        // Bounded, and the bound is a refusal (apply_refusals forces NotDetermined, never Undergenerated), not unbounded: an unbounded apply_up path count can grow large enough to kill the process outright on a pathological word, and a dead process reports no verdict at all — strictly worse than an honest NotDetermined.
        let proposed = crate::composite::propose_union_peel_with_diagnostics(
            grammar,
            &mut proposer,
            peeler,
            peel_budget,
            word,
            apply_budget,
        );
        let (proposals, _peel_used, peel_chain_depth_error, diagnostics, proposal_calls) =
            match proposed {
                Ok(complete) => complete,
                Err((dimension, value, limit, diagnostics, proposal_calls)) => {
                    // This occurrence is counted as checked and refused, never silently skipped, so the refusal share in verdict_from's message is over the real denominator.
                    apply_refusal_witnesses.push(crate::backend_accuracy::ApplyRefusalWitness {
                        word: word.clone(),
                        dimension: dimension.label(),
                        value: value as u64,
                        limit: limit as u64,
                    });
                    counters.absorb(AccuracyCounters {
                        occurrences_checked: 1,
                        apply_refusals: 1,
                        raw_paths: diagnostics.raw_paths as u64,
                        proposal_calls: proposal_calls as u64,
                        ..AccuracyCounters::default()
                    });
                    continue;
                }
            };
        let mut occurrence = crate::backend_accuracy::check_occurrence(
            word,
            occurrence_ordinal as u64,
            oracle,
            &proposals,
            &mut misses,
        );
        occurrence.raw_paths = diagnostics.raw_paths as u64;
        occurrence.proposal_calls = proposal_calls as u64;
        // A refused peel means this occurrence's proposal set is incomplete; verdict_from turns any non-zero total into NotDetermined, since a containment verdict over a truncated set is not a verdict.
        occurrence.peel_refusals = u64::from(peel_chain_depth_error.is_some());
        counters.absorb(occurrence);
    }
    CandidateAccuracy {
        requested_strategy,
        realized_strategy,
        verdict: crate::backend_accuracy::verdict_from(&counters, misses),
        counters,
        apply_refusal_witnesses,
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
