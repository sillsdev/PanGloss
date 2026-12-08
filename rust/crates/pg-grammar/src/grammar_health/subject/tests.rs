use super::*;
use crate::grammar_health::check_grammar_health;
use crate::grammar_health::diagnostic::GrammarHealthDiagnostic;
use crate::grammar_health::link::*;
use crate::grammar_health::report::*;
use crate::grammar_health::subject::is_internal_subject_label;
use crate::grammar_health::subject_builders::lex_entry_subject;
use crate::grammar_health::subject_builders::morph_rule_subject;
use crate::grammar_health::test_support::undeclared_shape;
use crate::grammar_health::test_support::AFFIX_INSERT_SEGMENTS_XML;
use crate::grammar_health::test_support::CLEAN_LEXICON_XML;
use crate::grammar_health::test_support::COMPOUNDING_INSERT_SEGMENTS_XML;
use crate::grammar_health::test_support::DISTINCT_BUNDLES_XML;
use crate::grammar_health::test_support::FIELDWORKS_GUID_PARTIAL_XML;
use crate::grammar_health::test_support::PARTIAL_LEX_ENTRY_XML;
use crate::grammar_health::test_support::PARTIAL_MORPHEME_AND_EXISTING_PROBLEM_XML;
use crate::grammar_health::test_support::PARTIAL_TEMPLATE_RULE_XML;
use crate::grammar_health::test_support::TWO_SEGMENTS_SHARE_BUNDLE_XML;
use crate::grammar_health::test_support::ZERO_FEATURE_SYSTEM_XML;
use crate::grammar_health::test_support::{assert_no_blank_or_internal_subjects, grammar};
use crate::model::*;

#[test]
fn blank_named_import_subject_still_assembles_into_a_report() {
    let warning = pg_snapshot::Warning::new(
        pg_snapshot::ImportWarningCode::TemplateNoSlots,
        "Empty template.",
    )
    .with_subject(
        pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::MoInflAffixTemplate)
            .guid("12345678-1234-1234-1234-123456789abc")
            .name(" "),
    );
    let diagnostic = GrammarHealthDiagnostic::from_import_warning(&warning);
    assert_eq!(diagnostic.subjects[0].title, "Unnamed affix template");
    GrammarHealthReport::new(vec![diagnostic])
        .expect("a blank FieldWorks name must not refuse the report");
}

#[test]
fn internal_hash_identifiers_are_not_accepted_as_human_titles() {
    assert!(is_internal_subject_label("mrule#18"));
    assert!(is_internal_subject_label("lex_entry#4:entry"));
}

#[test]
fn authored_names_resembling_ids_are_accepted_as_titles() {
    for authored in [
        "rule1",
        "slot2",
        "entry3",
        "Rule #1",
        "table#2nd edition",
        "mrule#1a",
        "0a1b2c3d-0000-0000-0000-000000000000",
    ] {
        assert!(!is_internal_subject_label(authored), "{authored}");
    }
}

#[test]
fn every_existing_grammar_fixture_has_complete_human_diagnostics() {
    let mut compounding_grammar = grammar(COMPOUNDING_INSERT_SEGMENTS_XML);
    let MorphRuleDef::Compounding(def) = &mut compounding_grammar.mrules[0] else {
        panic!("expected a Compounding rule");
    };
    for action in &mut def.subrules[0].rhs {
        if let OutputAction::InsertSegments { shape, .. } = action {
            shape.shape = undeclared_shape();
        }
    }
    let compounding_diagnostics =
        check_grammar_health(&compounding_grammar, Some("FieldWorks Demo"))
            .expect("grammar-health checks");
    let compounding_subject = compounding_diagnostics
        .iter()
        .flat_map(|diagnostic| &diagnostic.subjects)
        .find(|subject| subject.kind == FwClass::MoCompoundRule)
        .expect("compounding diagnostic names its rule");
    // An HC-XML compound rule has a tool but no FieldWorks GUID.
    assert!(matches!(
        compounding_subject.fieldworks,
        FieldWorksLink::Unavailable {
            reason: FieldWorksUnavailableReason::GuidNotRecorded,
            ..
        }
    ));
    for xml in [
        TWO_SEGMENTS_SHARE_BUNDLE_XML,
        DISTINCT_BUNDLES_XML,
        ZERO_FEATURE_SYSTEM_XML,
        CLEAN_LEXICON_XML,
        AFFIX_INSERT_SEGMENTS_XML,
        COMPOUNDING_INSERT_SEGMENTS_XML,
        PARTIAL_LEX_ENTRY_XML,
        PARTIAL_TEMPLATE_RULE_XML,
        PARTIAL_MORPHEME_AND_EXISTING_PROBLEM_XML,
        FIELDWORKS_GUID_PARTIAL_XML,
    ] {
        let diagnostics = check_grammar_health(&grammar(xml), None).expect("grammar-health checks");
        assert_no_blank_or_internal_subjects(&diagnostics);
    }
}

#[test]
fn rule_subject_internal_id_is_the_canonical_model_id() {
    let g = grammar(AFFIX_INSERT_SEGMENTS_XML);
    let subject = morph_rule_subject(&g, None, MRuleId(0)).expect("rule subject");
    assert_eq!(
        subject.internal_id,
        Some(g.morph_rule_internal_id(MRuleId(0)).expect("model id"))
    );
    assert!(
        subject
            .internal_id
            .as_deref()
            .expect("compiled rule id")
            .starts_with("morph_rule#0"),
        "{}",
        subject.internal_id.as_deref().unwrap_or_default()
    );
    assert_eq!(
        subject.internal_id.as_deref().unwrap().matches('#').count(),
        1,
        "{}",
        subject.internal_id.as_deref().unwrap_or_default()
    );
}

#[test]
fn invalid_subject_references_return_named_errors_instead_of_panicking() {
    let mut lexical = grammar(FIELDWORKS_GUID_PARTIAL_XML);
    lexical.entries[0].morpheme = crate::model::MorphemeId(u32::MAX);
    let error = lex_entry_subject(&lexical, None, LexEntryId(0))
        .expect_err("invalid lexical subject reference must fail");
    assert!(
        error.to_string().contains("morpheme id 4294967295"),
        "{error}"
    );

    let mut rule = grammar(AFFIX_INSERT_SEGMENTS_XML);
    let MorphRuleDef::AffixProcess(def) = &mut rule.mrules[0] else {
        panic!("fixture must contain an affix-process rule");
    };
    def.morpheme = crate::model::MorphemeId(u32::MAX);
    let error = morph_rule_subject(&rule, None, MRuleId(0))
        .expect_err("invalid morphological subject reference must fail");
    assert!(
        error.to_string().contains("morpheme id 4294967295"),
        "{error}"
    );
}
