//! A compound non-head root's required stem name is not enforced; its excluded stem names answer to its own features (machine#663, divergence 142).

use pg_conformance_fixtures::require_fixture;
use pg_grammar::load;
use pg_parse::{Morpher, ParseOptions};

const FIXTURE_ENTRIES: &str = "<LexicalEntry id=\"eK\"";
const FIXTURE_SEGMENTS: &str = "</SegmentDefinitions>";

fn seg(id: &str, rep: &str) -> String {
    format!("<SegmentDefinition id=\"{id}\"><Representations><Representation>{rep}</Representation></Representations></SegmentDefinition>")
}

fn entry(id: &str, default: &str, named: Option<&str>, gloss: &str) -> String {
    let named = named
        .map(|n| format!("<Allomorph id=\"{id}s\" stemName=\"snIll\"><PhoneticShape>{n}</PhoneticShape></Allomorph>"))
        .unwrap_or_default();
    format!("<LexicalEntry id=\"{id}\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"{id}d\"><PhoneticShape>{default}</PhoneticShape></Allomorph>{named}</Allomorphs><MorphemeId>{gloss}</MorphemeId><Gloss>{gloss}</Gloss></LexicalEntry>\n          ")
}

/// The fixture grammar, plus whatever the later words need that the pinned suite lacks: a head entry MON (default `mon`, stem-named `mo`, mirroring LST), TAV with a default `tavlu` and an oblique stem `tavllu` (stem name snIll, case=ill; a Nom head is outside it) as a non-head of the head PEM `pemra`, and a pattern entry for guessing. A pin that already carries a piece is read as it is.
fn grammar_xml() -> String {
    let path = require_fixture("edge-cases", "compound-nonhead-stem-name").grammar_path();
    let mut xml = std::fs::read_to_string(path).expect("read fixture grammar");
    assert!(xml.contains(FIXTURE_ENTRIES) && xml.contains(FIXTURE_SEGMENTS));
    let segments: String = [
        ("cu", "u"),
        ("cv", "v"),
        ("ct", "t"),
        ("cp", "p"),
        ("ce", "e"),
    ]
    .iter()
    .filter(|(i, _)| !xml.contains(&format!("<SegmentDefinition id=\"{i}\">")))
    .map(|(i, r)| seg(i, r))
    .collect();
    let mut entries = String::new();
    if !xml.contains("<MorphemeId>TAV</MorphemeId>") {
        entries += &[
            entry("eM", "mon", Some("mo"), "MON"),
            entry("eG", "tavlu", Some("tavllu"), "TAV"),
            entry("eS", "pemra", None, "PEM"),
        ]
        .concat();
    }
    if !xml.contains("id=\"ePat\"") {
        entries += "<LexicalEntry id=\"ePat\"><Allomorphs><Allomorph id=\"aPat\" stemName=\"snIll\"><PhoneticShape>p[Any]*</PhoneticShape></Allomorph></Allomorphs><Gloss>pat</Gloss></LexicalEntry>\n          ";
    }
    xml = xml.replacen(
        FIXTURE_SEGMENTS,
        &format!("{segments}{FIXTURE_SEGMENTS}"),
        1,
    );
    xml.replacen(FIXTURE_ENTRIES, &format!("{entries}{FIXTURE_ENTRIES}"), 1)
}

fn readings(morpher: &Morpher, word: &str) -> usize {
    let sig = morpher.parse_word(word).signature();
    if sig.is_empty() || sig == "-" {
        0
    } else {
        sig.split(';').count()
    }
}

fn signatures(morpher: &Morpher, word: &str) -> String {
    morpher.parse_word(word).signature()
}

#[test]
fn nonhead_default_allomorph_survives_the_heads_case_and_required_stem_name_is_waived() {
    let grammar = load(&grammar_xml()).expect("load grammar");
    let morpher = Morpher::new(&grammar, usize::MAX);
    // Excluded direction: non-head LST under an illative head. The default `dan` is no longer excluded by the head's case=ill (hc.dll: no parse).
    assert!(readings(&morpher, "dangilii") > 0, "dangilii");
    // Required direction: the stem-named `da` fits an illative head's case (in snIll's region) with or without waiving, as in hc.dll.
    assert!(readings(&morpher, "dagilii") > 0, "dagilii");
    // Required direction, head outside the region (a Sg Nom head): `da` is not required-matched for a non-head, so it parses (hc.dll: no parse).
    assert!(readings(&morpher, "dagilma") > 0, "dagilma");
    // Controls unchanged.
    assert!(readings(&morpher, "dangilma") > 0, "dangilma");
    assert!(readings(&morpher, "korgilii") > 0, "korgilii");
}

#[test]
fn oblique_first_member_parses_under_every_head_cell() {
    let grammar = load(&grammar_xml()).expect("load grammar");
    let morpher = Morpher::new(&grammar, usize::MAX);
    // The oblique stem `tavllu` before a head cell inside snIll's region (illative) and before one outside it (the feature-less cell), .
    assert!(readings(&morpher, "tavllupemraii") > 0, "ill head");
    assert!(readings(&morpher, "tavllupemrama") > 0, "plain head");
    // The default shape is not excluded by the head's case either .
    assert!(readings(&morpher, "tavlupemraii") > 0, "default, ill head");
    assert!(
        readings(&morpher, "tavlupemrama") > 0,
        "default, plain head"
    );
}

#[test]
fn nonhead_readings_are_one_per_surface_allomorph() {
    let grammar = load(&grammar_xml()).expect("load grammar");
    let morpher = Morpher::new(&grammar, usize::MAX);
    // `tavllu` and `tavlu` are different surface shapes, so waiving the required match gives each word exactly the readings it had for its own allomorph (no twin from the other shape).
    let a = signatures(&morpher, "tavllupemrama");
    let b = signatures(&morpher, "tavlupemrama");
    assert_eq!(
        a.matches("TAV").count(),
        b.matches("TAV").count(),
        "{a} / {b}"
    );
}

#[test]
fn head_root_stem_names_are_still_enforced() {
    let grammar = load(&grammar_xml()).expect("load grammar");
    let morpher = Morpher::new(&grammar, usize::MAX);
    // A head root is checked against the whole word: `mon` is excluded by case=ill, `mo` is required by it.
    assert_eq!(readings(&morpher, "kormonii"), 0, "kormonii");
    assert!(readings(&morpher, "kormoii") > 0, "kormoii");
    assert_eq!(readings(&morpher, "kormoma"), 0, "kormoma");
    assert!(readings(&morpher, "kormonma") > 0, "kormonma");
}

#[test]
fn guessed_head_root_keeps_the_whole_word_required_match() {
    let grammar = load(&grammar_xml()).expect("load grammar");
    let morpher = Morpher::new(&grammar, usize::MAX);
    let guess = ParseOptions::default().with_guess_only(true);
    // The guessed root `pdda` is a head, so its stem-named pattern allomorph is required-matched against the whole word: only the illative word fits snIll.
    let n = |w: &str| morpher.parse_word_opts(w, &guess).analyses.len();
    assert!(n("pddaii") > 0, "pddaii");
    assert_eq!(n("pddama"), 0, "pddama");
}
