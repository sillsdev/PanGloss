//! A compound's first member that lacks the rule's non-head exception feature is dropped before the head is walked: same analyses, less work.

use pg_grammar::load;
use pg_parse::{Morpher, ParseOptions};

const DATA: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/compound-nonhead-prod-restriction"
);

fn parse(morpher: &Morpher, word: &str) -> (String, usize) {
    let out = morpher.parse_word_opts(word, &ParseOptions::default());
    let got: Vec<String> = out
        .analyses
        .iter()
        .map(|a| format!("{}|{}", a.0, a.1))
        .collect();
    let got = if got.is_empty() {
        "-".to_string()
    } else {
        got.join(";")
    };
    (got, out.work_steps)
}

#[test]
fn restricted_first_members_cost_less_and_answers_stay() {
    let xml = std::fs::read_to_string(format!("{DATA}/grammar.xml")).expect("grammar");
    let grammar = load(&xml).expect("load");
    let morpher = Morpher::new(&grammar, usize::MAX);
    let expected = std::fs::read_to_string(format!("{DATA}/expected.tsv")).expect("expected");
    let mut checked = 0;
    for line in expected.lines() {
        let (word, want) = line.split_once('\t').expect("word<TAB>analyses");
        assert_eq!(parse(&morpher, word).0, want, "{word}");
        checked += 1;
    }
    assert_eq!(checked, 16);
    // KOT carries no exception feature, so it cannot be a first member. Before the walk read the restriction these spent 678 and 459 steps.
    let (_, stacked) = parse(&morpher, "kotsumtanelo");
    assert!(stacked <= 400, "kotsumtanelo spent {stacked} steps");
    let (_, short) = parse(&morpher, "kotsumtane");
    assert!(short <= 250, "kotsumtane spent {short} steps");
}
