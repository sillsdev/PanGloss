//! A compound non-head root's stem name answers to its own features, not the whole word's (machine#663, divergence 142).

use pg_conformance_fixtures::require_fixture;
use pg_grammar::load;
use pg_parse::Morpher;

const FIXTURE_ENTRIES: &str = "<LexicalEntry id=\"eK\"";

/// The fixture grammar, plus a head entry MON whose default allomorph `mon` and stem-named `mo` (snIll) mirror LST.
fn grammar_xml() -> String {
    let path = require_fixture("edge-cases", "compound-nonhead-stem-name").grammar_path();
    let xml = std::fs::read_to_string(path).expect("read fixture grammar");
    let mon = "<LexicalEntry id=\"eM\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"aMd\"><PhoneticShape>mon</PhoneticShape></Allomorph><Allomorph id=\"aMs\" stemName=\"snIll\"><PhoneticShape>mo</PhoneticShape></Allomorph></Allomorphs><MorphemeId>MON</MorphemeId><Gloss>mon</Gloss></LexicalEntry>\n          ";
    assert!(xml.contains(FIXTURE_ENTRIES));
    xml.replacen(FIXTURE_ENTRIES, &format!("{mon}{FIXTURE_ENTRIES}"), 1)
}

fn readings(morpher: &Morpher, word: &str) -> usize {
    let sig = morpher.parse_word(word).signature();
    if sig.is_empty() || sig == "-" {
        0
    } else {
        sig.split(';').count()
    }
}

#[test]
fn nonhead_default_allomorph_survives_the_heads_case_and_head_roots_stay_excluded() {
    let grammar = load(&grammar_xml()).expect("load grammar");
    let morpher = Morpher::new(&grammar, usize::MAX);
    // Non-head LST under an illative head: the default `dan` is no longer excluded by the head's case=ill.
    assert!(readings(&morpher, "dangilii") > 0, "dangilii");
    // The stem-named allomorph is required-matched against LST's own features, which carry no case: `da` fits no head cell.
    assert_eq!(readings(&morpher, "dagilma"), 0, "dagilma");
    assert_eq!(readings(&morpher, "dagilii"), 0, "dagilii");
    // Controls unchanged.
    assert!(readings(&morpher, "dangilma") > 0, "dangilma");
    assert!(readings(&morpher, "korgilii") > 0, "korgilii");
    // A head root is still checked against the whole word: `mon` is excluded by case=ill, `mo` is required by it.
    assert_eq!(readings(&morpher, "kormonii"), 0, "kormonii");
    assert!(readings(&morpher, "kormoii") > 0, "kormoii");
    assert_eq!(readings(&morpher, "kormoma"), 0, "kormoma");
    assert!(readings(&morpher, "kormonma") > 0, "kormonma");
}
