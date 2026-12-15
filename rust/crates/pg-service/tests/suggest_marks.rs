//! `suggest` edits whole letter units: a letter with the combining marks that belong to it, whether the grammar lists the mark on its own (Tamil pulli, Devanagari virama, Arabic shadda) or the unit occurs only in its roots (#1349, #1313).

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("data/suggest-marks.xml");

fn session() -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    )
}

fn ask(session: &Session, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("s");
    line["op"] = json!("suggest");
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

/// The suggestions for `word` at one edit.
fn offered(session: &Session, word: &str) -> Vec<String> {
    let answer = ask(
        session,
        json!({"word": word, "maxEdits": 1, "timeoutMs": 10000}),
    );
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| s["word"].as_str().unwrap().to_string())
        .collect()
}

#[track_caller]
fn offers(typo: &str, intended: &str) {
    let got = offered(&session(), typo);
    assert!(
        got.iter().any(|w| w == intended),
        "{typo:?} should offer {intended:?}, got {got:?}"
    );
}

#[test]
fn a_tamil_final_pulli_that_is_missing_is_offered() {
    offers(
        "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}",
        "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}\u{bcd}",
    );
}

#[test]
fn a_tamil_letter_with_pulli_that_is_missing_is_offered() {
    offers(
        "\u{b95}\u{baa}\u{bb2}\u{bcd}",
        "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}\u{bcd}",
    );
}

#[test]
fn a_tamil_letter_with_pulli_can_be_substituted() {
    offers(
        "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb0}\u{bcd}",
        "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}\u{bcd}",
    );
}

#[test]
fn a_tamil_letter_with_pulli_mid_word_that_is_missing_is_offered() {
    offers(
        "\u{ba8}\u{bbe}\u{b9f}\u{bbf}\u{bb2}\u{bc7}",
        "\u{ba8}\u{bbe}\u{b9f}\u{bcd}\u{b9f}\u{bbf}\u{bb2}\u{bc7}",
    );
}

#[test]
fn an_extra_tamil_letter_with_pulli_is_still_deleted() {
    offers(
        "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}\u{bcd}\u{bae}\u{bcd}",
        "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}\u{bcd}",
    );
}

#[test]
fn a_tamil_vowel_sign_is_still_substituted() {
    offers(
        "\u{ba8}\u{bbe}\u{b9f}\u{bcd}\u{b9f}\u{bbf}\u{bb2}\u{bc8}",
        "\u{ba8}\u{bbe}\u{b9f}\u{bcd}\u{b9f}\u{bbf}\u{bb2}\u{bc7}",
    );
}

#[test]
fn a_devanagari_letter_with_virama_is_offered() {
    offers(
        "\u{915}\u{924}\u{93e}",
        "\u{915}\u{937}\u{94d}\u{924}\u{93e}",
    );
}

#[test]
fn a_latin_letter_with_two_stacked_marks_is_offered() {
    // The unit e + dot below + circumflex occurs only in a root.
    offers("tak", "t\u{1ec7}k");
}

#[test]
fn an_arabic_letter_with_shadda_is_offered() {
    offers("\u{643}\u{628}", "\u{643}\u{62a}\u{651}\u{628}");
}

#[test]
fn a_precomposed_letter_made_of_two_pieces_is_one_unit() {
    // U+0B94 (au) is U+0B92 + U+0BD7 in NFD; one substitution reaches it, not two edits.
    offers("\u{b92}\u{baa}", "\u{b94}\u{baa}");
}
