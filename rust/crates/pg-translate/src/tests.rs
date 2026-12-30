//! The matching and ordering rules over an invented lexicon: entry `x` has MSA `mx` and sense `sx`.

use std::collections::BTreeMap;

use super::*;
use crate::word_forms::HeadKind;

fn entry(id: &str, glosses: &[&str], complex_forms: &[&[&str]]) -> (String, LexEntry) {
    let senses = glosses
        .iter()
        .enumerate()
        .map(|(n, gloss)| Sense {
            id: match n {
                0 => format!("s{id}"),
                _ => format!("s{id}{n}"),
            },
            msa: Some(format!("m{id}")),
            gloss: gloss.to_string(),
        })
        .collect();
    let complex_forms = complex_forms
        .iter()
        .map(|link| link.iter().map(|c| c.to_string()).collect())
        .collect();
    let entry = LexEntry {
        msas: vec![format!("m{id}")],
        senses,
        complex_forms,
        heads: Vec::new(),
    };
    (id.to_string(), entry)
}

/// The simple entries every test has, with `more` added.
fn lexicon(more: Vec<(String, LexEntry)>) -> Lexicon {
    let simple = [
        ("hit", "hit"),
        ("cry", "cry"),
        ("recp", "RECP"),
        ("caus", "CAUS"),
        ("appl", "APPL"),
        ("nmlz", "NMLZ"),
        ("past", "PST"),
        ("pl", "PL"),
    ];
    let mut entries: BTreeMap<String, LexEntry> = simple
        .iter()
        .map(|(id, gloss)| entry(id, &[gloss], &[]))
        .collect();
    entries.extend(more);
    Lexicon::new(entries.into_iter().collect())
}

/// Pieces as written: `=x` stem, `-x` inflection, `>x` prefix, `<x` suffix, `+x` position unsaid.
fn word(written: &[&str]) -> Vec<Piece> {
    written
        .iter()
        .enumerate()
        .map(|(place, piece)| {
            let (mark, id) = piece.split_at(1);
            let position = match mark {
                ">" => Some(Position::Prefix),
                "<" => Some(Position::Suffix),
                _ => None,
            };
            Piece {
                position,
                entry: id.to_string(),
                msa: format!("m{id}"),
                infl_type: None,
                kind: match mark {
                    "=" => Kind::Stem,
                    "+" | ">" | "<" => Kind::Derivational,
                    _ => Kind::Inflectional,
                },
                place,
                gloss: None,
                root: None,
            }
        })
        .collect()
}

fn read(lexicon: &Lexicon, written: &[&str]) -> Vec<Reading> {
    translate(lexicon, &[word(written)]).readings
}

fn texts(readings: &[Reading]) -> Vec<&str> {
    readings.iter().map(|r| r.text.as_str()).collect()
}

fn unsaid(reading: &Reading) -> Vec<usize> {
    reading.not_said.iter().map(|n| n.piece).collect()
}

fn repeated(piece: usize) -> Dropped {
    Dropped {
        piece,
        why: DropReason::Repeated,
    }
}

#[test]
fn an_entry_over_stem_and_affix_replaces_them() {
    let lexicon = lexicon(vec![entry("fight", &["fight"], &[&["hit", "recp"]])]);
    let readings = read(&lexicon, &["=hit", "+recp"]);
    assert_eq!(texts(&readings), ["fight"]);
    assert_eq!(readings[0].source, Source::Entry);
    assert_eq!(readings[0].senses, ["sfight"]);
    assert!(readings[0].uncertain.is_empty() && readings[0].not_said.is_empty());
}

#[test]
fn pieces_outside_the_entry_are_listed_as_not_said() {
    let lexicon = lexicon(vec![entry("fight", &["fight"], &[&["hit", "recp"]])]);
    let readings = read(&lexicon, &["-past", "=hit", "+recp", "-pl"]);
    assert_eq!(texts(&readings), ["fight"]);
    assert_eq!(unsaid(&readings[0]), [0, 3]);
    assert_eq!(readings[0].uncertain, [Uncertain::NotSaid]);
}

#[test]
fn a_word_no_entry_covers_is_a_literal_reading() {
    let readings = read(&lexicon(vec![]), &["-past", "=hit", "+recp"]);
    assert_eq!(texts(&readings), ["PST-hit-RECP"]);
    assert_eq!(readings[0].source, Source::Literal);
    assert_eq!(
        readings[0].uncertain,
        [Uncertain::Literal, Uncertain::NotSaid]
    );
    assert_eq!(unsaid(&readings[0]), [2]);
}

#[test]
fn a_bare_stem_shows_its_own_senses_in_order() {
    let lexicon = lexicon(vec![entry("wood", &["wood", "tree"], &[])]);
    let readings = read(&lexicon, &["=wood"]);
    assert_eq!(texts(&readings), ["wood", "tree"]);
    assert!(readings
        .iter()
        .all(|r| r.source == Source::Entry && r.uncertain.is_empty()));
}

#[test]
fn the_longest_entry_from_the_stem_wins() {
    let lexicon = lexicon(vec![
        entry("a", &["short"], &[&["cry", "recp"]]),
        entry("b", &["long"], &[&["cry", "recp", "caus"]]),
    ]);
    assert_eq!(
        texts(&read(&lexicon, &["=cry", "+recp", "+caus"])),
        ["long"]
    );
}

#[test]
fn an_entry_that_skips_a_derivational_affix_does_not_match() {
    let lexicon = lexicon(vec![entry("x", &["no"], &[&["cry", "caus"]])]);
    let readings = read(&lexicon, &["=cry", "+appl", "+caus"]);
    assert_eq!(readings[0].source, Source::Literal);
}

#[test]
fn an_entry_lists_its_affixes_outward_from_the_stem() {
    let lexicon = lexicon(vec![entry("x", &["no"], &[&["cry", "caus", "recp"]])]);
    let readings = read(&lexicon, &["=cry", "+recp", "+caus"]);
    assert_eq!(readings[0].source, Source::Literal);
}

#[test]
fn the_result_of_an_entry_is_the_next_entrys_stem() {
    let lexicon = lexicon(vec![
        entry("a", &["fight"], &[&["hit", "recp"]]),
        entry("b", &["referee"], &[&["a", "caus"]]),
    ]);
    let readings = read(&lexicon, &["=hit", "+recp", "+caus"]);
    assert_eq!(texts(&readings), ["referee"]);
    assert!(readings[0].uncertain.is_empty());
}

#[test]
fn an_inflectional_affix_an_entry_names_must_be_present_but_has_no_place() {
    let lexicon = lexicon(vec![entry("x", &["planks"], &[&["hit", "pl"]])]);
    let present = read(&lexicon, &["-pl", "=hit"]);
    assert_eq!(texts(&present), ["planks"]);
    assert!(present[0].not_said.is_empty());
    let beyond_another = read(&lexicon, &["=hit", "-past", "-pl"]);
    assert_eq!(texts(&beyond_another), ["planks"]);
    assert_eq!(unsaid(&beyond_another[0]), [1]);
    assert_eq!(
        read(&lexicon, &["=hit", "-past"])[0].source,
        Source::Literal
    );
}

