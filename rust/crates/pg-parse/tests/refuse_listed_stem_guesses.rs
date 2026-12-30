//! Synthetic fixture tests for `ParseOptions::refuse_listed_stem_guesses`.

use std::sync::Arc;

use pg_grammar::load;
use pg_grammar_model::model::{MprSet, StratumId};
use pg_parse::{
    GuessRefusalReason, MatchedListedStem, Morpher, ParseOptions, RootAuthority, SuppliedRoot,
    SuppliedRootOverlay,
};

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

const FEATURE_BEARING_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>FeatureBearingRefuseFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
    </PartsOfSpeech>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprBack"><Name>back</Name></MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="fVoice"><Name>voice</Name>
        <Symbols>
          <Symbol id="sPlus">+</Symbol>
          <Symbol id="sMinus">-</Symbol>
        </Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="fId"><Name>seg</Name>
        <Symbols>
          <Symbol id="idA">a</Symbol>
          <Symbol id="idT">t</Symbol>
          <Symbol id="idP">p</Symbol>
          <Symbol id="idL">l</Symbol>
          <Symbol id="idU">u</Symbol>
          <Symbol id="idE">e</Symbol>
          <Symbol id="idM">m</Symbol>
          <Symbol id="idO">o</Symbol>
          <Symbol id="idI">i</Symbol>
          <Symbol id="idN">n</Symbol>
          <Symbol id="idApos">apos</Symbol>
        </Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sPlus" /><FeatureValue feature="fId" symbolValues="idA" /></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sMinus" /><FeatureValue feature="fId" symbolValues="idT" /></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sMinus" /><FeatureValue feature="fId" symbolValues="idP" /></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sPlus" /><FeatureValue feature="fId" symbolValues="idL" /></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sPlus" /><FeatureValue feature="fId" symbolValues="idU" /></SegmentDefinition>
        <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sPlus" /><FeatureValue feature="fId" symbolValues="idE" /></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sPlus" /><FeatureValue feature="fId" symbolValues="idM" /></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sPlus" /><FeatureValue feature="fId" symbolValues="idO" /></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sPlus" /><FeatureValue feature="fId" symbolValues="idI" /></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sPlus" /><FeatureValue feature="fId" symbolValues="idN" /></SegmentDefinition>
        <SegmentDefinition id="cApos"><Representations><Representation>'</Representation></Representations><FeatureValue feature="fVoice" symbolValues="sMinus" /><FeatureValue feature="fId" symbolValues="idApos" /></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
      <SegmentNaturalClass id="ncStem">
        <Name>Stem</Name>
        <Segment segment="cA" />
        <Segment segment="cT" />
        <Segment segment="cP" />
        <Segment segment="cL" />
        <Segment segment="cU" />
        <Segment segment="cE" />
        <Segment segment="cM" />
        <Segment segment="cO" />
        <Segment segment="cI" />
        <Segment segment="cN" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRules="">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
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
        <AffixTemplates>
          <AffixTemplate id="tN" final="true" requiredPartsOfSpeech="posN">
            <Name>tN</Name>
            <Slot optional="false" morphologicalRules="mrIn"><Name>case</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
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
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

const MULTI_REP_BOUNDARY_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>MultiRepBoundaryRefuseFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
    </PartsOfSpeech>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprBack"><Name>back</Name></MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation><Representation>T</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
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
        <Segment segment="cT" />
        <Segment segment="cA" />
        <Segment segment="cL" />
        <Segment segment="cU" />
        <Segment segment="cI" />
        <Segment segment="cN" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRules="">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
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
        <AffixTemplates>
          <AffixTemplate id="tN" final="true" requiredPartsOfSpeech="posN">
            <Name>tN</Name>
            <Slot optional="false" morphologicalRules="mrIn"><Name>case</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="ePattern" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aPattern"><PhoneticShape>[Stem]*</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>pattern</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eTalu" partOfSpeech="posN" ruleFeatures="mprBack">
            <Allomorphs><Allomorph id="aTalu"><PhoneticShape>Ta+lu</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TALU</MorphemeId>
            <Gloss>listed</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

const MULTI_STRATUM_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>MultiStratumRefuseFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
    </PartsOfSpeech>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprBack"><Name>back</Name></MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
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
        <Segment segment="cT" />
        <Segment segment="cA" />
        <Segment segment="cL" />
        <Segment segment="cU" />
        <Segment segment="cI" />
        <Segment segment="cN" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>Inner</Name>
        <LexicalEntries>
          <LexicalEntry id="eTalu" partOfSpeech="posN" ruleFeatures="mprBack">
            <Allomorphs><Allomorph id="aTalu"><PhoneticShape>talu</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TALU</MorphemeId>
            <Gloss>listed</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
      <Stratum characterDefinitionTable="t1" morphologicalRules="mrIn">
        <Name>Outer</Name>
        <MorphologicalRuleDefinitions>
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
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

