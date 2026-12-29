//! A natural class listed by its sounds matches, in a grammar with features, every sound that fits the features the listed ones share, as C# HermitCrab does (#1895). Expected counts are hc.dll's on the same grammar.

use std::sync::Arc;

use pg_parse::Morpher;

/// Class `L` lists `p b k`, so `g` fits it and `n` does not.
const GRAMMAR: &str = include_str!("data/class-union.xml");

const EXPECTED: [(&str, usize); 14] = [
    ("angon", 1),
    ("akgon", 0),
    ("anbon", 1),
    ("akbon", 0),
    ("ongon", 2),
    ("onbon", 2),
    ("anga", 0),
    ("ango", 1),
    ("anba", 0),
    ("anbo", 1),
    // `t` has a place no listed sound has, so the class refuses it.
    ("akton", 1),
    ("anton", 0),
    ("anta", 1),
    ("anto", 0),
];

/// The fixture plus `t`, a coronal that no listed sound's place covers, and the roots `ton` and `ant`.
fn with_refused_sound(xml: &str) -> String {
    let segment = r#"<SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations><FeatureValue feature="voc" symbolValues="voc_m" /><FeatureValue feature="vd" symbolValues="vd_m" /><FeatureValue feature="pl" symbolValues="pl_cor" /></SegmentDefinition>"#;
    let entries: String = ["ton", "ant"]
        .iter()
        .map(|root| {
            format!(
                r#"<LexicalEntry id="{root}" partOfSpeech="pv"><Allomorphs><Allomorph id="al{root}"><PhoneticShape>{root}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>{root}</MorphemeId><Gloss>{root}</Gloss></LexicalEntry>"#
            )
        })
        .collect();
    xml.replace(
        "</SegmentDefinitions>",
        &format!("{segment}</SegmentDefinitions>"),
    )
    .replace("</LexicalEntries>", &format!("{entries}</LexicalEntries>"))
}

fn assert_counts(xml: &str) {
    let xml = &with_refused_sound(xml);
    let grammar = Arc::new(pg_grammar::load(xml).expect("the fixture grammar loads"));
    let morpher = Morpher::new(grammar, usize::MAX);
    let got: Vec<(&str, usize)> = EXPECTED
        .iter()
        .map(|&(word, _)| (word, morpher.parse_word(word).analyses.len()))
        .collect();
    assert_eq!(got, EXPECTED);
}

/// The class as an affix input pattern and as a rewrite environment.
#[test]
fn patterns_and_rewrite_environments_match_the_shared_features() {
    assert_counts(GRAMMAR);
}

/// The same class as an allomorph environment: the suffix asks for one of `L` before it.
#[test]
fn allomorph_environments_match_the_shared_features() {
    let environment = r#"<RequiredEnvironments><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncL" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></RequiredEnvironments></MorphologicalSubrule>"#;
    let subrule = "+a</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>";
    assert!(GRAMMAR.contains(subrule));
    let xml = GRAMMAR.replace(
        subrule,
        &subrule.replace("</MorphologicalSubrule>", environment),
    );
    assert_counts(&xml);
}

/// Over 64 character definitions, identity travels in chunked lanes instead of one lane.
#[test]
fn a_wide_table_matches_the_shared_features() {
    let padding: String = (0..70)
        .map(|i| {
            format!(
                r#"<SegmentDefinition id="pad{i}"><Representations><Representation>q{i}</Representation></Representations><FeatureValue feature="voc" symbolValues="voc_m" /><FeatureValue feature="vd" symbolValues="vd_m" /><FeatureValue feature="pl" symbolValues="pl_cor" /></SegmentDefinition>"#
            )
        })
        .collect();
    let xml = GRAMMAR.replace(
        "</SegmentDefinitions>",
        &format!("{padding}</SegmentDefinitions>"),
    );
    assert_counts(&xml);
}

fn assert_word_counts(xml: &str, expected: &[(&str, usize)]) {
    let grammar = Arc::new(pg_grammar::load(xml).expect("the fixture grammar loads"));
    let morpher = Morpher::new(grammar, usize::MAX);
    let got: Vec<(&str, usize)> = expected
        .iter()
        .map(|&(word, _)| (word, morpher.parse_word(word).analyses.len()))
        .collect();
    assert_eq!(got, expected);
}

/// Class `bt` lists `b t`; its members share consonant and take either voicing and either place, so `d` fits it.
#[test]
fn an_obligatory_rule_applies_after_an_unlisted_sound_of_the_class() {
    assert_word_counts(
        include_str!("data/example-segment-class-union.xml"),
        &[("du", 1), ("do", 0), ("bu", 0)],
    );
}

/// The suffix's environment is the class, so it follows `od` as well as `ot`.
#[test]
fn an_affix_environment_takes_an_unlisted_sound_of_the_class() {
    assert_word_counts(
        include_str!("data/example-segment-class-affix-env.xml"),
        &[("odu", 1), ("otu", 1), ("od", 1)],
    );
}
