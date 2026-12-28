//! Casing follows the grammar's language (#1824), and a suggestion keeps the typed word's capitals (#1825).

use pg_parse::EngineConfig;
use pg_service::rich_trace::TraceMetadata;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("data/casing.xml");

fn session(tag: &str) -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    let metadata = TraceMetadata {
        vernacular_writing_systems: vec![tag.to_string()],
        ..TraceMetadata::default()
    };
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ef".repeat(32),
            writing_system_digest: Some("cd".repeat(32)),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata,
            ..LoadReport::default()
        },
    )
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("c");
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn status(session: &Session, word: &str) -> String {
    let answer = ask(session, "check", json!({"checks": [{"word": word}]}));
    answer["results"][0]["status"]
        .as_str()
        .unwrap_or_else(|| panic!("no status: {answer}"))
        .to_string()
}

#[test]
fn a_turkish_grammar_checks_capital_i_by_the_turkish_rule_without_a_text_policy() {
    for tag in ["tr", "az-Latn"] {
        let session = session(tag);
        assert_eq!(status(&session, "\u{130}mko"), "accepted", "{tag}");
        assert_eq!(status(&session, "Irmo"), "accepted", "{tag}");
        assert_ne!(status(&session, "Imko"), "accepted", "{tag}");
        assert_ne!(status(&session, "Imbakor"), "accepted", "{tag}");
    }
}

#[test]
fn another_language_keeps_the_unicode_casing_rule() {
    let session = session("qaa");
    assert_eq!(status(&session, "Imko"), "accepted");
    assert_eq!(status(&session, "Imbakor"), "accepted");
    assert_ne!(status(&session, "\u{130}mko"), "accepted");
}
