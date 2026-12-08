use super::*;
use crate::grammar_health::check_grammar_health;
use crate::grammar_health::code::diagnostic_advice;
use crate::grammar_health::code::GrammarHealthCode;
use crate::grammar_health::link::*;
use crate::grammar_health::report::*;
use crate::grammar_health::test_support::assert_no_blank_or_internal_subjects;
use crate::grammar_health::test_support::grammar;
use crate::grammar_health::test_support::FIELDWORKS_GUID_PARTIAL_XML;
use crate::grammar_health::test_support::TWO_SEGMENTS_SHARE_BUNDLE_XML;

#[test]
fn validated_empty_report_renders_lossless_log() {
    let report = GrammarHealthReport::new(Vec::new()).expect("empty report is valid");
    assert_eq!(render_log(&report, false), "");
}

#[test]
fn log_and_json_render_the_same_guid_fixture_with_explicit_link_state() {
    let mut g = grammar(FIELDWORKS_GUID_PARTIAL_XML);
    g.entries[0].source_guid = Some("f4e4b416-5a15-41e3-9039-c3cca7093153".to_string());
    let with_project =
        check_grammar_health(&g, Some("FieldWorks Demo")).expect("grammar-health checks");
    assert_no_blank_or_internal_subjects(&with_project);
    let subject = &with_project[0].subjects[0];
    assert_eq!(subject.title, "a");
    assert_eq!(subject.subtitle.as_deref(), Some("walk"));
    let FieldWorksLink::Available { guid, tool, url } = &subject.fieldworks else {
        panic!("provenance-backed lexical subject should have a link");
    };
    assert_eq!(guid, "f4e4b416-5a15-41e3-9039-c3cca7093153");
    assert_eq!(tool, "lexiconEdit");
    assert!(url.contains("database%3DFieldWorks+Demo%26tool%3DlexiconEdit%26guid%3Df4e4b416-5a15-41e3-9039-c3cca7093153%26tag%3D"));
    assert!(!url.contains("&tool="));
    assert!(!url.contains("&guid="));

    let log = render_log(&with_project, false);
    assert_eq!(log.lines().count(), with_project.len());
    assert!(log.lines().all(|line| !line.trim().is_empty()));
    assert!(log.contains("a (walk)"));
    assert!(log.contains("Stem has no category"));
    assert!(log.contains(url));
    assert!(!log.contains("entry0"));
    let log_with_guids = render_log(&with_project, true);
    assert!(log_with_guids.contains("a (walk) [guid f4e4b416-5a15-41e3-9039-c3cca7093153]"));
    assert!(!log_with_guids.contains("entry0"));

    let json = render_json(&with_project).expect("structured diagnostics serialize");
    assert!(json.contains("\"schemaVersion\": 6"));
    assert!(json.contains("\"group_name\": \"Stem has no category\""));
    assert!(json.contains("silfw://localhost/link?database%3DFieldWorks+Demo%26tool%3DlexiconEdit"));
    assert!(json.contains("\"internal_id\""));

    let without_project = check_grammar_health(&g, None).expect("grammar-health checks");
    let no_link = &without_project[0].subjects[0].fieldworks;
    assert!(matches!(
        no_link,
        FieldWorksLink::Unavailable {
            reason: FieldWorksUnavailableReason::MissingProject,
            guid: Some(_),
        }
    ));
    let no_project_json = render_json(&without_project).expect("structured diagnostics serialize");
    assert!(no_project_json.contains("missing_project"));
    assert!(no_project_json.contains("f4e4b416-5a15-41e3-9039-c3cca7093153"));
    assert!(!no_project_json.contains("silfw://localhost/link?database="));

    let no_guid_diagnostics = check_grammar_health(
        &grammar(TWO_SEGMENTS_SHARE_BUNDLE_XML),
        Some("FieldWorks Demo"),
    )
    .expect("grammar-health checks");
    let no_guid_log = render_log(&no_guid_diagnostics, true);
    assert!(no_guid_log.contains("source item has no FieldWorks GUID"));
    assert!(no_guid_log.contains("[guid unavailable]"));
}

#[test]
fn log_rendering_keeps_subject_context_and_navigation_state() {
    let duplicate = check_grammar_health(
        &grammar(TWO_SEGMENTS_SHARE_BUNDLE_XML),
        Some("FieldWorks Demo"),
    )
    .expect("duplicate fixture checks");
    let log = render_log(&duplicate, false);
    assert!(log.contains("in table1"), "{log}");
    assert!(log.contains("FieldWorks link unavailable:"), "{log}");
    assert!(log.contains("source item has no FieldWorks GUID"), "{log}");
}

#[test]
fn diagnostics_reference_is_current() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(DIAGNOSTICS_REFERENCE_PATH);
    let expected = render_diagnostics_reference();
    let actual = std::fs::read_to_string(&path).unwrap_or_default();
    if actual.replace("\r\n", "\n") != expected {
        std::fs::write(&path, &expected)
            .unwrap_or_else(|error| panic!("regenerate {}: {error}", path.display()));
        panic!(
            "{DIAGNOSTICS_REFERENCE_PATH} was stale and has been regenerated; review and commit it"
        );
    }
}

#[test]
fn diagnostic_page_background_is_independent_of_help_source_line_endings() {
    const LF_HELP: &str = " First paragraph.\n\n```text\nexample\n```\n\nLast paragraph. \n";
    const CRLF_HELP: &str =
        " First paragraph.\r\n\r\n```text\r\nexample\r\n```\r\n\r\nLast paragraph. \r\n";

    for code in registered_diagnostic_codes() {
        let mut advice = diagnostic_advice(&code).expect("registered code has owned advice");
        advice.help_body = Some(LF_HELP);
        let expected = render_diagnostic_page(&code, advice.clone());
        assert!(expected.contains(
            "## Background\n\nFirst paragraph.\n\n```text\nexample\n```\n\nLast paragraph.\n"
        ));

        advice.help_body = Some(CRLF_HELP);
        assert_eq!(
            render_diagnostic_page(&code, advice),
            expected,
            "{} must render the same page from LF and CRLF help",
            code.wire()
        );
    }
}

#[test]
fn every_registered_code_has_a_current_version_pinnable_page() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let pages = render_diagnostic_pages();
    assert_eq!(
        pages.len(),
        GrammarHealthCode::ALL.len() + ImportWarningCode::ALL.len()
    );
    let mut stale = Vec::new();
    for (relative, expected) in pages {
        let path = root.join(&relative);
        let actual = std::fs::read_to_string(&path).unwrap_or_default();
        let code = path.file_stem().unwrap().to_str().unwrap();
        assert!(expected.starts_with(&format!("# {code}\n")));
        assert!(!expected.contains("<!--"));
        assert!(!expected.contains("{subject}"));
        if actual.replace("\r\n", "\n") != expected {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, expected).unwrap();
            stale.push(relative);
        }
    }
    assert!(
        stale.is_empty(),
        "stale/missing diagnostic pages regenerated; review and commit: {stale:?}"
    );
}