#[test]
fn a_sense_link_means_its_entry_and_its_msa() {
    let lexicon = lexicon(vec![entry("x", &["fight"], &[&["shit", "recp"]])]);
    assert_eq!(texts(&read(&lexicon, &["=hit", "+recp"])), ["fight"]);
    let mut other = word(&["=hit", "+recp"]);
    other[0].msa = "another".to_string();
    let readings = translate(&lexicon, &[other]).readings;
    assert_eq!(readings[0].source, Source::Literal);
}

#[test]
fn a_variant_counts_as_the_entry_that_owns_its_msa() {
    let lexicon = lexicon(vec![entry("x", &["fight"], &[&["hit", "recp"]])]);
    let mut pieces = word(&["=hit", "+recp"]);
    pieces[0].entry = "a-variant".to_string();
    pieces[0].infl_type = Some("irregular".to_string());
    let readings = translate(&lexicon, &[pieces]).readings;
    assert_eq!(texts(&readings), ["fight"]);
    assert_eq!(readings[0].uncertain, [Uncertain::IrregularForm]);
}

#[test]
fn an_irregular_form_keeps_its_own_words_in_a_literal_reading() {
    let mut pieces = word(&["=hit"]);
    pieces[0].infl_type = Some("irregular".to_string());
    pieces[0].gloss = Some("hit.PST".to_string());
    let readings = translate(&lexicon(vec![]), &[pieces]).readings;
    assert_eq!(texts(&readings), ["hit.PST"]);
    assert_eq!(readings[0].uncertain, [Uncertain::Literal]);
}

#[test]
fn the_same_affix_twice_in_a_row_counts_once() {
    let lexicon = lexicon(vec![entry("x", &["make cry"], &[&["cry", "caus"]])]);
    let readings = read(&lexicon, &["=cry", "+caus", "+caus"]);
    assert_eq!(texts(&readings), ["make cry"]);
    assert_eq!(readings[0].dropped, [repeated(2)]);
    assert!(readings[0].uncertain.is_empty() && readings[0].not_said.is_empty());
}

#[test]
fn an_entry_listing_an_affix_twice_needs_it_twice() {
    let lexicon = lexicon(vec![entry("x", &["force"], &[&["cry", "caus", "caus"]])]);
    assert_eq!(
        read(&lexicon, &["=cry", "+caus"])[0].source,
        Source::Literal
    );
    assert_eq!(
        texts(&read(&lexicon, &["=cry", "+caus", "+caus"])),
        ["force"]
    );
}

#[test]
fn entries_that_tie_are_all_listed_and_marked() {
    let lexicon = lexicon(vec![
        entry("b", &["brawl"], &[&["hit", "recp"]]),
        entry("a", &["fight"], &[&["hit", "recp"]]),
    ]);
    let readings = read(&lexicon, &["=hit", "+recp"]);
    assert_eq!(texts(&readings), ["fight", "brawl"]);
    assert!(readings.iter().all(|r| r.uncertain == [Uncertain::Tie]));
}

#[test]
fn affixes_on_both_sides_are_uncertain() {
    let lexicon = lexicon(vec![]);
    let readings = read(&lexicon, &["+caus", "=hit", "+recp"]);
    assert_eq!(
        readings[0].uncertain,
        [
            Uncertain::Literal,
            Uncertain::NotSaid,
            Uncertain::AffixOrder
        ]
    );
    let lexicon = self::lexicon(vec![entry("x", &["fight"], &[&["hit", "recp"]])]);
    let readings = read(&lexicon, &["+caus", "=hit", "+recp"]);
    assert_eq!(
        readings[0].uncertain,
        [Uncertain::NotSaid, Uncertain::AffixOrder]
    );
}

#[test]
fn one_entry_over_both_sides_settles_the_order() {
    let lexicon = lexicon(vec![entry("x", &["referee"], &[&["hit", "recp", "caus"]])]);
    let readings = read(&lexicon, &["+caus", "=hit", "+recp"]);
    assert_eq!(texts(&readings), ["referee"]);
    assert!(readings[0].uncertain.is_empty());
}

#[test]
fn a_compound_with_an_entry_shows_the_entry() {
    let lexicon = lexicon(vec![entry("x", &["outcry"], &[&["hit", "cry"]])]);
    assert_eq!(texts(&read(&lexicon, &["=hit", "=cry"])), ["outcry"]);
    assert_eq!(texts(&read(&lexicon, &["=cry", "=hit"])), ["cry-hit"]);
}

#[test]
fn one_text_is_one_row_and_fewer_pieces_come_first() {
    let lexicon = lexicon(vec![entry("x", &["fight"], &[&["hit", "recp"]])]);
    let analyses = [
        word(&["=hit", "+recp", "-past"]),
        word(&["=hit", "+recp"]),
        word(&["=cry", "-pl"]),
    ];
    let translation = translate(&lexicon, &analyses);
    assert!(translation.left_out.is_empty(), "cry is another stem");
    let readings = translation.readings;
    assert_eq!(texts(&readings), ["fight", "cry-PL"]);
    assert_eq!(readings[0].analyses, [0, 1]);
    assert!(
        readings[0].uncertain.is_empty(),
        "one way to the text is sure"
    );
}

#[test]
fn rows_past_the_limit_are_cut_and_said_to_be() {
    let glosses: Vec<String> = (0..=MAX_READINGS).map(|n| format!("g{n}")).collect();
    let glosses: Vec<&str> = glosses.iter().map(String::as_str).collect();
    let lexicon = lexicon(vec![entry("many", &glosses, &[])]);
    let translation = translate(&lexicon, &[word(&["=many"])]);
    assert_eq!(translation.readings.len(), MAX_READINGS);
    assert!(translation.truncated);
}

#[test]
fn the_index_size_counts_forms_and_components() {
    let lexicon = lexicon(vec![entry("x", &["fight"], &[&["hit", "recp"]])]);
    let size = lexicon.index_size();
    assert_eq!((size.forms, size.components), (1, 2));
    assert!(size.bytes > 0);
}

#[test]
fn a_literal_reading_says_a_doubled_affix_once_and_lists_the_repeat() {
    let readings = read(&lexicon(vec![]), &["=cry", "+caus", "+caus"]);
    assert_eq!(texts(&readings), ["cry-CAUS"]);
    assert_eq!(readings[0].dropped, [repeated(2)]);
    assert_eq!(unsaid(&readings[0]), [1]);
}

#[test]
fn the_same_stem_twice_is_two_pieces() {
    let lexicon = lexicon(vec![entry("x", &["battle"], &[&["hit", "hit"]])]);
    assert_eq!(texts(&read(&lexicon, &["=hit", "=hit"])), ["battle"]);
    let once = read(&lexicon, &["=hit"]);
    assert_eq!(texts(&once), ["hit"]);
    let plain = read(&self::lexicon(vec![]), &["=hit", "=hit"]);
    assert_eq!(texts(&plain), ["hit-hit"]);
}

#[test]
fn an_entry_linked_to_one_stem_alone_never_replaces_it() {
    let lexicon = lexicon(vec![entry("x", &["hit-list"], &[&["hit"]])]);
    let bare = read(&lexicon, &["=hit"]);
    assert_eq!(texts(&bare), ["hit"]);
    assert!(bare[0].uncertain.is_empty());
    assert_eq!(texts(&read(&lexicon, &["=hit", "+recp"])), ["hit-RECP"]);
}

