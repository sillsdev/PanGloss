use super::*;
use crate::grammar_health::code::GrammarHealthCode;
use crate::grammar_health::diagnostic::GrammarHealthDiagnostic;
use crate::grammar_health::render::*;

#[test]
fn import_warning_uses_human_group_name_and_table_guidance() {
    let warning = pg_snapshot::Warning::new(
        pg_snapshot::ImportWarningCode::TemplateNoSlots,
        "affix template has no slots with any loaded affix rule",
    );

    let diagnostic = GrammarHealthDiagnostic::from_import_warning(&warning);

    assert_eq!(diagnostic.group_name, "Empty affix template");
    let guidance = diagnostic
        .guidance
        .expect("import metadata supplies guidance");
    assert!(guidance.contains(pg_snapshot::fieldworks_paths::GRAMMAR_CATEGORY_EDIT));
    assert!(guidance.contains("Affix Templates"));
}

#[test]
fn linguist_warning_metadata_avoids_compiler_vocabulary() {
    let engine_terms = [
        "rule form",
        "loadable allomorphs",
        "inflectional rule",
        "decomposed character sequence could not be aligned",
        "cannot be distinguished by FieldWorks rules",
        "inferred segment",
    ];

    for code in ImportWarningCode::ALL {
        let metadata = crate::grammar_health::import_catalog::import_warning_metadata(code.clone());
        if metadata.level == DiagnosticLevel::Info {
            continue;
        }
        let text = format!(
            "{} {}",
            metadata.group_name,
            metadata.guidance.unwrap_or_default()
        )
        .to_lowercase()
        // FieldWorks' own field label, not the engine's "rule form" vocabulary.
        .replace("rule formula", "");
        for term in engine_terms {
            assert!(
                !text.contains(term),
                "{} contains engine wording {term:?}",
                code.wire()
            );
        }
    }
}

#[test]
fn import_warning_guidance_template_uses_its_subject_name() {
    let warning = pg_snapshot::Warning::new(
        pg_snapshot::ImportWarningCode::EnvironmentInvalid,
        "Phonological environment 'bad environment' is invalid.",
    )
    .with_subject(
        pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::PhEnvironment).name("bad environment"),
    );

    let diagnostic = GrammarHealthDiagnostic::from_import_warning(&warning);

    let guidance = diagnostic.guidance.as_deref().unwrap();
    assert!(guidance.contains("Grammar > Environments"));
    assert!(guidance.contains("bad environment"));
    assert!(!guidance.contains("{subject}"));
}

#[test]
fn import_warning_guidance_uses_subject_kind_when_name_is_missing() {
    let warning = pg_snapshot::Warning::new(
        pg_snapshot::ImportWarningCode::EnvironmentInvalid,
        "Phonological environment is invalid.",
    )
    .with_subject(pg_snapshot::FwObjectRef::new(
        pg_snapshot::FwClass::PhEnvironment,
    ));

    let diagnostic = GrammarHealthDiagnostic::from_import_warning(&warning);
    let guidance = diagnostic.guidance.expect("catalog guidance");

    assert!(guidance.contains("phonological environment"), "{guidance}");
    assert!(!guidance.contains("{subject}"), "{guidance}");
    assert!(!guidance.contains("the affected item"), "{guidance}");
}

#[test]
fn unknown_warning_code_from_snapshot_is_unregistered_and_stays_a_warning() {
    let issue: pg_snapshot::ConversionIssue = serde_json::from_value(serde_json::json!({
        "code": "future.warning-code",
        "class": "migrationDifference",
        "source": null,
        "fatal": false,
        "audience": "developer",
        "message": "future warning text"
    }))
    .expect("old snapshot issue deserializes");
    let warning = pg_snapshot::Warning::from_conversion_issue(&issue);

    let diagnostic = GrammarHealthDiagnostic::from_import_warning(&warning);

    assert_eq!(diagnostic.code.wire(), "future.warning-code");
    assert_eq!(diagnostic.level, DiagnosticLevel::Warning);
    assert!(diagnostic.message.contains("future.warning-code"));
    assert!(diagnostic.message.contains("future warning text"));
}

