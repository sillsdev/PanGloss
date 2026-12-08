//! Helpers shared by the grammar-health tests.

use super::code::GrammarHealthCode;
use super::diagnostic::GrammarHealthDiagnostic;
use super::report::GrammarHealthReport;
use crate::grammar_health::subject::is_internal_subject_label;
use crate::model::{Grammar, MorphRuleDef, OutputAction};
use pg_shape::{Shape, ShapeBuilder};

pub(crate) fn grammar(xml: &str) -> Grammar {
    crate::load(xml).unwrap_or_else(|e| panic!("fixture grammar failed to load: {e}"))
}

pub(crate) fn codes(diagnostics: &[GrammarHealthDiagnostic]) -> Vec<GrammarHealthCode> {
    diagnostics.iter().map(|f| f.code.clone()).collect()
}

pub(crate) fn assert_no_blank_or_internal_subjects(report: &GrammarHealthReport) {
    let diagnostics = report.diagnostics();
    for diagnostic in diagnostics {
        assert!(!diagnostic.message.trim().is_empty());
        assert!(!diagnostic.code.wire().is_empty());
        for subject in &diagnostic.subjects {
            assert!(
                !crate::grammar_health::import_catalog::fieldworks_subject_kind_label(subject.kind)
                    .is_empty()
            );
            assert!(!subject.title.trim().is_empty());
            assert!(!subject.render_location(false).trim().is_empty());
            assert!(!is_internal_subject_label(&subject.title));
        }
        let json = serde_json::to_value(diagnostic).expect("diagnostic serializes");
        assert!(json["level"]
            .as_str()
            .is_some_and(|value| !value.is_empty()));
        assert_eq!(json["group_name"], diagnostic.code.group_name());
        assert!(json["description"]
            .as_str()
            .is_some_and(|value| !value.is_empty()));
        let subjects = json["subjects"]
            .as_array()
            .expect("subjects serialize as an array");
        assert!(!subjects.is_empty());
        for subject in subjects {
            assert!(subject["kind"]
                .as_str()
                .is_some_and(|value| !value.is_empty()));
            assert!(subject["title"]
                .as_str()
                .is_some_and(|value| !value.trim().is_empty()));
        }
    }
}

pub(crate) const PARTIAL_LEX_ENTRY_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>PartialLexEntry</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table1">
  <Name>table1</Name>
  <SegmentDefinitions>
    <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions>
</CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
<Strata>
  <Stratum characterDefinitionTable="table1">
    <Name>Surface</Name>
    <LexicalEntries>
      <LexicalEntry id="entry1" partial="true">
        <Allomorphs><Allomorph id="a1"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs>
      </LexicalEntry>
    </LexicalEntries>
  </Stratum>
</Strata>
  </Language>
</HermitCrabInput>
"#;

pub(crate) const PARTIAL_TEMPLATE_RULE_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>PartialTemplateRule</Name>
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
  <Stratum characterDefinitionTable="table1">
    <Name>Surface</Name>
    <MorphologicalRuleDefinitions>
      <MorphologicalRule id="mr1" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV" partial="true">
        <Name>subject</Name>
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
    <AffixTemplates>
      <AffixTemplate>
        <Name>verb1</Name>
        <Slot morphologicalRules="mr1"><Name>Sl1</Name></Slot>
      </AffixTemplate>
      <AffixTemplate>
        <Name>verb2</Name>
        <Slot morphologicalRules="mr1"><Name>Sl2</Name></Slot>
      </AffixTemplate>
    </AffixTemplates>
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

pub(crate) const PARTIAL_MORPHEME_AND_EXISTING_PROBLEM_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>PartialAndDuplicate</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem>
  <SymbolicFeature id="feat_voc"><Name>voc</Name>
    <Symbols><Symbol id="sym_p">+</Symbol><Symbol id="sym_m">-</Symbol></Symbols>
  </SymbolicFeature>
</PhonologicalFeatureSystem>
<CharacterDefinitionTable id="table1">
  <Name>table1</Name>
  <SegmentDefinitions>
    <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations>
      <FeatureValue feature="feat_voc" symbolValues="sym_p" />
    </SegmentDefinition>
    <SegmentDefinition id="char_b"><Representations><Representation>b</Representation></Representations>
      <FeatureValue feature="feat_voc" symbolValues="sym_p" />
    </SegmentDefinition>
  </SegmentDefinitions>
</CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
<Strata>
  <Stratum characterDefinitionTable="table1">
    <Name>Surface</Name>
    <LexicalEntries>
      <LexicalEntry id="entry1" partial="true">
        <Allomorphs><Allomorph id="a1"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs>
      </LexicalEntry>
    </LexicalEntries>
  </Stratum>
</Strata>
  </Language>
</HermitCrabInput>
"#;

pub(crate) const FIELDWORKS_GUID_PARTIAL_XML: &str = r#"<HermitCrabInput><Language>
<Name>FieldWorks Demo</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table1"><Name>Orthography</Name>
<SegmentDefinitions><SegmentDefinition id="segA"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions>
</CharacterDefinitionTable>
<Strata><Stratum characterDefinitionTable="table1"><Name>main</Name><LexicalEntries>
<LexicalEntry id="f4e4b416-5a15-41e3-9039-c3cca7093153" partial="true">
<MorphemeId>walk</MorphemeId><Gloss>walk</Gloss>
<Allomorphs><Allomorph id="allo1"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs>
</LexicalEntry>
</LexicalEntries></Stratum></Strata>
</Language></HermitCrabInput>"#;

