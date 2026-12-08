//! Tests that an allomorph form the grammar cannot segment is rejected with a structured warning naming the FieldWorks form.
use super::*;

#[test]
fn unsegmentable_allomorph_is_rejected_with_a_structured_warning() {
    let (mut snapshot, _f) = fixture();
    snapshot.lexicon.entries[0].allomorphs[0].forms = vec![ws("sen", "xyz")];

    let (grammar, warnings, inventory, _) = compile_recording_ok(&snapshot);
    assert_eq!(grammar.entries[0].allomorphs.len(), 1);
    let key = InventoryKey::object(InventoryKind::Allomorph, "allo-stem");
    assert!(inventory.represented.contains(&key));
    assert!(!inventory.rejected.contains(&key));
    for letter in ["x", "y", "z"] {
        let warning = warnings
            .iter()
            .find(|warning| {
                warning.code == "provisional.letter"
                    && warning.message.contains(&format!("'{letter}'"))
            })
            .unwrap();
        assert_eq!(
            warning_metadata(warning).level,
            pg_snapshot::DiagnosticLevel::Info
        );
    }
    snapshot.lexicon.entries[0].allomorphs[0].forms = vec![ws("sen", "xy\u{0001}z")];
    let error = compile_project_with(&snapshot, CompileOptions::default())
        .expect("an unsegmentable form is dropped and warned, never a refusal (ADR 0018)");
    assert!(error.issues.iter().all(|issue| !issue.fatal));
    assert!(error.issues.iter().any(|issue| issue.code
        == ImportWarningCode::AllomorphUnsegmentable
        && !issue.fatal
        && issue
            .source
            .as_ref()
            .is_some_and(|source| source.id == "allo-stem")));
    let (grammar, warnings, inventory, issues) = compile_recording_ok(&snapshot);
    assert!(warnings.iter().any(|warning| {
        warning.code == ImportWarningCode::AllomorphUnsegmentable.wire()
            && warning
                .subjects
                .iter()
                .any(|subject| subject.guid.as_deref() == Some("allo-stem"))
    }));
    assert_eq!(
        grammar.entries.len(),
        0,
        "the unsegmentable stem entry must be dropped"
    );

    let key = InventoryKey::object(InventoryKind::Allomorph, "allo-stem".to_string());
    assert!(
        inventory.rejected.contains(&key),
        "the unsegmentable allomorph must be recorded rejected"
    );
    assert!(
        issues
            .iter()
            .any(|i| i.code == ImportWarningCode::AllomorphUnsegmentable),
        "expected an issue carrying the unsegmentable code; got {issues:?}"
    );
}

#[test]
fn unsegmentable_warning_names_the_fieldworks_form_and_action() {
    let (mut snapshot, _f) = fixture();
    snapshot.lexicon.entries[0].allomorphs[0].forms = vec![ws("sen", "xyz")];

    let (grammar, warnings) = compile_project(&snapshot).unwrap();
    assert_eq!(grammar.entries[0].allomorphs.len(), 1);
    assert!(warnings
        .iter()
        .any(|warning| warning.code == "provisional.letter"
            && warning_metadata(warning).level == pg_snapshot::DiagnosticLevel::Info));
    let form = "xy\u{0001}z";
    snapshot.lexicon.entries[0].allomorphs[0].forms = vec![ws("sen", form)];
    let (_, warnings, _, _) = compile_recording_ok(&snapshot);
    let warning = warnings
        .iter()
        .find(|warning| warning.code == ImportWarningCode::AllomorphUnsegmentable.wire())
        .expect("the unsegmentable allomorph must produce a warning");

    assert!(warning.message.starts_with(&format!(
        "Allomorph '{form}' could not be segmented with this project's phonemes:"
    )));
    assert!(warning.message.contains("skipped"));
    assert_eq!(
        warnings
            .iter()
            .filter(|warning| warning.code == ImportWarningCode::AllomorphUnsegmentable.wire())
            .count(),
        1,
        "the substrate and allomorph compiler reports describe the same fact"
    );
    assert_eq!(warning.subjects.len(), 1);
    assert_eq!(warning.subjects[0].class, pg_snapshot::FwClass::MoForm);
    assert_eq!(warning.subjects[0].guid.as_deref(), Some("allo-stem"));
    assert_eq!(warning.subjects[0].name.as_deref(), Some(form));
    let advice = warning_guidance(warning).expect("owned advice");
    assert!(advice.contains(pg_snapshot::fieldworks_paths::LEXICON_EDIT));
    assert!(advice.contains("named in the finding"));
    assert!(advice.contains("unintended spelling"));
}
