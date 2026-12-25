//! The `screen` op's choice of the template stage by the length of the request (#1663).

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pg_lexicon::AddRequest;
use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::screen::{BuildLimits, ScreenSession};
use crate::{CallCtx, CancelToken, Session};

const STAGE_GRAMMAR: &str = include_str!("../../tests/data/screen-template-stage-grammar.xml");
const ROOTS: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

fn session(grammar: &str) -> Session {
    Session::open_hc_xml(grammar, EngineConfig::cli().with_guess(Some(false))).unwrap()
}

fn send(session: &Session, request: &Value) -> Value {
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let response = crate::handle_line(session, &request.to_string(), &ctx);
    let answer = serde_json::to_value(&response).unwrap();
    assert_eq!(answer["type"], "result", "{answer}");
    answer
}

fn request(count: usize) -> Value {
    let words: Vec<&str> = (0..count).map(|i| ["taks", "task", "ta"][i % 3]).collect();
    json!({"op": "screen", "id": "1", "words": words})
}

/// The stage reported, and the outcome of the first three words.
fn told(answer: &Value) -> (Value, Vec<Value>) {
    let rows = answer["rows"].as_array().unwrap();
    (
        answer["build"]["templateStage"].clone(),
        rows.iter().take(3).map(|r| r["outcome"].clone()).collect(),
    )
}

fn ask(session: &Session, count: usize) -> (Value, Vec<Value>) {
    told(&send(session, &request(count)))
}

/// Sends `request` until the second screen is no longer building.
fn settled(session: &Session, request: &Value) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let answer = send(session, request);
        if answer["build"]["templateStage"] != "building" {
            return answer;
        }
        assert!(Instant::now() < deadline, "still building");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn plain(stage: &str) -> (Value, Vec<Value>) {
    (json!(stage), vec![json!("yes"), json!("yes"), json!("yes")])
}

fn staged() -> (Value, Vec<Value>) {
    (
        json!("built"),
        vec![json!("yes"), json!("no"), json!("yes")],
    )
}

const SHORT: &str = "none (fewer than 800 words)";

/// A session whose plain screen is ready, so a test can act on the second build alone.
fn warm(grammar: &str) -> Session {
    let session = session(grammar);
    assert_eq!(ask(&session, 799), plain(SHORT));
    session
}

fn stage_builds(session: &Session) -> usize {
    let probe = &session.screen_builds().probe;
    probe.stage_started.load(Ordering::SeqCst)
}

#[test]
fn a_long_request_gets_the_stage_and_a_short_one_stays_plain() {
    let session = warm(STAGE_GRAMMAR);
    assert_eq!(stage_builds(&session), 0);
    assert_eq!(told(&settled(&session, &request(800))), staged());
    assert_eq!(ask(&session, 800), staged());
    assert_eq!(ask(&session, 3), plain(SHORT));
    assert_eq!(stage_builds(&session), 1);
}

#[test]
fn the_plain_screen_answers_long_requests_while_the_stage_builds() {
    let session = warm(STAGE_GRAMMAR);
    session.screen_builds().probe.hold_build(true);
    let mut timed = request(800);
    timed["wordTimeoutMs"] = json!(60_000);
    std::thread::scope(|scope| {
        for id in 2..6 {
            let mut timed = timed.clone();
            timed["id"] = json!(id.to_string());
            let session = &session;
            scope.spawn(move || {
                let answer = send(session, &timed);
                assert_eq!(told(&answer), plain("building"));
                assert!(answer.get("stopReason").is_none(), "{answer}");
                assert_eq!(answer["rows"].as_array().unwrap().len(), 800);
            });
        }
    });
    session.screen_builds().probe.hold_build(false);
    assert_eq!(told(&settled(&session, &timed)), staged());
    assert_eq!(stage_builds(&session), 1);
}

