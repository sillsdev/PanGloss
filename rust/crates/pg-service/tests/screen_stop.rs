//! A request that stops (cancel or deadline) while the screen builds answers "stopped", never `no`; the build runs on under the session's limits and the next request finds it (#1072, #1124, ADR 0017).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use pg_cascade::{Interrupt, InterruptReason};
use pg_parse::EngineConfig;
use pg_service::screen::ScreenWaitError;
use pg_service::{
    CallCtx, CancelToken, GrammarSource, LoadReport, Request, ResourceProfile, Session,
};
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
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel,
                marks: None,
            },
        ),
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
fn a_request_stopped_while_waiting_leaves_the_build_to_finish() {
    for xml in [ROOTS, PHON] {
        for reason in [InterruptReason::Cancelled, InterruptReason::Deadline] {
            let session = session(xml);
            let polls = Arc::new(AtomicUsize::new(0));
            let stopped = session.screen(&after(0, reason, &polls));
            assert_eq!(stopped.err(), Some(ScreenWaitError::Interrupted(reason)));
            session
                .screen(&Interrupt::never())
                .expect("the build the stopped request left running finishes");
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
fn a_suggest_does_not_wait_for_the_first_screen_build_and_the_next_finds_it() {
    let session = session(ROOTS);
    let ask = || {
        let line = json!({"op": "suggest", "id": "g", "word": "abc"}).to_string();
        let request = Request::from_line(&line).expect("a suggest request parses");
        let response = pg_service::handle(
            &session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        );
        serde_json::to_value(response).expect("a response serializes")
    };
    let first = ask();
    assert!(
        ["building", "used"].contains(&first["screen"].as_str().unwrap()),
        "{first}"
    );
    session.screen(&Interrupt::never()).unwrap();
    let next = ask();
    assert_eq!(next["screen"], "used", "{next}");
}

#[test]
fn session_with_build_limits_applies_resource_profile_bytes() {
    let default_session = session(ROOTS);
    assert_eq!(
        default_session.screen_build_bytes(),
        ResourceProfile::Balanced.screen_build_bytes()
    );
    let low = session(ROOTS).with_build_limits(ResourceProfile::LowMemory.build_limits());
    assert_eq!(low.screen_build_bytes(), 512 << 20);
    let high = session(ROOTS).with_build_limits(ResourceProfile::Throughput.build_limits());
    assert_eq!(high.screen_build_bytes(), 8192 << 20);
}
