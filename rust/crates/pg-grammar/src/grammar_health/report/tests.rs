use super::*;
use crate::grammar_health::check_grammar_health;
use crate::grammar_health::code::place;
use crate::grammar_health::code::GrammarHealthCode;
use crate::grammar_health::diagnostic::GrammarHealthDiagnostic;
use crate::grammar_health::link::*;
use crate::grammar_health::render::*;
use crate::grammar_health::test_support::grammar;
use crate::grammar_health::test_support::FIELDWORKS_GUID_PARTIAL_XML;
use crate::grammar_health::test_support::PARTIAL_LEX_ENTRY_XML;
use pg_snapshot::*;

#[test]
fn schema_five_reader_rejects_inconsistent_summary_and_navigation() {
    let warning = pg_snapshot::Warning::new(
        ImportWarningCode::PhonemeNoRepresentation,
        "Missing spelling.",
    )
    .with_subject(
        pg_snapshot::FwObjectRef::new(FwClass::PhPhoneme)
            .guid("12345678-1234-1234-1234-123456789abc")
            .name("a"),
    );
    let report =
        GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(&warning)])
            .unwrap()
            .with_fieldworks_project(FieldWorksProject {
                name: Some("Demo".to_string()),
                source: Some(FieldWorksProjectSource::Argument),
            });
    let original = serde_json::to_value(&report).unwrap();
    let mut invalid = original.clone();
    invalid["summary"][0]["count"] = serde_json::json!(9);
    assert!(GrammarHealthReport::from_json(&invalid.to_string()).is_err());
    let mut invalid = original.clone();
    invalid["diagnostics"][0]["subjects"][0]["fieldworks"]["url"] =
        serde_json::json!("https://example.invalid/");
    assert!(GrammarHealthReport::from_json(&invalid.to_string()).is_err());
    let mut invalid = original;
    invalid["diagnostics"][0]["scope"] = serde_json::json!("project_settings");
    assert!(GrammarHealthReport::from_json(&invalid.to_string()).is_err());
}

#[test]
fn grammar_health_report_uses_the_schema_envelope() {
    let report = GrammarHealthReport::new(Vec::new()).expect("empty report is valid");
    let json = serde_json::to_value(report).expect("report serializes");

    assert_eq!(json["schema"], "pangloss.grammar-health");
    assert_eq!(json["schemaVersion"], 6);
    assert!(json["fieldworks_project"].is_object());
    assert!(json["summary"].is_array());
    assert!(json["diagnostics"].is_array());
}

#[test]
fn report_round_trips_through_the_single_decode_path() {
    let g = grammar(PARTIAL_LEX_ENTRY_XML);
    let report = check_grammar_health(&g, None).expect("grammar-health checks");
    let json = report.to_json().expect("report must serialize");
    assert_eq!(
        report.diagnostics()[0].code,
        GrammarHealthCode::StemWithoutCategory
    );
    let round_tripped = GrammarHealthReport::from_json(&json).expect("report must decode");
    assert_eq!(round_tripped, report);
}

#[test]
fn report_rejects_an_incomplete_diagnostic_instead_of_dropping_it() {
    let incomplete = GrammarHealthDiagnostic {
        level: DiagnosticLevel::Error,
        code: GrammarHealthCode::StemWithoutCategory,
        blocks_fst: true,
        fst_reason: GrammarHealthCode::StemWithoutCategory
            .fst_reason()
            .map(str::to_owned),
        group_name: "Stem has no category".to_string(),
        origin: DiagnosticOrigin::Check,
        message: " ".to_string(),
        guidance: None,
        explanation: None,
        help_path: None,
        help_body: None,
        fieldworks_places: Vec::new(),
        subjects: Vec::new(),
    };
    let error = GrammarHealthReport::new(vec![incomplete])
        .expect_err("incomplete diagnostics must fail report construction");
    assert_eq!(error.code, GrammarHealthReportErrorCode::InvalidDiagnostic);
    assert_eq!(error.diagnostic_index, Some(0));
    assert_eq!(error.field.as_deref(), Some("description"));
}

#[test]
fn an_empty_report_remains_valid() {
    let report = GrammarHealthReport::new(Vec::new()).expect("empty report is valid");
    assert_eq!(render_log(&report, false), "");
    let json = render_json(&report).expect("empty report serializes");
    let report: serde_json::Value = serde_json::from_str(&json).expect("versioned report");
    assert_eq!(report["schemaVersion"], GRAMMAR_HEALTH_SCHEMA_VERSION);
    assert_eq!(report["diagnostics"], serde_json::json!([]));
}

#[test]
fn direct_report_decode_rejects_an_unsupported_schema_version() {
    let json = serde_json::json!({
        "schema": "pangloss.grammar-health",
        "schemaVersion": 99,
        "diagnostics": [],
    });
    let error = GrammarHealthReport::from_json(&json.to_string())
        .expect_err("unsupported schema versions must be rejected");
    assert_eq!(
        error.code,
        GrammarHealthReportErrorCode::UnsupportedSchemaVersion
    );
    assert_eq!(error.field.as_deref(), Some("schemaVersion"));
}