#[test]
fn a_failed_stage_build_is_named_and_not_tried_again() {
    let panicked = warm(STAGE_GRAMMAR);
    let probe = &panicked.screen_builds().probe;
    probe.panic_build.store(true, Ordering::SeqCst);
    let first = told(&settled(&panicked, &request(800)));
    probe.panic_build.store(false, Ordering::SeqCst);
    let why = "failed (the screen build panicked (test build panic); it is not retried)";
    assert_eq!(first, plain(why));
    assert_eq!(ask(&panicked, 800), plain(why));
    assert_eq!(stage_builds(&panicked), 1);

    let no_thread = warm(STAGE_GRAMMAR);
    let probe = &no_thread.screen_builds().probe;
    probe.refuse_spawn.store(true, Ordering::SeqCst);
    let why = "failed (could not start the screen build thread: test refusal)";
    for _ in 0..2 {
        assert_eq!(ask(&no_thread, 800), plain(why));
    }
    assert_eq!(stage_builds(&no_thread), 0);
}

#[test]
fn a_stage_over_the_byte_limit_is_refused_and_the_plain_screen_answers() {
    let grammar = Arc::new(pg_grammar::load(STAGE_GRAMMAR).unwrap());
    let within = |bytes| BuildLimits {
        bytes,
        ..BuildLimits::default()
    };
    let (mut low, mut high) = (0, BuildLimits::default().bytes);
    while low + 1 < high {
        let mid = low + (high - low) / 2;
        let built = ScreenSession::build_within(Arc::clone(&grammar), within(mid)).unwrap();
        if built.refusal().is_none() {
            high = mid;
        } else {
            low = mid;
        }
    }
    let session = session(STAGE_GRAMMAR).with_build_limits(within(high));
    let answer = settled(&session, &request(800));
    assert_eq!(told(&answer), plain("budget.construction"));
    assert_eq!(ask(&session, 800), plain("budget.construction"));
}

#[test]
fn closing_the_session_stops_the_stage_build() {
    let session = warm(STAGE_GRAMMAR);
    let screens = Arc::clone(session.screen_builds());
    screens.probe.hold_build(true);
    assert_eq!(ask(&session, 800), plain("building"));
    drop(session);
    let deadline = Instant::now() + Duration::from_secs(20);
    while screens.probe.stage_finished.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "the build goes on");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn the_stage_answers_queries_and_a_case_policy_as_the_plain_screen_does() {
    let session = warm(STAGE_GRAMMAR);
    let mut asked = request(800);
    asked["casePolicy"] = json!("written-then-lower");
    asked["queries"] = json!([{"name": "q", "objects": [{"kind": "root", "id": "le1"}]}]);
    let answer = settled(&session, &asked);
    assert_eq!(told(&answer), staged());
    assert_ne!(answer["rows"][1]["affected"], "maybe", "{answer}");
    assert_eq!(answer["rows"][0]["affected"], "maybe", "{answer}");
}

#[test]
fn the_stage_screens_added_stems_and_keeps_ruling_out_misses() {
    let session = warm(STAGE_GRAMMAR);
    let lexicon = session.lexicon().expect("the grammar takes stems");
    let signature = lexicon.catalog().signatures()[0].id.clone();
    let added = AddRequest {
        stem: "tas".into(),
        gloss: String::new(),
        signatures: vec![signature],
        expected_revision: None,
    };
    lexicon.add(added).expect("the stem is added");
    let answer = settled(&session, &request(800));
    // `tas` + suffix `k` (`mr0`) makes `task` valid now too.
    let outcomes = vec![json!("yes"), json!("yes"), json!("yes")];
    assert_eq!(told(&answer), (json!("built"), outcomes));
    let mut check_words = vec!["tas", "task", "tasmk", "tamk"];
    check_words.resize(800, "ta");
    let with_added = settled(
        &session,
        &json!({"op": "screen", "id": "2", "words": check_words}),
    );
    assert_eq!(
        with_added["build"]["templateStage"], "built",
        "{with_added}"
    );
    assert_eq!(with_added["rows"][0]["outcome"], "yes", "{with_added}");
    assert_eq!(with_added["rows"][1]["outcome"], "yes", "{with_added}");
    assert_eq!(with_added["rows"][2]["outcome"], "no", "{with_added}");
    assert_eq!(with_added["rows"][3]["outcome"], "no", "{with_added}");
}

#[test]
fn a_grammar_without_templates_reports_no_stage_for_a_long_request() {
    let session = session(ROOTS);
    assert_eq!(ask(&session, 3).0, json!(SHORT));
    let answer = settled(&session, &request(800));
    assert_eq!(told(&answer).0, json!("none"));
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
