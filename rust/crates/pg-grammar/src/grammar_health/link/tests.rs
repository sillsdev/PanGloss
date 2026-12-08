use super::*;
use crate::chardef::CharDefId;
use crate::chardef::CharDefKind;
use crate::chardef::CharDefTable;
use crate::grammar_health::check_grammar_health;
use crate::grammar_health::diagnostic::GrammarHealthDiagnostic;
use crate::grammar_health::report::*;
use crate::grammar_health::test_support::grammar;
use crate::grammar_health::test_support::insert_segments_shape_mut;
use crate::grammar_health::test_support::undeclared_shape;
use crate::grammar_health::test_support::AFFIX_INSERT_SEGMENTS_XML;
use crate::grammar_health::test_support::COMPOUNDING_INSERT_SEGMENTS_XML;
use crate::grammar_health::test_support::FIELDWORKS_GUID_PARTIAL_XML;
use crate::grammar_health::test_support::TWO_SEGMENTS_SHARE_BUNDLE_XML;
use crate::grammar_health_presentation::fieldworks_identity;
use crate::grammar_health_presentation::fieldworks_link_from_identity;
use crate::grammar_health_presentation::FieldWorksSource;
use crate::model::*;
use pg_snapshot::*;

#[test]
fn report_trims_fieldworks_project_name_when_attaching_project() {
    let report = GrammarHealthReport::new(Vec::new())
        .expect("empty report is valid")
        .with_fieldworks_project(FieldWorksProject {
            name: Some("  Chosen Project  ".to_string()),
            source: Some(FieldWorksProjectSource::Argument),
        });
    let value = serde_json::to_value(report).expect("report serializes");

    assert_eq!(value["fieldworks_project"]["name"], "Chosen Project");
    assert_eq!(value["fieldworks_project"]["source"], "argument");
}

#[test]
fn open_target_survives_project_attachment_and_json() {
    let set = "11111111-1111-1111-1111-111111111111";
    let warning = pg_snapshot::Warning::new(
        pg_snapshot::ImportWarningCode::BoundaryNoRepresentation,
        "Boundary marker has no representation.",
    )
    .with_subject(
        pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::PhBdryMarker)
            .guid("44444444-4444-4444-4444-444444444444")
            .name("+")
            .opens_in("phonemeEdit", set),
    );
    let report =
        GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(&warning)])
            .expect("report is valid")
            .with_fieldworks_project(FieldWorksProject {
                name: Some("Demo".to_string()),
                source: Some(FieldWorksProjectSource::Argument),
            });
    let round_tripped =
        GrammarHealthReport::from_json(&report.to_json().expect("report serializes"))
            .expect("report decodes");

    for report in [&report, &round_tripped] {
        let subject = &report.diagnostics()[0].subjects[0];
        assert_eq!(
            subject.guid.as_deref(),
            Some("44444444-4444-4444-4444-444444444444")
        );
        match &subject.fieldworks {
            FieldWorksLink::Available { tool, guid, .. } => {
                assert_eq!((tool.as_str(), guid.as_str()), ("phonemeEdit", set));
            }
            other => panic!("boundary marker must open its phoneme set: {other:?}"),
        }
    }
}

