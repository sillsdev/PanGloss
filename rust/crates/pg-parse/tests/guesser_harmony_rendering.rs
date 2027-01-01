//! Integration tests ported from `edge-cases/guesser-harmony-rendering` (`sillsdev/machine#754`, PanGloss `#2171`).

use std::sync::Arc;

use pg_parse::{Morpher, ParseOptions};

/// Exact grammar from `edge-cases/guesser-harmony-rendering/grammar.xml` (`fpc` commit `bd0bd33680c3fe05b414572797b5fa27425282b9`).
const GRAMMAR_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>GuesserHarmonyRendering</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN">
        <Name>n</Name>
      </PartOfSpeech>
    </PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="featCons">
        <Name>cons</Name>
        <Symbols>
          <Symbol id="fConsPlus">+</Symbol>
          <Symbol id="fConsMinus">-</Symbol>
        </Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="featVoc">
        <Name>voc</Name>
        <Symbols>
          <Symbol id="fVocPlus">+</Symbol>
          <Symbol id="fVocMinus">-</Symbol>
        </Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="featHigh">
        <Name>high</Name>
        <Symbols>
          <Symbol id="fHighPlus">+</Symbol>
          <Symbol id="fHighMinus">-</Symbol>
        </Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="featBack">
        <Name>back</Name>
        <Symbols>
          <Symbol id="fBackPlus">+</Symbol>
          <Symbol id="fBackMinus">-</Symbol>
        </Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="featLetter">
        <Name>letter</Name>
        <Symbols>
          <Symbol id="fLetterPlus">+</Symbol>
          <Symbol id="fLetterMinus">-</Symbol>
        </Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="featPlace">
        <Name>place</Name>
        <Symbols>
          <Symbol id="fPlaceVocalic">vocalic</Symbol>
          <Symbol id="fPlaceBilabial">bilabial</Symbol>
          <Symbol id="fPlaceNasal">nasal</Symbol>
          <Symbol id="fPlacePalatal">palatal</Symbol>
          <Symbol id="fPlaceGlottal">glottal</Symbol>
        </Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <HeadFeatures />
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA">
          <Representations>
            <Representation>a</Representation>
          </Representations>
          <FeatureValue feature="featCons" symbolValues="fConsMinus" />
          <FeatureValue feature="featVoc" symbolValues="fVocPlus" />
          <FeatureValue feature="featHigh" symbolValues="fHighMinus" />
          <FeatureValue feature="featBack" symbolValues="fBackPlus" />
          <FeatureValue feature="featLetter" symbolValues="fLetterPlus" />
          <FeatureValue feature="featPlace" symbolValues="fPlaceVocalic" />
        </SegmentDefinition>
        <SegmentDefinition id="cE">
          <Representations>
            <Representation>e</Representation>
          </Representations>
          <FeatureValue feature="featCons" symbolValues="fConsMinus" />
          <FeatureValue feature="featVoc" symbolValues="fVocPlus" />
          <FeatureValue feature="featHigh" symbolValues="fHighMinus" />
          <FeatureValue feature="featBack" symbolValues="fBackMinus" />
          <FeatureValue feature="featLetter" symbolValues="fLetterPlus" />
          <FeatureValue feature="featPlace" symbolValues="fPlaceVocalic" />
        </SegmentDefinition>
        <SegmentDefinition id="cO">
          <Representations>
            <Representation>o</Representation>
            <Representation>o&#x0301;</Representation>
          </Representations>
          <FeatureValue feature="featCons" symbolValues="fConsMinus" />
          <FeatureValue feature="featVoc" symbolValues="fVocPlus" />
          <FeatureValue feature="featHigh" symbolValues="fHighPlus" />
          <FeatureValue feature="featBack" symbolValues="fBackPlus" />
          <FeatureValue feature="featLetter" symbolValues="fLetterPlus" />
          <FeatureValue feature="featPlace" symbolValues="fPlaceVocalic" />
        </SegmentDefinition>
        <SegmentDefinition id="cB">
          <Representations>
            <Representation>b</Representation>
          </Representations>
          <FeatureValue feature="featCons" symbolValues="fConsPlus" />
          <FeatureValue feature="featVoc" symbolValues="fVocMinus" />
          <FeatureValue feature="featHigh" symbolValues="fHighMinus" />
          <FeatureValue feature="featBack" symbolValues="fBackMinus" />
          <FeatureValue feature="featLetter" symbolValues="fLetterPlus" />
          <FeatureValue feature="featPlace" symbolValues="fPlaceBilabial" />
        </SegmentDefinition>
        <SegmentDefinition id="cN">
          <Representations>
            <Representation>n</Representation>
          </Representations>
          <FeatureValue feature="featCons" symbolValues="fConsPlus" />
          <FeatureValue feature="featVoc" symbolValues="fVocMinus" />
          <FeatureValue feature="featHigh" symbolValues="fHighMinus" />
          <FeatureValue feature="featBack" symbolValues="fBackMinus" />
          <FeatureValue feature="featLetter" symbolValues="fLetterPlus" />
          <FeatureValue feature="featPlace" symbolValues="fPlaceNasal" />
        </SegmentDefinition>
        <SegmentDefinition id="cY">
          <Representations>
            <Representation>y</Representation>
          </Representations>
          <FeatureValue feature="featCons" symbolValues="fConsPlus" />
          <FeatureValue feature="featVoc" symbolValues="fVocMinus" />
          <FeatureValue feature="featHigh" symbolValues="fHighMinus" />
          <FeatureValue feature="featBack" symbolValues="fBackMinus" />
          <FeatureValue feature="featLetter" symbolValues="fLetterPlus" />
          <FeatureValue feature="featPlace" symbolValues="fPlacePalatal" />
        </SegmentDefinition>
        <SegmentDefinition id="cApos">
          <Representations>
            <Representation>'</Representation>
          </Representations>
          <FeatureValue feature="featCons" symbolValues="fConsPlus" />
          <FeatureValue feature="featVoc" symbolValues="fVocMinus" />
          <FeatureValue feature="featHigh" symbolValues="fHighMinus" />
          <FeatureValue feature="featBack" symbolValues="fBackMinus" />
          <FeatureValue feature="featLetter" symbolValues="fLetterMinus" />
          <FeatureValue feature="featPlace" symbolValues="fPlaceGlottal" />
        </SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="bPlus">
          <Representations>
            <Representation>+</Representation>
          </Representations>
        </BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny">
        <Name>Any</Name>
      </FeatureNaturalClass>
      <FeatureNaturalClass id="ncLetter">
        <Name>Letter</Name>
        <FeatureValue feature="featLetter" symbolValues="fLetterPlus" />
      </FeatureNaturalClass>
      <FeatureNaturalClass id="ncV">
        <Name>V</Name>
        <FeatureValue feature="featVoc" symbolValues="fVocPlus" />
      </FeatureNaturalClass>
      <FeatureNaturalClass id="ncLowV">
        <Name>LowV</Name>
        <FeatureValue feature="featVoc" symbolValues="fVocPlus" />
        <FeatureValue feature="featHigh" symbolValues="fHighMinus" />
      </FeatureNaturalClass>
      <FeatureNaturalClass id="ncC">
        <Name>C</Name>
        <FeatureValue feature="featCons" symbolValues="fConsPlus" />
      </FeatureNaturalClass>
    </NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="prAHarmony">
        <Name>aHarmony</Name>
        <VariableFeatures>
          <VariableFeature id="varBack" name="α" phonologicalFeature="featBack" />
        </VariableFeatures>
        <PhoneticInput>
          <PhoneticSequence>
            <SimpleContext naturalClass="ncLowV" />
          </PhoneticSequence>
        </PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput>
              <PhoneticSequence>
                <SimpleContext naturalClass="ncLowV">
                  <AlphaVariables>
                    <AlphaVariable variableFeature="varBack" polarity="plus" />
                  </AlphaVariables>
                </SimpleContext>
              </PhoneticSequence>
            </PhoneticOutput>
            <Environment>
              <LeftEnvironment>
                <PhoneticTemplate>
                  <PhoneticSequence>
                    <SimpleContext naturalClass="ncV">
                      <AlphaVariables>
                        <AlphaVariable variableFeature="varBack" polarity="plus" />
                      </AlphaVariables>
                    </SimpleContext>
                    <OptionalSegmentSequence min="1" max="-1">
                      <SimpleContext naturalClass="ncC" />
                    </OptionalSegmentSequence>
                    <BoundaryMarker boundary="bPlus" />
                    <OptionalSegmentSequence min="0" max="-1">
                      <SimpleContext naturalClass="ncC" />
                    </OptionalSegmentSequence>
                  </PhoneticSequence>
                </PhoneticTemplate>
              </LeftEnvironment>
            </Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="table1" morphologicalRuleOrder="unordered" phonologicalRules="prAHarmony">
        <Name>Morphology</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrPref" requiredPartsOfSpeech="posN">
            <Name>pref</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subPref">
                <MorphologicalInput>
                  <PhoneticSequence id="stemPref">
                    <OptionalSegmentSequence min="1" max="-1">
                      <SimpleContext naturalClass="ncAny" />
                    </OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <InsertSegments>
                    <PhoneticShape>e+</PhoneticShape>
                  </InsertSegments>
                  <CopyFromInput index="stemPref" />
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>PREF</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="mrDat" requiredPartsOfSpeech="posN">
            <Name>dat</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subDat">
                <MorphologicalInput>
                  <PhoneticSequence id="stemDat">
                    <OptionalSegmentSequence min="1" max="-1">
                      <SimpleContext naturalClass="ncAny" />
                    </OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="stemDat" />
                  <InsertSegments>
                    <PhoneticShape>+ya</PhoneticShape>
                  </InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>DAT</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate requiredPartsOfSpeech="posN">
            <Name>nounTemplate</Name>
            <Slot optional="true" morphologicalRules="mrPref">
              <Name>prefix</Name>
            </Slot>
            <Slot optional="true" morphologicalRules="mrDat">
              <Name>dative</Name>
            </Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="eBan" partOfSpeech="posN">
            <Allomorphs>
              <Allomorph id="aBan">
                <PhoneticShape>ban</PhoneticShape>
              </Allomorph>
            </Allomorphs>
            <MorphemeId>BAN</MorphemeId>
            <Gloss>ban</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eGuessPat" partOfSpeech="posN">
            <Allomorphs>
              <Allomorph id="aGuessPat">
                <PhoneticShape>[Letter][Letter]*'</PhoneticShape>
              </Allomorph>
            </Allomorphs>
            <MorphemeId>GUESS</MorphemeId>
            <Gloss>guess</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

