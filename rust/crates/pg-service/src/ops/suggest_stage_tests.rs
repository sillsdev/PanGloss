use std::cell::RefCell;
use std::rc::Rc;

use pg_parse::EngineConfig;
use serde_json::{json, Value};
use web_time::{Duration, Instant};

use super::*;
use crate::{handle_framed, CallCtx, CancelToken, Request, Response};

const GRAMMAR: &str = include_str!("../../tests/data/suggest-diacritic.xml");

fn session() -> Session {
    Session::open_hc_xml(GRAMMAR, EngineConfig::cli().with_work_cap(5_000_000)).unwrap()
}

fn ask(session: &Session, fields: Value) -> (Vec<Value>, Value) {
    let mut line = fields;
    line["id"] = json!("s");
    line["op"] = json!("suggest");
    let frames = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&frames);
    let last = match Request::from_value(line) {
        Ok(request) => handle_framed(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
            Some(Box::new(move |frame: Response| {
                seen.borrow_mut().push(serde_json::to_value(frame).unwrap());
            })),
        ),
        Err(refused) => *refused,
    };
    let frames = frames.borrow().clone();
    (frames, serde_json::to_value(last).unwrap())
}

#[test]
fn a_request_without_the_field_gets_one_frame_and_no_stage() {
    let session = session();
    let (frames, last) = ask(&session, json!({"word": "kem"}));
    assert!(frames.is_empty());
    assert_eq!(last["type"], "result");
    assert!(last.get("stage").is_none(), "{last}");
}

#[test]
fn a_request_that_finishes_before_the_first_answer_sends_only_the_final_frame() {
    let session = session();
    let (frames, last) = ask(
        &session,
        json!({"word": "kem", "firstAnswerMs": 9000, "timeoutMs": 10000}),
    );
    assert!(frames.is_empty());
    assert_eq!(last["stage"], 2, "{last}");
}

#[test]
fn the_first_answer_is_sent_once_with_stage_1_and_what_was_found() {
    let token = CancelToken::new();
    let sent = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&sent);
    let bounds = Bounds::unbounded(&token).with_partial(Some(PartialSink::new(move |body| {
        seen.borrow_mut().push(serde_json::to_value(body).unwrap());
    })));
    let request: SuggestRequest =
        serde_json::from_value(json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}))
            .unwrap();
    let stage = Stage::of(&request, &bounds, "kem".to_string(), None).unwrap();
    let group = || super::super::SuggestGroup {
        language: None,
        source: crate::Source::Grammar,
        status: super::super::SuggestStatus::None,
        max_edits_applied: 1,
        suggestions: Vec::new(),
        complete: false,
        stop_reason: Some(crate::StopReason::Stage),
        limits: Vec::new(),
        candidates_tried: 0,
        verified: 0,
        screened_out: 0,
    };
    stage.checkpoint(Instant::now(), group);
    assert!(sent.borrow().is_empty(), "before firstAnswerMs");
    let old = Instant::now() - Duration::from_secs(1);
    stage.checkpoint(old, group);
    stage.checkpoint(old, group);
    let sent = sent.borrow();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["stage"], 1);
    assert_eq!(sent[0]["results"][0]["stopReason"], "stage");
    assert_eq!(sent[0]["results"][0]["complete"], false);
}

#[test]
fn a_finished_answer_is_kept_and_a_repeat_is_not_searched() {
    let session = session();
    let (_, first) = ask(&session, json!({"word": "kem"}));
    assert_eq!(first["results"][0]["complete"], true, "{first}");
    assert_eq!(session.suggestions.lock().unwrap().len(), 1);
    let before = session.cached_verdicts();
    let (_, second) = ask(&session, json!({"word": "kem"}));
    assert_eq!(first, second);
    assert_eq!(session.cached_verdicts(), before, "a hit asks no verdict");
    // A different bound that changes the answer is a different key.
    let _ = ask(&session, json!({"word": "kem", "maxSuggestions": 20}));
    assert_eq!(session.suggestions.lock().unwrap().len(), 2);
}

#[test]
fn a_cut_answer_is_never_kept() {
    let session = session();
    let (_, cut) = ask(&session, json!({"word": "kem", "maxSuggestions": 1}));
    if cut["results"][0]["complete"] == false {
        assert_eq!(session.suggestions.lock().unwrap().len(), 0);
    }
    let token = CancelToken::new();
    token.cancel();
    let request = Request::from_value(json!({"id": "c", "op": "suggest", "word": "kam"})).unwrap();
    let _ = crate::handle(
        &session,
        request,
        &CallCtx {
            cancel: &token,
            marks: None,
        },
    );
    let kept = session.suggestions.lock().unwrap().len();
    assert!(kept <= 1, "a cancelled search stores nothing: {kept}");
}

#[test]
fn ready_advertises_the_recommended_staging() {
    let ready = serde_json::to_value(session().ready()).unwrap();
    assert_eq!(
        ready["suggestStaging"],
        json!({"firstAnswerMs": 1000, "timeoutMs": 3000})
    );
}

#[test]
fn first_answer_ms_must_leave_room_before_the_deadline() {
    let session = session();
    for bad in [json!(0), json!(1000), json!(5000)] {
        let (_, last) = ask(&session, json!({"word": "kem", "firstAnswerMs": bad}));
        assert_eq!(last["type"], "error", "{bad}");
        assert_eq!(last["code"], "bad_request");
    }
}
