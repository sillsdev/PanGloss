//! Confirms both derivation orders from one proposal in a scalar-deletion control derived from mpr-gated-exception.

use std::fs;

use pg_foma::enumerate::{enumerate_default, CandidateRole, EmissionStrategy, LoweredCandidate};
use pg_foma::grammar_semantics::GrammarSemantics;
use pg_foma::junctions::PhonologyProbe;
use pg_foma_backend::backend_runtime::evaluate_plans_observed_with_cache;
use pg_foma_backend::backend_runtime::prepared_corpus::RunEvaluationCache;
use pg_foma_backend::backend_runtime::runtime_budget::RuntimeBudget;
use pg_foma_backend::backend_runtime::word_evidence::word_proposal_containment;

fn load() -> pg_grammar::model::Grammar {
    let path =
        pg_conformance_fixtures::suite_root().join("edge-cases/mpr-gated-exception/grammar.xml");
    let xml = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let wide_target = r#"<SimpleContext naturalClass="ncVoicelessObstruent" />"#;
    assert_eq!(xml.matches(wide_target).count(), 1);
    let xml = xml.replace(wide_target, r#"<Segment segment="cT" />"#);
    let mut g =
        pg_grammar::load(&xml).unwrap_or_else(|e| panic!("fixture failed to load: {e}\n{xml}"));
    pg_conformance_fixtures::drop_segment_deletions(&mut g);
    g
}

#[test]
fn mentanukam_proposes_once_but_confirms_the_oracles_full_multiplicity() {
    let g = load();
    let words = vec!["mentanukam".to_string()];
    let semantics = GrammarSemantics::derive(&g);
    let phonology = PhonologyProbe::new_with_semantics(&semantics);
    let baseline_plan = enumerate_default(&g, semantics.prules_in_order(), phonology.as_ref());

    {
        let strategy = EmissionStrategy::TunedSurfaceProbed;
        let candidate = LoweredCandidate {
            label: "mentanukam-multiplicity",
            plan: baseline_plan.clone(),
            adapter: strategy,
            role: CandidateRole::Alternative,
        };
        let mut cache = RunEvaluationCache::prepare(&g, &words, RuntimeBudget::default())
            .unwrap_or_else(|e| panic!("{strategy:?}: oracle prep faulted: {e}"));
        let observed = evaluate_plans_observed_with_cache(
            &g,
            std::slice::from_ref(&candidate),
            &words,
            RuntimeBudget::default(),
            &mut cache,
        );
        let evidence = observed[0]
            .words
            .as_ref()
            .unwrap_or_else(|| panic!("{strategy:?}: no per-word evidence produced"));
        assert_eq!(evidence.len(), 1, "{strategy:?}: exactly one word measured");
        let word = &evidence[0];

        assert_eq!(
            word.expected.len(),
            2,
            "{strategy:?}: the oracle must require this identity twice (two derivation orders)"
        );
        assert_eq!(
            word.proposals.len(),
            1,
            "{strategy:?}: the proposer deduplicates the two derivation orders into one candidate \
             pre-confirm -- if this changes, the multiplicity-recovery claim this test pins may no \
             longer be exercised"
        );
        assert_eq!(
            word.actual.len(),
            2,
            "{strategy:?}: confirm_all's D4 multiplicity recovery must restore both derivations \
             from the single deduplicated candidate"
        );
        assert_eq!(
            word_proposal_containment(word),
            Ok(()),
            "{strategy:?}: presence containment must hold even though pre-confirm multiplicity (1) \
             is below the oracle's own (2)"
        );
        assert!(
            matches!(
                observed[0].evaluation.certification,
                pg_foma_backend::backend_optimizer::Certification::FullHcConfirmed { .. }
            ),
            "{strategy:?}: the end-to-end pipeline output must be oracle-exact: {:?}",
            observed[0].evaluation.certification
        );
    }
}
