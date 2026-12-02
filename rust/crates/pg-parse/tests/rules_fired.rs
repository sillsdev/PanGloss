//! `parse_word_reports` with `rules_fired`: the rules each reading's derivation applied, in firing order, and the template slot each affix filled (#672).

use pg_conformance_fixtures::require_fixture;
use pg_grammar::trace_identity::TraceRuleIdentities;
use pg_parse::morpher::FiredRule;
use pg_parse::{Morpher, ParseOptions};

/// One fired rule as `(identity key, template slot index)`, the key being the one `--trace-details` and `stats` use.
fn keyed(g: &pg_grammar_model::model::Grammar, fired: &[FiredRule]) -> Vec<(String, Option<u16>)> {
    let identities = TraceRuleIdentities::build(g);
    fired
        .iter()
        .map(|rule| match *rule {
            FiredRule::Morphological { rule, slot } => (
                identities.morph_rule(rule).key.clone(),
                slot.map(|(_, index)| index),
            ),
            FiredRule::Phonological { rule } => (identities.phon_rule(rule).key.clone(), None),
        })
        .collect()
}

fn fired_for(word: &str) -> Vec<Vec<(String, Option<u16>)>> {
    let g = require_fixture("languages", "suffixing-vowel-harmony").load_grammar();
    let morpher = Morpher::new(&g, usize::MAX);
    let opts = ParseOptions::default().with_rules_fired(true);
    let (outcome, reports) = morpher.parse_word_reports(word, &opts);
    assert_eq!(reports.rules_fired.len(), outcome.structured.len());
    reports
        .rules_fired
        .iter()
        .map(|fired| keyed(&g, fired))
        .collect()
}

fn pair(key: &str, slot: Option<u16>) -> (String, Option<u16>) {
    (key.to_string(), slot)
}

#[test]
fn an_affix_and_every_phonological_rule_that_changed_the_word_fire_in_derivation_order() {
    // The fixture's hand derivation: the past suffix, then harmony, gradation and epenthesis.
    assert_eq!(
        fired_for("kutagida"),
        vec![vec![
            pair("mrPast", Some(0)),
            pair("prBacknessHarmony", None),
            pair("prGradation", None),
            pair("prEpenthesis", None),
        ]]
    );
}

#[test]
fn a_rule_that_does_not_change_the_word_is_not_reported() {
    // Harmony cannot reach the back vowel across the third consonant, so it never fires.
    assert_eq!(
        fired_for("unitide"),
        vec![vec![pair("mrPast", Some(0)), pair("prEpenthesis", None)]]
    );
}

#[test]
fn each_affix_names_the_template_slot_it_filled() {
    assert_eq!(
        fired_for("semitideler"),
        vec![vec![
            pair("mrPast", Some(0)),
            pair("mrPlural", Some(1)),
            pair("prEpenthesis", None),
        ]]
    );
}

#[test]
fn asking_for_the_rules_changes_no_reading_and_no_work_counter() {
    let g = require_fixture("languages", "suffixing-vowel-harmony").load_grammar();
    let morpher = Morpher::new(&g, usize::MAX);
    for word in ["kutagida", "semitideler", "unitide", "kutagila", "nonword"] {
        let plain = morpher.parse_word_opts(word, &ParseOptions::default());
        let (asked, reports) =
            morpher.parse_word_reports(word, &ParseOptions::default().with_rules_fired(true));
        assert_eq!(plain.analyses, asked.analyses, "{word}");
        assert_eq!(plain.structured, asked.structured, "{word}");
        assert_eq!(plain.work_steps, asked.work_steps, "{word}");
        assert_eq!(reports.rules_fired.len(), asked.structured.len(), "{word}");
        let (_, unasked) = morpher.parse_word_reports(word, &ParseOptions::default());
        assert!(unasked.rules_fired.is_empty(), "{word}");
    }
}
