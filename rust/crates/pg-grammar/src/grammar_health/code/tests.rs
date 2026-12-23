use super::*;
use crate::grammar_health::code::diagnostic_advice;
use crate::grammar_health::code::GrammarHealthCode;
use crate::grammar_health::diagnostic::GrammarHealthDiagnostic;
use crate::grammar_health::render::*;
use crate::grammar_health::report::*;
use crate::grammar_health::subject::GrammarHealthSubject;
use pg_snapshot::*;

#[test]
fn blocks_fst_label_is_independent_of_level_and_import_loss() {
    let expected = [
        "hc-undeclared-segment",
        "hc-stem-no-grammatical-category",
        "hc-inflectional-affix-missing-template-slot",
        "hc-unclassified-affix",
        "hc-partial-reason-unspecified",
        "fst.pattern-root-shape",
        "fst.circumfix-no-route",
        "fst.reduplication-no-route",
        "fst.process-not-emittable",
        "fst.shape-not-in-surface-table",
    ];
    for code in GrammarHealthCode::ALL.iter().cloned().chain(
        ImportWarningCode::ALL
            .iter()
            .map(|code| GrammarHealthCode::ImportWarning(code.wire().to_string())),
    ) {
        let subject = FwObjectRef::new(FwClass::Project)
            .name("Grammar")
            .project_settings();
        let diagnostic = match &code {
            GrammarHealthCode::ImportWarning(wire) => GrammarHealthDiagnostic::from_import_warning(
                &Warning::new(
                    ImportWarningCode::from_wire_or_unregistered(wire),
                    "Dropped construct.",
                )
                .with_subject(subject),
            ),
            _ => GrammarHealthDiagnostic::from_check(
                code.clone(),
                "Retained construct.",
                vec![subject],
            ),
        };
        let report = GrammarHealthReport::new(vec![diagnostic]).unwrap();
        let value = serde_json::to_value(&report).unwrap();
        let labelled = expected.contains(&code.wire());
        assert_eq!(
            value["diagnostics"][0]["blocks_fst"],
            labelled,
            "{}",
            code.wire()
        );
        assert_eq!(
            value["summary"][0]["blocks_fst"],
            labelled,
            "{}",
            code.wire()
        );
        assert_eq!(
            value["diagnostics"][0]["fst_reason"].as_str().is_some(),
            labelled
        );
        assert_eq!(
            render_log(&report, false).contains("[blocks FST]"),
            labelled
        );
        assert_eq!(
            GrammarHealthReport::from_json(&report.to_json().unwrap()).unwrap(),
            report
        );
    }
}

#[test]
fn schema_five_supplies_owned_advice_for_every_registered_code() {
    let codes = GrammarHealthCode::ALL.iter().cloned().chain(
        ImportWarningCode::ALL
            .iter()
            .map(|code| GrammarHealthCode::ImportWarning(code.wire().to_string())),
    );
    for code in codes {
        let diagnostic = match &code {
            GrammarHealthCode::ImportWarning(wire) => GrammarHealthDiagnostic::from_import_warning(
                &pg_snapshot::Warning::new(
                    ImportWarningCode::from_wire_or_unregistered(wire),
                    "Producer detail.",
                )
                .with_subject(
                    FwObjectRef::new(FwClass::Project)
                        .name("Project settings")
                        .project_settings(),
                ),
            ),
            _ => GrammarHealthDiagnostic::checked(
                code.clone(),
                "Producer detail.".to_string(),
                vec![GrammarHealthSubject::from_source(
                    FwObjectRef::new(FwClass::Project)
                        .name("Project settings")
                        .project_settings(),
                )],
            ),
        };
        let value =
            serde_json::to_value(GrammarHealthReport::new(vec![diagnostic]).unwrap()).unwrap();
        assert_eq!(value["schema"], "pangloss.grammar-health");
        assert_eq!(value["schemaVersion"], 6);
        assert_eq!(value["locale"], "en");
        let finding = &value["diagnostics"][0];
        assert!(
            finding["explanation"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()),
            "{}",
            code.wire()
        );
        assert!(
            finding["guidance"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()),
            "{}",
            code.wire()
        );
        assert!(finding.get("help_path").is_some());
        assert!(finding["fieldworks_places"].is_array());
    }
}