#[test]
fn every_import_warning_code_has_exactly_one_metadata_entry() {
    let mut wires = Vec::new();
    for code in ImportWarningCode::ALL {
        let metadata = crate::grammar_health::import_catalog::import_warning_metadata(code.clone());
        assert!(!metadata.group_name.trim().is_empty(), "{code:?}");
        assert_eq!(
            ImportWarningCode::from_wire(code.wire()),
            Some(code.clone())
        );
        assert!(
            !wires.contains(&code.wire()),
            "{code:?} duplicates a registered import warning code"
        );
        wires.push(code.wire());
        if metadata.level != DiagnosticLevel::Info {
            assert!(
                metadata.guidance.is_some(),
                "{code:?}: every warning has FieldWorks guidance"
            );
        }
        if let Some(guidance) = metadata.guidance {
            assert!(
                !guidance.trim().is_empty(),
                "{code:?} must supply actionable advice or an explicit no-change explanation"
            );
        }
    }
    assert_eq!(wires.len(), ImportWarningCode::ALL.len());
}

#[test]
fn import_warning_guidance_uses_the_tool_that_edits_each_object() {
    let cases = [
        (
            ImportWarningCode::FwdataMissingLangProject,
            "File > Restore a Project...",
        ),
        (
            ImportWarningCode::FwdataWritingSystemStoreUnreadable,
            "Tools > Configure > Set up Vernacular Writing Systems...",
        ),
        (ImportWarningCode::FwdataOnlyFirstUsed, "Grammar > Phonemes"),
        (
            ImportWarningCode::SnapshotRuleFeatureUnresolved,
            "Grammar > Phonological Rules",
        ),
        (
            ImportWarningCode::RuleBuildFailed,
            "Grammar > Phonological Rules",
        ),
        (
            ImportWarningCode::FeatureConstraintUnresolved,
            "Grammar > Phonological Rules",
        ),
        (
            ImportWarningCode::FeatureConstraintPhonFeatureUnresolved,
            "Grammar > Phonological Rules",
        ),
        (
            ImportWarningCode::RuleFeatureUnresolved,
            "Grammar > Phonological Rules",
        ),
        (
            ImportWarningCode::MsaLexEntryInflTypeUnresolved,
            "Lists > Variant Types",
        ),
        (
            ImportWarningCode::NullAffixMprUnresolved,
            "Lists > Variant Types",
        ),
        (
            ImportWarningCode::NullAffixSynFsFailed,
            "Lists > Variant Types",
        ),
        (
            ImportWarningCode::StemNameBuildFailed,
            "Grammar > Category Edit",
        ),
        (
            ImportWarningCode::StemNameEmptyRegions,
            "Grammar > Category Edit",
        ),
        (
            ImportWarningCode::FwdataInvalidParserParameter,
            "Words area, open Parser > Edit Parser Parameters...",
        ),
        (
            ImportWarningCode::AllomorphEnvironmentBuildFailed,
            "Lexicon > Lexicon Edit",
        ),
        (
            ImportWarningCode::CircumfixEnvironmentCombinationSkipped,
            "Lexicon > Lexicon Edit",
        ),
    ];

    for (code, expected_path) in cases {
        let metadata = crate::grammar_health::import_catalog::import_warning_metadata(code.clone());
        let guidance = metadata
            .guidance
            .unwrap_or_else(|| panic!("{code:?} must have guidance"));
        assert!(
            guidance.contains(expected_path),
            "{code:?} should guide to {expected_path}, got {guidance}"
        );
    }

    let environment_reference = crate::grammar_health::import_catalog::import_warning_metadata(
        ImportWarningCode::EnvironmentInvalid,
    )
    .guidance
    .expect("unresolved environment guidance");
    assert!(environment_reference.contains("Grammar > Environments"));
    assert!(environment_reference.contains("Lexicon > Lexicon Edit"));
}

#[test]
fn every_code_has_a_level_and_errors_carry_guidance() {
    let reference = render_diagnostics_reference();
    for code in GrammarHealthCode::ALL {
        assert!(
            reference.contains(&format!(
                "[{}](diagnostics/{}.md)",
                code.wire(),
                code.wire()
            )),
            "{code:?}"
        );
    }
    for code in ImportWarningCode::ALL {
        assert!(
            reference.contains(&format!(
                "[{}](diagnostics/{}.md)",
                code.wire(),
                code.wire()
            )),
            "{code:?}"
        );
        let metadata = crate::grammar_health::import_catalog::import_warning_metadata(code.clone());
        if metadata.level == DiagnosticLevel::Error {
            assert!(
                metadata.guidance.is_some(),
                "{code:?}: an error must say what to fix"
            );
        }
    }
    assert_eq!(
        GrammarHealthCode::DuplicateFeatureBundle.level(),
        DiagnosticLevel::Error
    );
    assert_eq!(
        GrammarHealthCode::UndeclaredSegment.level(),
        DiagnosticLevel::Warning
    );
}
