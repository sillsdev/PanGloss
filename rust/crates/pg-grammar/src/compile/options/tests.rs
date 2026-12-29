use super::*;

#[test]
fn default_options_refuse_at_full_detail_with_no_import_warnings() {
    let CompileOptions {
        semantic_loss,
        detail,
        import_warnings,
        include_wfi_glosses,
    } = CompileOptions::default();
    assert_eq!(semantic_loss, SemanticLossPolicy::Refuse);
    assert_eq!(detail, CompileDetail::Full);
    assert!(import_warnings.is_empty());
    assert!(!include_wfi_glosses);
}

#[test]
fn canonical_projection_names_only_the_semantic_loss_policy() {
    let policy = CompileOptions::default().canonical_projection_json();
    assert_eq!(policy, "{\"semanticLossPolicy\":\"refuse\"}");
    let carried = CompileOptions::grammar_only(vec![pg_snapshot::Warning::new(
        pg_snapshot::ImportWarningCode::EnvironmentInvalid,
        "carried",
    )]);
    assert_eq!(carried.canonical_projection_json(), policy);
    assert_eq!(
        CompileOptions::measure_only().canonical_projection_json(),
        "{\"semanticLossPolicy\":\"measureOnly\"}"
    );
}
