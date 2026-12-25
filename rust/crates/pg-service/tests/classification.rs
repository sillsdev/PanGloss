//! The classification ops: a judgment narrows the classes, and no request outlasts a cancel or grows without bound.

use std::sync::Arc;
use std::time::{Duration, Instant};

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Session};
use serde_json::{json, Value};

fn send(session: &Session, request: &Value) -> Value {
    let cancel = CancelToken::new();
    let response = pg_service::handle_line(
        session,
        &request.to_string(),
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    serde_json::to_value(response).expect("a response serializes")
}

/// A grammar with several classes, and a stem it holds.
fn session() -> (Session, String) {
    let fixture = pg_conformance_fixtures::discover()
        .into_iter()
        .find(|f| f.name == "spelling-coverage-compound-depth-prefix-zone")
        .expect("the fixture is in the suite");
    let stem = fixture.load_words_yaml().words[0].word.clone();
    let session = Session::open(
        Arc::new(fixture.load_grammar()),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::native_abi(),
        LoadReport::default(),
    );
    (session, stem)
}

fn matrix(session: &Session, stem: &str) -> Value {
    let answer = send(
        session,
        &json!({"id":"m","op":"classificationMatrix","stem":stem}),
    );
    answer["matrix"].clone()
}

fn guide(session: &Session, matrix: &Value, answers: &Value) -> Value {
    send(
        session,
        &json!({"id":"g","op":"classificationGuide","matrix":matrix,"answers":answers}),
    )
}

#[test]
fn a_judgment_changes_what_remains() {
    let (session, stem) = session();
    let matrix = matrix(&session, &stem);
    let start = guide(&session, &matrix, &json!([]));
    let form = start["next"]["id"].as_str().expect("a form to ask about");
    let left = |judgments: &[&str]| {
        let answers: Vec<Value> = judgments
            .iter()
            .map(|j| json!({"formId":form,"judgment":j}))
            .collect();
        guide(&session, &matrix, &json!(answers))["remaining"]
            .as_array()
            .expect("remaining")
            .clone()
    };
    let all = left(&[]);
    let (yes, no) = (left(&["yes"]), left(&["no"]));
    assert!(!yes.is_empty() && !no.is_empty(), "{start}");
    assert_eq!(
        yes.len() + no.len(),
        all.len(),
        "yes and no split the classes"
    );
    assert_eq!(left(&["yes", "no"]), no, "the later answer replaces");
    assert_eq!(left(&["unknown"]), all);
}

#[test]
fn a_matrix_with_more_forms_than_one_can_hold_is_refused() {
    let (session, stem) = session();
    let mut matrix = matrix(&session, &stem);
    let form = matrix["forms"][0].clone();
    matrix["forms"] = json!(vec![form; 129]);
    let answer = guide(&session, &matrix, &json!([]));
    assert_eq!(
        answer["reason"],
        json!("invalid_classification_matrix"),
        "{answer}"
    );
}

fn huge(stem: &str) -> Value {
    json!({"id":"long","op":"classificationMatrix","stem":stem,"budgets":{
        "maxForms":128,"maxDerivations":1_000_000_000u64,"maxCandidates":1_000_000_000u64,
        "maxSteps":1_000_000_000u64,"maxTimeMs":u64::MAX}})
}

#[test]
fn the_deadline_stops_a_large_matrix() {
    let (session, stem) = session();
    let mut request = huge(&stem);
    request["wordTimeoutMs"] = json!(100);
    let answer = send(&session, &request);
    assert_eq!(
        answer["matrix"]["truncationReason"],
        json!("timeLimit"),
        "{answer}"
    );
    assert_eq!(answer["matrix"]["exhaustive"], json!(false));
}

#[test]
fn a_cancel_stops_a_large_matrix() {
    let (session, stem) = session();
    let request = huge(&stem);
    std::thread::scope(|scope| {
        let long = scope.spawn(|| send(&session, &request));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!long.is_finished(), "the matrix ended before the cancel");
        let asked = Instant::now();
        let cancel = send(&session, &json!({"id":"c","op":"cancel","target":"long"}));
        assert_eq!(cancel["state"], json!("running"), "{cancel}");
        let answer = long.join().expect("the matrix answers");
        assert_eq!(
            answer["matrix"]["truncationReason"],
            json!("cancelled"),
            "{answer}"
        );
        assert!(
            asked.elapsed() < Duration::from_secs(20),
            "{:?}",
            asked.elapsed()
        );
    });
}

#[test]
fn a_cancel_stops_a_classification_guide() {
    let (session, stem) = session();
    let matrix = matrix(&session, &stem);
    let cancel = CancelToken::new();
    cancel.cancel();
    let request = json!({"id":"g","op":"classificationGuide","matrix":matrix,"answers":[]});
    let response = pg_service::handle_line(
        &session,
        &request.to_string(),
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    let answer = serde_json::to_value(response).expect("a response serializes");
    assert_eq!(answer["complete"], json!(false), "{answer}");
    assert_eq!(answer["stopReason"], json!("cancelled"), "{answer}");
}

#[test]
fn server_word_timeout_stops_classification_matrix() {
    let fixture = pg_conformance_fixtures::discover()
        .into_iter()
        .find(|f| f.name == "spelling-coverage-compound-depth-prefix-zone")
        .expect("the fixture is in the suite");
    let stem = fixture.load_words_yaml().words[0].word.clone();
    let session = Session::open(
        Arc::new(fixture.load_grammar()),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::native_abi().with_word_timeout(Some(Duration::from_millis(100))),
        LoadReport::default(),
    );
    let started = Instant::now();
    let answer = send(&session, &huge(&stem));
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        answer["matrix"]["truncationReason"],
        json!("timeLimit"),
        "{answer}"
    );
    assert_eq!(answer["matrix"]["exhaustive"], json!(false));
}

#[test]
fn server_word_timeout_stops_classification_guide() {
    let (normal_session, stem) = session();
    let matrix = matrix(&normal_session, &stem);
    let fixture = pg_conformance_fixtures::discover()
        .into_iter()
        .find(|f| f.name == "spelling-coverage-compound-depth-prefix-zone")
        .expect("the fixture is in the suite");
    let timeout_session = Session::open(
        Arc::new(fixture.load_grammar()),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::native_abi().with_word_timeout(Some(Duration::ZERO)),
        LoadReport::default(),
    );
    let answer = guide(&timeout_session, &matrix, &json!([]));
    assert_eq!(answer["complete"], json!(false), "{answer}");
    assert_eq!(answer["stopReason"], json!("deadline"), "{answer}");
}

#[test]
fn classification_matrix_reports_clamped_budgets() {
    let (session, stem) = session();
    let normal = send(
        &session,
        &json!({"id":"m","op":"classificationMatrix","stem":stem}),
    );
    assert!(
        normal["matrix"].get("clampedBudgets").is_none(),
        "clampedBudgets must be omitted when nothing is clamped: {normal}"
    );
    let mut request = huge(&stem);
    request["wordTimeoutMs"] = json!(50);
    let answer = send(&session, &request);
    assert_eq!(
        answer["matrix"]["clampedBudgets"],
        json!(["maxDerivations", "maxCandidates", "maxSteps", "maxTimeMs"]),
        "{answer}"
    );
}
