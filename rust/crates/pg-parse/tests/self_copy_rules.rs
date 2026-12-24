//! Rules that add nothing to a word must not make un-application repeat without end. The grammars are invented; the expected readings are hc.dll's where it finishes.

use pg_parse::{Morpher, ParseOptions, ParseRun};
use pg_rules::observations::{Decision, Recorder};

const REAL_COPY: &str = include_str!("data/self-copy-rules/real-copy.xml");
const REAL_COPY_LINEAR: &str = include_str!("data/self-copy-rules/real-copy-linear.xml");
const REAL_COPY_NOFEAT: &str = include_str!("data/self-copy-rules/real-copy-nofeat.xml");
const REAL_TWO: &str = include_str!("data/self-copy-rules/real-two.xml");
const REAL_SUFFIX: &str = include_str!("data/self-copy-rules/real-suffix.xml");
const REAL_TRUNC: &str = include_str!("data/self-copy-rules/real-trunc.xml");
const REAL_SWAP: &str = include_str!("data/self-copy-rules/real-swap.xml");
const REAL_SLOT: &str = include_str!("data/self-copy-rules/real-slot.xml");
const REAL_TWO_SLOTS: &str = include_str!("data/self-copy-rules/real-two-slots.xml");
const REAL_SLOT_AFFIX: &str = include_str!("data/self-copy-rules/real-slot-affix.xml");
const AFFIX_COPY_1: &str = include_str!("data/self-copy-rules/affix-copy-1.xml");
const AFFIX_COPY_3: &str = include_str!("data/self-copy-rules/affix-copy-3.xml");
const AFFIX_COPY_3_LINEAR: &str = include_str!("data/self-copy-rules/affix-copy-3-linear.xml");
const AFFIX_COPY_9: &str = include_str!("data/self-copy-rules/affix-copy-9.xml");
const AFFIX_SLOT: &str = include_str!("data/self-copy-rules/affix-slot.xml");
const COMPOUND_COPY: &str = include_str!("data/self-copy-rules/compound-copy.xml");
const COMPOUND_COPY_9: &str = include_str!("data/self-copy-rules/compound-copy-9.xml");
const COMPOUND_REAL: &str = include_str!("data/self-copy-rules/compound-real.xml");

/// Each analysis of `word` as its morpheme ids, sorted, repeats kept.
fn analyses(xml: &str, word: &str) -> Vec<String> {
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("probe grammar loads"));
    let outcome = Morpher::new(grammar, usize::MAX).parse_word(word);
    let mut ids: Vec<String> = outcome
        .analyses
        .iter()
        .map(|(ids, _)| ids.clone())
        .collect();
    ids.sort();
    ids
}

/// In an unordered or linear stratum, with or without realizational features.
#[test]
fn a_copy_only_realizational_rule_is_undone_once() {
    assert_eq!(analyses(REAL_COPY, "sag"), ["ROOT", "ROOT+RZ"]);
    assert_eq!(analyses(REAL_COPY_LINEAR, "sag"), ["ROOT", "ROOT+RZ"]);
    assert_eq!(analyses(REAL_COPY_NOFEAT, "sag"), ["ROOT", "ROOT+RZ"]);
}

/// Each rule may be undone once, so two of them cannot alternate for ever.
#[test]
fn two_copy_only_realizational_rules_do_not_take_turns() {
    assert_eq!(analyses(REAL_TWO, "sag"), ["ROOT", "ROOT+RY", "ROOT+RZ"]);
}

/// A realizational rule applies at most once in a word.
#[test]
fn a_suffixing_realizational_rule_still_applies_once() {
    assert_eq!(analyses(REAL_SUFFIX, "sagz"), ["ROOT+RZ"]);
    assert_eq!(analyses(REAL_SUFFIX, "sagzz"), Vec::<String>::new());
}

/// hc.dll does not finish on these two grammars; the words are what generation gives.
#[test]
fn truncating_and_reordering_realizational_rules_finish() {
    assert_eq!(analyses(REAL_TRUNC, "sa"), ["ROOT+RZ"]);
    assert_eq!(analyses(REAL_SWAP, "gsa"), ["ROOT+RZ"]);
}

