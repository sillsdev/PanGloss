use std::sync::{Arc, Mutex};

use pg_parse::EngineConfig;
use serde_json::{json, Value};
use web_time::{Duration, Instant};

use super::*;
use crate::{handle_framed, CallCtx, CancelToken, Request, Response};

const GRAMMAR: &str = include_str!("../../tests/data/suggest-diacritic.xml");

fn session() -> Session {
    Session::open_hc_xml(GRAMMAR, EngineConfig::cli().with_work_cap(5_000_000)).unwrap()
}

/// Makes `firstAnswerMs` due the moment a request starts, so a partial frame is certain without a slow word.
struct Due;

impl Due {
    fn now() -> Self {
        SKEW.with(|skew| skew.set((10_000, false)));
        Self
    }

    /// Due only once the search has found a suggestion, so the partial carries one.
    fn after_the_first_suggestion() -> Self {
        SKEW.with(|skew| skew.set((10_000, true)));
        Self
    }
}

impl Drop for Due {
    fn drop(&mut self) {
        SKEW.with(|skew| skew.set((0, false)));
    }
}

type OnFrame = Box<dyn Fn(Response) + Send + Sync>;

/// The frames before the final one, and the final one.
fn ask_with(
    session: &Session,
    fields: Value,
    token: &CancelToken,
    on_frame: impl Fn(&Value) + Send + Sync + 'static,
) -> (Vec<Value>, Value) {
    let mut line = fields;
    line["id"] = json!("s");
    line["op"] = json!("suggest");
    let frames = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&frames);
    let sink: OnFrame = Box::new(move |frame: Response| {
        let frame = serde_json::to_value(frame).unwrap();
        seen.lock().unwrap().push(frame.clone());
        on_frame(&frame);
    });
    let last = match Request::from_value(line) {
        Ok(request) => handle_framed(
            session,
            request,
            &CallCtx {
                cancel: token,
                marks: None,
            },
            Some(sink),
        ),
        Err(refused) => *refused,
    };
    let frames = frames.lock().unwrap().clone();
    (frames, serde_json::to_value(last).unwrap())
}

fn ask(session: &Session, fields: Value) -> (Vec<Value>, Value) {
    ask_with(session, fields, &CancelToken::new(), |_| {})
}

#[test]
fn a_request_without_the_field_gets_one_frame_and_a_repeat_is_the_same_bytes() {
    let session = session();
    let (frames, first) = ask(&session, json!({"word": "kem"}));
    assert!(frames.is_empty());
    assert_eq!(first["type"], "result");
    assert!(first.get("stage").is_none(), "{first}");
    let (_, second) = ask(&session, json!({"word": "kem"}));
    assert_eq!(first, second, "a kept answer is the answer it kept");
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
fn the_partial_comes_once_before_the_final_with_the_same_id() {
    let session = session();
    let _due = Due::now();
    let (frames, last) = ask(
        &session,
        json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}),
    );
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0]["type"], "partial");
    assert_eq!(frames[0]["id"], "s");
    assert_eq!(frames[0]["op"], "suggest");
    assert_eq!(frames[0]["stage"], 1);
    // Due at once, the partial may go before the search has published a group; any group it carries is the cut one.
    for group in frames[0]["results"].as_array().unwrap() {
        assert_eq!(group["stopReason"], "stage");
        assert_eq!(group["complete"], false);
    }
    assert_eq!(last["type"], "result");
    assert_eq!(last["id"], "s");
    assert_eq!(last["stage"], 2);
}

#[test]
fn a_partial_is_a_prefix_of_the_final_answer_for_each_language() {
    let session = session();
    let _due = Due::after_the_first_suggestion();
    let (frames, last) = ask(
        &session,
        json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 2000, "maxSuggestions": 20}),
    );
    assert_eq!(frames.len(), 1, "{frames:?}");
    let shown = frames[0]["results"].as_array().unwrap();
    assert!(
        shown
            .iter()
            .any(|g| !g["suggestions"].as_array().unwrap().is_empty()),
        "the partial shows a suggestion: {frames:?}"
    );
    let finished = last["results"].as_array().unwrap();
    assert!(shown.len() <= finished.len());
    for (early, late) in shown.iter().zip(finished) {
        assert_eq!(early["language"], late["language"]);
        let (early, late) = (
            early["suggestions"].as_array().unwrap(),
            late["suggestions"].as_array().unwrap(),
        );
        assert!(early.len() <= late.len());
        assert_eq!(
            early[..],
            late[..early.len()],
            "nothing shown is dropped or reordered"
        );
    }
}

