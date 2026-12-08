//! A run-scoped evaluator cache must never change a score, certification, or winner relative to the uncached path, and a cache prepared for fewer occurrences than requested must fail closed rather than select silently.

use pg_conformance_fixtures::require_fixture;
use pg_foma::{enumerate::enumerate_default, junctions::PhonologyProbe};
use pg_foma_backend::backend_optimizer::{pareto_frontier, select_confirmed, Certification};
use pg_foma_backend::backend_registry::{MaterializerContext, Registry};
use pg_foma_backend::backend_runtime::prepared_corpus::RunEvaluationCache;
use pg_foma_backend::backend_runtime::runtime_budget::RuntimeBudget;
use pg_foma_backend::backend_runtime::{evaluate_plans, evaluate_plans_with_cache};

fn fixture() -> (pg_grammar::model::Grammar, Vec<String>) {
    let fixture = require_fixture("edge-cases", "backend-gated-generic");
    let xml = fixture.load_grammar_xml();
    let wide_target = r#"<SimpleContext naturalClass="ncVoicelessObstruent" />"#;
    assert_eq!(xml.matches(wide_target).count(), 1);
    let xml = xml.replace(wide_target, r#"<Segment segment="cT" />"#);
    let mut grammar = pg_grammar::load(&xml).expect("scalar deletion control must load");
    pg_conformance_fixtures::drop_segment_deletions(&mut grammar);
    let words = fixture
        .load_words_yaml()
        .words
        .into_iter()
        .map(|word| word.word)
        .collect();
    (grammar, words)
}

fn plans(grammar: &pg_grammar::model::Grammar) -> Vec<pg_foma::enumerate::LoweredCandidate> {
    let prules = grammar
        .strata
        .iter()
        .flat_map(|stratum| &stratum.prules)
        .map(|id| &grammar.prules[id.0 as usize])
        .collect::<Vec<_>>();
    let phonology = PhonologyProbe::new(grammar);
    let baseline = enumerate_default(grammar, &prules, phonology.as_ref());
    Registry::seeded()
        .materialize_distinct(&MaterializerContext {
            grammar,
            baseline: &baseline,
        })
        .expect("fixture plans")
        .into_iter()
        .map(|(_, plan)| plan)
        .collect()
}

fn deterministic_score(
    score: pg_foma_backend::backend_optimizer::Score,
) -> (u64, u64, u64, u64, u64, u64, u64) {
    (
        score.states,
        score.arcs,
        score.proposals,
        score.confirmation,
        score.confirmation_work,
        score.raw_paths,
        score.key("test").0,
    )
}

#[test]
fn cached_and_uncached_scores_and_winner_are_invariant() {
    let (grammar, words) = fixture();
    let plans = plans(&grammar);
    let uncached = evaluate_plans(&grammar, &plans, &words, RuntimeBudget::default())
        .expect("the oracle liveness net / memory ceiling must not trip on this fixture");
    let mut cache = RunEvaluationCache::prepare(&grammar, &words, RuntimeBudget::default())
        .expect("oracle preparation must succeed for this fixture");
    let cached = evaluate_plans_with_cache(
        &grammar,
        &plans,
        &words,
        RuntimeBudget::default(),
        &mut cache,
    );

    assert_eq!(
        uncached
            .iter()
            .map(|evaluation| (
                &evaluation.certification,
                deterministic_score(evaluation.score)
            ))
            .collect::<Vec<_>>(),
        cached
            .iter()
            .map(|evaluation| (
                &evaluation.certification,
                deterministic_score(evaluation.score)
            ))
            .collect::<Vec<_>>()
    );
    let winner =
        |evaluations: &[pg_foma_backend::backend_runtime::runtime_budget::RuntimeEvaluation]| {
            evaluations
                .iter()
                .enumerate()
                .filter(|(_, evaluation)| evaluation.certification.selectable())
                .min_by_key(|(index, evaluation)| evaluation.score.key(&index.to_string()))
                .map(|(index, _)| index)
        };
    assert!(
        winner(&uncached).is_some(),
        "the cache control must confirm a candidate"
    );
    assert_eq!(winner(&uncached), winner(&cached));
}

#[test]
fn prepared_oracle_is_shared_across_every_candidate() {
    let (grammar, words) = fixture();
    let all_plans = plans(&grammar);
    assert!(!all_plans.is_empty(), "fixture must have a candidate");

    let mut cache = RunEvaluationCache::prepare(&grammar, &words, RuntimeBudget::default())
        .expect("oracle preparation must succeed for this fixture");
    evaluate_plans_with_cache(
        &grammar,
        &all_plans,
        &words,
        RuntimeBudget::default(),
        &mut cache,
    );
    assert_eq!(cache.oracle_calls(), words.len());
}

#[test]
fn cache_prepared_for_fewer_different_occurrences_fails_closed_without_selection() {
    let (grammar, _) = fixture();
    let plans = plans(&grammar);
    let prepared = vec!["tulik".to_string()];
    let requested = vec!["tulik".to_string(), "menulik".to_string()];
    let mut cache = RunEvaluationCache::prepare(&grammar, &prepared, RuntimeBudget::default())
        .expect("oracle preparation must succeed for this fixture");

    let evaluations = evaluate_plans_with_cache(
        &grammar,
        &plans,
        &requested,
        RuntimeBudget::default(),
        &mut cache,
    );
    assert!(!evaluations.is_empty());

    let ranked = evaluations
        .iter()
        .enumerate()
        .map(|(index, evaluation)| {
            (
                format!("candidate-{index}"),
                evaluation.certification.clone(),
                evaluation.score,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(select_confirmed(&ranked), None);
    assert!(pareto_frontier(&ranked).is_empty());

    for evaluation in evaluations {
        let Certification::Truncated {
            ref stage,
            ref corpus,
        } = evaluation.certification
        else {
            panic!("missing requested occurrence must truncate: {evaluation:?}");
        };
        assert_eq!(stage, "corpus-incomplete");
        let corpus = corpus
            .as_ref()
            .expect("truncation must carry occurrence completeness evidence");
        assert_eq!(
            (corpus.requested, corpus.included, corpus.excluded),
            (2, 1, 1)
        );
        assert_eq!(corpus.exclusions.len(), 1);
        let exclusion = serde_json::to_value(&corpus.exclusions[0])
            .expect("exclusion evidence must be serializable");
        assert_eq!(exclusion["requested_ordinal"], 1);
        assert_eq!(exclusion["word"], "menulik");
        assert_eq!(exclusion["reason"], "corpus-row-not-prepared");
    }
}

#[test]
fn cache_excess_duplicate_occurrence_is_truncated_and_keeps_occurrences_distinct() {
    let (grammar, _) = fixture();
    let plans = plans(&grammar);
    let prepared = vec!["tulik".to_string()];
    let requested = vec!["tulik".to_string(), "tulik".to_string()];
    let mut cache = RunEvaluationCache::prepare(&grammar, &prepared, RuntimeBudget::default())
        .expect("oracle preparation must succeed for this fixture");

    let evaluations = evaluate_plans_with_cache(
        &grammar,
        &plans,
        &requested,
        RuntimeBudget::default(),
        &mut cache,
    );
    assert!(!evaluations.is_empty());

    let mut repeat_cache =
        RunEvaluationCache::prepare(&grammar, &prepared, RuntimeBudget::default())
            .expect("oracle preparation must succeed for this fixture");
    let repeated_evaluations = evaluate_plans_with_cache(
        &grammar,
        &plans,
        &requested,
        RuntimeBudget::default(),
        &mut repeat_cache,
    );
    assert_eq!(
        evaluations
            .iter()
            .map(|evaluation| &evaluation.certification)
            .collect::<Vec<_>>(),
        repeated_evaluations
            .iter()
            .map(|evaluation| &evaluation.certification)
            .collect::<Vec<_>>()
    );

    let ranked = evaluations
        .iter()
        .enumerate()
        .map(|(index, evaluation)| {
            (
                format!("candidate-{index}"),
                evaluation.certification.clone(),
                evaluation.score,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(select_confirmed(&ranked), None);
    assert!(pareto_frontier(&ranked).is_empty());

    for evaluation in evaluations {
        let Certification::Truncated { ref corpus, .. } = evaluation.certification else {
            panic!("an excess duplicate occurrence must truncate: {evaluation:?}");
        };
        let corpus = corpus
            .as_ref()
            .expect("truncation must carry duplicate occurrence evidence");
        assert_eq!(
            (corpus.requested, corpus.included, corpus.excluded),
            (2, 1, 1)
        );
        assert_ne!(corpus.requested_hash, corpus.included_hash);
        assert_ne!(corpus.excluded_hash, corpus.included_hash);
        assert_ne!(corpus.excluded_hash, corpus.requested_hash);
        assert_eq!(corpus.exclusions.len(), 1);
        let exclusion = serde_json::to_value(&corpus.exclusions[0])
            .expect("duplicate exclusion evidence must be serializable");
        assert_eq!(exclusion["requested_ordinal"], 1);
        assert_eq!(exclusion["word"], "tulik");
        assert_eq!(exclusion["reason"], "corpus-row-not-prepared");
    }
}

#[test]
fn unrelated_excluded_prepared_row_does_not_poison_requested_pilot_subset() {
    let (grammar, _) = fixture();
    let plans = plans(&grammar);
    let prepared = vec!["tulik".to_string(), "membalo".to_string()];
    let requested = vec!["tulik".to_string()];
    let mut cache = RunEvaluationCache::prepare(
        &grammar,
        &prepared,
        RuntimeBudget {
            oracle_work_cap: Some(250),
            ..RuntimeBudget::default()
        },
    )
    .expect("oracle preparation must succeed for this fixture");

    assert_eq!(
        cache.corpus_evidence(&prepared).excluded,
        1,
        "the unrelated row must actually be excluded"
    );
    assert_eq!(cache.corpus_evidence(&requested).excluded, 0);

    let evaluations = evaluate_plans_with_cache(
        &grammar,
        &plans,
        &requested,
        RuntimeBudget {
            oracle_work_cap: Some(250),
            ..RuntimeBudget::default()
        },
        &mut cache,
    );
    assert!(
        evaluations
            .iter()
            .any(|evaluation| evaluation.certification.selectable()),
        "a complete requested pilot occurrence must remain certifiable even when an unrelated prepared row is excluded: {evaluations:?}"
    );
    assert!(evaluations.iter().all(|evaluation| {
        !matches!(
            evaluation.certification,
            Certification::Truncated {
                corpus: Some(_),
                ..
            }
        )
    }));
}
