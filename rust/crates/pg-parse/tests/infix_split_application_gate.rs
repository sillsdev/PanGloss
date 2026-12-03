//! A root's disjunctive candidate must also hold over the hull of one application's pieces to block it (divergence 138), never over two roots that share an allomorph, and the answer is the same with and without an observer.

use pg_grammar::load;
use pg_parse::{Morpher, ParseOptions};
use pg_rules::observations::{Decision, Recorder};

const DATA: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/infix-split-application"
);

struct Silent;

impl Recorder for Silent {
    fn record(&self, _decision: Decision<'_>) {}
}

/// `word -> analyses` with the plain parser and again with an observation trace, which must agree.
fn analyses(grammar: &str, word: &str) -> String {
    let xml = std::fs::read_to_string(format!("{DATA}/{grammar}.xml")).expect("grammar");
    let grammar = load(&xml).expect("load");
    let morpher = Morpher::new(&grammar, usize::MAX);
    let render = |analyses: &[(String, String)]| {
        if analyses.is_empty() {
            "-".to_string()
        } else {
            analyses
                .iter()
                .map(|a| format!("{}|{}", a.0, a.1))
                .collect::<Vec<_>>()
                .join(";")
        }
    };
    let plain = morpher.parse_word_opts(word, &ParseOptions::default());
    let (observed, stopped) = morpher.parse_word_observed(word, &ParseOptions::default(), &Silent);
    assert!(!stopped);
    let plain = render(&plain.analyses);
    assert_eq!(
        plain,
        render(&observed.analyses),
        "{grammar:?} {word}: tracing changed the answer"
    );
    plain
}

#[test]
fn two_roots_of_one_allomorph_in_a_compound_are_separate_applications() {
    // Each root is tested over its own span: the candidate `# _ V` holds on neither root alone, and a hull over both roots would hold on `gabasgabasa` and block it.
    assert_eq!(analyses("compound", "gabasgabas"), "ROOT|gabasgabas");
    assert_eq!(
        analyses("compound", "gabasgabasa"),
        "ROOT+SFX|gabasgabasa;ROOT+SFX|gabasgabasa"
    );
    assert_eq!(analyses("compound", "gabsgabas"), "-");
    assert_eq!(analyses("compound", "gabasgabsa"), "-");
    assert_eq!(analyses("compound", "gabsgabsa"), "-");
}

#[test]
fn an_unsplit_root_keeps_its_own_span() {
    assert_eq!(analyses("compound", "gabas"), "ROOT|gabas");
    assert_eq!(analyses("compound", "gabasa"), "-");
    assert_eq!(analyses("compound", "gabsa"), "ROOT+SFX|gabsa");
}

#[test]
fn a_split_root_is_tested_over_its_whole_span() {
    // hc.dll tests `# _ V` at the piece `g` (the infix's `i` follows it) and blocks `gabas`; the hull sees a root that is not followed by a vowel.
    assert_eq!(analyses("compound", "ginabas"), "ROOT+INF|ginabas");
    assert_eq!(
        analyses("compound", "ginabasgabas"),
        "ROOT+INF|ginabasgabas"
    );
}

#[test]
fn a_candidate_that_holds_only_over_the_whole_split_root_does_not_block_it() {
    // `# _ #` holds on no single piece of `ginabas`, so hc.dll parses it; the hull only licenses, it never blocks (divergence 138 awaits a ruling on machine#630).
    assert_eq!(analyses("blocks", "ginabas"), "ROOT+INF|ginabas");
    assert_eq!(analyses("blocks", "gabas"), "-");
    assert_eq!(analyses("blocks", "gabasa"), "ROOT+SFX|gabasa");
}
