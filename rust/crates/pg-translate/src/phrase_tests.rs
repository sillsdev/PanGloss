//! Labels to slots, and slots to English.

use crate::english::phrase;

/// The phrase that says all of the meaning.
fn compose(meaning: Meaning, gloss: &str, kind: HeadKind, e: &Exceptions) -> Option<String> {
    let (text, left) = phrase(meaning, gloss, kind, e);
    (left.filled() == 0 && !left.tie()).then_some(text)
}
use crate::gloss::clean;
use crate::meaning::{self as m, slot, Meaning};
use crate::word_forms::{Exceptions, Form, HeadKind};

/// The phrase of `gloss` with the labels of its affixes, `?` when a label is not said.
fn say(kind: HeadKind, gloss: &str, labels: &[&str]) -> String {
    let mut meaning = Meaning::default();
    for label in labels {
        match Meaning::of(label) {
            Some(one) => meaning.add(&one),
            None => return "?".to_string(),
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
    let (text, left) = phrase(meaning, gloss, kind, &exceptions);
    match () {
        _ if left.tie() => "tie".to_string(),
        _ if left.filled() != 0 => "?".to_string(),
        _ => text,
    }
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
    assert_eq!(verb("sing", &["3PL.S", "PST"]), "they sang");
    assert_eq!(verb("sing", &["3SG.7", "PST"]), "he/she sang");
    assert_eq!(verb("sing", &["3PL.8", "PST"]), "they sang");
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
    assert_eq!(noun(&["1", "PL"]), "our plank");
    assert_eq!(noun(&["3", "PL"]), "their plank");
    assert_eq!(noun(&["1SG", "PL"]), "my planks");
    assert_eq!(noun(&["POSS.3PL", "PL"]), "their planks");
    assert_eq!(noun(&["GEN"]), "of plank");
    assert_eq!(noun(&["1PL.POSS", "LOC"]), "in our plank");
    assert_eq!(noun(&["POSS"]), "plank's");
    assert_eq!(noun(&["NOM"]), "plank");
    assert_eq!(noun(&["PST"]), "?");
    assert_eq!(say(HeadKind::Noun, "planks", &["PL"]), "planks");
}

#[test]
fn modal_verbs_do_not_take_regular_inflection() {
    assert_eq!(verb("can", &["1SG", "PST"]), "I could");
    assert_eq!(verb("can", &["3SG"]), "he/she can");
    assert_eq!(verb("may", &["1SG", "PST"]), "I might");
    assert_eq!(verb("may", &["3SG"]), "he/she may");
    assert_eq!(verb("must", &["1SG", "PST"]), "I must");
    assert_eq!(verb("must", &["3SG"]), "he/she must");
    assert_eq!(verb("shall", &["1SG", "PST"]), "I should");
    assert_eq!(verb("will", &["1SG", "PST"]), "I would");
    assert_eq!(verb("would", &["3SG", "PST"]), "he/she would");
    assert_eq!(verb("could", &["3SG", "PST"]), "he/she could");
    assert_eq!(verb("should", &["3SG", "PST"]), "he/she should");
    assert_eq!(verb("might", &["3SG", "PST"]), "he/she might");
    assert_eq!(verb("ought", &["3SG", "PST"]), "he/she ought");
    // Homograph nouns keep normal pluralization.
    assert_eq!(say(HeadKind::Noun, "can", &["PL"]), "cans");
    assert_eq!(say(HeadKind::Noun, "will", &["PL"]), "wills");
}

#[test]
fn not_verb_glosses_use_do_support_instead_of_inflecting_not() {
    assert_eq!(verb("not know", &["1SG", "PST"]), "I did not know");
    assert_eq!(verb("not know", &["3SG"]), "he/she does not know");
    assert_eq!(verb("not know", &["1SG", "FUT"]), "I will not know");
    assert_eq!(verb("not sing", &["1SG", "PRF"]), "I have not sung");
    assert_eq!(verb("not know", &["IMP"]), "do not know");
    assert_eq!(verb("not know", &["INF"]), "not to know");
    assert_eq!(verb("not know", &["2SG", "PST", "Q"]), "did you not know?");
    assert_eq!(
        verb("not know", &["1SG", "PST", "NEG"]),
        "I did not not know"
    );
    assert_eq!(verb("not be big", &["3SG"]), "he/she is not big");
}

#[test]
fn plus_separator_and_mixed_case_tags_respect_english_word_guard() {
    let noun = |labels: &[&str]| say(HeadKind::Noun, "plank", labels);
    assert_eq!(noun(&["Sg+Nom"]), "plank");
    assert_eq!(noun(&["Pl+Com"]), "with planks");
    assert_eq!(noun(&["Com+Sg"]), "with plank");
    assert_eq!(noun(&["Sg+All"]), "to plank");
    assert_eq!(noun(&["com.pl"]), "?");
    assert_eq!(noun(&["Com"]), "?");
    assert_eq!(noun(&["All"]), "?");
}

#[test]
fn meaning_of_pos_separates_verbal_poss_and_loc_pass() {
    use crate::meaning::Pos;
    assert!(Meaning::of_pos("POSS", Some(Pos::Verb)).is_none());
    assert!(Meaning::of_pos("3SG.POSS", Some(Pos::Verb)).is_none());
    assert!(Meaning::of_pos("LOC.PASS", Some(Pos::Verb)).is_none());
    assert!(Meaning::of_pos("PASS", Some(Pos::Verb)).is_some());
    assert!(Meaning::of_pos("POSS", Some(Pos::Noun)).is_some());
    assert!(Meaning::of_pos("LOC", Some(Pos::Noun)).is_some());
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
fn one_gloss_may_say_who_and_whom() {
    for label in ["3SG.A.3PL.O", "3SG.SBJ.3PL.OBJ", "SBJ.3SG.OBJ.3PL"] {
        assert_eq!(verb("see", &[label]), "he/she sees them", "{label}");
    }
    assert_eq!(verb("see", &["1SG.3SG.O"]), "I see him/her");
    assert_eq!(verb("see", &["1SG.3SG"]), "tie");
    assert_eq!(verb("see", &["3SG.3SG"]), "tie");
    assert_eq!(verb("see", &["1SG.PL.SG"]), "tie");
}

#[test]
fn a_gender_belongs_to_the_person_it_is_written_with() {
    assert_eq!(verb("see", &["3SG", "3SG.F.OBJ"]), "he/she sees her");
    assert_eq!(verb("see", &["3SG.M", "3SG.F.OBJ"]), "he sees her");
    assert_eq!(say(HeadKind::Noun, "plank", &["3SG", "F"]), "?");
}

#[test]
fn a_number_is_a_person_only_as_the_standard_writes_it() {
    for label in ["CL.1", "CL-2", "CL 1", "CL1", "NC.1", "1+2", "4SG", "3M"] {
        assert_eq!(verb("sing", &[label, "PST"]), "?", "{label}");
    }
    assert_eq!(verb("see", &["1PL.INCL"]), "we (incl.) see");
    assert_eq!(verb("see", &["1DU.INCL"]), "we (two) (incl.) see");
}

#[test]
fn a_lower_case_english_word_is_no_label() {
    for label in [
        "all", "pass", "n", "ins", "com", "cont", "comp", "abs", "perf",
    ] {
        assert_eq!(say(HeadKind::Noun, "plank", &[label]), "?", "{label}");
    }
}

#[test]
fn a_combination_without_a_pattern_is_not_shortened() {
    let cases: &[&[&str]] = &[
        &["IMP", "PST"],
        &["INF", "FUT"],
        &["SBJV", "FUT"],
        &["PST", "HAB", "COND"],
        &["FUT", "HAB"],
        &["1SG", "IMP"],
        &["1SG", "IMP", "NEG"],
        &["3SG", "IMP", "NEG"],
        &["2SG", "PST", "HAB", "Q"],
        &["2SG", "PST", "NEG", "Q"],
        &["2SG", "COND", "Q"],
        &["IMP", "Q"],
        &["PST", "Q"],
        &["NEG"],
        &["PL"],
        &["INCL"],
        &["PST", "OBJ"],
        &["PST", "M"],
        &["1SG", "PASS", "3PL.O"],
        &["3PL.O", "REFL"],
        &["POSS"],
    ];
    for labels in cases {
        assert_eq!(verb("see", labels), "?", "{labels:?}");
    }
    assert_eq!(verb("be big", &["NEG", "PST"]), "?");
    assert_eq!(say(HeadKind::Noun, "plank", &["1SG", "POSS.3PL"]), "tie");
    assert_eq!(say(HeadKind::Adjective, "tall", &["PL"]), "?");
}

#[test]
fn a_be_question_moves_only_be() {
    assert_eq!(verb("be big", &["3SG", "Q"]), "is he/she big?");
    assert_eq!(verb("be big", &["2SG", "PST", "Q"]), "were you big?");
    assert_eq!(verb("be big", &["1PL", "FUT", "Q"]), "will we be big?");
}

#[test]
fn an_imperative_says_more_than_one() {
    assert_eq!(verb("sing", &["2DU", "IMP"]), "sing (two)");
    assert_eq!(verb("sing", &["2PL", "IMP"]), "sing (pl)");
    assert_eq!(verb("be big", &["IMP", "NEG"]), "do not be big");
}

#[test]
fn a_noun_plural_asks_the_exceptions_before_the_look_of_the_word() {
    let rows = vec![("gas".to_string(), Form::Plural, "gases".to_string())];
    let meaning = Meaning::of("PL").unwrap_or_default();
    assert_eq!(
        compose(meaning, "gas", HeadKind::Noun, &Exceptions::new(rows)).as_deref(),
        Some("gases")
    );
    assert_ne!(say(HeadKind::Noun, "lens", &["PL"]), "lens");
    assert_eq!(say(HeadKind::Noun, "plank", &["PL", "POSS"]), "planks'");
}

#[test]
fn an_object_follows_the_head_word_of_its_verb() {
    let cases = [
        ("see", "I see them"),
        ("put to bed", "I put them to bed"),
        ("bring up", "I bring them up"),
        ("cause trouble", "I cause them trouble"),
        ("look at", "I look at them"),
        ("take care of", "I take care of them"),
        ("move in", "I move in them"),
        ("call on", "I call on them"),
        ("watch over", "I watch over them"),
        ("Put to bed", "I Put them to bed"),
        ("be angry with", "I am angry with them"),
    ];
    for (gloss, text) in cases {
        assert_eq!(verb(gloss, &["1SG", "3PL.O"]), text, "{gloss}");
    }
    // A remark in parentheses is gone before a phrase is made.
    let cleaned = clean("put to bed (at night)");
    assert_eq!(verb(&cleaned, &["1SG", "3PL.O"]), "I put them to bed");
    assert_eq!(verb("be big", &["1SG", "3PL.O"]), "?");
    assert_eq!(
        verb("put to bed", &["3PL", "REFL"]),
        "they put themselves to bed"
    );
    assert_eq!(
        verb("look at", &["2SG", "1SG.OBJ", "Q"]),
        "do you look at me?"
    );
    assert_eq!(verb("bring up", &["IMP", "1SG.OBJ"]), "bring me up");
}

#[test]
fn a_gender_that_english_does_not_mark_does_not_block_the_phrase() {
    assert_eq!(verb("sing", &["3PL.F", "PST"]), "they sang");
    assert_eq!(verb("sing", &["2SG.F", "PST"]), "you sang");
    assert_eq!(verb("sing", &["1SG.F", "PST"]), "I sang");
    assert_eq!(verb("sing", &["2SG.F", "IMP"]), "sing");
    assert_eq!(verb("see", &["1SG", "3PL.M.OBJ"]), "I see them");
    assert_eq!(say(HeadKind::Noun, "plank", &["2SG.F.POSS"]), "your plank");
    assert_eq!(verb("sing", &["3SG.F", "PST"]), "she sang");
    assert_eq!(verb("sing", &["3SG.F.M"]), "tie");
    assert_eq!(verb("sing", &["3PL.F", "3PL.M"]), "tie");
}

#[test]
fn a_long_adjective_compares_with_more_and_most() {
    let adjective = |labels: &[&str]| say(HeadKind::Adjective, "beautiful", labels);
    assert_eq!(adjective(&["CMPR"]), "more beautiful");
    assert_eq!(adjective(&["SUPL"]), "most beautiful");
}

#[test]
fn a_capitalised_be_is_be() {
    assert_eq!(verb("Be big", &["3SG", "Q"]), "is he/she big?");
}

#[test]
fn a_role_letter_before_its_person_gives_it_that_role() {
    assert_eq!(verb("see", &["O.3SG"]), "see him/her");
    assert_eq!(verb("sing", &["O.3PL", "PST"]), "sang them");
    assert_eq!(verb("see", &["S.1SG.O.3SG"]), "I see him/her");
    assert_eq!(verb("see", &["A.3SG.3PL.O"]), "he/she sees them");
    for label in ["O.3SG.A", "A.3SG.A", "3SG.O.3PL", "3SG.PST.A"] {
        assert_eq!(verb("see", &[label]), "?", "{label}");
    }
}

#[test]
fn a_lone_letter_is_a_class_only_beside_a_number_on_a_noun() {
    for label in ["3PL.B", "3SG.R", "1SG.B.PST"] {
        assert_eq!(verb("sing", &[label]), "?", "{label}");
    }
    assert_eq!(verb("sing", &["B.PL"]), "?");
    assert_eq!(say(HeadKind::Noun, "plank", &["B.PL"]), "planks");
    assert_eq!(say(HeadKind::Noun, "plank", &["B"]), "?");
}

#[test]
fn a_case_or_a_subject_role_is_not_dropped_from_a_word_that_cannot_say_it() {
    assert_eq!(verb("see", &["3SG.ACC"]), "?");
    assert_eq!(say(HeadKind::Noun, "plank", &["ACC"]), "plank");
    assert_eq!(say(HeadKind::Noun, "plank", &["3SG.SBJ"]), "?");
    assert_eq!(say(HeadKind::Noun, "plank", &["All"]), "?");
}

#[test]
fn the_same_person_on_two_affixes_without_a_role_is_a_tie() {
    assert_eq!(verb("see", &["3SG", "3SG"]), "tie");
    assert_eq!(verb("see", &["3SG", "3SG.SBJ"]), "tie");
    assert_eq!(verb("see", &["3SG.SBJ", "3SG.SBJ"]), "he/she sees");
}

/// Every part of a label that the reader knows, with two it does not: a class letter and number.
const PARTS: &[&str] = &[
    "1", "2", "3", "1SG", "1PL", "2SG", "2PL", "3SG", "3PL", "3DU", "SG", "PL", "DU", "INCL",
    "EXCL", "M", "F", "N", "Q", "POSS", "SBJ", "SUBJ", "OBJ", "S", "A", "O", "P", "PST", "PRS",
    "PRES", "NPST", "FUT", "PRF", "PERF", "PROG", "IPFV", "CONT", "HAB", "PFV", "IMP", "SBJV",
    "SJV", "COND", "INF", "NEG", "PASS", "REFL", "LOC", "DAT", "INS", "INST", "COM", "ABL", "ALL",
    "GEN", "CMPR", "CMPV", "COMP", "SUPL", "SPRL", "NOM", "ACC", "ERG", "ABS", "VOC", "IND",
    "DECL", "B", "7",
];

/// The one list of what a composed phrase may leave unwritten: `part`, beside `other`.
fn silent(kind: HeadKind, part: &str, other: &str) -> bool {
    let noun = kind == HeadKind::Noun;
    let person = other.starts_with(['1', '2', '3']);
    let numeral = part.len() == 1 && part.starts_with(|c: char| c.is_ascii_digit());
    // Both give one value, so one of them adds nothing: PERF beside PRF, PL beside 3PL.
    let repeated = other.ends_with(part) && matches!(part, "SG" | "PL" | "DU")
        || !part.starts_with(['1', '2', '3'])
            && matches!(
                (Meaning::of(part), Meaning::of(other)),
                (Some(part), Some(other)) if other.says(&part)
            );
    // A number right after a third person, or beside a number on a noun, is a noun class.
    let classed = numeral
        && (other.starts_with('3') || noun && matches!(other, "SG" | "PL" | "DU"))
        || other == "3" && part.starts_with('3');
    repeated
        || classed
        || match part {
            // English leaves one of a number and the present unmarked; the indicative has no word.
            "SG" | "PRS" | "PRES" | "NPST" | "IND" | "DECL" => true,
            // A command is the plain verb, and the person commanded is "you".
            "IMP" => !noun,
            "2" | "2SG" => other == "IMP",
            "PST" => other == "PFV",
            "PFV" => other == "PST",
            // A person without a role is the subject, or on a noun the owner.
            "SBJ" | "SUBJ" | "S" | "A" if person => !noun,
            "POSS" => noun && person,
            // Only "he", "she" and "it" mark a gender; beside a number on a noun it is a class.
            "M" | "F" | "N" => !matches!(other, "3" | "3SG"),
            // A noun's class and its unmarked cases.
            "S" | "A" | "O" | "P" | "B" | "NOM" | "ACC" | "ERG" | "ABS" | "VOC" => noun,
            _ => false,
        }
}

#[test]
fn every_part_of_a_label_is_said_or_reported() {
    let none = Exceptions::default();
    let mut dropped = Vec::new();
    for (kind, gloss) in [(HeadKind::Verb, "see"), (HeadKind::Noun, "plank")] {
        let said = |labels: &[&str]| {
            let mut meaning = Meaning::default();
            for label in labels {
                meaning.add(&Meaning::of(label)?);
            }
            compose(meaning, gloss, kind, &none)
        };
        let bare = said(&[]);
        for a in PARTS {
            for b in PARTS {
                let joined = format!("{a}.{b}");
                for labels in [vec![joined.as_str()], vec![*a, *b]] {
                    let Some(text) = said(&labels) else { continue };
                    for (part, other) in [(a, b), (b, a)] {
                        let without = said(&[other]);
                        // Beside a part that says nothing alone, the text must still show this one.
                        let lost = without.as_ref() == Some(&text)
                            || without.is_none() && bare.as_ref() == Some(&text);
                        if lost && !silent(kind, part, other) {
                            dropped.push(format!("{gloss} {labels:?} drops {part}: {text}"));
                        }
                    }
                }
            }
        }
    }
    let first: Vec<&String> = dropped.iter().take(60).collect();
    assert!(dropped.is_empty(), "{} dropped: {first:#?}", dropped.len());
}

/// Every slot with every value it can hold.
fn all_values() -> Vec<(usize, u8)> {
    let mut all = Vec::new();
    let mut of = |at: usize, count: u8| all.extend((1..=count).map(|value| (at, value)));
    for base in [slot::WHO, slot::WHOM, slot::OWNER] {
        of(base + slot::PERSON, 3);
        of(base + slot::NUMBER, 3);
        of(base + slot::GENDER, 3);
        of(base + slot::CLUSIVITY, 2);
    }
    let rest = [3, 2, 3, 4, 4, 1, 2, 1, 6, 2, 1];
    for (at, count) in (slot::LOOSE_NUMBER..slot::COUNT).zip(rest) {
        of(at, count);
    }
    all
}

/// The values that English says by writing nothing.
fn unmarked(kind: HeadKind, set: &[(usize, u8)], at: usize, value: u8) -> bool {
    let has = |at, value| set.contains(&(at, value));
    let number = at == slot::LOOSE_NUMBER || at < slot::LOOSE_NUMBER && at % 4 == slot::NUMBER;
    if at < slot::LOOSE_NUMBER && at % 4 == slot::GENDER {
        // Only "he", "she" and "it" mark a gender. On a noun WHO and OWNER are one person.
        let base = at - slot::GENDER;
        let (other, number) = match (kind, base) {
            (HeadKind::Noun, slot::WHO) => (slot::OWNER, slot::OWNER + slot::NUMBER),
            (HeadKind::Noun, slot::OWNER) => (slot::WHO, slot::WHO + slot::NUMBER),
            (_, slot::WHO) => (base, slot::LOOSE_NUMBER),
            _ => (base, base + slot::NUMBER),
        };
        let third = has(base + slot::PERSON, 3) || has(other + slot::PERSON, 3);
        let loose =
            kind == HeadKind::Noun && base == slot::OWNER && !has(base + slot::NUMBER, m::SINGULAR);
        let plural = [base + slot::NUMBER, number]
            .into_iter()
            .chain(loose.then_some(slot::LOOSE_NUMBER))
            .any(|n| has(n, m::PLURAL) || has(n, m::DUAL));
        return !third || plural;
    }
    match at {
        _ if number => value == m::SINGULAR,
        slot::TENSE => value == m::PRESENT || value == m::PAST && has(slot::ASPECT, m::PERFECTIVE),
        slot::ASPECT => value == m::PERFECTIVE && has(slot::TENSE, m::PAST),
        // An English command is the plain verb, and the person commanded is "you".
        slot::MOOD => value == m::IMPERATIVE,
        _ => at == slot::WHO + slot::PERSON && value == 2 && has(slot::MOOD, m::IMPERATIVE),
    }
}

/// Whether another affix gives the same value to the same place, so that one of them adds nothing.
fn twice(kind: HeadKind, set: &[(usize, u8)], at: usize, value: u8) -> bool {
    let mut pairs = Vec::new();
    if kind == HeadKind::Verb {
        pairs.push((slot::LOOSE_NUMBER, slot::WHO + slot::NUMBER));
        pairs.push((slot::LOOSE_CLUSIVITY, slot::WHO + slot::CLUSIVITY));
    } else {
        pairs.extend((0..4).map(|n| (slot::WHO + n, slot::OWNER + n)));
        pairs.push((slot::LOOSE_CLUSIVITY, slot::OWNER + slot::CLUSIVITY));
        pairs.push((slot::LOOSE_CLUSIVITY, slot::WHO + slot::CLUSIVITY));
    }
    let other = |a, b| at == a && set.contains(&(b, value));
    pairs.iter().any(|&(a, b)| other(a, b) || other(b, a))
}

#[test]
fn every_value_is_said_or_left_over() {
    let all = all_values();
    let glosses = [
        (HeadKind::Verb, "see"),
        (HeadKind::Verb, "be big"),
        (HeadKind::Noun, "plank"),
        (HeadKind::Adjective, "tall"),
    ];
    let none = Exceptions::default();
    for (kind, gloss) in glosses {
        let said = |set: &[(usize, u8)]| compose(Meaning::from_slots(set), gloss, kind, &none);
        let check = |set: &[(usize, u8)]| {
            let Some(text) = said(set) else { return };
            for (i, &(at, value)) in set.iter().enumerate() {
                if unmarked(kind, set, at, value) || twice(kind, set, at, value) {
                    continue;
                }
                let mut without = set.to_vec();
                without.remove(i);
                assert_ne!(
                    said(&without).as_ref(),
                    Some(&text),
                    "{gloss}: {set:?} drops {at}={value}"
                );
                for &(_, other) in all.iter().filter(|v| v.0 == at && v.1 != value) {
                    if unmarked(kind, set, at, other) {
                        continue;
                    }
                    let mut changed = set.to_vec();
                    changed[i] = (at, other);
                    // Cases that English writes with one preposition.
                    let same = at == slot::CASE
                        && [value, other]
                            .iter()
                            .all(|v| [m::DATIVE, m::ALLATIVE].contains(v));
                    assert!(
                        same || said(&changed).as_ref() != Some(&text),
                        "{gloss}: {set:?} says {at}={value} and {other} alike"
                    );
                }
            }
        };
        for (i, &a) in all.iter().enumerate() {
            check(&[a]);
            for (j, &b) in all.iter().enumerate().skip(i + 1) {
                if a.0 == b.0 {
                    continue;
                }
                check(&[a, b]);
                for &c in all.iter().skip(j + 1).filter(|c| c.0 != a.0 && c.0 != b.0) {
                    check(&[a, b, c]);
                }
            }
        }
    }
}

#[test]
fn the_meaning_module_names_no_english_word() {
    let source = include_str!("meaning.rs");
    for path in ["use ", "crate::", "super::"] {
        let found = source.lines().find(|l| l.trim_start().starts_with(path));
        assert_eq!(found, None);
        assert!(path == "use " || !source.contains(path), "{path}");
    }
}
