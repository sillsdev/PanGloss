//! What one adapter answers to a marks request set, and what a session under its caps answers: the two must be equal.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Session, Sources};
use serde_json::Value;

use super::transcript::Adapter;

/// The marks document of the record, relative to the `pg-service` crate, for an adapter that takes a path.
pub const RECORD_MARKS: &str = "tests/data/marks-trace-family.pgmarks.json";

/// The transcript whose `>` lines are the requests of the record.
const RECORD_TRANSCRIPT: &str = "transcripts/check-marks-document.transcript";

fn service_file(relative: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-service")
        .join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The grammar of the record, as HC XML.
pub fn record_grammar() -> String {
    service_file("../pg-parse/tests/data/trace-family.xml")
}

/// The sources object that holds the record's marks document.
pub fn record_sources() -> String {
    format!("{{\"spellingMarks\":[{}]}}", service_file(RECORD_MARKS))
}

/// `ready` without its load time, then the answer to each record request.
fn record(ready: Value, mut answer: impl FnMut(&str) -> Value) -> Vec<Value> {
    let mut record = vec![ready];
    record[0].as_object_mut().unwrap().remove("loadMs");
    let requests = service_file(RECORD_TRANSCRIPT);
    record.extend(
        requests
            .lines()
            .filter_map(|line| line.strip_prefix("> "))
            .map(&mut answer),
    );
    record
}

/// The record of a session under `config`, offering what `host` leaves of it.
fn session_record(config: EngineConfig, host: fn(Session) -> Session) -> Vec<Value> {
    let session = host(Session::open_hc_xml(&record_grammar(), config).expect("the grammar loads"));
    let marks = Sources::from_json(&record_sources())
        .and_then(|sources| sources.bind_marks(&session))
        .expect("the marks bind");
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: Some(&marks),
    };
    let ready = serde_json::to_value(session.ready().with_spelling_marks(&marks)).unwrap();
    record(ready, |request| {
        serde_json::to_value(pg_service::handle_line(&session, request, &ctx)).unwrap()
    })
}

/// `record` without what states or hashes the host's caps, which differ between the adapters.
fn without_host_caps(mut record: Vec<Value>) -> Vec<Value> {
    for answer in &mut record {
        let object = answer.as_object_mut().unwrap();
        object.remove("configHash");
        object.remove("inputsStamp");
        object.remove("grammarInputsStamps");
    }
    record[0]["limits"]
        .as_object_mut()
        .unwrap()
        .remove("workSteps");
    record
}

/// `adapter`, opened with the record's grammar and marks, answers exactly as a session under its own `caps`, and apart from those caps as a session under serve's.
// Each adapter crate calls one of these two; this crate has no adapter to hold to them.
#[allow(dead_code)]
pub fn assert_answers_as_serve(adapter: &mut dyn Adapter, caps: EngineConfig) {
    assert_answers_as(adapter, caps, |session| session);
}

/// [`assert_answers_as_serve`] for an adapter that offers no screen ([`Session::without_screen`]).
#[allow(dead_code)]
pub fn assert_answers_as_serve_without_screen(adapter: &mut dyn Adapter, caps: EngineConfig) {
    assert_answers_as(adapter, caps, Session::without_screen);
}

fn assert_answers_as(adapter: &mut dyn Adapter, caps: EngineConfig, host: fn(Session) -> Session) {
    let parse = |text: String| serde_json::from_str::<Value>(&text).expect("JSON");
    let ready = parse(adapter.ready());
    let answers = record(ready, |request| parse(adapter.send(request)));
    let stamp = answers[0]["inputsStamp"].as_str().expect("a stamp");
    assert_eq!(stamp.len(), 64, "{stamp}");
    assert_eq!(
        answers[1]["inputsStamp"], stamp,
        "check echoes ready's stamp"
    );
    assert_eq!(answers, session_record(caps, host), "its own caps");
    assert_eq!(
        without_host_caps(answers),
        without_host_caps(session_record(EngineConfig::cli(), host)),
        "serve's caps"
    );
}
