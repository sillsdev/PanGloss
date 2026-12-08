use super::*;
use crate::grammar_health::check_grammar_health;
use crate::grammar_health::code::diagnostic_advice;
use crate::grammar_health::code::GrammarHealthCode;
use crate::grammar_health::diagnostic::GrammarHealthDiagnostic;
use crate::grammar_health::link::*;
use crate::grammar_health::subject::GrammarHealthSubject;
use crate::grammar_health::test_support::FIELDWORKS_GUID_PARTIAL_XML;
use crate::grammar_health::test_support::PARTIAL_LEX_ENTRY_XML;
use crate::grammar_health::test_support::PARTIAL_MORPHEME_AND_EXISTING_PROBLEM_XML;
use crate::grammar_health::test_support::PARTIAL_TEMPLATE_RULE_XML;
use crate::grammar_health::test_support::{codes, grammar};
use crate::grammar_health_presentation::fieldworks_identity;
use crate::grammar_health_presentation::FieldWorksSource;
use crate::model::*;
use pg_snapshot::*;

#[test]
fn affix_without_slot_explains_partial_behavior_and_carries_help() {
    let diagnostic = GrammarHealthDiagnostic::checked(
        GrammarHealthCode::InflectionalAffixWithoutTemplateSlot,
        "No template slot.".to_string(),
        vec![GrammarHealthSubject::from_source(
            FwObjectRef::new(FwClass::MoInflAffMsa).name("Affix"),
        )],
    );
    let value = serde_json::to_value(diagnostic).unwrap();
    assert!(value["explanation"]
        .as_str()
        .is_some_and(|text| text.contains("partial")));
    assert!(value["help_body"]
        .as_str()
        .is_some_and(|text| text.contains("Affix Templates")));
    assert!(!value["explanation"]
        .as_str()
        .unwrap()
        .contains("never adds"));
}

#[test]
fn partial_lexical_entry_reports_actionable_error() {
    let g = grammar(PARTIAL_LEX_ENTRY_XML);
    let diagnostics = check_grammar_health(&g, None).expect("grammar-health checks");
    assert_eq!(diagnostics.len(), 1);
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code.wire(), "hc-stem-no-grammatical-category");
    assert_eq!(diagnostic.level, DiagnosticLevel::Error);
    assert!(diagnostic.message.contains("'a'"));
    assert!(diagnostic.message.contains("no grammatical category"));
    let guidance = diagnostic.guidance.as_deref().expect("FieldWorks guidance");
    assert!(guidance.contains("Lexicon > Lexicon Edit"));
    assert!(guidance.contains("Category"));
    assert!(matches!(
        &diagnostic.subjects[..],
        [GrammarHealthSubject { kind: FwClass::LexEntry, title, .. }] if title == "a"
    ));
}

#[test]
fn partial_ordinary_rule_reports_rule() {
    // Distinct from the template-only fixture below: this one lists `mr1` in the stratum's own `morphologicalRules`, exercising the ordinary-rule path.
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>PartialOrdinaryRule</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table1">
  <Name>table1</Name>
  <SegmentDefinitions>
    <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions>
</CharacterDefinitionTable>
<NaturalClasses>
  <SegmentNaturalClass id="ncAll"><Name>All</Name><Segment segment="char_a" /></SegmentNaturalClass>
</NaturalClasses>
<Strata>
  <Stratum characterDefinitionTable="table1" morphologicalRules="mr1">
    <Name>Surface</Name>
    <MorphologicalRuleDefinitions>
      <MorphologicalRule id="mr1" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV" partial="true">
        <Name>plural</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="sub1">
            <MorphologicalInput>
              <PhoneticSequence id="stem">
                <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence>
              </PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="stem" /></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
      </MorphologicalRule>
    </MorphologicalRuleDefinitions>
    <LexicalEntries>
      <LexicalEntry id="e1" partOfSpeech="posV">
        <Allomorphs><Allomorph id="a1"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs>
      </LexicalEntry>
    </LexicalEntries>
  </Stratum>
</Strata>
  </Language>
</HermitCrabInput>
"#;
    let g = grammar(XML);
    let diagnostics = check_grammar_health(&g, None).expect("grammar-health checks");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(
        diagnostics[0].code,
        GrammarHealthCode::PartialReasonUnspecified
    );
    assert!(diagnostics[0].message.contains("plural"));
    assert!(matches!(
        &diagnostics[0].subjects[..],
        [GrammarHealthSubject { kind: FwClass::MoInflAffMsa, title, .. }] if title == "plural"
    ));
}

#[test]
fn partial_template_rule_referenced_twice_reports_once() {
    let g = grammar(PARTIAL_TEMPLATE_RULE_XML);
    let diagnostics = check_grammar_health(&g, None).expect("grammar-health checks");
    assert_eq!(
        diagnostics.len(),
        1,
        "referenced by two slots, reported once"
    );
    assert_eq!(diagnostics[0].code.wire(), "hc-partial-reason-unspecified");
    assert_eq!(
        diagnostics[0].message,
        "Affix 'subject' is marked partial in the grammar file; the reason is not recorded."
    );
    assert_eq!(
        diagnostics[0].guidance.as_deref(),
        Some(diagnostic_advice(&diagnostics[0].code).unwrap().guidance)
    );
}