/// Template slots, alone and beside a stratum rule.
#[test]
fn copy_only_slot_rules_finish() {
    assert_eq!(analyses(REAL_SLOT, "sag"), ["ROOT", "ROOT+RZ"]);
    assert_eq!(analyses(REAL_TWO_SLOTS, "sag"), ["ROOT", "ROOT+RZ"]);
    assert_eq!(
        analyses(REAL_SLOT_AFFIX, "sag"),
        ["ROOT", "ROOT+AX", "ROOT+AX+RZ", "ROOT+RZ"]
    );
    assert_eq!(analyses(AFFIX_SLOT, "sag"), ["ROOT", "ROOT+AX"]);
}

/// `multipleApplication` bounds an ordinary affix rule; hc.dll repeats the reading three times too.
#[test]
fn copy_only_affix_rules_finish() {
    assert_eq!(analyses(AFFIX_COPY_1, "sag"), ["ROOT", "ROOT+AX"]);
    assert_eq!(
        analyses(AFFIX_COPY_3, "sag"),
        ["ROOT", "ROOT+AX", "ROOT+AX", "ROOT+AX"]
    );
    assert_eq!(
        analyses(AFFIX_COPY_3_LINEAR, "sag"),
        ["ROOT", "ROOT+AX", "ROOT+AX", "ROOT+AX"]
    );
    let mut nine = analyses(AFFIX_COPY_9, "sag");
    nine.dedup();
    assert_eq!(nine, ["AX+ROOT", "ROOT", "ROOT+AX"]);
}

/// A compounding rule that keeps only its head.
#[test]
fn copy_only_compounding_rules_finish() {
    assert_eq!(analyses(COMPOUND_COPY, "sag"), ["ROOT"]);
    assert_eq!(analyses(COMPOUND_COPY_9, "sag"), ["ROOT"]);
    assert_eq!(analyses(COMPOUND_REAL, "sag"), ["ROOT", "ROOT+RZ"]);
}

/// hc.dll's DTD stops `multipleApplication` at 9; this loader takes any `u16`, and a rule that changes nothing must not be undone that many times.
#[test]
fn a_very_large_multiple_application_count_finishes() {
    let huge = AFFIX_COPY_9.replace(
        r#"multipleApplication="9""#,
        r#"multipleApplication="60000""#,
    );
    assert_ne!(huge, AFFIX_COPY_9);
    assert!(analyses(&huge, "sag").contains(&"ROOT+AX".to_string()));
    let huge = COMPOUND_COPY_9.replace(
        r#"multipleApplication="9""#,
        r#"multipleApplication="60000""#,
    );
    assert_ne!(huge, COMPOUND_COPY_9);
    assert_eq!(analyses(&huge, "sag"), ["ROOT"]);
}

/// An affix rule past FieldWorks' 10-application ceiling under an observer matches a plain parse.
#[test]
fn a_very_large_multiple_application_count_under_observer_matches_plain() {
    for xml in [
        AFFIX_COPY_9.replace(
            r#"multipleApplication="9""#,
            r#"multipleApplication="60000""#,
        ),
        COMPOUND_COPY_9.replace(
            r#"multipleApplication="9""#,
            r#"multipleApplication="60000""#,
        ),
    ] {
        let grammar = std::sync::Arc::new(pg_grammar::load(&xml).expect("probe grammar loads"));
        let parser = Morpher::new(grammar, usize::MAX);
        let options = ParseOptions::default();
        let plain = parser.parse_word_opts("sag", &options);
        let run = ParseRun::default().observer(&Listener);
        let observed = parser.parse_word_run("sag", &options, &run).0;
        assert_eq!(plain.analyses, observed.analyses);
        assert_eq!(plain.work_steps, observed.work_steps);
        assert!(!plain.capped);
    }
}

struct Listener;

impl Recorder for Listener {
    fn record(&self, _decision: Decision<'_>) {}
}

#[test]
fn an_observed_parse_spends_the_steps_of_an_ordinary_one() {
    for xml in [
        REAL_SLOT_AFFIX,
        REAL_TWO,
        REAL_TRUNC,
        AFFIX_COPY_9,
        COMPOUND_REAL,
    ] {
        let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("probe grammar loads"));
        let parser = Morpher::new(grammar, usize::MAX);
        let options = ParseOptions::default();
        let plain = parser.parse_word_opts("sag", &options);
        let run = ParseRun::default().observer(&Listener);
        let observed = parser.parse_word_run("sag", &options, &run).0;
        assert_eq!(plain.analyses, observed.analyses);
        assert_eq!(plain.work_steps, observed.work_steps);
    }
}
