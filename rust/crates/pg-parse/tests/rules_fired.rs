//! `parse_word_run` with `rules_fired`: the rules each reading's derivation applied, in firing order, and the template slot each affix filled (#672).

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
    fired_in("languages", "suffixing-vowel-harmony", word)
}

fn fired_in(kind: &str, fixture: &str, word: &str) -> Vec<Vec<(String, Option<u16>)>> {
    let g = std::sync::Arc::new(require_fixture(kind, fixture).load_grammar());
    let morpher = Morpher::new(g.clone(), usize::MAX);
    let opts = ParseOptions::default().with_rules_fired(true);
    let (outcome, reports) = morpher.parse_word_run(word, &opts, &pg_parse::ParseRun::default());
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
    let g =
        std::sync::Arc::new(require_fixture("languages", "suffixing-vowel-harmony").load_grammar());
    let morpher = Morpher::new(g.clone(), usize::MAX);
    for word in ["kutagida", "semitideler", "unitide", "kutagila", "nonword"] {
        let plain = morpher.parse_word_opts(word, &ParseOptions::default());
        let (asked, reports) = morpher.parse_word_run(
            word,
            &ParseOptions::default().with_rules_fired(true),
            &pg_parse::ParseRun::default(),
        );
        assert_eq!(plain.analyses, asked.analyses, "{word}");
        assert_eq!(plain.structured, asked.structured, "{word}");
        assert_eq!(plain.work_steps, asked.work_steps, "{word}");
        assert_eq!(reports.rules_fired.len(), asked.structured.len(), "{word}");
        let (_, unasked) = morpher.parse_word_run(
            word,
            &ParseOptions::default(),
            &pg_parse::ParseRun::default(),
        );
        assert!(unasked.rules_fired.is_empty(), "{word}");
    }
}

#[test]
fn each_reading_of_an_ambiguous_word_lists_only_its_own_rules() {
    // `hdljq` (kanmo in the cell `first`) reads as the -mo suffix alone, or as the -bo suffix with the post-nasal rule: the lists differ in length and content, so a log shared between the readings fails here.
    let mut readings = fired_in("edge-cases", "boundary-narrowing-probe", "hdljq");
    readings.sort();
    assert_eq!(
        readings,
        vec![
            vec![pair("mrSfxBo_first", None), pair("prPostNasal_first", None)],
            vec![pair("mrSfxMo_first", None)],
        ]
    );
}

#[test]
fn ambiguous_readings_keep_their_own_rule_order_and_slot() {
    // The two readings apply the same three rules in different orders; each keeps its own order and the past suffix's slot.
    let mut readings = fired_in("edge-cases", "clitic-enclitic-and-proclitic", "zsagds");
    readings.sort();
    assert_eq!(
        readings,
        vec![
            vec![
                pair("mrPast", Some(0)),
                pair("mrEnc", None),
                pair("mrProc", None)
            ],
            vec![
                pair("mrPast", Some(0)),
                pair("mrProc", None),
                pair("mrEnc", None)
            ],
        ]
    );
}

#[test]
fn an_affix_applied_twice_is_listed_twice() {
    assert_eq!(
        fired_in("edge-cases", "affix-multiple-application", "katishish"),
        vec![vec![pair("mrCaus", None), pair("mrCaus", None)]]
    );
}

#[test]
fn a_compound_rule_is_listed_with_its_own_key_in_each_reading() {
    // Two readings of `db`: the prefix rule alone, or the compound rule alone.
    let mut readings = fired_in("edge-cases", "compound-allomorph-identity", "db");
    readings.sort();
    assert_eq!(
        readings,
        vec![
            vec![pair("PRE_separated_plain", None)],
            vec![pair("cr1_separated_plain", None)],
        ]
    );
}

#[test]
fn a_compound_applied_twice_is_listed_twice() {
    assert_eq!(
        fired_in("edge-cases", "compound-max-applications", "katumi"),
        vec![vec![pair("crJoin", None), pair("crJoin", None)]]
    );
}
