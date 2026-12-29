//! A natural class listed by its sounds matches, in a grammar with features, every sound that fits the features the listed ones share, as C# HermitCrab does (#1895). Expected counts are hc.dll's on the same grammar.

use std::sync::Arc;

use pg_parse::Morpher;

/// Class `L` lists `p b k`, so `g` fits it and `n` does not.
const GRAMMAR: &str = include_str!("data/class-union.xml");

const EXPECTED: [(&str, usize); 10] = [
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
];

fn assert_counts(xml: &str) {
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
