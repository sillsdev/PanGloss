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
