//! Labels to `SemOp`s, and `MeaningNode` to English directly through the node pipeline.

use pg_grammar_model::sem_op::{SemOp, SemOpSource};

use crate::gloss::clean;
use crate::label_ops::parse_label;
use crate::meaning_node::{
    GlossLookup, LexHead, MsaPosTransition, NodeBuildInput, NodePieceInput, PosCat, RealizationTier,
};
use crate::node_builder::build_meaning_node;
use crate::realize::realize_node;
use crate::word_forms::{Exceptions, Form, HeadKind};
use crate::Kind;

struct SingleGloss<'a>(&'a str);

impl GlossLookup for SingleGloss<'_> {
    fn gloss_of(&self, _head: &LexHead) -> Option<String> {
        Some(self.0.to_string())
    }
}

fn pos_cat(kind: HeadKind) -> PosCat {
    match kind {
        HeadKind::Verb => PosCat::Verb,
        HeadKind::Noun => PosCat::Noun,
        HeadKind::Adjective => PosCat::Adjective,
    }
}

fn compose(kind: HeadKind, gloss: &str, labels: &[&str], e: &Exceptions) -> String {
    let head_pos = pos_cat(kind);
    let mut pieces = Vec::new();
    for (i, label) in labels.iter().enumerate() {
        let Some(ops) = parse_label(label, Some(head_pos)) else {
            return "?".to_string();
        };
        pieces.push(NodePieceInput {
            place: i + 1,
            entry: format!("a{i}"),
            msa: format!("m{i}"),
            kind: Kind::Inflectional,
            position: None,
            ops,
            sem_source: SemOpSource::StdTag,
            ambiguous: false,
            pos_transition: MsaPosTransition::default(),
            is_circumfix_pair_secondary: false,
        });
    }
    let built = build_meaning_node(&NodeBuildInput {
        head: LexHead {
            entry: "stem".to_string(),
            msa: Some("mstem".to_string()),
            sense_id: None,
            complex_form_id: None,
            is_proper_name: false,
            root_key: None,
        },
        head_pos,
        pieces,
    });
    if !built.conflicts.is_empty() {
        let cat_mismatch = built
            .conflicts
            .iter()
            .all(|c| c.kind == crate::meaning_node::ConflictKind::CategoryMismatch);
        return if cat_mismatch { "?" } else { "tie" }.to_string();
    }
    if !built.unsupported_pieces.is_empty() || !built.deriv_depth_exceeded.is_empty() {
        return "?".to_string();
    }
    let realized = realize_node(&built.node, &SingleGloss(gloss), e);
    if realized.tier == RealizationTier::Tier3Fallback || !realized.unconsumed.is_empty() {
        return "?".to_string();
    }
    realized.text
}

