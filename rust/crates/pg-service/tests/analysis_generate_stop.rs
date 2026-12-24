//! `generate` with `analysis` over more affix orders than it can walk stops on a cancel or the deadline.

use std::sync::Arc;

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Session};
use serde_json::{json, Value};

/// One root between this many copies of one suffix on each side: hundreds of millions of orders.
const COPIES: usize = 16;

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

fn session() -> Session {
    let fixture = pg_conformance_fixtures::discover()
        .into_iter()
        .find(|f| f.name == "affix-multiple-application")
        .expect("the fixture is in the suite");
    Session::open(
        Arc::new(fixture.load_grammar()),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::native_abi(),
        LoadReport::default(),
    )
}

/// The `analysis` argument for a root with `COPIES` of its suffix before and after it.
fn long_analysis(session: &Session) -> Value {
    let parsed = send(
        session,
        &json!({"id":"p","op":"parse","word":"katish","verdict":true}),
    );
    let mut analysis = parsed["verdict"]["structured"][0].clone();
    let root = analysis["rootMorphemeIndex"].as_u64().expect("a root") as usize;
    let ids = analysis["morphemeIds"].as_array().expect("ids").clone();
    let suffix = ids[1 - root].clone();
    let mut long = vec![suffix.clone(); COPIES];
    long.push(ids[root].clone());
    long.extend(vec![suffix; COPIES]);
    analysis["morphemeRoots"] = Value::Array(vec![Value::Null; long.len()]);
    analysis["morphemeIds"] = Value::Array(long);
    analysis["rootMorphemeIndex"] = json!(COPIES);
    json!({"revision": parsed["verdict"]["revision"], "analysis": analysis})
}

#[test]
fn the_deadline_stops_a_long_analysis() {
    let session = session();
    let analysis = long_analysis(&session);
    let answer = send(
        &session,
        &json!({"id":"g","op":"generate","analysis":analysis,"wordTimeoutMs":200}),
    );
    assert_eq!(answer["complete"], json!(false), "{answer}");
    assert_eq!(answer["stopReason"], json!("deadline"), "{answer}");
}

#[test]
fn a_cancel_stops_a_long_analysis_and_the_next_request_answers() {
    let session = session();
    let analysis = long_analysis(&session);
    std::thread::scope(|scope| {
        let long = scope.spawn(|| {
            send(
                &session,
                &json!({"id":"long","op":"generate","analysis":analysis}),
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(!long.is_finished(), "the walk ended before the cancel");
        let cancel = send(&session, &json!({"id":"c","op":"cancel","target":"long"}));
        assert_eq!(cancel["state"], json!("running"), "{cancel}");
        let answer = long.join().expect("the generation answers");
        assert_eq!(answer["complete"], json!(false), "{answer}");
        assert_eq!(answer["stopReason"], json!("cancelled"), "{answer}");
    });
    let next = send(&session, &json!({"id":"n","op":"parse","word":"kat"}));
    assert_eq!(next["type"], json!("result"), "{next}");
}
