//! A compound non-head root's required stem name is not enforced; its excluded stem names answer to its own features (machine#663, divergence 142).

use pg_conformance_fixtures::require_fixture;
use pg_grammar::load;
use pg_parse::Morpher;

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

/// The fixture grammar plus a head entry MON (default `mon`, stem-named `mo`, mirroring LST) and the sme shape of the lane repro: GUO with a default `guovlu` and an oblique stem `guovllu` (stem name snIll, case=ill; a Nom head is outside it), as a non-head of the head STV `stivra`.
fn grammar_xml() -> String {
    let path = require_fixture("edge-cases", "compound-nonhead-stem-name").grammar_path();
    let xml = std::fs::read_to_string(path).expect("read fixture grammar");
    assert!(xml.contains(FIXTURE_ENTRIES) && xml.contains(FIXTURE_SEGMENTS));
    let segments: String = [("cu", "u"), ("cv", "v"), ("cs", "s"), ("ct", "t")]
        .iter()
        .map(|(i, r)| seg(i, r))
        .collect();
    let entries = [
        entry("eM", "mon", Some("mo"), "MON"),
        entry("eG", "guovlu", Some("guovllu"), "GUO"),
        entry("eS", "stivra", None, "STV"),
    ]
    .concat();
    xml.replacen(
        FIXTURE_SEGMENTS,
        &format!("{segments}{FIXTURE_SEGMENTS}"),
        1,
    )
    .replacen(FIXTURE_ENTRIES, &format!("{entries}{FIXTURE_ENTRIES}"), 1)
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
    // Required direction, head outside the region (the sme Sg Nom head): `da` is not required-matched for a non-head, so it parses (hc.dll: no parse).
    assert!(readings(&morpher, "dagilma") > 0, "dagilma");
    // Controls unchanged.
    assert!(readings(&morpher, "dangilma") > 0, "dangilma");
    assert!(readings(&morpher, "korgilii") > 0, "korgilii");
}

#[test]
fn sme_shape_oblique_first_member_parses_under_every_head_cell() {
    let grammar = load(&grammar_xml()).expect("load grammar");
    let morpher = Morpher::new(&grammar, usize::MAX);
    // The oblique stem `guovllu` before a head cell inside snIll's region (illative) and before one outside it (the feature-less cell), as guovllustivrrat and guovllurádji in the lane.
    assert!(readings(&morpher, "guovllustivraii") > 0, "ill head");
    assert!(readings(&morpher, "guovllustivrama") > 0, "plain head");
    // The default shape is not excluded by the head's case either (sajusdola, guovlustivrrat).
    assert!(
        readings(&morpher, "guovlustivraii") > 0,
        "default, ill head"
    );
    assert!(
        readings(&morpher, "guovlustivrama") > 0,
        "default, plain head"
    );
}

#[test]
fn nonhead_readings_are_one_per_surface_allomorph() {
    let grammar = load(&grammar_xml()).expect("load grammar");
    let morpher = Morpher::new(&grammar, usize::MAX);
    // `guovllu` and `guovlu` are different surface shapes, so waiving the required match gives each word exactly the readings it had for its own allomorph (no twin from the other shape).
    let a = signatures(&morpher, "guovllustivrama");
    let b = signatures(&morpher, "guovlustivrama");
    assert_eq!(
        a.matches("GUO").count(),
        b.matches("GUO").count(),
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