fn say(kind: HeadKind, gloss: &str, labels: &[&str]) -> String {
    let irregular = |form, said: &str| ("sing".to_string(), form, said.to_string());
    let exceptions = Exceptions::new(vec![
        irregular(Form::Past, "sang"),
        irregular(Form::PastParticiple, "sung"),
    ]);
    compose(kind, gloss, labels, &exceptions)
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
    assert_eq!(noun(&["1", "PL"]), "my planks");
    assert_eq!(noun(&["3", "PL"]), "his/her planks");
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
fn parse_label_separates_verbal_poss_and_loc_pass() {
    assert!(parse_label("POSS", Some(PosCat::Verb)).is_none());
    assert!(parse_label("3SG.POSS", Some(PosCat::Verb)).is_none());
    assert!(parse_label("LOC.PASS", Some(PosCat::Verb)).is_none());
    assert!(parse_label("PASS", Some(PosCat::Verb)).is_some());
    assert!(parse_label("POSS", Some(PosCat::Noun)).is_some());
    assert!(parse_label("LOC", Some(PosCat::Noun)).is_some());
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
    assert_eq!(
        compose(HeadKind::Noun, "gas", &["PL"], &Exceptions::new(rows)),
        "gases"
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
fn matching_person_on_two_affixes_is_extended_exponence() {
    assert_eq!(verb("see", &["3SG", "3SG"]), "he/she sees");
    assert_eq!(verb("see", &["3SG", "3SG.SBJ"]), "he/she sees");
    assert_eq!(verb("see", &["3SG.SBJ", "3SG.SBJ"]), "he/she sees");
}

#[test]
fn displaced_conflicting_features_preserve_resolved_role_and_tie() {
    assert_eq!(say(HeadKind::Noun, "plank", &["3SG.M.F.POSS"]), "tie");
    assert_eq!(verb("see", &["2SG", "1SG.OBJ.PL"]), "tie");
    assert_eq!(verb("see", &["1PL.INCL", "1PL.OBJ.INCL.EXCL"]), "tie");
}

#[test]
fn a_case_or_a_subject_role_is_not_dropped_from_a_word_that_cannot_say_it() {
    assert_eq!(verb("see", &["3SG.ACC"]), "?");
    assert_eq!(say(HeadKind::Noun, "plank", &["ACC"]), "plank");
    assert_eq!(say(HeadKind::Noun, "plank", &["3SG.SBJ"]), "?");
    assert_eq!(say(HeadKind::Noun, "plank", &["All"]), "?");
}

const PARTS: &[&str] = &[
    "1", "2", "3", "1SG", "1PL", "2SG", "2PL", "3SG", "3PL", "3DU", "SG", "PL", "DU", "INCL",
    "EXCL", "M", "F", "N", "Q", "POSS", "SBJ", "SUBJ", "OBJ", "S", "A", "O", "P", "PST", "PRS",
    "PRES", "NPST", "FUT", "PRF", "PERF", "PROG", "IPFV", "CONT", "HAB", "PFV", "IMP", "SBJV",
    "SJV", "COND", "INF", "NEG", "PASS", "REFL", "LOC", "DAT", "INS", "INST", "COM", "ABL", "ALL",
    "GEN", "CMPR", "CMPV", "COMP", "SUPL", "SPRL", "NOM", "ACC", "ERG", "ABS", "VOC", "IND",
    "DECL", "B", "7",
];

fn silent_part(kind: HeadKind, part: &str, other: &str) -> bool {
    let noun = kind == HeadKind::Noun;
    let person = other.starts_with(['1', '2', '3']);
    let numeral = part.len() == 1 && part.starts_with(|c: char| c.is_ascii_digit());
    let repeated = other.ends_with(part) && matches!(part, "SG" | "PL" | "DU")
        || !part.starts_with(['1', '2', '3'])
            && matches!(
                (parse_label(part, Some(pos_cat(kind))), parse_label(other, Some(pos_cat(kind)))),
                (Some(a), Some(b)) if a.iter().all(|op| b.contains(op))
            );
    let classed = numeral
        && (other.starts_with('3') || noun && matches!(other, "SG" | "PL" | "DU"))
        || other == "3" && part.starts_with('3');
    repeated
        || classed
        || part == other
        || match part {
            "SG" | "PRS" | "PRES" | "NPST" | "IND" | "DECL" => true,
            "IMP" => !noun,
            "2" | "2SG" => other == "IMP" || (!noun && other == "INF"),
            "PST" => other == "PFV",
            "PFV" => other == "PST" || (!noun && matches!(other, "PRS" | "PRES" | "NPST" | "FUT")),
            "SBJ" | "SUBJ" | "S" | "A" if person => !noun,
            "POSS" => noun && person,
            "M" | "F" | "N" => !matches!(other, "3" | "3SG"),
            "S" | "A" | "O" | "P" | "B" | "NOM" | "ACC" | "ERG" | "ABS" | "VOC" => noun,
            // Pre-existing `realize.rs` omissions guarded here so any new silent drop fails immediately.
            "INCL" | "EXCL" => noun && !matches!(other, "1PL" | "1DU"),
            "FUT" if matches!(other, "SBJV" | "SJV" | "COND") => !noun,
            _ if part.starts_with(['1', '2', '3']) && other == "INF" => !noun,
            _ => false,
        }
}

#[test]
fn every_part_of_a_label_is_said_or_reported() {
    let none = Exceptions::default();
    let mut dropped = Vec::new();
    for (kind, gloss) in [(HeadKind::Verb, "see"), (HeadKind::Noun, "plank")] {
        let said = |labels: &[&str]| {
            let text = compose(kind, gloss, labels, &none);
            (text != "?" && text != "tie").then_some(text)
        };
        let bare = said(&[]);
        for a in PARTS {
            for b in PARTS {
                let joined = format!("{a}.{b}");
                for labels in [vec![joined.as_str()], vec![*a, *b]] {
                    let Some(text) = said(&labels) else { continue };
                    for (part, other) in [(a, b), (b, a)] {
                        let without = said(&[other]);
                        let lost = without.as_ref() == Some(&text)
                            || without.is_none() && bare.as_ref() == Some(&text);
                        if lost && !silent_part(kind, part, other) {
                            // Cross-piece matching person (e.g. 3SG + 3SG.SBJ) is extended exponence.
                            let same_person = part.starts_with(['1', '2', '3'])
                                && other.starts_with(['1', '2', '3'])
                                && part.as_bytes()[0] == other.as_bytes()[0];
                            if !same_person {
                                dropped.push(format!("{gloss} {labels:?} drops {part}: {text}"));
                            }
                        }
                    }
                }
            }
        }
    }
    let first: Vec<&String> = dropped.iter().take(40).collect();
    assert!(dropped.is_empty(), "{} dropped: {first:#?}", dropped.len());
}

#[test]
fn every_value_is_said_or_left_over() {
    use pg_grammar_model::sem_op::{
        SemAspect, SemCase, SemClusivity, SemDegree, SemGender, SemMood, SemNumber, SemPerson,
        SemRole, SemTense, SemVoiceFocus,
    };
    let none = Exceptions::default();
    let run = |kind: HeadKind, gloss: &str, ops: &[SemOp]| -> Option<String> {
        let head_pos = pos_cat(kind);
        let built = build_meaning_node(&NodeBuildInput {
            head: LexHead {
                entry: "stem".to_string(),
                msa: Some("mstem".to_string()),
                sense_id: None,
                complex_form_id: None,
                is_proper_name: false,
                root_key: None,
            },
            head_pos,
            pieces: vec![NodePieceInput {
                place: 1,
                entry: "a1".to_string(),
                msa: "m1".to_string(),
                kind: Kind::Inflectional,
                position: None,
                ops: ops.to_vec(),
                sem_source: SemOpSource::FwCatalogId,
                ambiguous: false,
                pos_transition: MsaPosTransition::default(),
                is_circumfix_pair_secondary: false,
            }],
        });
        if !built.conflicts.is_empty() || !built.unsupported_pieces.is_empty() {
            return None;
        }
        let res = realize_node(&built.node, &SingleGloss(gloss), &none);
        (res.tier != RealizationTier::Tier3Fallback && res.unconsumed.is_empty())
            .then_some(res.text)
    };
    // Every distinct value changes the output relative to the bare stem unless explicitly unmarked.
    let verb_checked: Vec<SemOp> = vec![
        SemOp::Person {
            role: SemRole::Who,
            value: SemPerson::First,
        },
        SemOp::Person {
            role: SemRole::Who,
            value: SemPerson::Second,
        },
        SemOp::Person {
            role: SemRole::Who,
            value: SemPerson::Third,
        },
        SemOp::Person {
            role: SemRole::Whom,
            value: SemPerson::First,
        },
        SemOp::Tense {
            value: SemTense::Past,
        },
        SemOp::Tense {
            value: SemTense::Future,
        },
        SemOp::Aspect {
            value: SemAspect::Perfect,
        },
        SemOp::Aspect {
            value: SemAspect::Progressive,
        },
        SemOp::Aspect {
            value: SemAspect::Habitual,
        },
        SemOp::Aspect {
            value: SemAspect::Perfective,
        },
        SemOp::Mood {
            value: SemMood::Subjunctive,
        },
        SemOp::Mood {
            value: SemMood::Conditional,
        },
        SemOp::Deriv {
            value: pg_grammar_model::sem_op::SemDerivOp::Inf,
        },
        SemOp::Voice {
            value: SemVoiceFocus::Passive,
        },
        SemOp::Voice {
            value: SemVoiceFocus::Reflexive,
        },
    ];
    let bare_verb = run(HeadKind::Verb, "see", &[]).expect("bare verb");
    for op in &verb_checked {
        let out = run(HeadKind::Verb, "see", std::slice::from_ref(op));
        assert_ne!(
            out.as_deref(),
            Some(bare_verb.as_str()),
            "verb dropped {op:?}"
        );
    }
    let noun_checked: Vec<SemOp> = vec![
        SemOp::LooseNumber {
            value: SemNumber::Plural,
        },
        SemOp::LooseNumber {
            value: SemNumber::Dual,
        },
        SemOp::Person {
            role: SemRole::Owner,
            value: SemPerson::First,
        },
        SemOp::Case {
            value: SemCase::Locative,
        },
        SemOp::Case {
            value: SemCase::Dative,
        },
        SemOp::Case {
            value: SemCase::Instrumental,
        },
        SemOp::Case {
            value: SemCase::Ablative,
        },
        SemOp::Case {
            value: SemCase::Allative,
        },
        SemOp::Case {
            value: SemCase::Genitive,
        },
        SemOp::Case {
            value: SemCase::Possessive,
        },
    ];
    let bare_noun = run(HeadKind::Noun, "plank", &[]).expect("bare noun");
    for op in &noun_checked {
        let out = run(HeadKind::Noun, "plank", std::slice::from_ref(op));
        assert_ne!(
            out.as_deref(),
            Some(bare_noun.as_str()),
            "noun dropped {op:?}"
        );
    }
    // Check gender/clusivity when paired with a compatible person/number.
    let g_base = run(
        HeadKind::Verb,
        "see",
        &[SemOp::Person {
            role: SemRole::Who,
            value: SemPerson::Third,
        }],
    );
    for g in [SemGender::Masculine, SemGender::Feminine, SemGender::Neuter] {
        let out = run(
            HeadKind::Verb,
            "see",
            &[
                SemOp::Person {
                    role: SemRole::Who,
                    value: SemPerson::Third,
                },
                SemOp::Gender {
                    role: SemRole::Who,
                    value: g,
                },
            ],
        );
        assert_ne!(out, g_base, "dropped gender {g:?}");
    }
    let c_base = run(
        HeadKind::Verb,
        "see",
        &[
            SemOp::Person {
                role: SemRole::Who,
                value: SemPerson::First,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: SemNumber::Plural,
            },
        ],
    );
    for c in [SemClusivity::Inclusive, SemClusivity::Exclusive] {
        let out = run(
            HeadKind::Verb,
            "see",
            &[
                SemOp::Person {
                    role: SemRole::Who,
                    value: SemPerson::First,
                },
                SemOp::Number {
                    role: SemRole::Who,
                    value: SemNumber::Plural,
                },
                SemOp::Clusivity {
                    role: SemRole::Who,
                    value: c,
                },
            ],
        );
        assert_ne!(out, c_base, "dropped clusivity {c:?}");
    }
    // Adjective degree values change the output.
    let bare_adj = run(HeadKind::Adjective, "tall", &[]).expect("bare adj");
    for d in [SemDegree::Comparative, SemDegree::Superlative] {
        let out = run(HeadKind::Adjective, "tall", &[SemOp::Degree { value: d }]);
        assert_ne!(out.as_deref(), Some(bare_adj.as_str()), "adj dropped {d:?}");
    }
}

#[test]
fn parse_label_emits_sem_ops_directly() {
    let ops = parse_label("1PL.INCL", Some(PosCat::Verb)).expect("parses");
    assert!(ops.iter().any(|op| matches!(op, SemOp::Person { .. })));
    assert!(ops.iter().any(|op| matches!(op, SemOp::Clusivity { .. })));
}