#[test]
fn direct_report_decode_rejects_both_fieldworks_link_states() {
    let grammar = grammar(FIELDWORKS_GUID_PARTIAL_XML);
    let source_report = check_grammar_health(&grammar, None).expect("grammar-health checks");
    let diagnostic = source_report
        .diagnostics()
        .iter()
        .next()
        .expect("fixture has a diagnostic");
    let report = GrammarHealthReport::new(vec![diagnostic.clone()]).expect("report validates");
    let mut json = serde_json::to_value(&report).expect("report serializes");
    json["diagnostics"][0]["subjects"][0]["fieldworks"] = serde_json::json!({
        "status": "available",
        "guid": "invalid",
        "tool": "lexiconEdit",
        "url": "silfw://invalid"
    });
    let error = GrammarHealthReport::from_json(&json.to_string())
        .expect_err("invalid link state must be rejected");
    assert_eq!(error.field.as_deref(), Some("fieldworks.guid"));
}

#[test]
fn canonical_report_round_trips_without_changing_consumer_values() {
    let diagnostics = check_grammar_health(&grammar(FIELDWORKS_GUID_PARTIAL_XML), None)
        .expect("grammar-health checks");
    let original = diagnostics;
    let json = original.to_json().expect("canonical report serializes");
    let decoded = GrammarHealthReport::from_json(&json).expect("canonical report decodes");
    assert_eq!(decoded, original);
}

#[test]
fn report_constructor_owns_validation_and_renderers_accept_only_reports() {
    let diagnostic = GrammarHealthDiagnostic {
        level: DiagnosticLevel::Error,
        code: GrammarHealthCode::StemWithoutCategory,
        blocks_fst: true,
        fst_reason: GrammarHealthCode::StemWithoutCategory
            .fst_reason()
            .map(str::to_owned),
        group_name: "Stem has no category".to_string(),
        origin: DiagnosticOrigin::Check,
        message: "partial".to_string(),
        guidance: None,
        explanation: None,
        help_path: None,
        help_body: None,
        fieldworks_places: Vec::new(),
        subjects: vec![],
    };
    let error = GrammarHealthReport::new(vec![diagnostic])
        .expect_err("every diagnostic must name a structured subject");
    assert_eq!(error.field.as_deref(), Some("subjects"));
}

#[test]
fn schema_five_preserves_producer_advice_across_catalog_versions() {
    let warning = Warning::new(
        ImportWarningCode::PhonemeNoRepresentation,
        "Missing spelling.",
    )
    .with_subject(FwObjectRef::new(FwClass::PhPhoneme).name("a"));
    let report =
        GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(&warning)])
            .unwrap();
    for wire in ["grammar.phoneme.no-representation", "future.finding"] {
        let mut value = serde_json::to_value(&report).unwrap();
        value["locale"] = serde_json::json!("fr");
        let finding = &mut value["diagnostics"][0];
        finding["code"] = serde_json::json!(wire);
        finding["title"] = serde_json::json!("Producer title");
        finding["group_name"] = serde_json::json!("Producer title");
        finding["explanation"] = serde_json::json!("Explanation from the producing tag.");
        finding["help_body"] = serde_json::json!("**Background** from that tag.");
        finding["guidance"] = serde_json::json!("Advice from that tag.");
        finding["help_path"] = serde_json::json!(format!("docs/diagnostics/{wire}.md"));
        finding["fieldworks_places"] =
            serde_json::json!([{ "tool": "phonemeEdit", "field": "Representation" }]);
        value["summary"][0]["code"] = serde_json::json!(wire);
        value["summary"][0]["group_name"] = serde_json::json!("Producer title");
        let decoded = GrammarHealthReport::from_json(&value.to_string()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), value);
    }
}

#[test]
fn subjectless_import_findings_are_rejected_instead_of_claiming_project_scope() {
    let warning = Warning::new(
        ImportWarningCode::SnapshotDanglingReference,
        "Missing item.",
    );
    let diagnostic = GrammarHealthDiagnostic::from_import_warning(&warning);
    let error = GrammarHealthReport::new(vec![diagnostic]).unwrap_err();
    assert_eq!(error.field.as_deref(), Some("subjects"));
    let explicit = warning.with_subject(
        FwObjectRef::new(FwClass::Project)
            .name("Demo")
            .project_settings(),
    );
    let report = GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(
        &explicit,
    )])
    .unwrap();
    assert_eq!(report[0].scope(), "project_settings");
}