#[test]
fn fieldworks_navigation_has_exact_supported_and_unavailable_states() {
    // Proof citations: FieldWorks/Src/xWorks/FwLinkArgs.cs; RecordClerk.cs:1036, 998-1016; RecordList.cs:3435.
    let mut lexical_grammar = grammar(FIELDWORKS_GUID_PARTIAL_XML);
    lexical_grammar.entries[0].source_guid =
        Some("f4e4b416-5a15-41e3-9039-c3cca7093153".to_string());
    let lexical =
        check_grammar_health(&lexical_grammar, Some("Demo")).expect("lexical fixture checks");
    let lexical = &lexical[0].subjects[0].fieldworks;
    assert!(matches!(
        lexical,
        FieldWorksLink::Available { guid, tool, url }
            if guid == "f4e4b416-5a15-41e3-9039-c3cca7093153"
                && tool == "lexiconEdit"
                && url == "silfw://localhost/link?database%3DDemo%26tool%3DlexiconEdit%26guid%3Df4e4b416-5a15-41e3-9039-c3cca7093153%26tag%3D"
    ));

    let mut affix = grammar(AFFIX_INSERT_SEGMENTS_XML);
    *insert_segments_shape_mut(&mut affix) = undeclared_shape();
    let MorphRuleDef::AffixProcess(def) = &affix.mrules[0] else {
        panic!("affix fixture checks");
    };
    affix.morphemes[def.morpheme.0 as usize].source_msa_guid =
        Some("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_string());
    affix.morphemes[def.morpheme.0 as usize].source_msa_class = Some(FwClass::MoInflAffMsa);
    let affix = check_grammar_health(&affix, Some("Demo")).expect("affix fixture checks");
    let affix = affix[0]
        .subjects
        .iter()
        .find(|subject| subject.kind == FwClass::MoInflAffMsa)
        .expect("affix subject")
        .fieldworks
        .clone();
    assert!(matches!(
        affix,
        FieldWorksLink::Available { guid, tool, url }
            if guid == "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
                && tool == "lexiconEdit"
                && url.contains("tool%3DlexiconEdit")
    ));

    let mut infl_type = grammar(AFFIX_INSERT_SEGMENTS_XML);
    *insert_segments_shape_mut(&mut infl_type) = undeclared_shape();
    let MorphRuleDef::AffixProcess(def) = &infl_type.mrules[0] else {
        panic!("infl-type fixture checks");
    };
    let info = &mut infl_type.morphemes[def.morpheme.0 as usize];
    info.source_msa_guid = None;
    info.source_msa_class = None;
    info.source_infl_type_guid = Some("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".to_string());
    let infl_type =
        check_grammar_health(&infl_type, Some("Demo")).expect("infl-type fixture checks");
    let infl_type = infl_type[0]
        .subjects
        .iter()
        .find(|subject| subject.kind == FwClass::LexEntryInflType)
        .expect("infl-type subject")
        .fieldworks
        .clone();
    assert!(matches!(
        infl_type,
        FieldWorksLink::Available { guid, tool, .. }
            if guid == "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb" && tool == "variantEntryTypeEdit"
    ));

    let mut compound = grammar(COMPOUNDING_INSERT_SEGMENTS_XML);
    let MorphRuleDef::Compounding(def) = &mut compound.mrules[0] else {
        panic!("fixture must contain a compounding rule");
    };
    for action in &mut def.subrules[0].rhs {
        if let OutputAction::InsertSegments { shape, .. } = action {
            shape.shape = undeclared_shape();
        }
    }
    let compound = check_grammar_health(&compound, Some("Demo")).expect("compound fixture checks");
    let compound = compound[0]
        .subjects
        .iter()
        .find(|subject| subject.kind == FwClass::MoCompoundRule)
        .expect("compound subject")
        .fieldworks
        .clone();
    assert!(matches!(
        compound,
        FieldWorksLink::Unavailable {
            reason: FieldWorksUnavailableReason::GuidNotRecorded,
            ..
        }
    ));

    let duplicate = check_grammar_health(&grammar(TWO_SEGMENTS_SHARE_BUNDLE_XML), Some("Demo"))
        .expect("table fixture checks");
    for (kind, reason) in [
        (
            FwClass::PhPhonemeSet,
            FieldWorksUnavailableReason::GuidNotRecorded,
        ),
        (
            FwClass::PhPhoneme,
            FieldWorksUnavailableReason::GuidNotRecorded,
        ),
    ] {
        let link = duplicate[0]
            .subjects
            .iter()
            .find(|subject| subject.kind == kind)
            .expect("character-definition subject")
            .fieldworks
            .clone();
        assert!(matches!(
            link,
            FieldWorksLink::Unavailable {
                reason: actual_reason,
                ..
            } if actual_reason == reason
        ));
    }
}

#[test]
fn fieldworks_link_resolution_checks_kind_before_guid() {
    let unsupported = fieldworks_link_from_identity(FwClass::Project, None, Some("Demo"));
    assert!(matches!(
        unsupported,
        FieldWorksLink::Unavailable {
            reason: FieldWorksUnavailableReason::UnsupportedKind,
            guid: None,
        }
    ));

    let phoneme = fieldworks_link_from_identity(
        FwClass::PhPhoneme,
        Some("12345678-1234-1234-1234-123456789abc"),
        Some("Demo"),
    );
    assert!(matches!(
        phoneme,
        FieldWorksLink::Available { tool, .. } if tool == "phonemeEdit"
    ));

    let invalid = fieldworks_link_from_identity(FwClass::PhPhoneme, Some("not-a-guid"), None);
    assert!(matches!(
        invalid,
        FieldWorksLink::Unavailable {
            reason: FieldWorksUnavailableReason::InvalidGuid,
            guid: Some(guid),
        } if guid == "not-a-guid"
    ));
}

#[test]
fn phoneme_link_uses_verified_phoneme_edit_tool() {
    assert!(matches!(
        fieldworks_link_from_identity(
            FwClass::PhPhoneme,
            Some("12345678-1234-1234-1234-123456789abc"),
            Some("Demo"),
        ),
        FieldWorksLink::Available { tool, .. } if tool == "phonemeEdit"
    ));
}

#[test]
fn phoneme_source_identity_keeps_imported_guid_for_navigation() {
    let guid = "12345678-1234-1234-1234-123456789abc";
    let mut g = grammar(TWO_SEGMENTS_SHARE_BUNDLE_XML);
    g.char_tables[0] = CharDefTable::from_raw(
        "table1".to_string(),
        Some("Phonemes".to_string()),
        vec![crate::chardef::RawCharDef {
            xml_id: "phoneme-a".to_string(),
            source_guid: Some(guid.to_string()),
            kind: CharDefKind::Segment,
            representations: vec!["a".to_string()],
            feature_values: vec![],
        }],
        &g.phon_features,
    )
    .expect("synthetic phoneme table");

    let source = fieldworks_identity(&g, &FieldWorksSource::CharDef(TableId(0), CharDefId(0)));
    assert_eq!(source.class, FwClass::PhPhoneme);
    assert_eq!(source.guid.as_deref(), Some(guid));
    assert!(matches!(
        fieldworks_link_from_identity(source.class, source.guid.as_deref(), Some("Demo")),
        FieldWorksLink::Available { tool, .. } if tool == "phonemeEdit"
    ));
}

#[test]
fn authored_xml_guid_shape_does_not_create_a_fieldworks_link() {
    let report = check_grammar_health(&grammar(FIELDWORKS_GUID_PARTIAL_XML), Some("Demo"))
        .expect("grammar-health checks");
    assert!(matches!(
        &report.diagnostics()[0].subjects[0].fieldworks,
        FieldWorksLink::Unavailable {
            reason: FieldWorksUnavailableReason::GuidNotRecorded,
            ..
        }
    ));
}

#[test]
fn unresolved_subject_never_becomes_a_live_link_when_project_is_supplied() {
    let guid = "00000000-0000-0000-0000-000000000042";
    let warning = Warning::new(
        ImportWarningCode::SnapshotDanglingReference,
        "Missing environment.",
    )
    .with_subject(
        FwObjectRef::new(FwClass::PhEnvironment)
            .guid(guid)
            .unresolved_reference(),
    );
    let report =
        GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(&warning)])
            .unwrap()
            .with_fieldworks_project(FieldWorksProject {
                name: Some("Demo".to_string()),
                source: Some(FieldWorksProjectSource::Argument),
            });
    assert!(matches!(
        report[0].subjects[0].fieldworks,
        FieldWorksLink::Unavailable {
            reason: FieldWorksUnavailableReason::UnresolvedReference,
            ..
        }
    ));
    assert_eq!(
        GrammarHealthReport::from_json(&report.to_json().unwrap()).unwrap(),
        report
    );
}