#[test]
fn a_cancelled_request_sends_no_partial_and_an_uncancelled_one_does() {
    let request: SuggestRequest =
        serde_json::from_value(json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}))
            .unwrap();
    for (cancelled, expected) in [(true, 0), (false, 1)] {
        let token = CancelToken::new();
        let sent = Arc::new(Mutex::new(0));
        let seen = Arc::clone(&sent);
        let bounds = Bounds::unbounded(&token).with_partial(Some(PartialSink::new(move |_| {
            *seen.lock().unwrap() += 1;
        })));
        let _due = Due::now();
        if cancelled {
            token.cancel();
        }
        let stage = Stage::of(&request, &bounds, "kem".to_string()).unwrap();
        stage.emit();
        drop(stage);
        assert_eq!(*sent.lock().unwrap(), expected, "cancelled: {cancelled}");
    }
}

#[test]
fn a_kept_answer_is_the_final_frame_alone() {
    let session = session();
    let _ = ask(&session, json!({"word": "kem"}));
    let _due = Due::now();
    let (frames, last) = ask(
        &session,
        json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}),
    );
    assert!(frames.is_empty());
    assert_eq!(last["stage"], 2);
    assert_eq!(last["results"][0]["complete"], true);
}

#[test]
fn a_cancel_between_the_partial_and_the_final_ends_the_search_and_keeps_nothing() {
    let session = session();
    let token = CancelToken::new();
    let trip = token.clone();
    let _due = Due::now();
    let (frames, last) = ask_with(
        &session,
        json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}),
        &token,
        move |_| trip.cancel(),
    );
    assert_eq!(frames.len(), 1);
    assert_eq!(last["type"], "result");
    assert_eq!(last["results"][0]["stopReason"], "cancelled", "{last}");
    assert_eq!(session.suggestions.lock().unwrap().len(), 0);
}

#[test]
fn a_cancelled_request_is_never_answered_from_the_kept_answers() {
    let session = session();
    let _ = ask(&session, json!({"word": "kem"}));
    let token = CancelToken::new();
    token.cancel();
    let (_, last) = ask_with(&session, json!({"word": "kem"}), &token, |_| {});
    assert_eq!(last["results"][0]["stopReason"], "cancelled", "{last}");
}

#[test]
fn a_failure_after_the_partial_is_the_terminal_error_frame() {
    let session = session();
    let _due = Due::now();
    let (frames, last) = ask_with(
        &session,
        json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}),
        &CancelToken::new(),
        |_| panic!("the host's writer failed"),
    );
    assert_eq!(frames.len(), 1);
    assert_eq!(last["type"], "error");
    assert_eq!(last["code"], "internal");
    assert_eq!(last["id"], "s");
}

#[test]
fn a_timer_sends_the_partial_while_the_search_is_busy_elsewhere() {
    let token = CancelToken::new();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&sent);
    let bounds = Bounds::unbounded(&token).with_partial(Some(PartialSink::new(move |body| {
        seen.lock()
            .unwrap()
            .push((Instant::now(), serde_json::to_value(body).unwrap()));
    })));
    let request: SuggestRequest =
        serde_json::from_value(json!({"word": "kem", "firstAnswerMs": 30, "timeoutMs": 100}))
            .unwrap();
    let started = Instant::now();
    let stage = Stage::of(&request, &bounds, "kem".to_string()).unwrap();
    stage.set_screen(None);
    while sent.lock().unwrap().is_empty() && started.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let frames = sent.lock().unwrap().clone();
    assert_eq!(
        frames.len(),
        1,
        "nothing polled the stage; the timer sent it"
    );
    let late = frames[0].0 - started;
    assert!(late >= Duration::from_millis(30), "{late:?}");
    assert_eq!(frames[0].1["results"], json!([]), "nothing published yet");
    drop(stage);
    assert_eq!(sent.lock().unwrap().len(), 1);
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