#[test]
fn unknown_code_preserves_message_without_invented_advice() {
    let warning = pg_snapshot::Warning::new(
        ImportWarningCode::from_wire_or_unregistered("future.code"),
        "New finding.",
    )
    .with_subject(
        FwObjectRef::new(FwClass::Project)
            .name("Project settings")
            .project_settings(),
    );
    let report =
        GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(&warning)])
            .unwrap();
    let value = serde_json::to_value(&report).unwrap();
    assert!(value["diagnostics"][0].get("explanation").is_some());
    assert!(value["diagnostics"][0]["explanation"].is_null());
    assert!(value["diagnostics"][0]["guidance"].is_null());
    assert_eq!(
        GrammarHealthReport::from_json(&report.to_json().unwrap()).unwrap(),
        report
    );
}

#[test]
fn every_code_has_a_distinct_stable_linguist_group_name() {
    let mut names = Vec::new();
    for code in GrammarHealthCode::ALL {
        let name = code.group_name();
        assert!(!name.trim().is_empty(), "{code:?} has no group name");
        assert!(
            name.chars().count() <= 30,
            "{code:?} group name is too long: {name}"
        );
        assert!(!names.contains(&name), "duplicate group name: {name}");
        names.push(name);
    }
}

#[test]
fn every_catalog_kind_delivers_advice_or_has_a_documented_correction_limit() {
    let without_specific_correction = [
        ("fst.pattern-root-shape", "An intentional pattern root can be valid HC-XML; no FieldWorks edit fixes an FST route gap."),
        ("fst.circumfix-no-route", "The retained HC-XML circumfix is not an import drop; no verified FieldWorks edit supplies a compiler route."),
        ("fst.reduplication-no-route", "Intentional retained reduplication needs a compiler route rather than a change in linguistic meaning."),
        ("fst.process-not-emittable", "An intentional morphological process can exceed current emission support; no FieldWorks correction is established."),
        ("fst.shape-not-in-surface-table", "An intentional multi-table spelling can exceed current surface emission support; no universal FieldWorks edit is verified."),
        ("fwdata.dangling-reference", "The owning class and field vary; no universal editable field is established."),
        ("fwdata.unexpected-class", "The owning class and field vary; valid data can expose an importer limitation."),
        ("fwdata.missing-required-field", "The owning class and required field vary by producer."),
        ("fwdata.conflicting-spelling-marks", "Spelling Status is a wordform list column, not a verified grammar editor destination."),
        ("fwdata.unrecognized-enum-value", "The enum and owner vary; no universal grammar correction is established."),
        ("invalid-source.duplicate-guid", "Internal object identities are not editable grammar fields."),
        ("invalid-source.missing-guid", "Internal object identities are not editable grammar fields."),
        ("snapshot.dangling-reference", "Intermediate snapshot integrity does not identify a universal FieldWorks correction."),
        ("snapshot.feature-structure-unresolved", "Feature structures occur on several classes; the editable owner field is unknown."),
        ("grammar.boundary.nfd-collision", "No editable FieldWorks boundary representation control was verified."),
        ("grammar.boundary.no-representation", "No editable FieldWorks boundary representation control was verified."),
        ("grammar.boundary.morph-marker-unresolved", "PanGloss selects the fixed morpheme marker internally."),
        ("grammar.null-affix.segment-failed", "The failing marker is generated internally, rather than supplied in a source form field."),
        ("grammar.strata.unknown-rule", "The Strata parser parameter is a free-text field with no object to reselect."),
        ("conversion.source-provenance-unknown", "Conversion provenance is not an editable FieldWorks identity field."),
        ("grammar.compile.failed", "An early loader failure names no individual FieldWorks object; its description is the only locator."),
        ("hc-partial-reason-unspecified", "A partial morpheme without a recorded cause identifies no specific missing FieldWorks field."),
        ("grammar.stored-analysis.incomplete", "An unfinished comparison shows no source defect; the stored analyses may still parse."),
        ("grammar.stored-analysis.budget-reached", "A bounded default run shows no source defect; the remedy is a full comparison, not an edit."),
        ("grammar.rule.deletion-tail-filter", "The finding reports an optimisation's state; readings are the same either way, so no source field is wrong."),
    ];
    let verified_menu_destinations = [
        "File > Restore a Project...",
        "Parser > Edit Parser Parameters...",
        "Parser > Choose Parser",
        "Tools > Configure > Set up Vernacular Writing Systems...",
    ];
    let codes: Vec<_> = registered_diagnostic_codes().collect();
    for (wire, reason) in without_specific_correction {
        assert!(!reason.trim().is_empty(), "{wire}: missing research reason");
        assert_eq!(
            codes.iter().filter(|code| code.wire() == wire).count(),
            1,
            "{wire}: correction-limit inventory must name a registered kind"
        );
    }
    for code in codes {
        let reason = without_specific_correction
            .iter()
            .find(|(wire, _)| *wire == code.wire());
        let Some(advice) = diagnostic_advice(&code) else {
            assert!(
                reason.is_some(),
                "{}: advice or a reason is required",
                code.wire()
            );
            continue;
        };
        assert!(!advice.explanation.trim().is_empty(), "{}", code.wire());
        assert!(!advice.guidance.trim().is_empty(), "{}", code.wire());
        assert!(
            !advice.fieldworks_places.is_empty()
                || verified_menu_destinations
                    .iter()
                    .any(|path| advice.guidance.contains(path))
                || reason.is_some(),
            "{}: guidance needs a researched destination or an explicit correction limit",
            code.wire()
        );
        let diagnostic = match &code {
            GrammarHealthCode::ImportWarning(wire) => {
                let warning = pg_snapshot::Warning::new(
                    ImportWarningCode::from_wire(wire).expect("registered import kind"),
                    "Affected item",
                );
                GrammarHealthDiagnostic::from_import_warning(&warning)
            }
            _ => GrammarHealthDiagnostic::checked(code.clone(), "Affected item".into(), vec![]),
        };
        assert_eq!(diagnostic.explanation.as_deref(), Some(advice.explanation));
        assert!(
            diagnostic
                .guidance
                .as_ref()
                .is_some_and(|guidance| !guidance.trim().is_empty()),
            "{}: runtime guidance must reach the host",
            code.wire()
        );
        assert_eq!(diagnostic.fieldworks_places, advice.fieldworks_places);
        let json = serde_json::to_value(&diagnostic).expect("host diagnostic serializes");
        assert_eq!(json["explanation"], advice.explanation);
        assert_eq!(json["guidance"], diagnostic.guidance.as_deref().unwrap());
    }
}

