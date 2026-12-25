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

fn narrow_redup_xml(
    mode: &str,
    lhs: &str,
    rhs: &str,
    root: &str,
    word_final: bool,
    delete_a: bool,
    prefix: Option<&str>,
) -> String {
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
    let p2_def = if delete_a {
        r#"<PhonologicalRule id="P2" multipleApplicationOrder="leftToRightIterative"><Name>P2</Name>
<PhoneticInput><PhoneticSequence><Segment segment="c_a"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence/></PhoneticOutput><Environment/></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#
    } else {
        ""
    };
    let s1_prules = if delete_a { "P1 P2" } else { "P1" };
    let (s1_mrules, pfx_def) = match prefix {
        Some(p) => (
            r#" morphologicalRules="M0""#,
            format!(
                r#"<MorphologicalRuleDefinitions>
<MorphologicalRule id="M0" requiredPartsOfSpeech="v" outputPartOfSpeech="v"><Name>M0</Name><MorphemeId>M0</MorphemeId>
<MorphologicalSubrules><MorphologicalSubrule id="M0s">
<MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="0" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
<MorphologicalOutput><InsertSegments><PhoneticShape>{p}</PhoneticShape></InsertSegments><CopyFromInput index="s"/></MorphologicalOutput>
</MorphologicalSubrule></MorphologicalSubrules>
</MorphologicalRule>
</MorphologicalRuleDefinitions>"#
            ),
        ),
        None => ("", String::new()),
    };
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>NarrowRedup</Name>
<PartsOfSpeech><PartOfSpeech id="v"><Name>v</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem>
<SymbolicFeature id="f"><Name>f</Name><Symbols><Symbol id="fP">+</Symbol><Symbol id="fM">-</Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="g"><Name>g</Name><Symbols><Symbol id="gP">+</Symbol><Symbol id="gM">-</Symbol></Symbols></SymbolicFeature>
</PhonologicalFeatureSystem>
<CharacterDefinitionTable id="t"><Name>t</Name><SegmentDefinitions>
<SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/><FeatureValue feature="g" symbolValues="gP"/></SegmentDefinition>
<SegmentDefinition id="c_b"><Representations><Representation>b</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/><FeatureValue feature="g" symbolValues="gM"/></SegmentDefinition>
<SegmentDefinition id="c_d"><Representations><Representation>d</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/><FeatureValue feature="g" symbolValues="gP"/></SegmentDefinition>
<SegmentDefinition id="c_p"><Representations><Representation>p</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/><FeatureValue feature="g" symbolValues="gM"/></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="bdry"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="P1" multipleApplicationOrder="{mode}"><Name>P1</Name>
<PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>
{env}
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
{p2_def}
</PhonologicalRuleDefinitions>
<Strata>
<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered"{s1_mrules} phonologicalRuleOrder="linear" phonologicalRules="{s1_prules}"><Name>S1</Name>
{pfx_def}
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
}

fn parse_morphs(grammar_xml: &str, word: &str) -> Vec<String> {
    let g = std::sync::Arc::new(load(grammar_xml).expect("load"));
    let mut out: Vec<String> = Morpher::new(g, usize::MAX)
        .parse_word(word)
        .analyses
        .into_iter()
        .map(|(m, _)| m)
        .collect();
    out.sort();
    out
}

#[test]
fn narrow_rewrite_morph_order_matches_hermitcrab_in_every_mode() {
    for mode in [
        "leftToRightIterative",
        "rightToLeftIterative",
        "simultaneous",
    ] {
        // Whole-root replacements leave the replacement bare after the emptied root.
        assert_eq!(
            parse_morphs(
                &narrow_redup_xml(mode, "aa", "d", "aa", true, false, None),
                "dd"
            ),
            vec!["r.aa+M1"],
            "{mode}: aa>d/_# on aa"
        );
        assert_eq!(
            parse_morphs(
                &narrow_redup_xml(mode, "a", "dd", "a", true, false, None),
                "ddd"
            ),
            vec!["r.a+M1"],
            "{mode}: a>dd/_# on a"
        );
        // Partial root replacement (`aa>d/_` on `aaa`): LTR nests inside the root, RTL leaves it bare; simultaneous skips self-overlapping `aa`.
        if mode != "simultaneous" {
            let (partial_surface, partial_deleted_morphs) = if mode == "rightToLeftIterative" {
                ("aad", "r.aaa+M1")
            } else {
                ("dda", "M1+r.aaa")
            };
            assert_eq!(
                parse_morphs(
                    &narrow_redup_xml(mode, "aa", "d", "aaa", false, false, None),
                    partial_surface
                ),
                vec!["M1+r.aaa"],
                "{mode}: aa>d/_ on aaa"
            );
            assert_eq!(
                parse_morphs(
                    &narrow_redup_xml(mode, "aa", "d", "aaa", false, true, None),
                    "dd"
                ),
                vec![partial_deleted_morphs],
                "{mode}: aa>d/_ on aaa + P2: a>0"
            );
        }
        // Non-overlapping left-edge partial root replacement stays inside the root in every mode.
        assert_eq!(
            parse_morphs(
                &narrow_redup_xml(mode, "a", "dd", "ab", false, false, None),
                "dddb"
            ),
            vec!["M1+r.ab"],
            "{mode}: a>dd/_ on ab"
        );
        // Right-edge partial root replacement stays bare outside the root even if the surviving segment is later deleted.
        assert_eq!(
            parse_morphs(
                &narrow_redup_xml(mode, "b", "dd", "ab", false, true, None),
                "ddd"
            ),
            vec!["r.ab+M1"],
            "{mode}: b>dd/_ on ab + P2: a>0"
        );
        // Prefix + whole-root replacement leaves the replacement bare after the emptied root; M1 subsumes the emptied root at index 0 in postorder ahead of M0.
        assert_eq!(
            parse_morphs(
                &narrow_redup_xml(mode, "aa", "d", "aa", false, false, Some("p")),
                "ppd"
            ),
            vec!["r.aa+M1+M0"],
            "{mode}: p+aa with aa>d/_"
        );
    }
}
