//! `handle()` over the trace-family grammar: parse answers, refusals and the `ready` record.

use pg_service::{
    CallCtx, CancelToken, Engine, ErrorCode, GrammarSource, Limits, LoadInfo, Request, Session,
};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("../../pg-parse/tests/data/trace-family.xml");

fn with_session<T>(timing: bool, test: impl FnOnce(&Session<'_>) -> T) -> T {
    let grammar = pg_grammar::load(GRAMMAR).expect("fixture grammar loads");
    let morpher = pg_parse::Morpher::new(&grammar, 5_000_000);
    let session = Session::new(
        &grammar,
        &morpher,
        LoadInfo {
            load_ms: 3,
            diagnostics: json!([]),
            timing: timing.then_some(pg_service::LoadTiming {
                import_ms: 1,
                compile_ms: 2,
            }),
            engine: Engine {
                version: "0.0.0-test".into(),
                build: "test".into(),
            },
            source: GrammarSource {
                semantic_hash: "ab".repeat(32),
                writing_system_digest: Some("cd".repeat(32)),
            },
            metadata: pg_service::rich_trace::TraceMetadata::default(),
            guess: false,
            ceilings: Limits {
                work_steps: Some(5_000_000),
                ..Limits::default()
            },
        },
    );
    test(&session)
}

fn ask(session: &Session<'_>, line: &str) -> Value {
    let cancel = CancelToken::new();
    ask_with(session, line, &cancel)
}

fn ask_with(session: &Session<'_>, line: &str, cancel: &CancelToken) -> Value {
    let response = match Request::from_line(line) {
        Ok(request) => pg_service::handle(session, request, &CallCtx { cancel }),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).expect("a response serializes")
}

#[test]
fn ready_names_the_contract_the_engine_and_what_it_answers() {
    with_session(false, |session| {
        let ready = serde_json::to_value(session.ready()).unwrap();
        assert_eq!(ready["type"], "ready");
        assert_eq!(ready["schema"], "pangloss.serve");
        assert_eq!(ready["schemaVersion"], 4);
        assert_eq!(ready["loadMs"], 3);
        assert_eq!(ready["diagnostics"], json!([]));
        assert_eq!(
            ready["engine"],
            json!({"version": "0.0.0-test", "build": "test"})
        );
        assert_eq!(
            ready["capabilities"],
            json!([
                "parse",
                "generate",
                "inventory",
                "match",
                "effects",
                "segment"
            ])
        );
        assert_eq!(ready["limits"], json!({"workSteps": 5_000_000}));
        assert!(ready.get("timing").is_none(), "{ready}");
    });
    with_session(true, |session| {
        let ready = serde_json::to_value(session.ready()).unwrap();
        assert_eq!(ready["timing"], json!({"importMs": 1, "compileMs": 2}));
    });
}

#[test]
fn a_plain_parse_answers_status_counts_and_the_cold_text() {
    with_session(false, |session| {
        let r = ask(session, r#"{"id":"7","op":"parse","word":"vem"}"#);
        assert_eq!(r["type"], "result", "{r}");
        assert_eq!(
            (r["id"].as_str(), r["op"].as_str()),
            (Some("7"), Some("parse"))
        );
        assert_eq!(r["exitCode"], 0);
        assert_eq!(r["status"], "ok");
        assert!(r["workSteps"].as_u64().unwrap() > 0, "{r}");
        assert_eq!(r["guessed"], false);
        assert!(r["result"].as_str().unwrap().starts_with("vem\t"), "{r}");
        for absent in ["ruleCosts", "analyses", "unavailable", "timing"] {
            assert!(r.get(absent).is_none(), "{absent} only when asked: {r}");
        }
    });
}

#[test]
fn trace_details_answers_the_document_and_analyses_the_readings() {
    with_session(true, |session| {
        let r = ask(
            session,
            r#"{"id":"d","op":"parse","word":"zodut","traceDetails":true}"#,
        );
        assert_eq!(r["result"]["schema"], "pangloss.trace-details", "{r}");
        assert!(r["timing"]["parseMs"].is_u64(), "{r}");
        let r = ask(
            session,
            r#"{"id":"a","op":"parse","word":"vem","analyses":true,"morphSpans":true}"#,
        );
        assert!(
            r["analyses"].is_array() && r["unavailable"].is_array(),
            "{r}"
        );
        let r = ask(
            session,
            r#"{"id":"c","op":"parse","word":"zodut","ruleCosts":2}"#,
        );
        assert!(r["ruleCosts"].is_object(), "{r}");
    });
}

#[test]
fn a_cancel_seen_before_the_word_starts_parses_nothing() {
    with_session(false, |session| {
        let cancel = CancelToken::new();
        cancel.cancel();
        let r = ask_with(session, r#"{"id":"x","op":"parse","word":"vem"}"#, &cancel);
        assert_eq!(r["type"], "result");
        assert_eq!(
            (r["status"].as_str(), r["workSteps"].as_u64()),
            (Some("CANCELLED"), Some(0))
        );
    });
}

#[test]
fn refusals_name_the_field_and_echo_the_id() {
    with_session(false, |session| {
        let cases = [
            (r#"{not json"#, ErrorCode::MalformedJson, None),
            (r#"[1,2]"#, ErrorCode::BadRequest, None),
            (
                r#"{"op":"parse","word":"vem"}"#,
                ErrorCode::BadRequest,
                None,
            ),
            (
                r#"{"id":5,"op":"parse","word":"vem"}"#,
                ErrorCode::BadRequest,
                None,
            ),
            (
                r#"{"id":"u","op":"frobnicate"}"#,
                ErrorCode::UnknownOp,
                Some("u"),
            ),
            (
                r#"{"id":"u","op":"health"}"#,
                ErrorCode::UnknownOp,
                Some("u"),
            ),
            (r#"{"id":"o","op":7}"#, ErrorCode::BadRequest, Some("o")),
            (
                r#"{"id":"w","op":"parse"}"#,
                ErrorCode::BadRequest,
                Some("w"),
            ),
            (
                r#"{"id":"w","op":"parse","word":""}"#,
                ErrorCode::BadRequest,
                Some("w"),
            ),
            (
                r#"{"id":"t","op":"parse","word":"v","traceDetails":"yes"}"#,
                ErrorCode::BadRequest,
                Some("t"),
            ),
            (
                r#"{"id":"k","op":"parse","word":"v","ruleCosts":0}"#,
                ErrorCode::BadRequest,
                Some("k"),
            ),
            (
                r#"{"id":"k","op":"parse","word":"v","ruleCosts":"x"}"#,
                ErrorCode::BadRequest,
                Some("k"),
            ),
            (
                r#"{"id":"m","op":"parse","word":"v","morphSpans":true}"#,
                ErrorCode::BadRequest,
                Some("m"),
            ),
            (
                r#"{"id":"n","op":"parse","word":"v","analyses":true,"traceDetails":true}"#,
                ErrorCode::BadRequest,
                Some("n"),
            ),
            (
                r#"{"id":"z","op":"parse","word":"v","wrod":1}"#,
                ErrorCode::BadRequest,
                Some("z"),
            ),
            (
                r#"{"id":"s","schemaVersion":5,"op":"parse","word":"v"}"#,
                ErrorCode::UnsupportedVersion,
                Some("s"),
            ),
            (
                r#"{"id":"s","schemaVersion":"4","op":"parse","word":"v"}"#,
                ErrorCode::BadRequest,
                Some("s"),
            ),
        ];
        for (line, expected, id) in cases {
            let r = ask(session, line);
            let want = serde_json::to_value(expected).unwrap();
            assert_eq!(r["code"], want, "{line}: {r}");
            assert_eq!(r["id"], id.map_or(Value::Null, Value::from), "{line}: {r}");
        }
        let r = ask(
            session,
            r#"{"id":"t","op":"parse","word":"v","traceDetails":"yes"}"#,
        );
        assert!(
            r["message"].as_str().unwrap().contains("traceDetails"),
            "{r}"
        );
        let r = ask(session, r#"{"id":"z","op":"parse","word":"v","wrod":1}"#);
        assert!(r["message"].as_str().unwrap().contains("wrod"), "{r}");
    });
}

#[test]
fn an_older_or_current_schema_version_is_accepted() {
    with_session(false, |session| {
        for version in [0, 4] {
            let line =
                format!(r#"{{"id":"v","schemaVersion":{version},"op":"parse","word":"vem"}}"#);
            assert_eq!(ask(session, &line)["type"], "result", "{line}");
        }
    });
}

#[test]
fn a_null_optional_field_counts_as_absent() {
    with_session(false, |session| {
        let answer = ask(
            session,
            r#"{"id":"n","op":"inventory","maxWork":null,"wordTimeoutMs":null}"#,
        );
        assert_eq!(answer["type"], "result", "{answer}");
        let wrong = ask(session, r#"{"id":"n","op":"inventory","maxWork":"7"}"#);
        assert_eq!(wrong["code"], "bad_request", "{wrong}");
    });
}

#[test]
fn status_text_is_the_serde_name() {
    use pg_service::ops::parse::ParseStatus::*;
    for status in [Ok, Cap, MemCap, Timeout, Skipped, Cancelled] {
        assert_eq!(serde_json::to_value(status).unwrap(), status.as_str());
    }
}

#[test]
fn ready_and_every_result_carry_one_grammar_id_and_config_hash() {
    with_session(false, |session| {
        let ready = serde_json::to_value(session.ready()).unwrap();
        let (semantic, ws) = ("ab".repeat(16), "cd".repeat(8));
        assert_eq!(ready["grammarId"], format!("pg1:{semantic}:{ws}:test"));
        assert_eq!(
            ready["grammarIdParts"],
            json!({"semantic": semantic, "writingSystems": ws, "engineBuild": "test"})
        );
        let config = ready["configHash"].as_str().unwrap().to_string();
        assert_eq!(config.len(), 16);
        let r = ask(session, r#"{"id":"1","op":"parse","word":"vem"}"#);
        assert_eq!(r["grammarId"], ready["grammarId"], "{r}");
        assert_eq!(r["configHash"], config.as_str(), "{r}");
    });
}

#[test]
fn an_engine_build_keeps_its_version_and_a_short_revision() {
    let parts = |build: &str| {
        let grammar = pg_grammar::load(GRAMMAR).unwrap();
        let morpher = pg_parse::Morpher::new(&grammar, 5_000_000);
        let session = Session::new(
            &grammar,
            &morpher,
            LoadInfo {
                load_ms: 0,
                diagnostics: json!([]),
                timing: None,
                engine: Engine {
                    version: "0.39.19".into(),
                    build: build.into(),
                },
                source: GrammarSource {
                    semantic_hash: "ab".repeat(32),
                    writing_system_digest: None,
                },
                metadata: pg_service::rich_trace::TraceMetadata::default(),
                guess: false,
                ceilings: Limits::default(),
            },
        );
        serde_json::to_value(session.ready()).unwrap()["grammarId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let rev = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(
        parts(&format!("pangloss/0.39.19+{rev}")),
        format!("pg1:{}:none:0.39.19+0123456789ab", "ab".repeat(16))
    );
    assert!(parts("pangloss/0.39.19+unknown").ends_with(":0.39.19+unknown"));
}
