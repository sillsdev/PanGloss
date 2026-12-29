//! A segment one subrule of a rule has un-applied stays open to the next, as in C#, whose `IterativePhonologicalPatternRule.Apply` clears its marks. Each word is C# HermitCrab's reading at Machine f444ec0d.

fn parses(xml: &str, word: &str) -> usize {
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("loads"));
    pg_parse::Morpher::new(grammar, usize::MAX)
        .parse_word(word)
        .structured
        .len()
}

/// The first subrule, `kk > kt / _ x`, matches the surface `kt`; the second, `kk > ik`, must still take those segments.
#[test]
fn a_two_segment_subrule_takes_segments_an_earlier_one_undid() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Marks</Name>
<PartsOfSpeech><PartOfSpeech id="N"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table"><Name>Main</Name><SegmentDefinitions><SegmentDefinition id="k"><Representations><Representation>k</Representation></Representations></SegmentDefinition><SegmentDefinition id="t"><Representations><Representation>t</Representation></Representations></SegmentDefinition><SegmentDefinition id="i"><Representations><Representation>i</Representation></Representations></SegmentDefinition><SegmentDefinition id="x"><Representations><Representation>x</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="any"><Name>any</Name></FeatureNaturalClass></NaturalClasses>
<PhonologicalRuleDefinitions><PhonologicalRule id="r" multipleApplicationOrder="leftToRightIterative"><Name>r</Name>
<PhoneticInput><PhoneticSequence><Segment segment="k"/><Segment segment="k"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules>
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="k"/><Segment segment="t"/></PhoneticSequence></PhoneticOutput><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="x"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule>
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="i"/><Segment segment="k"/></PhoneticSequence></PhoneticOutput><Environment></Environment></PhonologicalSubrule>
</PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="table" morphologicalRuleOrder="unordered" phonologicalRules="r" morphologicalRules="m"><Name>Main</Name>
<MorphologicalRuleDefinitions><MorphologicalRule id="m" requiredPartsOfSpeech="N" outputPartOfSpeech="N"><Name>m</Name><MorphologicalSubrules><MorphologicalSubrule id="ms"><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem"/><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>SUF</MorphemeId></MorphologicalRule></MorphologicalRuleDefinitions>
<LexicalEntries><LexicalEntry id="e" partOfSpeech="N"><Allomorphs><Allomorph id="al"><PhoneticShape>kkt</PhoneticShape></Allomorph></Allomorphs><MorphemeId>ROOT</MorphemeId></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#;
    assert_eq!(parses(xml, "iktx"), 1);
}