#[test]
fn the_entry_that_names_a_doubled_affix_beats_the_one_that_names_it_once() {
    let lexicon = lexicon(vec![
        entry("a", &["make cry"], &[&["cry", "caus"]]),
        entry("b", &["force"], &[&["cry", "caus", "caus"]]),
    ]);
    let readings = read(&lexicon, &["=cry", "+caus", "+caus"]);
    assert_eq!(texts(&readings), ["force"]);
    assert!(readings[0].uncertain.is_empty() && readings[0].dropped.is_empty());
}

#[test]
fn one_row_keeps_apart_what_its_analyses_leave_out() {
    let lexicon = lexicon(vec![entry("x", &["fight"], &[&["hit", "recp"]])]);
    let analyses = [word(&["=hit", "+recp", "-past"]), word(&["=hit", "+recp"])];
    let readings = translate(&lexicon, &analyses).readings;
    let row = &readings[0];
    assert_eq!(row.analyses, [0, 1]);
    assert!(row.uncertain.is_empty() && row.not_said.is_empty());
    let gap = Marks {
        analysis: 0,
        uncertain: vec![Uncertain::NotSaid],
        not_said: vec![NotSaid {
            piece: 2,
            why: Why::NotComposed,
        }],
        dropped: vec![],
    };
    let none = Marks {
        analysis: 1,
        uncertain: vec![],
        not_said: vec![],
        dropped: vec![],
    };
    assert_eq!(row.per_analysis, [gap, none]);
}

#[test]
fn a_row_states_the_marks_that_all_its_analyses_share() {
    let lexicon = lexicon(vec![entry("x", &["fight"], &[&["hit", "recp"]])]);
    let analyses = [
        word(&["=hit", "+recp", "-past"]),
        word(&["=hit", "+recp", "-pl"]),
    ];
    let readings = translate(&lexicon, &analyses).readings;
    assert_eq!(unsaid(&readings[0]), [2]);
    assert!(readings[0].per_analysis.is_empty());
}

#[test]
fn a_listed_inflectional_affix_does_not_pass_over_a_derivational_one() {
    let lexicon = lexicon(vec![
        entry("e", &["planks"], &[&["hit", "pl"]]),
        entry("f", &["fight"], &[&["hit", "recp"]]),
    ]);
    assert_eq!(texts(&read(&lexicon, &["=hit", "+recp", "-pl"])), ["fight"]);
}

#[test]
fn prefixes_apply_outward_from_the_stem() {
    let good = lexicon(vec![entry("x", &["yes"], &[&["hit", "caus", "recp"]])]);
    assert_eq!(texts(&read(&good, &[">recp", ">caus", "=hit"])), ["yes"]);
    let bad = lexicon(vec![entry("x", &["no"], &[&["hit", "recp", "caus"]])]);
    let readings = read(&bad, &[">recp", ">caus", "=hit"]);
    assert_eq!(readings[0].source, Source::Literal);
}

#[test]
fn a_prefix_between_two_stems_belongs_to_the_second() {
    let lexicon = lexicon(vec![
        entry("good", &["good"], &[&["cry", "caus"]]),
        entry("bad", &["bad"], &[&["cry", "recp"]]),
    ]);
    let readings = read(&lexicon, &["=hit", ">recp", ">caus", "=cry"]);
    assert_eq!(texts(&readings), ["good"]);
    assert_eq!(unsaid(&readings[0]), [0, 1]);
}

#[test]
fn the_same_affix_on_two_stems_is_not_a_repeat() {
    let lexicon = lexicon(vec![entry("x", &["make hit"], &[&["hit", "caus"]])]);
    let readings = read(&lexicon, &["=hit", "<caus", ">caus", "=cry"]);
    assert!(readings[0].dropped.is_empty());
    assert_eq!(unsaid(&readings[0]), [2, 3]);
}

#[test]
fn an_entry_cannot_take_the_affix_of_a_stem_it_does_not_name() {
    let lexicon = lexicon(vec![entry("x", &["no"], &[&["hit", "caus"]])]);
    let readings = read(&lexicon, &["=hit", "=cry", "<caus"]);
    assert_eq!(readings[0].source, Source::Literal);
}

#[test]
fn a_compound_entry_does_not_pass_over_an_affix_between_its_stems() {
    let without = lexicon(vec![entry("x", &["outcry"], &[&["hit", "cry"]])]);
    let readings = read(&without, &["=hit", "<caus", "=cry"]);
    assert_eq!(readings[0].source, Source::Literal);
    let with = lexicon(vec![entry("x", &["outcry"], &[&["hit", "caus", "cry"]])]);
    let readings = read(&with, &["=hit", "<caus", "=cry"]);
    assert_eq!(texts(&readings), ["outcry"]);
}

#[test]
fn an_affix_between_stems_with_no_stated_position_matches_no_entry() {
    let lexicon = lexicon(vec![
        entry("x", &["outcry"], &[&["hit", "cry"]]),
        entry("y", &["no"], &[&["hit", "caus"]]),
    ]);
    let readings = read(&lexicon, &["=hit", "+caus", "=cry"]);
    assert_eq!(texts(&readings), ["hit-CAUS-cry"]);
    assert_eq!(
        readings[0].uncertain,
        [
            Uncertain::Literal,
            Uncertain::NotSaid,
            Uncertain::AffixOrder
        ]
    );
}

#[test]
fn entries_that_link_themselves_or_each_other_are_no_entry_for_a_word() {
    let lexicon = lexicon(vec![
        entry("own", &["own"], &[&["own"], &["own", "recp"]]),
        entry("a", &["a"], &[&["b"]]),
        entry("b", &["b"], &[&["a"]]),
    ]);
    assert_eq!(texts(&read(&lexicon, &["=own", "+recp"])), ["own"]);
    assert_eq!(texts(&read(&lexicon, &["=a"])), ["a"]);
}

#[test]
fn a_link_listed_twice_does_not_double_the_work_at_each_step() {
    let affixes: Vec<String> = (0..6).map(|n| format!("x{n}")).collect();
    let mut more: Vec<(String, LexEntry)> = affixes.iter().map(|a| entry(a, &["X"], &[])).collect();
    let mut under = "hit".to_string();
    for (n, affix) in affixes.iter().enumerate() {
        let link: &[&str] = &[&under, affix];
        let id = format!("d{n}");
        more.push(entry(&id, &["d"], &[link, link]));
        under = id;
    }
    let lexicon = lexicon(more);
    let mut written = vec!["=hit".to_string()];
    written.extend(affixes.iter().map(|a| format!("+{a}")));
    let written: Vec<&str> = written.iter().map(String::as_str).collect();
    let pieces = word(&written);
    let word = crate::matching::Word::new(&lexicon, &pieces);
    assert_eq!(crate::matching::covers(&lexicon, &word).len(), 1);
}

