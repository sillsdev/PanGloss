//! A root's or an affix's own environment and its disjunctive candidates are tested over the hull of one application's pieces (divergence 138), never over two roots that share an allomorph, and the answer is the same with and without an observer.

use pg_conformance_fixtures::require_fixture;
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
    analyses_of(&xml, word)
}

fn analyses_of(xml: &str, word: &str) -> String {
    let grammar = std::sync::Arc::new(load(xml).expect("load"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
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
    let (observed, stopped) = {
        let budget = morpher.word_budget();
        let out = morpher
            .parse_word_run(
                word,
                &ParseOptions::default(),
                &pg_parse::ParseRun::default()
                    .observer(&Silent)
                    .budget(&budget),
            )
            .0;
        (out, budget.work_limit_reached())
    };
    assert!(!stopped);
    let plain = render(&plain.analyses);
    assert_eq!(
        plain,
        render(&observed.analyses),
        "{grammar:?} {word}: tracing changed the answer"
    );
    plain
}

fn circumfix_grammar() -> String {
    require_fixture("edge-cases", "infix-split-root-allomorph-environment").load_grammar_xml()
}

/// The `circumfix` cell's rule `mrCirc_circumfix` plus an elsewhere subrule after it: same output, no environment, so the first subrule is its disjunctive candidate.
fn circumfix_grammar_with_elsewhere_subrule() -> String {
    let xml = circumfix_grammar();
    let rule = xml
        .find("<MorphologicalRule id=\"mrCirc_circumfix\"")
        .expect("circumfix rule");
    let first_end = rule
        + xml[rule..]
            .find("</MorphologicalSubrule>")
            .expect("first subrule")
        + "</MorphologicalSubrule>".len();
    let first_start = rule
        + xml[rule..]
            .find("<MorphologicalSubrule ")
            .expect("first subrule");
    let elsewhere = &xml[first_start..first_end];
    let env_start = elsewhere
        .find("<RequiredEnvironments>")
        .expect("environment");
    let env_end = elsewhere
        .find("</RequiredEnvironments>")
        .expect("environment")
        + "</RequiredEnvironments>".len();
    let elsewhere = format!("{}{}", &elsewhere[..env_start], &elsewhere[env_end..])
        .replace("subCirc_circumfix", "subCircElse_circumfix")
        .replace("subCircStem_circumfix", "subCircElseStem_circumfix");
    format!("{}{}{}", &xml[..first_end], elsewhere, &xml[first_end..])
}

#[test]
fn a_circumfix_candidate_is_tested_over_the_whole_circumfix() {
    // Subrule A holds over the whole circumfix (vowel before, consonant after), so it applies and blocks the elsewhere subrule B: one analysis. A candidate read at each piece would fail, leave B unblocked and add a second analysis. With the wrong left neighbour A does not apply, so B is the only analysis.
    let xml = circumfix_grammar_with_elsewhere_subrule();
    let one = "PRE_circumfix+CIRC_circumfix+ROOT_circumfix+SUF_circumfix|ðíóééïòêòëîì";
    assert_eq!(analyses_of(&xml, "ðíóééïòêòëîì"), one);
    let wrong_left = "PRE_circumfix+CIRC_circumfix+ROOT_circumfix+SUF_circumfix|ñîóééïòêòëîì";
    assert_eq!(analyses_of(&xml, "ñîóééïòêòëîì"), wrong_left);
}

#[test]
fn a_circumfix_environment_is_tested_over_the_whole_circumfix() {
    // The Require environment `/ V _ ... _ C` describes the neighbours of the whole circumfix (fpc cell `circumfix`, machine#630, PanGloss#1141); hc.dll tests it at each piece and finds no parse.
    let xml = circumfix_grammar();
    assert_eq!(
        analyses_of(&xml, "ðíóééïòêòëîì"),
        "PRE_circumfix+CIRC_circumfix+ROOT_circumfix+SUF_circumfix|ðíóééïòêòëîì"
    );
    // Wrong left neighbour, wrong right neighbour and no neighbours still fail.
    for word in ["ñîóééïòêòëîì", "ðíóééïòêòëìî", "óééïòêòë"] {
        assert_eq!(analyses_of(&xml, word), "-", "{word}");
    }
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
    assert_eq!(analyses("compound", "dinom"), "FREE+INF|dinom");
}

#[test]
fn a_candidate_that_holds_only_over_the_whole_split_root_blocks_it() {
    // `# _ #` holds on no single piece of `ginabas`, so hc.dll parses it; over the hull both neighbours are word edges, so the candidate applies and blocks `gabas` (machine#630, the reading of #631).
    assert_eq!(analyses("blocks", "ginabas"), "-");
    assert_eq!(analyses("blocks", "ginabs"), "ROOT+INF|ginabs");
    assert_eq!(analyses("blocks", "gabas"), "-");
    assert_eq!(analyses("blocks", "gabasa"), "ROOT+SFX|gabasa");
}

/// The answers hc.dll gives at machine d492d100 to every word of both grammars.
const HC_DLL: &[(&str, &str, &str)] = &[
    ("compound", "gabas", "ROOT|gabas"),
    ("compound", "gabasa", "-"),
    ("compound", "gabasgabas", "ROOT|gabasgabas"),
    (
        "compound",
        "gabasgabasa",
        "ROOT+SFX|gabasgabasa;ROOT+SFX|gabasgabasa",
    ),
    ("compound", "gabsgabas", "-"),
    ("compound", "gabasgabsa", "-"),
    ("compound", "ginabas", "-"),
    ("compound", "ginabasgabas", "-"),
    ("compound", "gabsa", "ROOT+SFX|gabsa"),
    ("compound", "gabsgabsa", "-"),
    ("compound", "gabs", "-"),
    ("compound", "dinom", "FREE+INF|dinom"),
    ("blocks", "gabas", "-"),
    ("blocks", "gabasa", "ROOT+SFX|gabasa"),
    ("blocks", "gabasgabas", "-"),
    ("blocks", "gabasgabasa", "-"),
    ("blocks", "gabsgabas", "-"),
    ("blocks", "gabasgabsa", "-"),
    ("blocks", "ginabas", "ROOT+INF|ginabas"),
    ("blocks", "ginabasgabas", "-"),
    ("blocks", "ginabs", "-"),
    ("blocks", "gabsa", "-"),
    ("blocks", "gabsgabsa", "-"),
    ("blocks", "gabs", "ROOT|gabs"),
];

/// The only words PanGloss answers differently from hc.dll: machine#630's defect, a split root's allomorph environment tested at each piece. The fpc rows are `infix-split-root-allomorph-environment` (`ginabas`), `-word-boundary-environment` (`ginabas`, `ginabs`) and `-compound` (`ginabasgabas`).
const DIVERGENT: &[(&str, &str)] = &[
    ("compound", "ginabas"),
    ("compound", "ginabasgabas"),
    ("blocks", "ginabas"),
    ("blocks", "ginabs"),
];

#[test]
fn only_the_machine_630_words_differ_from_hc_dll() {
    for (grammar, word, hc) in HC_DLL {
        let got = analyses(grammar, word);
        if DIVERGENT.contains(&(*grammar, *word)) {
            assert_ne!(
                &got, hc,
                "{grammar} {word}: hc.dll's defect is gone, drop the divergence"
            );
        } else {
            assert_eq!(&got, hc, "{grammar} {word}");
        }
    }
}