/// The same in features, `C > voiced / _ a` then `C > nasal / i _`, with the `a` deleted later.
#[test]
fn a_feature_subrule_takes_a_segment_an_earlier_one_undid() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput PUBLIC "-//SIL//DTD Machine HermitCrab Input 1.0//EN" "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Toy</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem>
<SymbolicFeature id="voi"><Name>voi</Name><Symbols><Symbol id="voiP">+</Symbol><Symbol id="voiM">-</Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="nas"><Name>nas</Name><Symbols><Symbol id="nasP">+</Symbol><Symbol id="nasM">-</Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="con"><Name>con</Name><Symbols><Symbol id="conP">+</Symbol><Symbol id="conM">-</Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="hi"><Name>hi</Name><Symbols><Symbol id="hiP">+</Symbol><Symbol id="hiM">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem><CharacterDefinitionTable id="t"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations><FeatureValue feature="voi" symbolValues="voiM"/><FeatureValue feature="nas" symbolValues="nasM"/><FeatureValue feature="con" symbolValues="conP"/></SegmentDefinition>
<SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations><FeatureValue feature="voi" symbolValues="voiP"/><FeatureValue feature="nas" symbolValues="nasM"/><FeatureValue feature="con" symbolValues="conP"/></SegmentDefinition>
<SegmentDefinition id="cq"><Representations><Representation>q</Representation></Representations><FeatureValue feature="voi" symbolValues="voiM"/><FeatureValue feature="nas" symbolValues="nasP"/><FeatureValue feature="con" symbolValues="conP"/></SegmentDefinition>
<SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations><FeatureValue feature="voi" symbolValues="voiP"/><FeatureValue feature="nas" symbolValues="nasP"/><FeatureValue feature="con" symbolValues="conP"/></SegmentDefinition>
<SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations><FeatureValue feature="con" symbolValues="conM"/><FeatureValue feature="hi" symbolValues="hiM"/></SegmentDefinition>
<SegmentDefinition id="ci"><Representations><Representation>i</Representation></Representations><FeatureValue feature="con" symbolValues="conM"/><FeatureValue feature="hi" symbolValues="hiP"/></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses>
<FeatureNaturalClass id="any"><Name>any</Name></FeatureNaturalClass>
<FeatureNaturalClass id="nC"><Name>C</Name><FeatureValue feature="con" symbolValues="conP"/></FeatureNaturalClass>
<FeatureNaturalClass id="nV1"><Name>V1</Name><FeatureValue feature="voi" symbolValues="voiP"/></FeatureNaturalClass>
<FeatureNaturalClass id="nN1"><Name>N1</Name><FeatureValue feature="nas" symbolValues="nasP"/></FeatureNaturalClass></NaturalClasses><PhonologicalRuleDefinitions>
<PhonologicalRule id="p0" multipleApplicationOrder="leftToRightIterative"><Name>r0</Name><PhoneticInput><PhoneticSequence><SimpleContext naturalClass="nC"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules>
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="nV1"/></PhoneticSequence></PhoneticOutput><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="ca"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule>
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="nN1"/></PhoneticSequence></PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="ci"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p1" multipleApplicationOrder="simultaneous"><Name>p1</Name><PhoneticInput><PhoneticSequence><Segment segment="ca"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules>
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence></PhoneticSequence></PhoneticOutput><Environment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions><Strata>
<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="m0x0" phonologicalRules="p0 p1"><Name>Main</Name><MorphologicalRuleDefinitions>
<MorphologicalRule id="m0x0" requiredPartsOfSpeech="n" outputPartOfSpeech="n" partial="false" multipleApplication="1"><Name>m0x0</Name><MorphologicalSubrules><MorphologicalSubrule id="m0x0s"><MorphologicalInput><PhoneticSequence id="m0x0b"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="m0x0b"/><InsertSegments><PhoneticShape>i</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>-x</MorphemeId></MorphologicalRule></MorphologicalRuleDefinitions>
<LexicalEntries><LexicalEntry id="ekt" partOfSpeech="n" partial="false"><Allomorphs><Allomorph id="akt"><PhoneticShape>ib</PhoneticShape></Allomorph></Allomorphs><MorphemeId>kt</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
    assert_eq!(parses(xml, "im"), 1);
}

/// The insertion `0 > kt / # _ ia` only seems to have applied; `0 > ti / k _ a` must still take the `t` it marked.
#[test]
fn an_insertion_subrule_takes_a_segment_an_earlier_one_unapplied() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Marks</Name>
<PartsOfSpeech><PartOfSpeech id="N"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table"><Name>Main</Name><SegmentDefinitions><SegmentDefinition id="k"><Representations><Representation>k</Representation></Representations></SegmentDefinition><SegmentDefinition id="t"><Representations><Representation>t</Representation></Representations></SegmentDefinition><SegmentDefinition id="i"><Representations><Representation>i</Representation></Representations></SegmentDefinition><SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="any"><Name>any</Name></FeatureNaturalClass></NaturalClasses>
<PhonologicalRuleDefinitions><PhonologicalRule id="r" multipleApplicationOrder="leftToRightIterative"><Name>r</Name>
<PhoneticInput><PhoneticSequence></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules>
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="k"/><Segment segment="t"/></PhoneticSequence></PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate initialBoundaryCondition="true"><PhoneticSequence></PhoneticSequence></PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="i"/><Segment segment="a"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule>
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="t"/><Segment segment="i"/></PhoneticSequence></PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="k"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="a"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule>
</PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="table" morphologicalRuleOrder="unordered" phonologicalRules="r"><Name>Main</Name>
<LexicalEntries><LexicalEntry id="e" partOfSpeech="N"><Allomorphs><Allomorph id="al"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs><MorphemeId>ROOT</MorphemeId></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#;
    assert_eq!(parses(xml, "ktia"), 1);
}