#[test]
fn a_larger_entry_takes_the_repeat_that_it_names() {
    let single = entry("x", &["make cry"], &[&["cry", "caus"]]);
    let twice = entry("y", &["force"], &[&["x", "caus"]]);
    let thrice = entry("z", &["compel"], &[&["y", "caus"]]);
    let word = ["=cry", "<caus", "<caus", "<caus"];
    let all = lexicon(vec![single.clone(), twice, thrice]);
    for (written, text) in [(3, "force"), (4, "compel")] {
        let readings = read(&all, &word[..written]);
        assert_eq!(texts(&readings), [text]);
        assert!(readings[0].dropped.is_empty() && readings[0].uncertain.is_empty());
    }
    let alone = read(&lexicon(vec![single]), &word);
    assert_eq!(texts(&alone), ["make cry"]);
    assert_eq!(alone[0].dropped, [repeated(2), repeated(3)]);
    assert!(alone[0].uncertain.is_empty() && alone[0].not_said.is_empty());
}

#[test]
fn an_unnamed_repeat_is_not_passed_over_by_a_listed_inflection() {
    let lexicon = lexicon(vec![entry("x", &["planks"], &[&["cry", "caus", "pl"]])]);
    let readings = read(&lexicon, &["=cry", "<caus", "<caus", "-pl"]);
    assert_eq!(texts(&readings), ["planks"]);
    assert_eq!(readings[0].dropped, [repeated(2)]);
}

#[test]
fn a_row_with_no_clean_analysis_carries_the_doubt_of_all() {
    let lexicon = lexicon(vec![entry("x", &["fight"], &[&["hit", "recp"]])]);
    let analyses = [
        word(&["=hit", "+recp", "-past"]),
        word(&["+caus", "=hit", "+recp"]),
    ];
    let readings = translate(&lexicon, &analyses).readings;
    let row = &readings[0];
    assert_eq!(row.uncertain, [Uncertain::NotSaid, Uncertain::AffixOrder]);
    assert!(row.not_said.is_empty() && row.dropped.is_empty());
    assert_eq!(row.per_analysis.len(), 2);
}

/// An invented verb `see` and the affixes a phrase can be made with.
fn verbs() -> Lexicon {
    let mut see = entry("see", &["see"], &[]);
    see.1.heads = vec![("msee".to_string(), HeadKind::Verb)];
    let more = [("imp", "IMP"), ("obj", "1SG.OBJ")];
    let mut entries = vec![see];
    entries.extend(more.iter().map(|(id, gloss)| entry(id, &[gloss], &[])));
    lexicon(entries)
}

#[test]
fn a_phrase_with_a_value_left_over_is_the_literal_reading_and_names_its_piece() {
    let readings = read(&verbs(), &["=see", "-imp", "-past"]);
    assert_eq!(texts(&readings), ["see-IMP-PST"]);
    assert_eq!(readings[0].source, Source::Literal);
    assert_eq!(
        readings[0].uncertain,
        [Uncertain::Literal, Uncertain::NotSaid]
    );
    let not_said = readings[0].not_said.iter();
    let why: Vec<(usize, Why)> = not_said.map(|n| (n.piece, n.why)).collect();
    assert_eq!(why, [(2, Why::NotComposed)]);
}

#[test]
fn a_refused_phrase_is_left_out_beside_a_whole_one() {
    let analyses = [
        word(&["=see", "-imp", "-past"]),
        word(&["=see", "-past", "-obj"]),
    ];
    let translation = translate(&verbs(), &analyses);
    // The second analysis says every piece, so the refused one is only the literal kind.
    assert_eq!(translation.readings.len(), 1);
    assert_eq!(translation.readings[0].analyses, [1]);
    assert_eq!(translation.left_out.len(), 1);
}

/// `see` as a verb, and `plank` of another stem as a noun with a label that has no wording.
fn two_stems() -> Lexicon {
    let mut see = entry("see", &["see"], &[]);
    see.1.heads = vec![("msee".to_string(), HeadKind::Verb)];
    let mut plank = entry("plank", &["plank"], &[]);
    plank.1.heads = vec![("mplank".to_string(), HeadKind::Noun)];
    let mir = entry("mir", &["MIR"], &[]);
    lexicon(vec![see, plank, mir, entry("obj", &["1SG.OBJ"], &[])])
}

#[test]
fn a_fewer_piece_literal_of_another_stem_comes_before_a_composed_one() {
    // Cross-stem readings stay ordered by fewest pieces first.
    let analyses = [word(&["=plank", "-mir"]), word(&["=see", "-past", "-obj"])];
    let translation = translate(&two_stems(), &analyses);
    assert!(translation.left_out.is_empty());
    let readings = translation.readings;
    assert_eq!(readings.len(), 2);
    assert_eq!(readings[0].analyses, [0]);
    assert_eq!(readings[0].source, Source::Literal);
    assert_eq!(unsaid(&readings[0]), [1]);
    assert_eq!(readings[1].analyses, [1]);
    assert_eq!(readings[1].source, Source::Composed);
}

#[test]
fn an_unclassified_affix_stays_literal_without_affix_order_doubt() {
    let pieces = vec![
        Piece {
            entry: "aff1".into(),
            msa: "maff1".into(),
            infl_type: None,
            kind: Kind::Unclassified,
            position: Some(Position::Prefix),
            place: 0,
            gloss: Some("FOO".into()),
            root: None,
        },
        Piece {
            entry: "hit".into(),
            msa: "mhit".into(),
            infl_type: None,
            kind: Kind::Stem,
            position: None,
            place: 1,
            gloss: None,
            root: None,
        },
        Piece {
            entry: "aff2".into(),
            msa: "maff2".into(),
            infl_type: None,
            kind: Kind::Unclassified,
            position: Some(Position::Suffix),
            place: 2,
            gloss: Some("BAR".into()),
            root: None,
        },
    ];
    let readings = translate(&lexicon(vec![]), &[pieces]).readings;
    assert_eq!(texts(&readings), ["FOO-hit-BAR"]);
    assert_eq!(readings[0].source, Source::Literal);
    assert_eq!(
        readings[0].uncertain,
        [Uncertain::Literal, Uncertain::NotSaid]
    );
    assert_eq!(unsaid(&readings[0]), [0, 2]);
}

#[test]
fn verbal_poss_and_loc_pass_report_unknown_label_instead_of_nominal_collision() {
    let mut see = entry("see", &["see"], &[]);
    see.1.heads = vec![("msee".to_string(), HeadKind::Verb)];
    let lex = lexicon(vec![
        see,
        entry("poss", &["POSS"], &[]),
        entry("locpass", &["LOC.PASS"], &[]),
    ]);
    for affix in ["-poss", "-locpass"] {
        let readings = read(&lex, &["=see", affix]);
        assert_eq!(readings[0].source, Source::Literal, "{affix}");
        assert_eq!(
            readings[0].not_said,
            [NotSaid {
                piece: 1,
                why: Why::UnknownLabel
            }],
            "{affix}"
        );
    }
}

#[test]
fn a_literal_reading_of_the_same_stem_is_left_out() {
    let analyses = [word(&["=see", "-mir"]), word(&["=see", "-past"])];
    let translation = translate(&two_stems(), &analyses);
    assert_eq!(translation.readings.len(), 1);
    assert_eq!(translation.left_out.len(), 1);
}

#[test]
fn a_compound_is_the_same_stem_only_with_every_stem_the_same() {
    let analyses = [word(&["=see", "=plank", "-mir"]), word(&["=see", "-past"])];
    let translation = translate(&two_stems(), &analyses);
    assert_eq!(translation.readings.len(), 2);
    assert!(translation.left_out.is_empty());
}