fn morpher() -> Morpher {
    let g = Arc::new(pg_grammar::load(GRAMMAR_XML).expect("guesser-harmony-rendering loads"));
    Morpher::new(g, 100_000)
}

#[test]
fn recovers_harmony_widened_front_vowels_and_preserves_controls() {
    let m = morpher();
    let opts = ParseOptions::default().with_guess_root(true);

    let cases = [
        // Four words where hc.dll drops parses under table-order FirstOrDefault().
        ("bene'ye", "bene'+DAT|bene'+?ye", true),
        ("abene'ye", "abene'+DAT|abene'+?ye", true),
        (
            "ebene'ye",
            "PREF+bene'+DAT|e+?bene'+?ye;ebene'+DAT|ebene'+?ye",
            true,
        ),
        (
            "eabene'ye",
            "PREF+abene'+DAT|e+?abene'+?ye;eabene'+DAT|eabene'+?ye",
            true,
        ),
        // Controls: back-vowel, disharmonic, prefix-strip, listed roots, single-CharDef multi-rep.
        ("bana'ya", "bana'+DAT|bana'+?ya", true),
        ("abena'ya", "abena'+DAT|abena'+?ya", true),
        (
            "ebna'ya",
            "PREF+bna'+DAT|e+?bna'+?ya;ebna'+DAT|ebna'+?ya",
            true,
        ),
        (
            "eabana'ya",
            "PREF+abana'+DAT|e+?abana'+?ya;eabana'+DAT|eabana'+?ya",
            true,
        ),
        ("ban", "BAN|ban", false),
        ("banya", "BAN+DAT|ban+?ya", false),
        ("b\u{00F3}na'ya", "bona'+DAT|b[o(o\u{0301})]na'+?ya", true),
        ("bo\u{0301}na'ya", "bona'+DAT|b[o(o\u{0301})]na'+?ya", true),
    ];

    for (word, expected_sig, expected_guessed) in cases {
        let out = m.parse_word_opts(word, &opts);
        assert_eq!(out.signature(), expected_sig, "word={word:?}");
        assert!(!out.structured.is_empty(), "word={word:?}");
        for analysis in &out.structured {
            assert_eq!(analysis.guessed, expected_guessed, "word={word:?}");
        }
    }
}
