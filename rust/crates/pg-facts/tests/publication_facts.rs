use pg_facts::FactsError;
use rusqlite::Connection;

mod common;
use common::base::*;
use common::environment::*;

#[test]
fn repeated_export_is_byte_deterministic_and_does_not_replace_an_existing_file() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.sqlite");
    let second = temp.path().join("second.sqlite");
    let source = snapshot().to_json().into_bytes();

    let first_result = build(&first, &source, context()).unwrap();
    let second_result = build(&second, &source, context()).unwrap();
    let first_bytes = std::fs::read(&first).unwrap();
    assert_eq!(first_bytes, std::fs::read(second).unwrap());
    assert_eq!(first_result.output_sha256, second_result.output_sha256);

    let error = build(&first, &source, context()).unwrap_err();
    assert!(matches!(error, FactsError::OutputExists));
    assert_eq!(first_bytes, std::fs::read(&first).unwrap());
}

#[test]
fn malformed_or_mismatched_context_publishes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let source = snapshot().to_json().into_bytes();
    let bad_context = br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{},"inputKind":"proposal-dry-run","dryRunDigest":null}"#;
    let output = temp.path().join("facts.sqlite");
    assert!(matches!(
        build(&output, &source, bad_context),
        Err(FactsError::InvalidContext(_))
    ));
    assert!(!output.exists());

    let mismatch = br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{},"inputKind":"baseline","dryRunDigest":null,"expectedModelFingerprint":"sha256:0000000000000000000000000000000000000000000000000000000000000000"}"#;
    assert!(matches!(
        build(&output, &source, mismatch),
        Err(FactsError::ModelMismatch { .. })
    ));
    assert!(!output.exists());
}

#[test]
fn context_rejects_unknown_properties_and_invalid_dry_run_scope() {
    let temp = tempfile::tempdir().unwrap();
    let source = snapshot().to_json().into_bytes();
    let output = temp.path().join("facts.sqlite");
    let unknown = br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{},"inputKind":"baseline","dryRunDigest":null,"extra":true}"#;
    assert!(matches!(
        build(&output, &source, unknown),
        Err(FactsError::InvalidContext(_))
    ));
    let dry_run_without_digest = br#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{},"inputKind":"proposal-dry-run","dryRunDigest":null}"#;
    assert!(matches!(
        build(&output, &source, dry_run_without_digest),
        Err(FactsError::InvalidContext(_))
    ));
    assert!(!output.exists());
}

#[test]
fn proposal_dry_run_identity_is_preserved_in_the_result_and_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let source = snapshot().to_json().into_bytes();
    let output = temp.path().join("proposal-facts.sqlite");
    let context = br#"{
        "schema":"pangloss.facts-context",
        "schemaVersion":1,
        "baselineToken":{"id":"baseline-1"},
        "inputKind":"proposal-dry-run",
        "dryRunDigest":"sha256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
    }"#;

    let result = build(&output, &source, context).unwrap();
    assert_eq!(result.input_kind, "proposal-dry-run");
    assert_eq!(
        result.dry_run_digest.as_deref(),
        Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    let db = Connection::open(output).unwrap();
    let (input_kind, dry_run_digest): (String, String) = db
        .query_row(
            "SELECT input_kind, dry_run_digest FROM artifact_meta WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(input_kind, "proposal-dry-run");
    assert_eq!(
        dry_run_digest,
        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
}

#[test]
fn unsupported_context_and_snapshot_versions_publish_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let source = snapshot().to_json().into_bytes();
    let output = temp.path().join("facts.sqlite");
    let context_v2 = br#"{"schema":"pangloss.facts-context","schemaVersion":2,"baselineToken":{},"inputKind":"baseline","dryRunDigest":null}"#;
    assert!(matches!(
        build(&output, &source, context_v2),
        Err(FactsError::UnsupportedContextVersion(2))
    ));
    let mut snapshot_v2: serde_json::Value = serde_json::from_slice(&source).unwrap();
    snapshot_v2["schemaVersion"] = serde_json::json!(5);
    let snapshot_v2 = serde_json::to_vec(&snapshot_v2).unwrap();
    assert!(matches!(
        build(&output, &snapshot_v2, context()),
        Err(FactsError::UnsupportedSnapshotVersion(5))
    ));
    assert!(!output.exists());
}

#[test]
fn non_snapshot_json_is_rejected_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("facts.sqlite");
    let mut wrong_format: serde_json::Value =
        serde_json::from_slice(&snapshot().to_json().into_bytes()).unwrap();
    wrong_format["schema"] = serde_json::json!("other");
    let wrong_format = serde_json::to_vec(&wrong_format).unwrap();
    assert!(matches!(
        build(&output, &wrong_format, context()),
        Err(FactsError::UnsupportedFactsSource(_))
    ));
    assert!(!output.exists());
}

#[test]
fn structured_compile_refusal_publishes_authored_facts_and_marks_effective_sections_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("refused.sqlite");
    let mut input = snapshot();
    input.conversion_provenance = Default::default();

    let result = build(&output, input.to_json().as_bytes(), context()).unwrap();
    assert_eq!(result.compile_status, "refused");
    let db = Connection::open(output).unwrap();
    let (compile_status, complete): (String, i64) = db
        .query_row(
            "SELECT compile_status, complete FROM artifact_meta WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(compile_status, "refused");
    assert_eq!(complete, 1);
    assert_eq!(
        db.query_row(
            "SELECT status FROM artifact_section WHERE section='effective_grammar'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "unavailable"
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM lex_entry", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        3
    );
}

#[test]
fn refused_compile_does_not_mark_environment_sides_complete() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("refused-sides.sqlite");
    let mut input = side_snapshot();
    input.conversion_provenance = Default::default();

    let result = build(&output, input.to_json().as_bytes(), context()).unwrap();
    assert_eq!(result.compile_status, "refused");
    let db = Connection::open(output).unwrap();
    let (status, reason): (String, Option<String>) = db
        .query_row(
            "SELECT status, reason_code FROM artifact_section WHERE section='environments'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_ne!(
        status, "complete",
        "a refused compile publishes no environment sides"
    );
    assert_eq!(reason.as_deref(), Some("compile_refused"));
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM environment_side", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
