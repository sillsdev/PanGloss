//! A call that carries a host cancel (`callWithCancel`) stops cleanly, before it works and while it runs.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use pg_wasm::session::{PanGlossSession, PanGlossSessionBuilder};
use serde_json::{json, Value};

fn session() -> PanGlossSession {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-parse/tests/data/trace-family.xml");
    PanGlossSessionBuilder::new()
        .grammar_xml(&std::fs::read_to_string(path).unwrap(), None)
        .unwrap()
        .open()
        .unwrap_or_else(|e| panic!("session opens: {}", e.message))
}

fn call(session: &PanGlossSession, request: &Value, probe: impl Fn() -> bool + 'static) -> Value {
    let answer = pg_wasm::call_with_probe(
        session.session(),
        session.marks(),
        &request.to_string(),
        probe,
    );
    serde_json::from_str(&answer).unwrap()
}

fn many_checks(words: usize) -> Value {
    let checks: Vec<Value> = (0..words)
        .map(|i| {
            let word: String = (0..8)
                .map(|digit| ['v', 'e', 'm'][(i / 3usize.pow(digit)) % 3])
                .collect();
            json!({ "word": word })
        })
        .collect();
    json!({"id": "c", "op": "check", "checks": checks})
}

fn skipped(answer: &Value) -> usize {
    answer["results"]
        .as_array()
        .map_or(0, |r| r.iter().filter(|w| w["status"] == "skipped").count())
}

#[test]
fn a_cancel_set_before_the_call_stops_a_check_at_once() {
    let session = session();
    let cancelled = call(&session, &many_checks(200), || true);
    assert_eq!(cancelled["type"], "result", "{cancelled}");
    assert_eq!(cancelled["stopReason"], "cancelled", "{cancelled}");
    assert_eq!(skipped(&cancelled), 200, "no word was worked on");
    let finished = call(&session, &many_checks(200), || false);
    assert!(finished.get("stopReason").is_none(), "{finished}");
    assert_eq!(skipped(&finished), 0);
}

#[test]
fn a_cancel_that_arrives_while_the_call_runs_stops_it_between_words() {
    let session = session();
    let polls = Rc::new(Cell::new(0usize));
    let seen = Rc::clone(&polls);
    let answer = call(&session, &many_checks(400), move || {
        seen.set(seen.get() + 1);
        seen.get() > 25
    });
    assert_eq!(answer["stopReason"], "cancelled", "{answer}");
    let left = skipped(&answer);
    assert!(left > 0 && left < 400, "{left} of 400 words skipped");
    assert!(polls.get() > 25);
}

#[test]
fn a_cancel_stops_a_parse_inside_the_search_and_not_just_between_ops() {
    let session = session();
    let request = json!({"id": "p", "op": "parse", "word": "vemvemvemvemvemvem"});
    let cancelled = call(&session, &request, || true);
    assert_eq!(cancelled["type"], "result", "{cancelled}");
    assert_eq!(cancelled["stopReason"], "cancelled", "{cancelled}");
}

#[test]
fn a_session_with_no_cancel_view_answers_like_call() {
    let session = session();
    let request = many_checks(5).to_string();
    let with = session.call_with_cancel(&request, None, None);
    let without = session.call(&request, None);
    assert_eq!(with, without);
}

fn screened() -> PanGlossSession {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/fixtures/wasm-session/screen.pgpack");
    PanGlossSessionBuilder::new()
        .pack(&std::fs::read(path).unwrap(), None)
        .unwrap()
        .open()
        .unwrap_or_else(|e| panic!("session opens: {}", e.message))
}

#[test]
fn a_cancel_stops_a_screened_suggest_and_the_session_answers_the_next_one() {
    let session = screened();
    let request = json!({"id": "s", "op": "suggest", "word": "daxdax"});
    let cancelled = call(&session, &request, || true);
    assert_eq!(
        cancelled["results"][0]["stopReason"], "cancelled",
        "{cancelled}"
    );
    let polls = Rc::new(Cell::new(0usize));
    let seen = Rc::clone(&polls);
    let mid = call(&session, &request, move || {
        seen.set(seen.get() + 1);
        seen.get() > 3
    });
    assert_eq!(mid["results"][0]["stopReason"], "cancelled", "{mid}");
    assert!(
        polls.get() > 3,
        "the search polled the cancel {} times",
        polls.get()
    );
    let finished = call(&session, &request, || false);
    assert!(
        finished["results"][0].get("stopReason").is_none(),
        "{finished}"
    );
    assert_eq!(finished["screen"], "used", "{finished}");
}

#[test]
fn a_session_opens_with_its_screens_built_so_no_suggest_builds_one() {
    let session = screened();
    let answer = call(
        &session,
        &json!({"id": "s", "op": "suggest", "word": "dax"}),
        || false,
    );
    assert_eq!(answer["screen"], "used", "{answer}");
}