#[test]
fn every_code_serializes_to_its_stable_wire_string() {
    for (code, wire) in [
        (
            GrammarHealthCode::UndeclaredSegment,
            "hc-undeclared-segment",
        ),
        (
            GrammarHealthCode::DuplicateFeatureBundle,
            "hc-duplicate-feature-bundle",
        ),
        (
            GrammarHealthCode::StemWithoutCategory,
            "hc-stem-no-grammatical-category",
        ),
        (
            GrammarHealthCode::InflectionalAffixWithoutTemplateSlot,
            "hc-inflectional-affix-missing-template-slot",
        ),
    ] {
        assert_eq!(code.wire(), wire);
        assert_eq!(serde_json::to_string(&code).unwrap(), format!("{wire:?}"));
    }
}

#[test]
fn group_names_describe_their_codes() {
    assert_eq!(
        GrammarHealthCode::UndeclaredSegment.group_name(),
        "Missing segment definition"
    );
    assert_eq!(
        GrammarHealthCode::DuplicateFeatureBundle.group_name(),
        "Duplicate segment features"
    );
    assert_eq!(
        GrammarHealthCode::StemWithoutCategory.group_name(),
        "Stem has no category"
    );
    assert_eq!(
        GrammarHealthCode::InflectionalAffixWithoutTemplateSlot.group_name(),
        "Inflectional affix has no slot"
    );
}