#[test]
fn a_root_without_an_entry_is_never_the_stem_of_an_entry() {
    let mut added = word(&["=see", "-past"]);
    added[0].entry = String::new();
    added[0].msa = String::new();
    added[0].root = Some("see".to_string());
    let translation = translate(&two_stems(), &[added, word(&["=see", "-past"])]);
    assert_eq!(translation.readings.len(), 2);
    assert!(translation.left_out.is_empty());
}

#[test]
fn a_variant_whose_addition_is_no_label_beside_a_stop_is_in_doubt() {
    let mut pieces = word(&["=see"]);
    pieces[0].infl_type = Some("irregular".to_string());
    pieces[0].gloss = Some("seen".to_string());
    let readings = translate(&verbs(), &[pieces]).readings;
    assert_eq!(texts(&readings), ["see"]);
    assert_eq!(readings[0].uncertain, [Uncertain::IrregularForm]);
}

#[test]
fn an_irregular_form_does_not_leave_out_a_literal_reading() {
    let mut irregular = word(&["=see"]);
    irregular[0].infl_type = Some("irregular".to_string());
    let translation = translate(&verbs(), &[irregular, word(&["=see", "+caus"])]);
    assert_eq!(translation.readings.len(), 2);
    assert!(translation.left_out.is_empty());
}

#[test]
fn ambiguous_sem_op_alternatives_emit_multiple_readings_marked_ambiguous() {
    use pg_grammar_model::sem_op::{CompiledMsaSemantics, SemAspect, SemOp, SemOpSource, SemTense};
    let mut lex = verbs();
    lex.set_msa_sem_ops(
        "mpast".to_string(),
        CompiledMsaSemantics {
            alternatives: vec![
                vec![SemOp::Tense {
                    value: SemTense::Past,
                }],
                vec![SemOp::Aspect {
                    value: SemAspect::Perfect,
                }],
            ],
            source: SemOpSource::StdTag,
            ambiguous: true,
            unmapped_reason: None,
        },
    );
    let tr = translate_with_mode(&lex, &[word(&["=see", "-past"])], TranslateMode::Explain);
    assert_eq!(texts(&tr.readings), ["seed", "have seed"]);
    for r in &tr.readings {
        assert!(r.uncertain.contains(&Uncertain::Ambiguous), "{r:?}");
        let exp = r.explain.as_ref().expect("explain present");
        assert!(exp.ties.iter().any(|t| t.kind == TieKind::AmbiguousTag));
    }
}

