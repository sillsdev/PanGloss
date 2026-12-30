//! Synthetic fixture tests for `ParseOptions::refuse_listed_stem_guesses`.

use std::sync::Arc;

use pg_grammar::load;
use pg_grammar_model::model::StratumId;
use pg_parse::{GuessRefusalReason, Morpher, ParseOptions};

const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>RefuseListedStemGuessesFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
    </PartsOfSpeech>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprBack"><Name>back</Name></MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cTUpper"><Representations><Representation>T</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cEAcute"><Representations><Representation>é</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cApos"><Representations><Representation>'</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
      <SegmentNaturalClass id="ncStem">
        <Name>Stem</Name>
        <Segment segment="cTUpper" />
        <Segment segment="cT" />
        <Segment segment="cA" />
        <Segment segment="cE" />
        <Segment segment="cEAcute" />
        <Segment segment="cL" />
        <Segment segment="cU" />
        <Segment segment="cP" />
        <Segment segment="cM" />
        <Segment segment="cO" />
        <Segment segment="cI" />
        <Segment segment="cN" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRules="mrOn mrIn">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrOn" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>on_suffix</Name>
            <MorphemeId>ON</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subOn">
                <MorphologicalInput>
                  <PhoneticSequence id="stem">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="stem" />
                  <InsertSegments><PhoneticShape>+'on</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrIn" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>in_suffix</Name>
            <MorphemeId>IN</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subIn">
                <MorphologicalInput excludedMPRFeatures="mprBack">
                  <PhoneticSequence id="stem">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="stem" />
                  <InsertSegments><PhoneticShape>+'in</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="ePattern" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aPattern"><PhoneticShape>[Stem]*</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>pattern</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eTalu" partOfSpeech="posN" ruleFeatures="mprBack">
            <Allomorphs><Allomorph id="aTalu"><PhoneticShape>talu</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TALU</MorphemeId>
            <Gloss>listed</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eTelu" partOfSpeech="posN" ruleFeatures="mprBack">
            <Allomorphs><Allomorph id="aTelu"><PhoneticShape>télu</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TELU</MorphemeId>
            <Gloss>listed_accent</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

fn morpher() -> Morpher {
    let g = Arc::new(load(XML).expect("load fixture grammar"));
    Morpher::new(g, usize::MAX)
}

#[test]
fn off_by_default_guesses_wrong_form_of_listed_stem_and_unlisted_stem() {
    let m = morpher();
    let opts = ParseOptions::default().with_guess_root(true);
    assert!(!opts.refuse_listed_stem_guesses);

    let wrong = m.parse_word_opts("talu'in", &opts);
    assert!(wrong.guessed, "analyses: {:?}", wrong.analyses);
    assert!(!wrong.analyses.is_empty());
    assert!(wrong.refused_listed_stem_guesses.is_empty());

    let unlisted = m.parse_word_opts("pemo'in", &opts);
    assert!(unlisted.guessed, "analyses: {:?}", unlisted.analyses);
    assert!(!unlisted.analyses.is_empty());
    assert!(unlisted.refused_listed_stem_guesses.is_empty());
}

#[test]
fn on_refuses_wrong_form_of_listed_stem_with_reason_and_keeps_unlisted_and_valid_forms() {
    let m = morpher();
    let opts = ParseOptions::default()
        .with_guess_root(true)
        .with_refuse_listed_stem_guesses(true);
    let talu_entry_idx = m
        .grammar()
        .entries
        .iter()
        .position(|e| e.authored_id == "eTalu")
        .expect("eTalu entry");
    let talu_entry = &m.grammar().entries[talu_entry_idx];
    let talu_allo = talu_entry.allomorphs[0].id;

    let wrong = m.parse_word_opts("talu'in", &opts);
    assert!(
        !wrong.guessed && wrong.analyses.is_empty(),
        "expected refusal, got analyses={:?} refused={:?}",
        wrong.analyses,
        wrong.refused_listed_stem_guesses
    );
    assert_eq!(wrong.refused_listed_stem_guesses.len(), 1);
    let refusal = &wrong.refused_listed_stem_guesses[0];
    assert_eq!(refusal.guess, "talu");
    assert_eq!(refusal.listed_allomorph, talu_allo);
    assert_eq!(refusal.listed_entry.0 as usize, talu_entry_idx);
    assert_eq!(refusal.stratum, StratumId(0));
    assert_eq!(refusal.reason, GuessRefusalReason::MatchesListedStem);

    let unlisted = m.parse_word_opts("pemo'in", &opts);
    assert!(unlisted.guessed, "analyses: {:?}", unlisted.analyses);
    assert!(!unlisted.analyses.is_empty());
    assert!(unlisted.refused_listed_stem_guesses.is_empty());

    let valid = m.parse_word_opts("talu'on", &opts);
    assert!(!valid.guessed, "analyses: {:?}", valid.analyses);
    assert_eq!(valid.analyses.len(), 1);
    assert!(valid.refused_listed_stem_guesses.is_empty());
}

#[test]
fn comparison_is_case_sensitive_and_nfd_normalized() {
    let m = morpher();
    let opts = ParseOptions::default()
        .with_guess_root(true)
        .with_refuse_listed_stem_guesses(true);

    let different_case = m.parse_word_opts("Talu'in", &opts);
    assert!(
        different_case.guessed && !different_case.analyses.is_empty(),
        "analyses={:?} refused={:?}",
        different_case.analyses,
        different_case.refused_listed_stem_guesses
    );
    assert!(different_case.refused_listed_stem_guesses.is_empty());

    let decomposed = m.parse_word_opts("te\u{0301}lu'in", &opts);
    assert!(
        !decomposed.guessed && decomposed.analyses.is_empty(),
        "analyses={:?} refused={:?}",
        decomposed.analyses,
        decomposed.refused_listed_stem_guesses
    );
    assert_eq!(decomposed.refused_listed_stem_guesses.len(), 1);
    assert_eq!(
        decomposed.refused_listed_stem_guesses[0].reason,
        GuessRefusalReason::MatchesListedStem
    );
}
