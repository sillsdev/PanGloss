//! Machine #655 pruning on the "ti"/"taai" probe grammars: an unrelated rule's optional node gives `a -> 0 / t _ V` a second position.

use pg_parse::Morpher;

const ONE_RULE: &str = include_str!("data/deletion-unapplication/ti-one-rule.xml");
const WITH_UNRELATED: &str = include_str!("data/deletion-unapplication/ti-with-unrelated-rule.xml");

/// The root morpheme ids "ti" analyses to, sorted.
fn roots_of(xml: &str, word: &str, delreapps: u32, prune: bool) -> Vec<String> {
    let mut grammar = pg_grammar::load(xml).expect("probe grammar loads");
    grammar.deletion_reapplications = delreapps;
    let morpher =
        Morpher::new(&grammar, usize::MAX).with_remove_redundant_deletion_unapplications(prune);
    let mut roots: Vec<String> = morpher
        .parse_word(word)
        .analyses
        .iter()
        .map(|analysis| format!("{analysis:?}"))
        .collect();
    roots.sort();
    roots
}

fn ids(xml: &str, word: &str, delreapps: u32, prune: bool) -> Vec<&'static str> {
    let rendered = roots_of(xml, word, delreapps, prune);
    ["RTAAI", "RTI", "RTPI"]
        .into_iter()
        .filter(|id| rendered.iter().any(|a| a.contains(id)))
        .collect()
}

#[test]
fn the_default_prunes() {
    let grammar = pg_grammar::load(WITH_UNRELATED).unwrap();
    assert!(Morpher::new(&grammar, usize::MAX).remove_redundant_deletion_unapplications());
}

#[test]
fn one_rule_grammar_is_unchanged_by_the_flag() {
    for (delreapps, expected) in [
        (0, &["RTI"][..]),
        (1, &["RTAAI", "RTI"]),
        (2, &["RTAAI", "RTI"]),
    ] {
        for prune in [true, false] {
            assert_eq!(
                ids(ONE_RULE, "ti", delreapps, prune),
                expected,
                "DelReapps {delreapps}, pruning {prune}"
            );
        }
    }
}

#[test]
fn an_unrelated_rule_adds_the_taai_reading_only_when_pruning_is_off() {
    assert_eq!(
        ids(WITH_UNRELATED, "ti", 0, false),
        ["RTAAI", "RTI", "RTPI"]
    );
    assert_eq!(ids(WITH_UNRELATED, "ti", 0, true), ["RTI", "RTPI"]);
}

#[test]
fn delreapps_allows_the_repeated_deletion_with_or_without_the_flag() {
    for delreapps in 1..=2 {
        for prune in [true, false] {
            assert_eq!(
                ids(WITH_UNRELATED, "ti", delreapps, prune),
                ["RTAAI", "RTI", "RTPI"],
                "DelReapps {delreapps}, pruning {prune}"
            );
        }
    }
}

#[test]
fn the_surface_form_taai_parses_the_same_with_the_flag_on_and_off() {
    for delreapps in 0..=2 {
        assert_eq!(
            ids(WITH_UNRELATED, "taai", delreapps, true),
            ids(WITH_UNRELATED, "taai", delreapps, false)
        );
    }
}