#[test]
fn every_code_variant_occurs_once_in_all() {
    assert_eq!(GrammarHealthCode::ALL.len(), 19);
    for code in [
        GrammarHealthCode::UndeclaredSegment,
        GrammarHealthCode::DuplicateFeatureBundle,
        GrammarHealthCode::StemWithoutCategory,
        GrammarHealthCode::InflectionalAffixWithoutTemplateSlot,
        GrammarHealthCode::UnclassifiedAffix,
        GrammarHealthCode::PartialReasonUnspecified,
        GrammarHealthCode::ProvisionalPhonemeFeatures,
        GrammarHealthCode::StoredAnalysisNoLongerParses,
        GrammarHealthCode::StoredAnalysisIncomplete,
        GrammarHealthCode::StoredAnalysisBudgetReached,
        GrammarHealthCode::StoredAnalysisExtraReading,
        GrammarHealthCode::ShadowedAlternate,
        GrammarHealthCode::LooseDeletion,
        GrammarHealthCode::DeletionTailFilter,
        GrammarHealthCode::FstPatternRootShape,
        GrammarHealthCode::FstCircumfixNoRoute,
        GrammarHealthCode::FstReduplicationNoRoute,
        GrammarHealthCode::FstProcessNotEmittable,
        GrammarHealthCode::FstShapeNotInSurfaceTable,
    ] {
        assert_eq!(
            GrammarHealthCode::ALL
                .iter()
                .filter(|candidate| **candidate == code)
                .count(),
            1
        );
    }
}

#[test]
fn unknown_diagnostic_codes_must_be_valid_stable_identifiers_without_help() {
    let warning = pg_snapshot::Warning::new(
        ImportWarningCode::from_wire_or_unregistered("future.code"),
        "Producer detail.",
    )
    .with_subject(
        FwObjectRef::new(FwClass::Project)
            .name("Project settings")
            .project_settings(),
    );
    let report =
        GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(&warning)])
            .unwrap();
    for code in ["", "../x", "future code", "future/code"] {
        let mut value = serde_json::to_value(&report).unwrap();
        value["diagnostics"][0]["code"] = serde_json::json!(code);
        value["summary"][0]["code"] = serde_json::json!(code);
        assert!(
            GrammarHealthReport::from_json(&value.to_string()).is_err(),
            "{code:?}"
        );
    }
}

#[test]
fn unknown_code_advice_is_complete_or_absent_independently_of_the_local_catalog() {
    let warning = pg_snapshot::Warning::new(
        ImportWarningCode::from_wire_or_unregistered("future.code"),
        "Producer detail.",
    )
    .with_subject(
        FwObjectRef::new(FwClass::Project)
            .name("Project settings")
            .project_settings(),
    );
    let report =
        GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(&warning)])
            .unwrap();
    for field in [
        "explanation",
        "guidance",
        "help_path",
        "help_body",
        "fieldworks_places",
    ] {
        let mut value = serde_json::to_value(&report).unwrap();
        value["diagnostics"][0][field] = if field == "fieldworks_places" {
            serde_json::json!([{ "tool": "lexiconEdit", "field": "Allomorphs" }])
        } else {
            serde_json::json!(if field == "help_path" {
                "docs/diagnostics/future.code.md"
            } else {
                "Producer advice."
            })
        };
        assert!(
            GrammarHealthReport::from_json(&value.to_string()).is_err(),
            "{field}"
        );
    }
}