const WILDCARD_NO_PATTERN_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>WildcardRefuseFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
    </PartsOfSpeech>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprBack"><Name>back</Name></MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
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
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRules="">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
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
        <AffixTemplates>
          <AffixTemplate id="tN" final="true" requiredPartsOfSpeech="posN">
            <Name>tN</Name>
            <Slot optional="false" morphologicalRules="mrIn"><Name>case</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="eTalu" partOfSpeech="posN" ruleFeatures="mprBack">
            <Allomorphs><Allomorph id="aTalu"><PhoneticShape>talu</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TALU</MorphemeId>
            <Gloss>listed</Gloss>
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
    assert_eq!(
        refusal.matched,
        MatchedListedStem::Grammar {
            allomorph: talu_allo,
            entry: pg_grammar_model::model::LexEntryId(talu_entry_idx as u32),
        }
    );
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

#[test]
fn feature_bearing_grammar_does_not_collapse_distinct_spellings() {
    let g = Arc::new(load(FEATURE_BEARING_XML).expect("load feature-bearing grammar"));
    let m = Morpher::new(g, usize::MAX);
    let opts = ParseOptions::default()
        .with_guess_root(true)
        .with_refuse_listed_stem_guesses(true);

    let wrong = m.parse_word_opts("talu'in", &opts);
    assert!(
        !wrong.guessed && wrong.analyses.is_empty(),
        "analyses={:?} refused={:?}",
        wrong.analyses,
        wrong.refused_listed_stem_guesses
    );
    assert_eq!(wrong.refused_listed_stem_guesses.len(), 1);

    let distinct_same_len = m.parse_word_opts("pemo'in", &opts);
    assert!(
        distinct_same_len.guessed && !distinct_same_len.analyses.is_empty(),
        "distinct same-length stem must not be collapsed onto listed stem; refused={:?}",
        distinct_same_len.refused_listed_stem_guesses
    );
    assert!(distinct_same_len.refused_listed_stem_guesses.is_empty());

    let first_seg_repeated = m.parse_word_opts("aaaa'in", &opts);
    assert!(
        first_seg_repeated.guessed && !first_seg_repeated.analyses.is_empty(),
        "first table segment repeated must not collide with listed stem; refused={:?}",
        first_seg_repeated.refused_listed_stem_guesses
    );
    assert!(first_seg_repeated.refused_listed_stem_guesses.is_empty());
}

#[test]
fn multi_rep_chardef_and_boundary_in_listed_stem_still_refuse_guess() {
    let g = Arc::new(load(MULTI_REP_BOUNDARY_XML).expect("load multi-rep boundary grammar"));
    let m = Morpher::new(g, usize::MAX);
    let opts = ParseOptions::default()
        .with_guess_root(true)
        .with_refuse_listed_stem_guesses(true);

    let wrong = m.parse_word_opts("talu'in", &opts);
    assert!(
        !wrong.guessed && wrong.analyses.is_empty(),
        "analyses={:?} refused={:?}",
        wrong.analyses,
        wrong.refused_listed_stem_guesses
    );
    assert_eq!(wrong.refused_listed_stem_guesses.len(), 1);
}

#[test]
fn overlay_added_stem_refuses_guess_and_override_suppresses_official_entry() {
    let g = Arc::new(load(XML).expect("load fixture grammar"));
    let syn_fs = g.entries[0].syn_fs;
    let syn_fs = g.fs_interner.get(syn_fs).clone();
    let back_mpr = g.entries[1].mpr.clone();
    let overlay = Arc::new(
        SuppliedRootOverlay::build(
            &g,
            vec![
                SuppliedRoot {
                    entry_id: "sup_pemo".into(),
                    realization_id: "sup_pemo:0".into(),
                    lexical_spelling: "pemo".into(),
                    gloss: "added".into(),
                    syn_fs: syn_fs.clone(),
                    mpr: back_mpr.clone(),
                    stratum: StratumId(0),
                    authority: RootAuthority::Supplied,
                },
                SuppliedRoot {
                    entry_id: "sup_override".into(),
                    realization_id: "sup_override:0".into(),
                    lexical_spelling: "mepo".into(),
                    gloss: "replacement".into(),
                    syn_fs,
                    mpr: back_mpr,
                    stratum: StratumId(0),
                    authority: RootAuthority::SuppliedOverride {
                        official_entry_id: "eTalu".into(),
                    },
                },
            ],
        )
        .expect("build overlay"),
    );
    let m = Morpher::new_with_overlay(g, usize::MAX, overlay);
    let opts = ParseOptions::default()
        .with_guess_root(true)
        .with_refuse_listed_stem_guesses(true);

    let added = m.parse_word_opts("pemo'in", &opts);
    assert!(
        !added.guessed && added.analyses.is_empty(),
        "overlay-added stem must be refused; analyses={:?}",
        added.analyses
    );
    assert_eq!(added.refused_listed_stem_guesses.len(), 1);
    assert_eq!(
        added.refused_listed_stem_guesses[0].matched,
        MatchedListedStem::Supplied {
            entry_id: "sup_pemo".into(),
            realization_id: "sup_pemo:0".into(),
        }
    );

    let replacement = m.parse_word_opts("mepo'in", &opts);
    assert!(
        !replacement.guessed && replacement.analyses.is_empty(),
        "override spelling must be refused; analyses={:?}",
        replacement.analyses
    );
    assert_eq!(
        replacement.refused_listed_stem_guesses[0].matched,
        MatchedListedStem::Supplied {
            entry_id: "sup_override".into(),
            realization_id: "sup_override:0".into(),
        }
    );

    let suppressed = m.parse_word_opts("talu'in", &opts);
    assert!(
        suppressed.guessed && !suppressed.analyses.is_empty(),
        "suppressed official entry must no longer refuse guess; refused={:?}",
        suppressed.refused_listed_stem_guesses
    );
    assert!(suppressed.refused_listed_stem_guesses.is_empty());
}

