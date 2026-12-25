//! A no-op Modify rule leaves the head root's morph record in a compound (PanGloss#1242).

use pg_grammar::load;
use pg_parse::{Morpher, ParseOptions};

const GRAMMAR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/zero-width-root-morph/grammar.xml"
);

#[test]
fn every_analysis_of_aspa_keeps_the_head_root() {
    let xml = std::fs::read_to_string(GRAMMAR).expect("grammar");
    let grammar = std::sync::Arc::new(load(&xml).expect("load"));
    let morpher = Morpher::new(grammar, usize::MAX);
    let outcome = morpher.parse_word_opts("aspa", &ParseOptions::default());
    for a in &outcome.structured {
        assert!(a.root_morpheme_index >= 0, "root-less analysis {a:?}");
    }
    // The intended row of fpc `edge-cases/compound-metathesis-root-drop` (aspa): five analyses, `Mmr16+Re3+Re2+Mmr10` twice (two routes, Machine #500 at b599b1c2).
    let mut signatures: Vec<String> = outcome.signature().split(';').map(str::to_string).collect();
    signatures.sort();
    assert_eq!(
        signatures,
        [
            "Mmr16+Re3+Mmr10+Re2|as+?pa",
            "Mmr16+Re3+Re2+Mmr10|a+?spa",
            "Mmr16+Re3+Re2+Mmr10|a+?spa",
            "Re3+Mmr10+Re2|as+?pa",
            "Re3+Re2+Mmr10|a+?spa",
        ]
    );
}

#[test]
fn narrow_rewrite_replacing_whole_root_places_prefix_redup_after_root() {
    let xml = |lhs: &str, rhs: &str, root: &str, word_final: bool| {
        let segs = |s: &str| {
            s.chars()
                .map(|c| format!(r#"<Segment segment="c_{c}"/>"#))
                .collect::<String>()
        };
        let env = if word_final {
            r#"<Environment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true"><PhoneticSequence/></PhoneticTemplate></RightEnvironment></Environment>"#
        } else {
            r#"<Environment/>"#
        };
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>NarrowRedup</Name>
<PartsOfSpeech><PartOfSpeech id="v"><Name>v</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem><SymbolicFeature id="f"><Name>f</Name><Symbols><Symbol id="fP">+</Symbol><Symbol id="fM">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem>
<CharacterDefinitionTable id="t"><Name>t</Name><SegmentDefinitions>
<SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/></SegmentDefinition>
<SegmentDefinition id="c_d"><Representations><Representation>d</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="bdry"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="P1" multipleApplicationOrder="leftToRightIterative"><Name>P1</Name>
<PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>
{env}
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata>
<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRuleOrder="linear" phonologicalRules="P1"><Name>S1</Name>
<LexicalEntries><LexicalEntry id="eR" partOfSpeech="v"><Allomorphs><Allomorph id="aR"><PhoneticShape>{root}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>r.{root}</MorphemeId></LexicalEntry></LexicalEntries>
</Stratum>
<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="M1"><Name>S2</Name>
<MorphologicalRuleDefinitions>
<MorphologicalRule id="M1" requiredPartsOfSpeech="v" outputPartOfSpeech="v" redupMorphType="prefix"><Name>M1</Name><MorphemeId>M1</MorphemeId>
<MorphologicalSubrules><MorphologicalSubrule id="M1s">
<MorphologicalInput><PhoneticSequence id="p"><SimpleContext naturalClass="ncAny"/></PhoneticSequence><PhoneticSequence id="q"><OptionalSegmentSequence min="0" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
<MorphologicalOutput><CopyFromInput index="p"/><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><CopyFromInput index="p"/><CopyFromInput index="q"/></MorphologicalOutput>
</MorphologicalSubrule></MorphologicalSubrules>
</MorphologicalRule>
</MorphologicalRuleDefinitions>
</Stratum>
</Strata></Language></HermitCrabInput>"#,
            segs(lhs),
            segs(rhs)
        )
    };
    let parse_morphs = |grammar_xml: &str, word: &str| {
        let g = std::sync::Arc::new(load(grammar_xml).expect("load"));
        let mut out: Vec<String> = Morpher::new(g, usize::MAX)
            .parse_word(word)
            .analyses
            .into_iter()
            .map(|(m, _)| m)
            .collect();
        out.sort();
        out
    };
    assert_eq!(
        parse_morphs(&xml("aa", "d", "aa", true), "dd"),
        vec!["r.aa+M1"]
    );
    assert_eq!(
        parse_morphs(&xml("a", "dd", "a", true), "ddd"),
        vec!["r.a+M1"]
    );
    assert_eq!(
        parse_morphs(&xml("aa", "d", "aaa", false), "dda"),
        vec!["M1+r.aaa"]
    );
}
