//! Labels to slots, and slots to English.

use crate::english::{phrase, said};
use crate::meaning::Meaning;
use crate::word_forms::{Exceptions, Form, HeadKind};

/// The phrase of `gloss` with the labels of its affixes, `?` when a label is not said.
fn say(kind: HeadKind, gloss: &str, labels: &[&str]) -> String {
    let mut meaning = Meaning::default();
    for label in labels {
        match Meaning::of(label) {
            Some(one) if said(kind, one.filled()) => meaning.add(&one),
            _ => return "?".to_string(),
        }
    }
    if meaning.tie() {
        return "tie".to_string();
    }
    let irregular = |form, said: &str| ("sing".to_string(), form, said.to_string());
    let exceptions = Exceptions::new(vec![
        irregular(Form::Past, "sang"),
        irregular(Form::PastParticiple, "sung"),
    ]);
    phrase(&meaning, gloss, kind, &exceptions).unwrap_or_else(|| "tie".to_string())
}

fn verb(gloss: &str, labels: &[&str]) -> String {
    say(HeadKind::Verb, gloss, labels)
}

#[test]
fn a_label_is_read_in_any_case_and_with_its_separators() {
    for label in ["1SG", "1.SG", "1sg", "1-SG", "1SG.SBJ"] {
        assert_eq!(verb("sing", &[label, "PST"]), "I sang", "{label}");
    }
    assert_eq!(verb("sing", &["3PL.A", "PST"]), "they sang");
    assert_eq!(verb("sing", &["3PL.B", "PST"]), "they sang");
    assert_eq!(verb("sing", &["3SG.1", "PST"]), "he/she sang");
    assert_eq!(verb("sing", &["3PL.2", "PST"]), "they sang");
    assert_eq!(verb("sing", &["go.PST"]), "?");
    assert_eq!(verb("sing", &["MIR"]), "?");
}

#[test]
fn tense_aspect_mood_and_polarity_use_helping_verbs() {
    let cases: &[(&[&str], &str)] = &[
        (&["3SG", "PRS"], "he/she sings"),
        (&["3SG.F"], "she sings"),
        (&["1SG", "FUT"], "I will sing"),
        (&["1SG", "PRF"], "I have sung"),
        (&["3SG.M", "PST", "PRF"], "he had sung"),
        (&["1PL", "PROG"], "we are singing"),
        (&["1SG", "PST", "PROG"], "I was singing"),
        (&["1SG", "HAB"], "I usually sing"),
        (&["1SG", "PST", "HAB"], "I used to sing"),
        (&["1SG", "PFV"], "I sang"),
        (&["1SG", "NEG", "PST"], "I did not sing"),
        (&["3SG", "NEG"], "he/she does not sing"),
        (&["1SG", "NEG", "FUT"], "I will not sing"),
        (&["1SG", "COND"], "I would sing"),
        (&["1SG", "SBJV"], "I may sing"),
        (&["IMP"], "sing"),
        (&["2PL", "IMP", "NEG"], "do not sing (pl)"),
        (&["INF"], "to sing"),
        (&["INF", "NEG"], "not to sing"),
        (&["2SG", "PST", "Q"], "did you sing?"),
        (&["2SG", "FUT", "Q"], "will you sing?"),
        (&["PST"], "sang"),
    ];
    for (labels, text) in cases {
        assert_eq!(verb("sing", labels), *text, "{labels:?}");
    }
}

#[test]
fn who_and_whom_are_pronouns() {
    assert_eq!(verb("see", &["1SG", "3PL.O"]), "I see them");
    assert_eq!(verb("see", &["3PL", "1SG.OBJ"]), "they see me");
    assert_eq!(verb("see", &["1PL.INCL"]), "we (incl.) see");
    assert_eq!(verb("see", &["1PL.EXCL"]), "we (excl.) see");
    assert_eq!(verb("see", &["2PL", "3SG.OBJ"]), "you (pl) see him/her");
    assert_eq!(verb("see", &["1DU"]), "we (two) see");
    assert_eq!(verb("see", &["1", "PL"]), "we see");
}

#[test]
fn a_passive_and_a_reflexive_are_the_inflection_of_a_verb() {
    assert_eq!(verb("help", &["1SG", "PST", "PASS"]), "I was helped");
    assert_eq!(verb("see", &["3PL", "REFL"]), "they see themselves");
}

#[test]
fn a_be_gloss_is_conjugated_as_be() {
    assert_eq!(verb("be big", &["1SG", "PST"]), "I was big");
    assert_eq!(verb("be big", &["HAB"]), "usually be big");
    assert_eq!(verb("be big", &["3SG", "NEG"]), "he/she is not big");
    assert_eq!(verb("be big", &["1PL", "FUT"]), "we will be big");
}

#[test]
fn a_noun_takes_number_possessor_and_case() {
    let noun = |labels: &[&str]| say(HeadKind::Noun, "plank", labels);
    assert_eq!(noun(&["PL"]), "planks");
    assert_eq!(noun(&["A.PL"]), "planks");
    assert_eq!(noun(&["1SG"]), "my plank");
    assert_eq!(noun(&["POSS.3PL", "PL"]), "their planks");
    assert_eq!(noun(&["GEN"]), "of plank");
    assert_eq!(noun(&["1PL.POSS", "LOC"]), "in our plank");
    assert_eq!(noun(&["POSS"]), "plank's");
    assert_eq!(noun(&["NOM"]), "plank");
    assert_eq!(noun(&["PST"]), "?");
    assert_eq!(say(HeadKind::Noun, "planks", &["PL"]), "planks");
}

#[test]
fn an_adjective_compares() {
    let adjective = |labels: &[&str]| say(HeadKind::Adjective, "tall", labels);
    assert_eq!(adjective(&["CMPR"]), "taller");
    assert_eq!(adjective(&["SUPL"]), "tallest");
}

#[test]
fn one_value_twice_is_not_a_tie_and_two_values_are() {
    assert_eq!(verb("sing", &["PST", "1SG", "PST"]), "I sang");
    assert_eq!(verb("sing", &["PST", "FUT"]), "tie");
    assert_eq!(verb("sing", &["1SG", "3SG"]), "tie");
    assert_eq!(verb("sing", &["1SG", "PL", "SG"]), "tie");
}

#[test]
fn the_meaning_module_names_no_english_word() {
    let source = include_str!("meaning.rs");
    for module in ["english", "gloss", "word_forms"] {
        assert!(!source.contains(&format!("crate::{module}")), "{module}");
    }
    let code = source.lines().filter(|l| !l.trim_start().starts_with("//"));
    for (at, part) in code.flat_map(|l| l.split('"').enumerate()) {
        let label = part.chars().all(|c| !c.is_lowercase());
        assert!(at % 2 == 0 || label, "a word in meaning.rs: {part}");
    }
}