#[test]
fn multi_stratum_grammar_matches_listed_stem_in_other_stratum() {
    let g = Arc::new(load(MULTI_STRATUM_XML).expect("load multi-stratum grammar"));
    let m = Morpher::new(g, usize::MAX);
    let opts = ParseOptions::default()
        .with_guess_root(true)
        .with_refuse_listed_stem_guesses(true);

    let wrong = m.parse_word_opts("talu'in", &opts);
    assert!(
        !wrong.guessed && wrong.analyses.is_empty(),
        "analyses={:?} refused={:?}",
        wrong.analyses,
        wrong.refused_listed_stem_guesses
    );
    assert_eq!(wrong.refused_listed_stem_guesses.len(), 1);
    assert_eq!(wrong.refused_listed_stem_guesses[0].stratum, StratumId(1));
    assert!(matches!(
        wrong.refused_listed_stem_guesses[0].matched,
        MatchedListedStem::Grammar { .. }
    ));
}

#[test]
fn wildcard_guess_refusal_does_not_burn_tried_budget_and_dedups() {
    let g = Arc::new(load(WILDCARD_NO_PATTERN_XML).expect("load wildcard grammar"));
    let syn_fs = g.fs_interner.get(g.entries[0].syn_fs).clone();
    let overlay = Arc::new(
        SuppliedRootOverlay::empty(&g)
            .with_wildcards(
                &g,
                vec![
                    SuppliedRoot {
                        entry_id: "wc_a".into(),
                        realization_id: "wc_a:0".into(),
                        lexical_spelling: "x".into(),
                        gloss: "class_a".into(),
                        syn_fs: syn_fs.clone(),
                        mpr: MprSet::EMPTY,
                        stratum: StratumId(0),
                        authority: RootAuthority::Supplied,
                    },
                    SuppliedRoot {
                        entry_id: "wc_b".into(),
                        realization_id: "wc_b:0".into(),
                        lexical_spelling: "x".into(),
                        gloss: "class_b".into(),
                        syn_fs,
                        mpr: MprSet::EMPTY,
                        stratum: StratumId(0),
                        authority: RootAuthority::Supplied,
                    },
                ],
                10,
            )
            .expect("build wildcard overlay"),
    );
    let m = Morpher::new_with_overlay(g, usize::MAX, overlay);
    let off_opts = ParseOptions::default().with_guess_root(true);
    let on_opts = off_opts.with_refuse_listed_stem_guesses(true);

    let off = m.parse_word_opts("talu'in", &off_opts);
    assert!(off.guessed && !off.analyses.is_empty());

    let wrong = m.parse_word_opts("talu'in", &on_opts);
    assert!(
        !wrong.guessed && wrong.analyses.is_empty(),
        "analyses={:?} refused={:?}",
        wrong.analyses,
        wrong.refused_listed_stem_guesses
    );
    assert_eq!(
        wrong.wildcard.tried + 2,
        off.wildcard.tried,
        "refused wildcard classes must not burn tried budget (on={}, off={})",
        wrong.wildcard.tried,
        off.wildcard.tried
    );
    assert_eq!(
        wrong.refused_listed_stem_guesses.len(),
        1,
        "two wildcard classes on the same refused stem must dedup"
    );

    let unlisted = m.parse_word_opts("pemo'in", &on_opts);
    assert!(unlisted.guessed && !unlisted.analyses.is_empty());
    assert!(unlisted.refused_listed_stem_guesses.is_empty());
}

#[test]
fn guess_only_respects_refuse_listed_stem_guesses() {
    let m = morpher();
    let opts = ParseOptions::default()
        .with_guess_only(true)
        .with_refuse_listed_stem_guesses(true);

    let wrong = m.parse_word_opts("talu'in", &opts);
    assert!(!wrong.guessed && wrong.analyses.is_empty());
    assert_eq!(wrong.refused_listed_stem_guesses.len(), 1);

    let unlisted = m.parse_word_opts("pemo'in", &opts);
    assert!(unlisted.guessed && !unlisted.analyses.is_empty());
    assert!(unlisted.refused_listed_stem_guesses.is_empty());
}
