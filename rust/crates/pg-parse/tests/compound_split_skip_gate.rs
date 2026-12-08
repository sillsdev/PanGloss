//! The per-split skip in compounding analysis changes no analysis or order on a grammar with many first-member candidates.

use pg_grammar::load;
use pg_parse::{Morpher, ParseOptions};

const DATA: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/compound-split-skip"
);

#[test]
fn long_compounds_parse_as_they_did_before_the_split_skip() {
    let xml = std::fs::read_to_string(format!("{DATA}/grammar.xml")).expect("grammar");
    let grammar = std::sync::Arc::new(load(&xml).expect("load"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let expected = std::fs::read_to_string(format!("{DATA}/expected.tsv")).expect("expected");
    let mut checked = 0;
    for line in expected.lines() {
        let (word, want) = line.split_once('\t').expect("word<TAB>analyses");
        let got = morpher.parse_word_opts(word, &ParseOptions::default());
        let got: Vec<String> = got
            .analyses
            .iter()
            .map(|a| format!("{}|{}", a.0, a.1))
            .collect();
        let got = if got.is_empty() {
            "-".to_string()
        } else {
            got.join(";")
        };
        assert_eq!(got, want, "{word}");
        checked += 1;
    }
    assert!(checked >= 17, "every word of the fixture is checked");
}
