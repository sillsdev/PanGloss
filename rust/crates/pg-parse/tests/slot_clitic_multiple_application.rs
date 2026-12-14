//! `multipleApplication` caps on a template slot rule and a Clitics-stratum rule, as the reference applies them (#1277).

use pg_conformance_fixtures::require_fixture;
use pg_parse::Morpher;

fn readings(word: &str) -> usize {
    let g = std::sync::Arc::new(
        require_fixture("edge-cases", "affix-multiple-application").load_grammar(),
    );
    Morpher::new(g, usize::MAX)
        .parse_word(word)
        .structured
        .len()
}

#[test]
fn a_slot_rule_with_cap_two_applies_twice_and_not_three_times() {
    assert_eq!(readings("katmu"), 1);
    assert_eq!(readings("katmuishmu"), 1);
    assert_eq!(readings("katmuishmuishmu"), 0);
}

#[test]
fn a_slot_rule_applied_twice_with_no_stratum_rule_between_is_refused() {
    assert_eq!(readings("katmumu"), 0);
}

#[test]
fn a_clitic_rule_with_cap_two_applies_twice_and_not_three_times() {
    assert_eq!(readings("katti"), 1);
    assert_eq!(readings("kattiti"), 1);
    assert_eq!(readings("kattititi"), 0);
}

#[test]
fn the_slot_and_clitic_caps_hold_across_strata() {
    assert_eq!(readings("katmutiti"), 1);
    assert_eq!(readings("katmuishmuti"), 1);
}
