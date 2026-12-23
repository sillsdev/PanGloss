//! The `screen` op's choice of the template stage by the length of the request (#1663).

use serde_json::{json, Value};

use pg_parse::EngineConfig;

use crate::{CallCtx, CancelToken, Session};

const STAGE_GRAMMAR: &str = include_str!("../../tests/data/screen-template-stage-grammar.xml");
const ROOTS: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

fn session(grammar: &str) -> Session {
    Session::open_hc_xml(grammar, EngineConfig::cli().with_guess(Some(false))).unwrap()
}

/// The stage reported, and the outcome of the first three words, for a request of `count` words.
fn ask(session: &Session, count: usize) -> (Value, Vec<Value>) {
    let words: Vec<&str> = (0..count).map(|i| ["taks", "task", "ta"][i % 3]).collect();
    let request = json!({"op": "screen", "id": "1", "words": words});
    let cancel = CancelToken::new();
    let response = crate::handle_line(
        session,
        &request.to_string(),
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    let answer = serde_json::to_value(&response).unwrap();
    assert_eq!(answer["type"], "result", "{answer}");
    let rows = answer["rows"].as_array().unwrap();
    (
        answer["build"]["templateStage"].clone(),
        rows.iter().take(3).map(|r| r["outcome"].clone()).collect(),
    )
}

#[test]
fn a_long_request_gets_the_stage_and_a_short_one_stays_plain() {
    let session = session(STAGE_GRAMMAR);
    session.prebuild_screen();
    let short = (
        json!("none (fewer than 800 words)"),
        vec![json!("yes"), json!("yes"), json!("yes")],
    );
    assert_eq!(ask(&session, 799), short);
    for _ in 0..2 {
        assert_eq!(
            ask(&session, 800),
            (
                json!("built"),
                vec![json!("yes"), json!("no"), json!("yes")]
            )
        );
    }
    assert_eq!(ask(&session, 3), short);
}

#[test]
fn a_grammar_without_templates_reports_no_stage_at_any_length() {
    let session = session(ROOTS);
    for count in [3, 800] {
        assert_eq!(ask(&session, count).0, json!("none"));
    }
}

#[test]
fn preloaded_layers_answer_a_long_request_as_they_are() {
    let grammar = pg_grammar::load(STAGE_GRAMMAR).unwrap();
    let layers = pg_foma::cascade_intersect::build_cascade(
        &grammar,
        false,
        &mut pg_cascade::BuildMeter::default_limits(),
    )
    .unwrap()
    .0;
    let session = session(STAGE_GRAMMAR).with_screen_layers(layers);
    let (stage, outcomes) = ask(&session, 800);
    assert_eq!(stage, Value::Null);
    assert_eq!(outcomes[1], json!("yes"));
}