#[test]
fn transparent_concord_is_absorbed_without_not_said_in_explain_mode() {
    use pg_grammar_model::sem_op::{CompiledMsaSemantics, SemConcord, SemOp, SemOpSource};
    let mut lex = verbs();
    lex.set_msa_sem_ops(
        "mpast".to_string(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Concord {
                kind: SemConcord::NounClass,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    let tr = translate_with_mode(&lex, &[word(&["=see", "-past"])], TranslateMode::Explain);
    assert_eq!(tr.readings.len(), 1);
    assert!(tr.readings[0].not_said.is_empty());
    assert!(tr.readings[0].uncertain.is_empty());
    let exp = tr.readings[0].explain.as_ref().expect("explain present");
    assert!(exp
        .pieces
        .iter()
        .any(|p| p.outcome == PieceOutcome::TransparentConcord));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn gloss_independent_ir_keeps_sem_ops_when_stem_has_no_english_gloss() {
    use pg_grammar_model::sem_op::{CompiledMsaSemantics, SemOp, SemOpSource, SemTense};
    let mut lex = Lexicon::new(vec![
        (
            "e-stem".into(),
            LexEntry {
                msas: vec!["m-stem".into()],
                senses: vec![Sense {
                    id: "s-stem".into(),
                    msa: Some("m-stem".into()),
                    gloss: String::new(),
                }],
                complex_forms: vec![],
                heads: vec![("m-stem".into(), crate::word_forms::HeadKind::Verb)],
            },
        ),
        (
            "e-pst".into(),
            LexEntry {
                msas: vec!["m-pst".into()],
                senses: vec![],
                complex_forms: vec![],
                heads: vec![],
            },
        ),
    ]);
    lex.set_msa_sem_ops(
        "m-pst".into(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Tense {
                value: SemTense::Past,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    let pieces = vec![
        Piece {
            entry: "e-stem".into(),
            msa: "m-stem".into(),
            infl_type: None,
            kind: Kind::Stem,
            position: None,
            place: 0,
            gloss: None,
            root: None,
        },
        Piece {
            entry: "e-pst".into(),
            msa: "m-pst".into(),
            infl_type: None,
            kind: Kind::Inflectional,
            position: Some(Position::Suffix),
            place: 1,
            gloss: None,
            root: None,
        },
    ];
    let tr = translate_with_mode(&lex, &[pieces], TranslateMode::Ir);
    assert_eq!(tr.ir_readings.len(), 1);
    let ir = &tr.ir_readings[0];
    assert_eq!(ir.reading_id, "r0");
    assert_eq!(ir.pieces.len(), 2);
    assert_eq!(
        ir.pieces[1].sem_ops,
        vec![SemOp::Tense {
            value: SemTense::Past
        }]
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn ir_mode_does_not_collapse_distinct_empty_gloss_analyses() {
    use pg_grammar_model::sem_op::{CompiledMsaSemantics, SemOp, SemOpSource, SemTense};
    let mut lex = Lexicon::new(vec![
        (
            "e-a".into(),
            LexEntry {
                msas: vec!["m-a".into()],
                senses: vec![Sense {
                    id: "s-a".into(),
                    msa: Some("m-a".into()),
                    gloss: String::new(),
                }],
                complex_forms: vec![],
                heads: vec![("m-a".into(), crate::word_forms::HeadKind::Verb)],
            },
        ),
        (
            "e-b".into(),
            LexEntry {
                msas: vec!["m-b".into()],
                senses: vec![Sense {
                    id: "s-b".into(),
                    msa: Some("m-b".into()),
                    gloss: String::new(),
                }],
                complex_forms: vec![],
                heads: vec![("m-b".into(), crate::word_forms::HeadKind::Verb)],
            },
        ),
        (
            "e-pst".into(),
            LexEntry {
                msas: vec!["m-pst".into()],
                senses: vec![],
                complex_forms: vec![],
                heads: vec![],
            },
        ),
        (
            "e-fut".into(),
            LexEntry {
                msas: vec!["m-fut".into()],
                senses: vec![],
                complex_forms: vec![],
                heads: vec![],
            },
        ),
    ]);
    lex.set_msa_sem_ops(
        "m-pst".into(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Tense {
                value: SemTense::Past,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    lex.set_msa_sem_ops(
        "m-fut".into(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Tense {
                value: SemTense::Future,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    let make = |stem_e: &str, stem_m: &str, aff_e: &str, aff_m: &str| {
        vec![
            Piece {
                entry: stem_e.into(),
                msa: stem_m.into(),
                infl_type: None,
                kind: Kind::Stem,
                position: None,
                place: 0,
                gloss: None,
                root: None,
            },
            Piece {
                entry: aff_e.into(),
                msa: aff_m.into(),
                infl_type: None,
                kind: Kind::Inflectional,
                position: Some(Position::Suffix),
                place: 1,
                gloss: None,
                root: None,
            },
        ]
    };
    let tr = translate_with_mode(
        &lex,
        &[
            make("e-a", "m-a", "e-pst", "m-pst"),
            make("e-b", "m-b", "e-fut", "m-fut"),
        ],
        TranslateMode::Ir,
    );
    assert_eq!(tr.ir_readings.len(), 2, "{:?}", tr.ir_readings);
    assert_eq!(tr.ir_readings[0].analyses, vec![0]);
    assert_eq!(
        tr.ir_readings[0].pieces[1].sem_ops,
        vec![SemOp::Tense {
            value: SemTense::Past
        }]
    );
    assert_eq!(tr.ir_readings[1].analyses, vec![1]);
    assert_eq!(
        tr.ir_readings[1].pieces[1].sem_ops,
        vec![SemOp::Tense {
            value: SemTense::Future
        }]
    );
}

#[test]
fn unsupported_inflectional_sem_op_reports_unmapped_tag_and_preserves_valid_alternative() {
    use pg_grammar_model::sem_op::{
        CompiledMsaSemantics, SemOp, SemOpSource, SemPerson, SemRole, SemTense,
    };
    let mut lex = verbs();
    lex.set_msa_sem_ops(
        "mpast".into(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Person {
                role: SemRole::Erg,
                value: SemPerson::First,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    let tr = translate_with_mode(&lex, &[word(&["=see", "-past"])], TranslateMode::Explain);
    let exp = tr.readings[0].explain.as_ref().expect("explain present");
    let aff = exp.pieces.iter().find(|p| p.piece == 1).unwrap();
    assert_eq!(aff.outcome, PieceOutcome::NotSaid);
    assert!(matches!(
        aff.error_reason,
        Some(ErrorReason::UnmappedTag | ErrorReason::UnsupportedDerivation)
    ));

    let mut lex2 = verbs();
    lex2.set_msa_sem_ops(
        "mpast".into(),
        CompiledMsaSemantics {
            alternatives: vec![
                vec![SemOp::Person {
                    role: SemRole::Erg,
                    value: SemPerson::First,
                }],
                vec![SemOp::Tense {
                    value: SemTense::Past,
                }],
            ],
            source: SemOpSource::StdTag,
            ambiguous: true,
            unmapped_reason: None,
        },
    );
    let tr2 = translate_with_mode(&lex2, &[word(&["=see", "-past"])], TranslateMode::Basic);
    assert_eq!(texts(&tr2.readings), ["seed"]);
    assert!(tr2.readings[0].uncertain.contains(&Uncertain::Ambiguous));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn literal_mode_counts_slot_conflicts_and_flags_unsupported_inflectional_sem_ops() {
    use pg_grammar_model::sem_op::{
        CompiledMsaSemantics, SemOp, SemOpSource, SemPerson, SemRole, SemTense,
    };
    let entries = vec![
        (
            "a1".into(),
            LexEntry {
                msas: vec!["ma1".into()],
                senses: vec![Sense {
                    id: "sa1".into(),
                    msa: Some("ma1".into()),
                    gloss: "PST".into(),
                }],
                complex_forms: vec![],
                heads: vec![],
            },
        ),
        (
            "a2".into(),
            LexEntry {
                msas: vec!["ma2".into()],
                senses: vec![Sense {
                    id: "sa2".into(),
                    msa: Some("ma2".into()),
                    gloss: "FUT".into(),
                }],
                complex_forms: vec![],
                heads: vec![],
            },
        ),
        (
            "ev".into(),
            LexEntry {
                msas: vec!["mev".into()],
                senses: vec![Sense {
                    id: "sev".into(),
                    msa: Some("mev".into()),
                    gloss: "EVID".into(),
                }],
                complex_forms: vec![],
                heads: vec![],
            },
        ),
        (
            "see".into(),
            LexEntry {
                msas: vec!["msee".into()],
                senses: vec![Sense {
                    id: "ssee".into(),
                    msa: Some("msee".into()),
                    gloss: "see".into(),
                }],
                complex_forms: vec![],
                heads: vec![("msee".into(), crate::word_forms::HeadKind::Verb)],
            },
        ),
    ];
    let mut lex = Lexicon::new(entries);
    lex.set_msa_sem_ops(
        "ma1".into(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Tense {
                value: SemTense::Past,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    lex.set_msa_sem_ops(
        "ma2".into(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Tense {
                value: SemTense::Future,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    lex.set_msa_sem_ops(
        "mev".into(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Person {
                role: SemRole::Erg,
                value: SemPerson::First,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    let tr = translate_with_mode(
        &lex,
        &[word(&["=see", "-a1", "-a2", "-ev"])],
        TranslateMode::Ir,
    );
    assert_eq!(tr.ir_readings[0].n_slot_conflicts, 1);
    assert_eq!(tr.ir_readings[0].n_unmapped_tags, 1);
    assert!(tr.readings[0].text.contains("[EVID]"));
    assert!(tr.readings[0].not_said.iter().any(|n| n.piece == 3));
}

#[test]
fn wfi_glosses_are_ignored_when_opted_out_and_preferred_in_order_when_opted_in() {
    let mut lex = lexicon(vec![entry("see", &["see"], &[])]);
    lex.set_wfi_glosses(
        "zopa".into(),
        vec![
            "I noticed".into(),
            "   ".into(),
            "I observed".into(),
            "I noticed".into(),
        ],
    );
    let analysis = vec![word(&["=see", "-past"])];

    let opted_out = translate_word(&lex, "zopa", &analysis, TranslateMode::Basic, false);
    assert_eq!(opted_out.readings[0].source, Source::Literal);
    assert!(opted_out
        .readings
        .iter()
        .all(|r| r.source != Source::WordGloss));

    let opted_in = translate_word(&lex, "zopa", &analysis, TranslateMode::Basic, true);
    let top: Vec<(&str, Source)> = opted_in
        .readings
        .iter()
        .map(|r| (r.text.as_str(), r.source))
        .collect();
    assert_eq!(top[0], ("I noticed", Source::WordGloss));
    assert_eq!(top[1], ("I observed", Source::WordGloss));
    assert_eq!(top[2].1, Source::Literal);
    assert_eq!(opted_in.readings.len(), 3);
}

#[test]
fn wfi_gloss_deduplicates_matching_entry_reading_and_preserves_senses() {
    let mut lex = lexicon(vec![entry("wood", &["plank"], &[])]);
    lex.set_wfi_glosses("klyb".into(), vec!["plank".into(), "timber board".into()]);
    let analysis = vec![word(&["=wood"])];
    let tr = translate_word(&lex, "klyb", &analysis, TranslateMode::Basic, true);
    assert_eq!(tr.readings.len(), 2);
    assert_eq!(tr.readings[0].text, "plank");
    assert_eq!(tr.readings[0].source, Source::WordGloss);
    assert_eq!(tr.readings[0].senses, vec!["swood"]);
    assert_eq!(tr.readings[1].text, "timber board");
    assert_eq!(tr.readings[1].source, Source::WordGloss);
}

#[test]
fn wfi_gloss_lookup_matches_nfd_input_against_nfc_key() {
    let mut lex = lexicon(vec![entry("wood", &["plank"], &[])]);
    let nfc_word = "klyb\u{00e9}q";
    let nfd_word = "klybe\u{0301}q";
    lex.set_wfi_glosses(nfc_word.into(), vec!["accented gloss".into()]);
    let analysis = vec![word(&["=wood"])];
    let tr = translate_word(&lex, nfd_word, &analysis, TranslateMode::Basic, true);
    assert_eq!(tr.readings[0].text, "accented gloss");
    assert_eq!(tr.readings[0].source, Source::WordGloss);
}

#[test]
fn wfi_gloss_match_preserves_explain_uncertain_not_said_and_updates_ir_readings() {
    let mut lex = lexicon(vec![entry("wood", &["plank"], &[]), entry("unk", &[], &[])]);
    let analysis = vec![word(&["=wood", "-unk"])];
    let base = translate_word(&lex, "klyb", &analysis, TranslateMode::Explain, false);
    assert_eq!(base.readings.len(), 1);
    let matched_text = base.readings[0].text.clone();
    assert!(!base.readings[0].uncertain.is_empty());
    assert!(!base.readings[0].not_said.is_empty());
    assert!(base.readings[0].explain.is_some());

    lex.set_wfi_glosses("klyb".into(), vec![matched_text.clone()]);
    let merged = translate_word(&lex, "klyb", &analysis, TranslateMode::Explain, true);
    assert_eq!(merged.readings.len(), 1);
    assert_eq!(merged.readings[0].text, matched_text);
    assert_eq!(merged.readings[0].source, Source::WordGloss);
    assert_eq!(merged.readings[0].uncertain, base.readings[0].uncertain);
    assert_eq!(merged.readings[0].not_said, base.readings[0].not_said);
    assert_eq!(merged.readings[0].dropped, base.readings[0].dropped);
    assert_eq!(merged.readings[0].explain, base.readings[0].explain);

    #[cfg(not(target_family = "wasm"))]
    {
        let ir_tr = translate_word(&lex, "klyb", &analysis, TranslateMode::Ir, true);
        assert_eq!(ir_tr.ir_readings.len(), 2);
        assert_eq!(ir_tr.ir_readings[0].reading_id, "r0");
        assert_eq!(ir_tr.ir_readings[0].source, Source::WordGloss);
        assert!(ir_tr.ir_readings[0].is_uncertain);
        assert_eq!(ir_tr.ir_readings[1].reading_id, "r1");
        assert_ne!(ir_tr.ir_readings[1].source, Source::WordGloss);

        let empty_ir = translate_word(&lex, "klyb", &[], TranslateMode::Ir, true);
        assert_eq!(empty_ir.ir_readings.len(), 1);
        assert_eq!(empty_ir.ir_readings[0].reading_id, "r0");
        assert_eq!(empty_ir.ir_readings[0].source, Source::WordGloss);
        assert!(!empty_ir.ir_readings[0].is_uncertain);
    }
}

#[test]
fn wfi_gloss_homographs_with_different_analyses_do_not_collide() {
    let mut lex = lexicon(vec![
        entry("bank_n", &["river bank"], &[]),
        entry("bank_v", &["to tilt"], &[]),
    ]);
    let analysis_n = word(&["=bank_n"]);
    let analysis_v = word(&["=bank_v"]);
    let sig_n = analysis_signature(&lex, &analysis_n);
    let sig_v = analysis_signature(&lex, &analysis_v);
    assert_ne!(sig_n, sig_v);

    lex.set_wfi_glosses_for_analysis("bank".into(), sig_n, vec!["shore".into()]);
    lex.set_wfi_glosses_for_analysis("bank".into(), sig_v, vec!["lean over".into()]);

    let tr = translate_word(
        &lex,
        "bank",
        &[analysis_n.clone(), analysis_v.clone()],
        TranslateMode::Basic,
        true,
    );
    assert_eq!(tr.readings.len(), 4);
    assert_eq!(tr.readings[0].text, "shore");
    assert_eq!(tr.readings[0].source, Source::WordGloss);
    assert_eq!(tr.readings[0].analyses, vec![0]);
    assert_eq!(tr.readings[1].text, "lean over");
    assert_eq!(tr.readings[1].source, Source::WordGloss);
    assert_eq!(tr.readings[1].analyses, vec![1]);
    assert_eq!(tr.readings[2].text, "river bank");
    assert_eq!(tr.readings[2].source, Source::Entry);
    assert_eq!(tr.readings[2].analyses, vec![0]);
    assert_eq!(tr.readings[3].text, "tilt");
    assert_eq!(tr.readings[3].source, Source::Entry);
    assert_eq!(tr.readings[3].analyses, vec![1]);

    // Gloss keyed to only one analysis must leave the other analysis on its own reading.
    let mut partial = lexicon(vec![
        entry("bank_n", &["river bank"], &[]),
        entry("bank_v", &["to tilt"], &[]),
    ]);
    let sig_n_only = analysis_signature(&partial, &analysis_n);
    partial.set_wfi_glosses_for_analysis("bank".into(), sig_n_only, vec!["shore".into()]);
    let tr_partial = translate_word(
        &partial,
        "bank",
        &[analysis_n.clone(), analysis_v.clone()],
        TranslateMode::Basic,
        true,
    );
    assert_eq!(tr_partial.readings[0].text, "shore");
    assert_eq!(tr_partial.readings[0].source, Source::WordGloss);
    assert_eq!(tr_partial.readings[0].analyses, vec![0]);
    assert_eq!(tr_partial.readings[1].text, "river bank");
    assert_eq!(tr_partial.readings[1].source, Source::Entry);
    assert_eq!(tr_partial.readings[1].analyses, vec![0]);
    assert_eq!(tr_partial.readings[2].text, "tilt");
    assert_eq!(tr_partial.readings[2].source, Source::Entry);
    assert_eq!(tr_partial.readings[2].analyses, vec![1]);

    // NFD surface lookup matches the NFC per-analysis key without leaking to other analyses.
    let mut accented = lexicon(vec![entry("e1", &["one"], &[]), entry("e2", &["two"], &[])]);
    let a1 = word(&["=e1"]);
    let a2 = word(&["=e2"]);
    let sig1 = analysis_signature(&accented, &a1);
    accented.set_wfi_glosses_for_analysis("klyb\u{00e9}q".into(), sig1, vec!["first only".into()]);
    let tr_nfd = translate_word(
        &accented,
        "klybe\u{0301}q",
        &[a1, a2],
        TranslateMode::Basic,
        true,
    );
    assert_eq!(tr_nfd.readings[0].text, "first only");
    assert_eq!(tr_nfd.readings[0].analyses, vec![0]);
    assert_eq!(tr_nfd.readings[1].text, "one");
    assert_eq!(tr_nfd.readings[1].analyses, vec![0]);
    assert_eq!(tr_nfd.readings[2].text, "two");
    assert_eq!(tr_nfd.readings[2].analyses, vec![1]);

    // When a per-analysis gloss matches a text shared by two homographs, split instead of stealing analysis 1.
    let mut shared = lexicon(vec![entry("s1", &["bat"], &[]), entry("s2", &["bat"], &[])]);
    let sa1 = word(&["=s1"]);
    let sa2 = word(&["=s2"]);
    let ssig1 = analysis_signature(&shared, &sa1);
    shared.set_wfi_glosses_for_analysis("bat".into(), ssig1, vec!["bat".into()]);
    let tr_split = translate_word(&shared, "bat", &[sa1, sa2], TranslateMode::Basic, true);
    assert_eq!(tr_split.readings.len(), 2);
    assert_eq!(tr_split.readings[0].source, Source::WordGloss);
    assert_eq!(tr_split.readings[0].analyses, vec![0]);
    assert_eq!(tr_split.readings[0].senses, vec!["ss1"]);
    assert_eq!(tr_split.readings[1].source, Source::Entry);
    assert_eq!(tr_split.readings[1].analyses, vec![1]);
    assert_eq!(tr_split.readings[1].senses, vec!["ss2"]);
}

#[test]
fn analysis_signature_normalizes_root_to_nfc_and_distinguishes_infl_type_none_vs_empty() {
    let lex = lexicon(vec![entry("e1", &["one"], &[])]);
    let mut nfc = word(&["=e1"]);
    nfc[0].root = Some("klyb\u{00e9}".into());
    let mut nfd = word(&["=e1"]);
    nfd[0].root = Some("klybe\u{0301}".into());
    assert_eq!(
        analysis_signature(&lex, &nfc),
        analysis_signature(&lex, &nfd)
    );

    let none_infl = word(&["=e1"]);
    let mut empty_infl = word(&["=e1"]);
    empty_infl[0].infl_type = Some(String::new());
    assert_ne!(
        analysis_signature(&lex, &none_infl),
        analysis_signature(&lex, &empty_infl)
    );
}

#[test]
fn mood_mismatch_literal_fallback_includes_interrogative_and_incompatible_person() {
    use pg_grammar_model::sem_op::{CompiledMsaSemantics, SemMood, SemOp, SemOpSource};
    let mut entries: Vec<(String, LexEntry)> = [
        ("see", "see", Some(HeadKind::Verb)),
        ("imp", "IMP", None),
        ("sg1", "1SG", None),
        ("interr", "Q", None),
        ("past", "PST", None),
    ]
    .into_iter()
    .map(|(id, gloss, hk)| {
        let mut e = entry(id, &[gloss], &[]);
        if let Some(k) = hk {
            e.1.heads = vec![(format!("m{id}"), k)];
        }
        e
    })
    .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut lex_local = Lexicon::new(entries);
    lex_local.set_msa_sem_ops(
        "minterr".into(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Mood {
                value: SemMood::Interrogative,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    let q_res = read(&lex_local, &["=see", "-imp", "-interr"]);
    assert_eq!(q_res[0].source, Source::Literal);
    assert_eq!(unsaid(&q_res[0]), [2]);

    let p_res = read(&lex_local, &["=see", "-imp", "-sg1", "-past"]);
    assert_eq!(p_res[0].source, Source::Literal);
    assert_eq!(unsaid(&p_res[0]), [2, 3]);
}

#[test]
fn build_explain_reports_failed_irregular_stem_variant_and_unsupported_derivational_piece() {
    let mut pieces = word(&["=see"]);
    pieces[0].infl_type = Some("irregular".to_string());
    pieces[0].gloss = Some("see.XYZZY".to_string());
    let tr = translate_with_mode(&verbs(), &[pieces], TranslateMode::Explain);
    let exp = tr.readings[0].explain.as_ref().expect("explain");
    assert_eq!(exp.pieces[0].outcome, PieceOutcome::NotSaid);
    assert_eq!(exp.pieces[0].error_reason, Some(ErrorReason::UnmappedTag));

    use pg_grammar_model::sem_op::{CompiledMsaSemantics, SemOp, SemOpSource, SemPerson, SemRole};
    let d = entry("bad", &["BAD"], &[]);
    let mut see = entry("see", &["see"], &[]);
    see.1.heads = vec![("msee".into(), HeadKind::Verb)];
    let mut lex = Lexicon::new(vec![d, see]);
    lex.set_msa_sem_ops(
        "mbad".into(),
        CompiledMsaSemantics {
            alternatives: vec![vec![SemOp::Person {
                role: SemRole::Erg,
                value: SemPerson::First,
            }]],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        },
    );
    let dtr = translate_with_mode(&lex, &[word(&["=see", "+bad"])], TranslateMode::Explain);
    let dexp = dtr.readings[0].explain.as_ref().expect("explain");
    let aff = dexp.pieces.iter().find(|p| p.piece == 1).expect("affix");
    assert_eq!(aff.outcome, PieceOutcome::NotSaid);
    assert_eq!(aff.error_reason, Some(ErrorReason::UnsupportedDerivation));
}

#[test]
fn split_shared_reading_preserves_metadata_and_partitions_senses() {
    let mut lex = lexicon(vec![
        entry("s1", &["bat"], &[]),
        entry("s2", &["bat"], &[]),
        entry("unk", &[], &[]),
    ]);
    let a1 = word(&["=s1", "-unk"]);
    let a2 = word(&["=s2"]);
    let sig1 = analysis_signature(&lex, &a1);
    lex.set_wfi_glosses_for_analysis("bat".into(), sig1, vec!["bat-? ".trim().into()]);
    let tr = translate_word(
        &lex,
        "bat",
        &[a1.clone(), a2.clone()],
        TranslateMode::Explain,
        true,
    );
    assert_eq!(tr.readings[0].source, Source::WordGloss);
    assert_eq!(tr.readings[0].analyses, vec![0]);
    assert_eq!(tr.readings[0].senses, vec!["ss1"]);
    assert!(!tr.readings[0].uncertain.is_empty());
    assert!(tr.readings[0].explain.is_some());

    // Direct split of a shared Literal reading with differing per_analysis marks.
    let mut lex2 = lexicon(vec![entry("x1", &["bat"], &[]), entry("x2", &["bat"], &[])]);
    let b1 = word(&["=x1"]);
    let b2 = word(&["=x2"]);
    let bsig1 = analysis_signature(&lex2, &b1);
    lex2.set_wfi_glosses_for_analysis("bat".into(), bsig1, vec!["bat".into()]);
    let tr2 = translate_word(&lex2, "bat", &[b1, b2], TranslateMode::Explain, true);
    assert_eq!(tr2.readings[0].source, Source::WordGloss);
    assert_eq!(tr2.readings[0].senses, vec!["sx1"]);
    assert!(tr2.readings[0].explain.is_some());
    assert_eq!(tr2.readings[1].source, Source::Entry);
    assert_eq!(tr2.readings[1].senses, vec!["sx2"]);
}

#[test]
fn covers_caps_exponential_tie_search_and_fails_conservatively() {
    let mut entries = vec![entry("s", &["root"], &[]), entry("a", &["aff"], &[])];
    for i in 0..300 {
        entries.push(entry(&format!("cf{i}"), &["tied"], &[&["s", "a"]]));
    }
    let lex = lexicon(entries);
    let pieces = word(&["=s", "-a"]);
    let w = crate::matching::Word::new(&lex, &pieces);
    let result = crate::matching::covers(&lex, &w);
    assert_eq!(result.len(), 1);
    assert!(result[0].entry.is_none());
    assert!(result[0].covered.is_empty());
    assert!(result[0].tie);
}