#[test]
fn partial_morpheme_and_existing_problem_reports_both() {
    let g = grammar(PARTIAL_MORPHEME_AND_EXISTING_PROBLEM_XML);
    let mut found = codes(&check_grammar_health(&g, None).expect("grammar-health checks"));
    found.sort_by_key(|c| c.wire().to_string());
    let mut expected = vec![
        GrammarHealthCode::DuplicateFeatureBundle,
        GrammarHealthCode::StemWithoutCategory,
    ];
    expected.sort_by_key(|c| c.wire().to_string());
    assert_eq!(found, expected);
}

#[test]
fn fieldworks_guid_partial_entry_uses_its_readable_name() {
    let mut g = grammar(FIELDWORKS_GUID_PARTIAL_XML);
    g.entries[0].source_guid = Some("f4e4b416-5a15-41e3-9039-c3cca7093153".to_string());
    let diagnostics =
        check_grammar_health(&g, Some("FieldWorks Demo")).expect("grammar-health checks");
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].message.contains("'a' (walk)"));
    assert!(diagnostics[0].message.contains("no grammatical category"));
    let guidance = diagnostics[0]
        .guidance
        .as_deref()
        .expect("FieldWorks guidance");
    assert!(guidance.contains("Lexicon > Lexicon Edit"));
    assert!(guidance.contains("Category"));
    assert!(matches!(
        &diagnostics[0].subjects[..],
        [GrammarHealthSubject {
            kind: FwClass::LexEntry,
            title,
            subtitle: Some(subtitle),
            fieldworks: FieldWorksLink::Available { guid, tool, .. },
            ..
        }] if title == "a" && subtitle == "walk"
            && guid == "f4e4b416-5a15-41e3-9039-c3cca7093153"
            && tool == "lexiconEdit"
    ));
    assert!(!diagnostics[0]
        .message
        .contains("f4e4b416-5a15-41e3-9039-c3cca7093153"));
}

#[test]
fn partial_warning_subjects_match_canonical_facts_in_both_directions() {
    for xml in [
        PARTIAL_MORPHEME_AND_EXISTING_PROBLEM_XML,
        PARTIAL_TEMPLATE_RULE_XML,
    ] {
        assert_partial_subjects_match_facts(&grammar(xml));
    }
}

fn assert_partial_subjects_match_facts(g: &Grammar) {
    let facts = g.partial_morpheme_facts().expect("valid partial facts");
    assert!(
        facts.has_partials(),
        "fixture must declare a partial morpheme"
    );
    let diagnostics = check_grammar_health(g, None).expect("grammar-health checks");
    let mut warning_subjects = diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(
                &diagnostic.code,
                GrammarHealthCode::StemWithoutCategory
                    | GrammarHealthCode::InflectionalAffixWithoutTemplateSlot
                    | GrammarHealthCode::PartialReasonUnspecified
            )
        })
        .flat_map(|diagnostic| diagnostic.subjects.iter())
        .map(|subject| {
            (
                subject.kind,
                subject.title.clone(),
                subject.internal_id.clone().unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    let mut fact_subjects = facts
        .identities()
        .map(|identity| match identity {
            PartialMorphemeIdentity::LexicalEntry { id, .. } => (
                fieldworks_identity(g, &FieldWorksSource::LexEntry(*id)).class,
                g.lex_entry_display_parts(*id).expect("entry title").0,
                g.lex_entry_internal_id(*id).expect("entry identity"),
            ),
            PartialMorphemeIdentity::MorphologicalRule { id, .. } => (
                fieldworks_identity(g, &FieldWorksSource::MorphRule(*id)).class,
                g.morph_rule_display_parts(*id).expect("rule title").0,
                g.morph_rule_internal_id(*id).expect("rule identity"),
            ),
        })
        .collect::<Vec<_>>();
    let sort_subjects = |subjects: &mut Vec<(FwClass, String, String)>| {
        subjects.sort_by(|left, right| {
            left.1
                .cmp(&right.1)
                .then_with(|| left.2.cmp(&right.2))
                .then_with(|| {
                    crate::grammar_health::import_catalog::fieldworks_subject_kind_label(left.0)
                        .cmp(
                            crate::grammar_health::import_catalog::fieldworks_subject_kind_label(
                                right.0,
                            ),
                        )
                })
        });
    };
    sort_subjects(&mut warning_subjects);
    sort_subjects(&mut fact_subjects);
    assert_eq!(warning_subjects, fact_subjects);
    for (_, _, internal_id) in &warning_subjects {
        assert_eq!(internal_id.matches('#').count(), 1, "{internal_id}");
    }
}

#[test]
fn partial_fact_failure_is_propagated_instead_of_admitted() {
    let mut g = grammar(PARTIAL_TEMPLATE_RULE_XML);
    let MorphRuleDef::AffixProcess(def) = &mut g.mrules[0] else {
        panic!("fixture must contain an affix-process rule");
    };
    def.morpheme = crate::model::MorphemeId(u32::MAX);
    let error = check_grammar_health(&g, None).expect_err("invalid partial facts must fail");
    assert!(error.to_string().contains("unknown morpheme"), "{error}");
}
