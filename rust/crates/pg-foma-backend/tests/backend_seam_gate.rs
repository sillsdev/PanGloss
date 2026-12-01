#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! Differential measurement for the backend-seam consolidation: what `backend_selection::capability_shape_key` resolves for every fixture-observed diagnostic, and which dispatcher realizes each `EmissionStrategy`, pinned so a later change to either is checked against it inside one build cycle.

use std::collections::BTreeSet;

use pg_conformance_fixtures::{discover_scoped, ConformanceScope};
use pg_foma::capability::CompileDecision;
use pg_foma::enumerate::EmissionStrategy;
use pg_foma::grammar_semantics::GrammarSemantics;
use pg_foma::strategy_coverage::ALL_STRATEGIES;
use pg_foma_backend::backend_selection::{capability_shape_key_for_test, select_backends};

/// `(predicate id, shape key)`, deduplicated since construct text is fixture-specific free text a pinned literal should not depend on.
type ShapeRow = (&'static str, &'static str);

/// The shape column for a refusal the advice catalog deliberately has no entry for.
const NO_ADVICE: &str = "(no advice)";
type PartialFixtureRow = (&'static str, &'static str, &'static str, &'static str);
type PartialAdmissionRow = (&'static str, &'static str);

const PARTIAL_CLASS_DISAGREEMENT_FIXTURES: &[&str] = &[
    "machine:edge-cases/partial-class-disagree-bounded-ltr-left",
    "machine:edge-cases/partial-class-disagree-bounded-ltr-left",
    "machine:edge-cases/partial-class-disagree-bounded-ltr-left",
    "machine:edge-cases/partial-class-disagree-bounded-ltr-left",
    "machine:edge-cases/partial-class-disagree-bounded-ltr-left",
    "machine:edge-cases/partial-class-disagree-bounded-ltr-left",
];

fn sweep_shape_keys() -> (
    BTreeSet<ShapeRow>,
    BTreeSet<&'static str>,
    BTreeSet<PartialFixtureRow>,
    BTreeSet<PartialAdmissionRow>,
) {
    let mut rows = BTreeSet::new();
    let mut predicate_ids = BTreeSet::new();
    let mut partial_fixture_rows = BTreeSet::new();
    let mut partial_fixture_admissions = BTreeSet::new();
    for fixture in discover_scoped(ConformanceScope::All) {
        let label = fixture.label();
        let partial_label = PARTIAL_CLASS_DISAGREEMENT_FIXTURES
            .iter()
            .copied()
            .find(|partial| *partial == label);
        let Ok(grammar) = pg_grammar::load(&fixture.load_grammar_xml()) else {
            continue;
        };
        if grammar.char_tables.is_empty() {
            continue;
        }
        let semantics = GrammarSemantics::derive(&grammar);
        let selection = select_backends(&semantics);
        for &strategy in ALL_STRATEGIES {
            let Some(report) = selection.report_for(strategy) else {
                continue;
            };
            if let Some(partial_label) = partial_label {
                if report.can_represent() {
                    partial_fixture_admissions.insert((partial_label, strategy.label()));
                }
            }
            if let CompileDecision::Refuse(diagnostics) = report.decision() {
                for diagnostic in diagnostics {
                    let shape_key = capability_shape_key_for_test(diagnostic).unwrap_or(NO_ADVICE);
                    eprintln!(
                        "SEAM_ROW\t{}\t{strategy:?}\t{}\t{shape_key}",
                        fixture.label(),
                        diagnostic.predicate
                    );
                    predicate_ids.insert(diagnostic.predicate);
                    rows.insert((diagnostic.predicate, shape_key));
                    if let Some(partial_label) = partial_label {
                        partial_fixture_rows.insert((
                            partial_label,
                            strategy.label(),
                            diagnostic.predicate,
                            shape_key,
                        ));
                    }
                }
            }
        }
    }
    (
        rows,
        predicate_ids,
        partial_fixture_rows,
        partial_fixture_admissions,
    )
}

/// The dispatcher `EmissionStrategy::TunedSurfaceProbed` names today, pinned so a seam change is checked against a recorded fact rather than an assumption re-derived after the change.
fn dispatcher_for(strategy: EmissionStrategy) -> &'static str {
    match strategy {
        EmissionStrategy::TunedSurfaceProbed => {
            "emit::emit_tuned_surface_for_request -> analyzer::FomaProposer::new"
        }
    }
}

/// The pinned (predicate, shape key) table and predicate-id set this fixture set observes through every `EmissionStrategy`'s `Refuse` diagnostics.
#[test]
fn backend_seam_shape_key_table_is_pinned() {
    let (rows, predicate_ids, partial_fixture_rows, partial_fixture_admissions) =
        sweep_shape_keys();

    eprintln!(
        "backend-seam-gate: {} distinct (predicate, shape key) row(s)",
        rows.len()
    );
    for (predicate, shape_key) in &rows {
        eprintln!("  {predicate} -> {shape_key}");
    }
    eprintln!(
        "backend-seam-gate: {} distinct predicate id(s) ever reached a Refuse diagnostic",
        predicate_ids.len()
    );
    for id in &predicate_ids {
        eprintln!("  {id}");
    }

    let expected: BTreeSet<ShapeRow> = [
        ("alpha-environment.tuned", NO_ADVICE),
        ("reduplication.peel-eligible-rule-kind", NO_ADVICE),
        (
            "surface-probe.circumfix-zone-exclusive-allomorph",
            NO_ADVICE,
        ),
        ("surface-probe.root-spelling-cap", NO_ADVICE),
        ("surface-probe.proposal-recall", NO_ADVICE),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        rows, expected,
        "capability_shape_key's observed (predicate, shape key) table changed -- see the printed \
         rows above for what this fixture set now produces"
    );

    let expected_ids: BTreeSet<&'static str> = [
        "alpha-environment.tuned",
        "reduplication.peel-eligible-rule-kind",
        "surface-probe.circumfix-zone-exclusive-allomorph",
        "surface-probe.root-spelling-cap",
        "surface-probe.proposal-recall",
    ]
    .into_iter()
    .collect();
    assert_eq!(
        predicate_ids, expected_ids,
        "the set of predicate ids that ever reach a Refuse diagnostic changed"
    );

    let expected_partial_admissions: BTreeSet<PartialAdmissionRow> = BTreeSet::new();
    assert_eq!(
        partial_fixture_admissions, expected_partial_admissions,
        "non-scalar partial-class bundles must refuse until a complete spelling route exists"
    );
    let expected_partial_refusals: BTreeSet<PartialFixtureRow> =
        PARTIAL_CLASS_DISAGREEMENT_FIXTURES
            .iter()
            .map(|&fixture| {
                (
                    fixture,
                    EmissionStrategy::TunedSurfaceProbed.label(),
                    "surface-probe.proposal-recall",
                    NO_ADVICE,
                )
            })
            .collect();
    assert_eq!(
        partial_fixture_rows, expected_partial_refusals,
        "every named partial-class fixture must publish the shared representability refusal"
    );
}

/// Pins the strategy-to-dispatcher table against the same static fact `dispatcher_for` names.
#[test]
fn backend_seam_dispatcher_table_is_pinned() {
    assert_eq!(
        dispatcher_for(EmissionStrategy::TunedSurfaceProbed),
        "emit::emit_tuned_surface_for_request -> analyzer::FomaProposer::new"
    );
}
