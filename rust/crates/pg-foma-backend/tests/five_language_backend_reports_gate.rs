#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! Static backend reports for the five private reference grammars.

use pg_grammar::compile::test_support::compile_grammar;

use pg_conformance_fixtures::corpus;
use pg_foma::enumerate::EmissionStrategy;
use pg_foma::strategy_coverage::ALL_STRATEGIES;
use pg_foma_backend::backend_selection::{
    select_backends_for_grammar, BackendSelection, BackendStatus,
};
use pg_foma_backend::grammar_admission::assess_completed_fst;
use pg_foma_backend::health::{FindingCode, Severity};
use pg_grammar::model::Grammar;

/// The named corpus' grammar, whatever file the manifest says backs it.
fn load(logical_name: &str) -> Grammar {
    let path = corpus::grammar_for(logical_name);
    let (snapshot, _) = pg_fwdata::import_file(&path)
        .unwrap_or_else(|error| panic!("import {}: {error}", path.display()));
    compile_grammar(&snapshot)
        .map(|(grammar, _)| grammar)
        .unwrap_or_else(|error| panic!("compile {}: {error:?}", path.display()))
}

fn characterize(name: &str, grammar: &Grammar) -> BackendSelection {
    let selection = select_backends_for_grammar(grammar);
    for report in selection.reports() {
        eprintln!(
            "{name}: backend={:?} status={:?} severity={:?} findings={:?} predicates={} shapes={:?} advice={}",
            report.strategy(),
            report.status(),
            report.worst_severity(),
            report
                .findings()
                .iter()
                .map(|finding| finding.code)
                .collect::<Vec<_>>(),
            report.failed_predicates().len(),
            report.shapes(),
            report.advice_references().len(),
        );
    }
    corpus::record_cases(&format!("{name}_backend_reports"), 1);
    selection
}

/// Fails when a backend is added without extending the per-grammar verdicts below to cover it.
fn assert_every_backend_reported(name: &str, selection: &BackendSelection) {
    assert_eq!(
        selection.reports().len(),
        ALL_STRATEGIES.len(),
        "{name}: a backend produced no compatibility report; an absent one reads as a pass it did \
         not earn, and the per-backend assertions below would silently stop covering it"
    );
    for &strategy in ALL_STRATEGIES {
        let report = selection
            .report_for(strategy)
            .unwrap_or_else(|| panic!("{name}: no report for {strategy:?}"));
        assert_ne!(
            report.status(),
            BackendStatus::Missing,
            "{name}: {strategy:?}"
        );
    }
}

fn assert_backend(
    name: &str,
    selection: &BackendSelection,
    strategy: EmissionStrategy,
    status: BackendStatus,
    severity: Severity,
    finding: Option<FindingCode>,
    shape: Option<&str>,
) {
    let report = selection
        .report_for(strategy)
        .unwrap_or_else(|| panic!("{name}: missing {strategy:?} report"));
    assert_eq!(
        report.status(),
        status,
        "{name}: {strategy:?} status: {report:?}"
    );
    assert_eq!(
        report.worst_severity(),
        severity,
        "{name}: {strategy:?} severity: {report:?}"
    );
    assert_eq!(
        report.findings().first().map(|item| item.code),
        finding,
        "{name}: {strategy:?} finding: {report:?}"
    );
    assert_eq!(
        report.shapes().first().map(String::as_str),
        shape,
        "{name}: {strategy:?} shape: {report:?}"
    );
}

/// The verdict every reference grammar measures to: the surface-probed backend is the only path.
fn assert_only_tuned_surface_accepts(name: &str, selection: &BackendSelection) {
    assert_every_backend_reported(name, selection);
    assert_backend(
        name,
        selection,
        EmissionStrategy::TunedSurfaceProbed,
        BackendStatus::Accepted,
        Severity::WithinLimits,
        None,
        None,
    );
}

#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn sena_backend_reports_are_complete() {
    let selection = characterize("sena", &load("sena"));
    assert_only_tuned_surface_accepts("sena", &selection);
}

#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn indonesian_backend_reports_are_complete() {
    let selection = characterize("indonesian", &load("indonesian"));
    assert_only_tuned_surface_accepts("indonesian", &selection);
}

#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn amharic_backend_reports_are_complete() {
    let selection = characterize("amharic", &load("amharic"));
    assert_only_tuned_surface_accepts("amharic", &selection);
}

/// Both were refused on `"repeated-application"` until the variant CAP became an advisory threshold; they now enumerate completely and match Indonesian/Amharic.
#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn aweti_backend_reports_are_complete() {
    let selection = characterize("aweti", &load("aweti"));
    assert_only_tuned_surface_accepts("aweti", &selection);
}

#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn mbugwe_backend_reports_are_complete() {
    let selection = characterize("mbugwe", &load("mbugwe"));
    assert_only_tuned_surface_accepts("mbugwe", &selection);
}

/// One grammar's FST publication status derived from grammar-health labels, so no grammar name appears in the decision.
fn assert_production_status_follows_grammar_health_labels(name: &str) {
    let grammar = load(name);
    let diagnostics = pg_grammar::grammar_health::check_grammar_health_diagnostics(&grammar)
        .unwrap_or_else(|error| panic!("{name}: grammar-health must decide: {error}"));
    let blocking = diagnostics.iter().filter(|d| d.blocks_fst).count();
    let expected_publishable = blocking == 0;
    for &strategy in ALL_STRATEGIES {
        let admission = assess_completed_fst(&grammar, strategy)
            .unwrap_or_else(|error| panic!("{name}: admission must decide: {error}"));
        eprintln!(
            "{name}: labelled_findings={} backend={:?} publishable={} \
             admission={:?} by_class=[{}]",
            blocking,
            strategy,
            !admission.blocks_publication(),
            admission.health().admission(),
            admission.health().admission_by_class().render(),
        );
        assert_eq!(
            !admission.blocks_publication(),
            expected_publishable,
            "{name} x {strategy:?}: production status must follow grammar-health labels ({blocking} findings)",
        );
        // A readiness refusal must never masquerade as a representability denial.
        assert_eq!(
            admission.health().admission_by_class().representability,
            Severity::WithinLimits,
            "{name} x {strategy:?}: partiality is a readiness fact, never representability"
        );
    }
    corpus::record_cases(&format!("{name}_production_admission"), 1);
}

// One test per grammar: all five in one test exceeds nextest's 10-minute per-test ceiling.

#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn sena_production_status_follows_its_partial_inventory() {
    assert_production_status_follows_grammar_health_labels("sena");
}

#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn indonesian_production_status_follows_its_partial_inventory() {
    assert_production_status_follows_grammar_health_labels("indonesian");
}

#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn amharic_production_status_follows_its_partial_inventory() {
    assert_production_status_follows_grammar_health_labels("amharic");
}

#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn aweti_production_status_follows_its_partial_inventory() {
    assert_production_status_follows_grammar_health_labels("aweti");
}

#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn mbugwe_production_status_follows_its_partial_inventory() {
    assert_production_status_follows_grammar_health_labels("mbugwe");
}

/// All five reference grammars keep an accepted backend; which one, and why, is pinned above.
#[test]
#[ignore = "needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend"]
fn every_reference_grammar_has_an_accepted_backend() {
    for name in ["sena", "indonesian", "amharic", "aweti", "mbugwe"] {
        let selection = characterize(name, &load(name));
        assert!(
            selection
                .reports()
                .iter()
                .any(|report| report.status() == BackendStatus::Accepted),
            "{name}: no backend accepts this grammar, so selection has no path and would write no \
             trusted FST"
        );
    }
}