pub(crate) const TWO_SEGMENTS_SHARE_BUNDLE_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>DuplicateBundle</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem>
  <SymbolicFeature id="feat_voc"><Name>voc</Name>
    <Symbols><Symbol id="sym_p">+</Symbol><Symbol id="sym_m">-</Symbol></Symbols>
  </SymbolicFeature>
</PhonologicalFeatureSystem>
<CharacterDefinitionTable id="table1">
  <Name>table1</Name>
  <SegmentDefinitions>
    <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations>
      <FeatureValue feature="feat_voc" symbolValues="sym_p" />
    </SegmentDefinition>
    <SegmentDefinition id="char_b"><Representations><Representation>b</Representation></Representations>
      <FeatureValue feature="feat_voc" symbolValues="sym_p" />
    </SegmentDefinition>
  </SegmentDefinitions>
</CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
  </Language>
</HermitCrabInput>
"#;

pub(crate) const DISTINCT_BUNDLES_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>DistinctBundles</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem>
  <SymbolicFeature id="feat_voc"><Name>voc</Name>
    <Symbols><Symbol id="sym_p">+</Symbol><Symbol id="sym_m">-</Symbol></Symbols>
  </SymbolicFeature>
</PhonologicalFeatureSystem>
<CharacterDefinitionTable id="table1">
  <Name>table1</Name>
  <SegmentDefinitions>
    <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations>
      <FeatureValue feature="feat_voc" symbolValues="sym_p" />
    </SegmentDefinition>
    <SegmentDefinition id="char_b"><Representations><Representation>b</Representation></Representations>
      <FeatureValue feature="feat_voc" symbolValues="sym_m" />
    </SegmentDefinition>
  </SegmentDefinitions>
</CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
  </Language>
</HermitCrabInput>
"#;

pub(crate) const ZERO_FEATURE_SYSTEM_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>ZeroFeatureSystem</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table1">
  <Name>table1</Name>
  <SegmentDefinitions>
    <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="char_b"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="char_c"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions>
</CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
  </Language>
</HermitCrabInput>
"#;

pub(crate) const CLEAN_LEXICON_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>CleanLexicon</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table1">
  <Name>table1</Name>
  <SegmentDefinitions>
    <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="char_b"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions>
</CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
<Strata>
  <Stratum characterDefinitionTable="table1">
    <Name>Surface</Name>
    <LexicalEntries>
      <LexicalEntry id="e1" partOfSpeech="posV">
        <Allomorphs><Allomorph id="a1"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs>
      </LexicalEntry>
    </LexicalEntries>
  </Stratum>
</Strata>
  </Language>
</HermitCrabInput>
"#;

pub(crate) const AFFIX_INSERT_SEGMENTS_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>AffixInsertSegments</Name>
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
      <MorphologicalRule id="mr1" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
        <Name>plural</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="sub1">
            <MorphologicalInput>
              <PhoneticSequence id="stem">
                <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence>
              </PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput>
              <CopyFromInput index="stem" />
              <InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments>
            </MorphologicalOutput>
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

pub(crate) const COMPOUNDING_INSERT_SEGMENTS_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
<Name>CompoundingInsertSegments</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table1">
  <Name>table1</Name>
  <SegmentDefinitions>
    <SegmentDefinition id="char_a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions>
  <BoundaryDefinitions>
    <BoundaryDefinition id="char_bnd"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
  </BoundaryDefinitions>
</CharacterDefinitionTable>
<NaturalClasses>
  <SegmentNaturalClass id="ncAll"><Name>All</Name><Segment segment="char_a" /></SegmentNaturalClass>
</NaturalClasses>
<Strata>
  <Stratum characterDefinitionTable="table1" morphologicalRules="mrC">
    <Name>Surface</Name>
    <MorphologicalRuleDefinitions>
      <CompoundingRule id="mrC">
        <Name>compound1</Name>
        <CompoundingSubrules><CompoundingSubrule>
          <HeadMorphologicalInput><PhoneticSequence id="head"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
          <NonHeadMorphologicalInput><PhoneticSequence id="nonHead"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="head" /><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><CopyFromInput index="nonHead" /></MorphologicalOutput>
        </CompoundingSubrule></CompoundingSubrules>
      </CompoundingRule>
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

pub(crate) fn undeclared_shape() -> Shape {
    let mut b = ShapeBuilder::new();
    b.push_segment(9_999);
    b.finish()
}

pub(crate) fn insert_segments_shape_mut(g: &mut Grammar) -> &mut Shape {
    let MorphRuleDef::AffixProcess(def) = &mut g.mrules[0] else {
        panic!("expected an AffixProcess rule");
    };
    for action in &mut def.allomorphs[0].rhs {
        if let OutputAction::InsertSegments { shape, .. } = action {
            return &mut shape.shape;
        }
    }
    panic!("expected an InsertSegments action");
}
