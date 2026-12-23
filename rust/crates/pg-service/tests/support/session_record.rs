//! What one adapter answers to a marks request set, and what a session under its caps answers: the two must be equal.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Session, Sources};
use serde_json::Value;

use super::transcript::Adapter;

/// The requests every adapter's record holds: marked and unmarked words, a grammar parse, and the refusals every adapter makes.
const RECORD_REQUESTS: [&str; 7] = [
    r#"{"id":"1","op":"check","checks":[{"word":"vem"},{"word":"zzzz"},{"word":"fom"},{"word":"qqqq"}]}"#,
    r#"{"id":"2","op":"check","checks":[{"word":"Vem"}]}"#,
    r#"{"id":"3","op":"suggest","word":"zzzz"}"#,
    r#"{"id":"4","op":"parse","word":"fom"}"#,
    r#"{"id":"5","op":"no-such-op"}"#,
    r#"{"id":"6","op":"check"}"#,
    "{",
];

/// The marks document of the record, relative to the `pg-service` crate, for an adapter that takes a path.
pub const RECORD_MARKS: &str = "tests/data/marks-trace-family.pgmarks.json";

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

/// `ready` without its load time, then the answer to each record request, from an adapter opened with the record's grammar and marks.
// The three adapter crates call this; this crate has no adapter to hold to it.
#[allow(dead_code)]
pub fn adapter_record(adapter: &mut dyn Adapter) -> Vec<Value> {
    let parse = |text: String| serde_json::from_str::<Value>(&text).expect("JSON");
    let mut record = vec![parse(adapter.ready())];
    record.extend(RECORD_REQUESTS.map(|request| parse(adapter.send(request))));
    record[0].as_object_mut().unwrap().remove("loadMs");
    let stamp = record[0]["inputsStamp"].as_str().expect("a stamp");
    assert_eq!(stamp.len(), 64, "{stamp}");
    assert_eq!(
        record[1]["inputsStamp"], stamp,
        "check echoes ready's stamp"
    );
    record
}

/// The record a session under `config` gives: what an adapter with those caps must give, host caps and hashes included.
pub fn session_record(config: EngineConfig) -> Vec<Value> {
    let session = Session::open_hc_xml(&record_grammar(), config).expect("the grammar loads");
    let marks = Sources::from_json(&record_sources())
        .and_then(|sources| sources.bind_marks(&session))
        .expect("the marks bind");
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: Some(&marks),
    };
    let mut record =
        vec![serde_json::to_value(session.ready().with_spelling_marks(&marks)).unwrap()];
    record.extend(RECORD_REQUESTS.map(|request| {
        serde_json::to_value(pg_service::handle_line(&session, request, &ctx)).unwrap()
    }));
    record[0].as_object_mut().unwrap().remove("loadMs");
    record
}
