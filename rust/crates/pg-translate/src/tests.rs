//! The matching and ordering rules over an invented lexicon: entry `x` has MSA `mx` and sense `sx`.

use std::collections::BTreeMap;

use super::*;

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
    Lexicon::new(entries)
}

/// Pieces in written order: `=x` a stem, `+x` a derivational affix, `-x` an inflectional one.
fn word(written: &[&str]) -> Vec<Piece> {
    written
        .iter()
        .enumerate()
        .map(|(place, piece)| {
            let (mark, id) = piece.split_at(1);
            Piece {
                entry: id.to_string(),
                msa: format!("m{id}"),
                infl_type: None,
                kind: match mark {
                    "=" => Kind::Stem,
                    "+" => Kind::Derivational,
                    _ => Kind::Inflectional,
                },
                place,
                gloss: None,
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
    assert_eq!(readings[0].uncertain, [Uncertain::Literal]);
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
    assert_eq!(
        readings[0].not_said,
        [NotSaid {
            piece: 2,
            why: Why::Repeat
        }]
    );
    assert!(readings[0].uncertain.is_empty());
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
        [Uncertain::Literal, Uncertain::AffixOrder]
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
    let readings = translate(&lexicon, &analyses).readings;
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
fn a_doubled_affix_is_two_pieces_with_their_own_places() {
    let readings = read(&lexicon(vec![]), &["=cry", "+caus", "+caus"]);
    assert_eq!(texts(&readings), ["cry-CAUS-CAUS"]);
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