#[test]
fn report_rejects_conflicting_metadata_for_one_code() {
    let warning = Warning::new(
        ImportWarningCode::SnapshotDanglingReference,
        "Missing item.",
    )
    .with_subject(
        FwObjectRef::new(FwClass::PhEnvironment)
            .guid("missing-environment")
            .name("Absent")
            .unresolved_reference(),
    );
    let first = GrammarHealthDiagnostic::from_import_warning(&warning);
    let mut conflicting = first.clone();
    conflicting.group_name = "Different title".to_string();
    assert_eq!(
        GrammarHealthReport::new(vec![first.clone(), conflicting])
            .unwrap_err()
            .field
            .as_deref(),
        Some("code")
    );
    let mut conflicting = first.clone();
    conflicting.level = DiagnosticLevel::Info;
    assert!(GrammarHealthReport::new(vec![first, conflicting]).is_err());
}

#[test]
fn report_rejects_conflicting_stable_advice_and_missing_reference_identity() {
    let warning = Warning::new(
        ImportWarningCode::SnapshotDanglingReference,
        "Missing item.",
    )
    .with_subject(
        FwObjectRef::new(FwClass::PhEnvironment)
            .guid("missing-environment")
            .name("Absent")
            .unresolved_reference(),
    );
    let first = GrammarHealthDiagnostic::from_import_warning(&warning);
    let mut conflicting = first.clone();
    conflicting.explanation = Some("A different meaning.".to_string());
    assert_eq!(
        GrammarHealthReport::new(vec![first.clone(), conflicting])
            .unwrap_err()
            .field
            .as_deref(),
        Some("code")
    );
    let mut conflicting = first.clone();
    conflicting
        .fieldworks_places
        .push(place("lexiconEdit", "Form"));
    assert!(GrammarHealthReport::new(vec![first.clone(), conflicting]).is_err());
    let report = GrammarHealthReport::new(vec![first.clone()]).unwrap();
    let mut value = serde_json::to_value(&report).unwrap();
    value["diagnostics"][0]["subjects"][0]["kind"] = serde_json::json!("FutureClass");
    assert_eq!(
        GrammarHealthReport::from_json(&value.to_string())
            .unwrap_err()
            .field
            .as_deref(),
        Some("subjects.kind")
    );
    let mut invalid = first;
    invalid.subjects[0].guid = None;
    assert!(GrammarHealthReport::new(vec![invalid]).is_err());
}

#[test]
fn report_rejects_blank_open_target_before_project_attachment() {
    let warning = pg_snapshot::Warning::new(
        ImportWarningCode::PhonemeNoRepresentation,
        "Missing spelling.",
    )
    .with_subject(
        FwObjectRef::new(FwClass::PhPhoneme)
            .guid("12345678-1234-1234-1234-123456789abc")
            .name("a")
            .opens_in("phonemeEdit", "12345678-1234-1234-1234-123456789abc"),
    );
    let diagnostic = GrammarHealthDiagnostic::from_import_warning(&warning);
    let report = GrammarHealthReport::new(vec![diagnostic.clone()]).unwrap();
    let mut invalid = serde_json::to_value(&report).unwrap();
    invalid["diagnostics"][0]["subjects"][0]["opens_in"]["tool"] = serde_json::json!("");
    assert!(GrammarHealthReport::from_json(&invalid.to_string()).is_err());
    let mut invalid = diagnostic;
    invalid.subjects[0].opens_in.as_mut().unwrap().tool.clear();
    assert!(GrammarHealthReport::new(vec![invalid]).is_err());
    let rebound = GrammarHealthReport::from_json(&report.to_json().unwrap())
        .unwrap()
        .with_fieldworks_project(FieldWorksProject {
            name: Some("Demo".to_string()),
            source: Some(FieldWorksProjectSource::Argument),
        });
    assert!(matches!(
        &rebound.diagnostics()[0].subjects[0].fieldworks,
        FieldWorksLink::Available { tool, .. } if tool == "phonemeEdit"
    ));
}

#[test]
fn report_rejects_inconsistent_labels_and_preserves_incomplete_inspection() {
    let diagnostic = GrammarHealthDiagnostic::from_check(
        GrammarHealthCode::StemWithoutCategory,
        "Retained partial stem.",
        vec![FwObjectRef::new(FwClass::Project)
            .name("Grammar")
            .project_settings()],
    );
    let report = GrammarHealthReport::new(vec![diagnostic])
        .unwrap()
        .with_fst_check_error("Construction work budget reached.".to_string());
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(value["fst_checked"], false);
    assert_eq!(
        value["fst_check_error"],
        "Construction work budget reached."
    );
    assert_eq!(
        GrammarHealthReport::from_json(&report.to_json().unwrap()).unwrap(),
        report
    );
    for (key, replacement) in [
        ("blocks_fst", serde_json::json!(false)),
        ("fst_reason", serde_json::Value::Null),
    ] {
        let mut invalid = value.clone();
        invalid["diagnostics"][0][key] = replacement;
        assert!(GrammarHealthReport::from_json(&invalid.to_string()).is_err());
    }
    let mut invalid = value;
    invalid["fst_checked"] = serde_json::json!(true);
    assert!(GrammarHealthReport::from_json(&invalid.to_string()).is_err());
}
