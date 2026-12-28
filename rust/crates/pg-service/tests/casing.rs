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

fn suggestions(session: &Session, word: &str) -> Vec<String> {
    let answer = ask(
        session,
        "suggest",
        json!({"word": word, "maxEdits": 1, "timeoutMs": 10000}),
    );
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| s["word"].as_str().unwrap().to_lowercase())
        .collect()
}

#[track_caller]
fn offers(tag: &str, typo: &str, intended: &str) {
    let got = suggestions(&session(tag), typo);
    assert!(
        got.iter().any(|w| w.replace("i\u{307}", "i") == intended),
        "{tag}: {typo:?} should offer {intended:?}, got {got:?}"
    );
}

#[test]
fn a_turkish_word_with_a_dotted_capital_gets_the_suggestions_of_its_lowercase() {
    offers("tr", "\u{130}mbkor", "imbakor");
    offers("tr", "imbkor", "imbakor");
}

#[test]
fn an_undotted_capital_is_also_read_as_a_dotted_one_typed_on_another_keyboard() {
    offers("tr", "Imbkor", "imbakor");
    offers("tr", "Imbakor", "imbakor");
    offers("tr", "Imko", "imko");
    offers("tr", "Irmoo", "\u{131}rmo");
}

#[test]
fn a_text_policy_s_turkish_casing_reaches_suggest_and_is_not_answered_from_the_cache() {
    let session = session("qaa");
    assert!(suggestions(&session, "Imbakor").is_empty());
    let answer = ask(
        &session,
        "textPolicy",
        json!({"document": "format = \"pangloss-text-policy/v1\"\n[normalization]\ncase_locale = \"tr\"\n"}),
    );
    assert_eq!(answer["type"], "result", "{answer}");
    offers_in(&session, "Imbakor", "imbakor");
}

#[track_caller]
fn offers_in(session: &Session, typo: &str, intended: &str) {
    let got = suggestions(session, typo);
    assert!(got.iter().any(|w| w == intended), "{typo:?}: {got:?}");
}
