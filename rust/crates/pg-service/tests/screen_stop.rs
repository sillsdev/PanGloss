//! A screen build that the request stops (cancel or deadline) answers "stopped", never `no`, and is not kept: the next request builds again (#1072, ADR 0017).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use pg_cascade::{Interrupt, InterruptReason};
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const ROOTS: &str = include_str!("data/screen-guess-roots-grammar.xml");
/// A grammar with a phonological rule, so the foma phase of the build runs.
const PHON: &str = include_str!("data/effects-output-r2-assim.xml");

fn session(xml: &str) -> Session {
    Session::open(
        Arc::new(pg_grammar::load(xml).expect("fixture grammar loads")),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_guess(Some(false)),
        LoadReport::default(),
    )
}

fn screen_line() -> String {
    json!({"op": "screen", "id": "s", "words": ["abc"]}).to_string()
}

fn ask(session: &Session, cancel: &CancelToken) -> Value {
    let response = match Request::from_line(&screen_line()) {
        Ok(request) => pg_service::handle(session, request, &CallCtx { cancel }),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).expect("a response serializes")
}

/// An interrupt that lets `quiet` polls pass and then fires `reason`; the count of polls so far is `polls`.
fn after(quiet: usize, reason: InterruptReason, polls: &Arc<AtomicUsize>) -> Interrupt {
    let polls = Arc::clone(polls);
    Interrupt::from_poll(move || (polls.fetch_add(1, Ordering::Relaxed) >= quiet).then_some(reason))
}

#[test]
fn a_cancelled_first_build_answers_stopped_with_no_rows_and_the_next_request_builds() {
    let session = session(ROOTS);
    let cancel = CancelToken::new();
    cancel.cancel();
    let stopped = ask(&session, &cancel);
    assert_eq!(stopped["build"]["status"], "stopped", "{stopped}");
    assert_eq!(stopped["build"]["reason"], "cancelled");
    assert_eq!(stopped["stopReason"], "cancelled");
    assert_eq!(stopped["rows"], json!([]));
    assert_eq!(stopped["counts"]["no"], 0);
    let built = ask(&session, &CancelToken::new());
    assert_eq!(built["build"]["status"], "built", "{built}");
    assert_eq!(built["rows"].as_array().unwrap().len(), 1);
    assert!(built.get("stopReason").is_none());
}

#[test]
fn a_build_stopped_at_any_poll_keeps_nothing_and_the_next_call_builds() {
    for xml in [ROOTS, PHON] {
        let session = session(xml);
        let total = Arc::new(AtomicUsize::new(0));
        session
            .screen(&after(usize::MAX, InterruptReason::Cancelled, &total))
            .expect("an interrupt that never fires builds");
        let polls = total.load(Ordering::Relaxed);
        assert!(polls > 3, "the build polls between its operations: {polls}");
        // a fresh session per stop point: the build above kept its screen
        for quiet in (0..polls).step_by(1.max(polls / 40)) {
            let session = self::session(xml);
            let seen = Arc::new(AtomicUsize::new(0));
            let reason = if quiet % 2 == 0 {
                InterruptReason::Cancelled
            } else {
                InterruptReason::Deadline
            };
            let stopped = session.screen(&after(quiet, reason, &seen));
            assert_eq!(stopped.err(), Some(reason), "stop after {quiet} of {polls}");
            session
                .screen(&Interrupt::never())
                .expect("the next call builds, so the stop was not cached");
        }
    }
}

#[test]
fn a_built_screen_is_kept_and_a_later_interrupt_does_not_touch_it() {
    let session = session(ROOTS);
    let first = session.screen(&Interrupt::never()).unwrap() as *const _;
    let polls = Arc::new(AtomicUsize::new(0));
    let again = session
        .screen(&after(0, InterruptReason::Cancelled, &polls))
        .expect("a built screen answers without a build");
    assert!(std::ptr::eq(first, again));
    assert_eq!(polls.load(Ordering::Relaxed), 0);
}

#[test]
fn a_suggest_whose_first_screen_build_is_cancelled_runs_without_the_screen_and_the_next_builds() {
    let session = session(ROOTS);
    let ask = |cancel: &CancelToken| {
        let line = json!({"op": "suggest", "id": "g", "word": "abc"}).to_string();
        let request = Request::from_line(&line).expect("a suggest request parses");
        let response = pg_service::handle(&session, request, &CallCtx { cancel });
        serde_json::to_value(response).expect("a response serializes")
    };
    let cancel = CancelToken::new();
    cancel.cancel();
    let stopped = ask(&cancel);
    assert_eq!(stopped["screen"], "unavailable", "{stopped}");
    let next = ask(&CancelToken::new());
    assert_eq!(next["screen"], "used", "{next}");
}
