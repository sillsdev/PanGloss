use super::*;
use crate::grammar_health::diagnostic::GrammarHealthDiagnostic;
use crate::grammar_health::link::*;
use crate::grammar_health::report::*;

#[test]
fn import_warning_constructor_preserves_source_identity_without_compiled_ids() {
    let code = ImportWarningCode::NaturalClassUnreferencedCompacted;
    let warning = pg_snapshot::Warning::new(code.clone(), "Unused natural class.").with_subject(
        pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::PhNaturalClass)
            .guid("12345678-1234-1234-1234-123456789abc")
            .name("unnamed natural class"),
    );

    let diagnostic = GrammarHealthDiagnostic::from_import_warning(&warning);

    assert_eq!(diagnostic.code.wire(), code.wire());
    assert_eq!(diagnostic.origin, DiagnosticOrigin::Import);
    assert_eq!(diagnostic.level, DiagnosticLevel::Info);
    assert_eq!(diagnostic.message, "Unused natural class.");
    assert!(diagnostic
        .guidance
        .as_deref()
        .is_some_and(|text| text.contains("No change") || text.contains("no change")));
    assert_eq!(diagnostic.subjects[0].internal_id, None);
    assert_eq!(diagnostic.subjects[0].title, "unnamed natural class");
    assert_eq!(
        diagnostic.subjects[0].kind,
        pg_snapshot::FwClass::PhNaturalClass
    );
    assert_eq!(
        diagnostic.subjects[0].guid.as_deref(),
        Some("12345678-1234-1234-1234-123456789abc")
    );
}

#[test]
fn compaction_notice_is_an_info_diagnostic() {
    let warning = pg_snapshot::Warning::new(
        pg_snapshot::ImportWarningCode::NaturalClassUnreferencedCompacted,
        "natural class 7 unreferenced after compaction",
    )
    .with_subject(
        pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::PhNaturalClass)
            .guid("12345678-1234-1234-1234-123456789abc")
            .name("unnamed natural class"),
    );

    let diagnostic = GrammarHealthDiagnostic::from_import_warning(&warning);

    assert_eq!(diagnostic.level, DiagnosticLevel::Info);
    assert_eq!(diagnostic.subjects[0].title, "unnamed natural class");
}

#[test]
fn invalid_source_guid_is_reported_as_invalid_not_missing() {
    let issue = pg_snapshot::ConversionIssue {
        code: ImportWarningCode::PhonemeNoRepresentation,
        class: pg_snapshot::IssueClass::MigrationDifference,
        source: Some(pg_snapshot::SourceRef {
            kind: pg_snapshot::FwClass::PhPhoneme,
            id: "not-a-guid".to_string(),
        }),
        fatal: false,
        message: "environment failed validation".to_string(),
    };
    let warning = pg_snapshot::Warning::from_conversion_issue(&issue);
    let report =
        GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(&warning)])
            .expect("diagnostic is valid")
            .with_fieldworks_project(FieldWorksProject {
                name: Some("Project".to_string()),
                source: Some(FieldWorksProjectSource::Argument),
            });

    assert!(matches!(
        report.diagnostics()[0].subjects[0].fieldworks,
        FieldWorksLink::Unavailable {
            reason: FieldWorksUnavailableReason::InvalidGuid,
            ..
        }
    ));
}