#[test]
fn report_normalizes_manually_supplied_navigation() {
    let mut diagnostic = GrammarHealthDiagnostic::from_import_warning(
        &Warning::new(
            ImportWarningCode::PhonemeNoRepresentation,
            "Missing spelling.",
        )
        .with_subject(FwObjectRef::new(FwClass::PhPhoneme).name("a")),
    );
    diagnostic.subjects[0].fieldworks = FieldWorksLink::Available {
        guid: "invalid-navigation-guid".to_string(),
        tool: String::new(),
        url: String::new(),
    };
    let report = GrammarHealthReport::new(vec![diagnostic]).unwrap();
    assert!(matches!(
        report[0].subjects[0].fieldworks,
        FieldWorksLink::Unavailable { .. }
    ));
    assert_eq!(
        GrammarHealthReport::from_json(&report.to_json().unwrap()).unwrap(),
        report
    );
}

#[test]
fn raw_owner_classes_use_verified_fieldworks_destinations() {
    for (class, tool) in [("PartOfSpeech", "posEdit"), ("LexEntryRef", "lexiconEdit")] {
        let warning = Warning::new(
            ImportWarningCode::SnapshotDanglingReference,
            "Missing reference.",
        )
        .with_subject(
            FwObjectRef::new(FwClass::Unknown)
                .source_class(class)
                .guid("12345678-1234-1234-1234-123456789abc")
                .name("Named owner"),
        );
        let report =
            GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(&warning)])
                .unwrap()
                .with_fieldworks_project(FieldWorksProject {
                    name: Some("Demo".to_string()),
                    source: Some(FieldWorksProjectSource::Argument),
                });
        assert!(
            matches!(&report[0].subjects[0].fieldworks, FieldWorksLink::Available { tool: actual, .. } if actual == tool)
        );
        assert_eq!(
            GrammarHealthReport::from_json(&report.to_json().unwrap()).unwrap(),
            report
        );
    }
}
