//! `stems` through `handle()`: proposals, the preview, and that a stem request leaves the session's answers alone.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GUESSING: &str = include_str!("data/stems-guess.xml");
const NON_GUESSING: &str = include_str!("data/suggest-diacritic.xml");

fn session(xml: &str) -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("fixture grammar loads"));
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    )
}

fn ask_with(session: &Session, op: &str, fields: Value, cancel: &CancelToken) -> Value {
    let mut line = fields;
    line["id"] = json!("s");
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(session, request, &CallCtx { cancel }),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    ask_with(session, op, fields, &CancelToken::new())
}

fn choices(answer: &Value) -> &Vec<Value> {
    answer["choices"]
        .as_array()
        .unwrap_or_else(|| panic!("no choices: {answer}"))
}

#[test]
fn an_unknown_word_gets_ranked_stem_choices_in_the_grammars_classes() {
    let session = session(GUESSING);
    let answer = ask(&session, "stems", json!({"word": "dad"}));
    assert_eq!(answer["status"], "choices", "{answer}");
    assert_eq!(answer["complete"], true, "{answer}");
    let list = choices(&answer);
    assert!(list.len() <= 3, "{answer}");
    // The whole word as the stem needs no affix, so it comes first.
    assert_eq!(list[0]["stem"], "dad", "{answer}");
    assert_eq!(list[0]["parse"]["morphemes"].as_array().unwrap().len(), 1);
    assert!(
        list.iter().any(|c| c["stem"] == "da"),
        "da plus the suffix is a choice: {answer}"
    );
    for choice in list {
        let id = choice["class"]["id"].as_str().unwrap();
        assert!(id.starts_with("sig_"), "{answer}");
        assert_eq!(choice["class"]["pos"]["label"], "N", "{answer}");
    }
}

#[test]
fn a_word_the_grammar_accepts_needs_no_stem() {
    let session = session(GUESSING);
    let answer = ask(&session, "stems", json!({"word": "ga"}));
    assert_eq!(answer["status"], "accepted", "{answer}");
    assert_eq!(choices(&answer).len(), 0);
}

#[test]
fn a_grammar_without_a_lexical_pattern_cannot_propose() {
    let session = session(NON_GUESSING);
    let answer = ask(&session, "stems", json!({"word": "zzzq"}));
    assert_eq!(answer["status"], "unavailable", "{answer}");
}

#[test]
fn the_preview_says_whether_the_word_parses_with_one_stem_in_one_class() {
    let session = session(GUESSING);
    let proposal = ask(&session, "stems", json!({"word": "dad"}));
    let first = &choices(&proposal)[0];
    let class = first["class"]["id"].clone();
    let yes = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "da", "class": class}),
    );
    assert_eq!(yes["status"], "choices", "{yes}");
    assert_eq!(choices(&yes).len(), 1, "{yes}");
    assert_eq!(choices(&yes)[0]["stem"], "da");
    assert_eq!(choices(&yes)[0]["class"]["id"], class);
    assert_eq!(
        choices(&yes)[0]["parse"]["morphemes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(yes.get("parses").is_none() && yes.get("parse").is_none());
    let no = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "gg", "class": class}),
    );
    assert_eq!(no["status"], "none", "{no}");
    assert!(choices(&no).is_empty(), "{no}");
    let outside = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "xyz", "class": class}),
    );
    assert_eq!(outside["status"], "none", "{outside}");
    assert_eq!(outside["limits"], json!(["invalid_shape"]));
}

#[test]
fn the_preview_refuses_a_class_the_grammar_lacks_and_a_stem_without_a_class() {
    let session = session(GUESSING);
    let unknown = format!("sig_{}", "0".repeat(64));
    let answer = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "da", "class": unknown}),
    );
    assert_eq!(answer["code"], "bad_request", "{answer}");
    let alone = ask(&session, "stems", json!({"word": "dad", "stem": "da"}));
    assert_eq!(alone["code"], "bad_request", "{alone}");
    let other = ask(&session, "stems", json!({"word": "dad", "class": unknown}));
    assert_eq!(other["code"], "bad_request", "{other}");
    let extra = ask(&session, "stems", json!({"word": "dad", "max": 3}));
    assert_eq!(extra["code"], "bad_request", "{extra}");
}

#[test]
fn stem_requests_change_neither_the_config_hash_nor_check_verdicts_nor_the_lexicon() {
    let session = session(GUESSING);
    let check = json!({"checks": [{"word": "dad"}, {"word": "ga"}]});
    let before = ask(&session, "check", check.clone());
    let hash = session.config_hash().to_string();
    let proposal = ask(&session, "stems", json!({"word": "dad"}));
    let class = choices(&proposal)[0]["class"]["id"].clone();
    ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "dad", "class": class}),
    );
    let after = ask(&session, "check", check);
    assert_eq!(before, after);
    assert_eq!(before["results"][0]["status"], "misspelled", "{before}");
    assert_eq!(session.config_hash(), hash);
    assert_eq!(after["configHash"], json!(hash));
    let snapshot = session.lexicon().unwrap().snapshot();
    assert!(snapshot.entries().is_empty() && !snapshot.has_roots());
}

#[test]
fn a_cancelled_request_is_an_incomplete_answer_not_an_error() {
    let session = session(GUESSING);
    let cancel = CancelToken::new();
    cancel.cancel();
    let answer = ask_with(&session, "stems", json!({"word": "dad"}), &cancel);
    assert_eq!(answer["complete"], false, "{answer}");
    assert_eq!(answer["stopReason"], "cancelled", "{answer}");
    assert_eq!(answer["status"], "none", "{answer}");
    let fresh = ask(&session, "stems", json!({"word": "dad"}));
    assert_eq!(
        fresh["status"], "choices",
        "a stopped answer is not remembered: {fresh}"
    );
}

/// An entry with two parts of speech cannot be given one class signature, so the grammar cannot hold a lexicon.
#[test]
fn a_grammar_that_cannot_hold_a_lexicon_is_a_typed_refusal() {
    let xml = GUESSING.replacen(
        r#"<LexicalEntry id="eGa" partOfSpeech="posN">"#,
        r#"<LexicalEntry id="eGa" partOfSpeech="posN posV">"#,
        1,
    );
    assert_ne!(xml, GUESSING, "the fixture edit must apply");
    let session = session(&xml);
    for fields in [
        json!({"word": "dad"}),
        json!({"word": "dad", "stem": "da", "class": format!("sig_{}", "0".repeat(64))}),
    ] {
        let answer = ask(&session, "stems", fields);
        assert_eq!(answer["type"], "error", "{answer}");
        assert_eq!(answer["code"], "lexicon_unavailable", "{answer}");
    }
}

fn flagged_session(ids: &[&str]) -> Session {
    let mut grammar = pg_grammar::load(GUESSING).expect("fixture grammar loads");
    grammar.syn_features.proper_noun_pos = ids.iter().map(|id| id.to_string()).collect();
    Session::open(
        std::sync::Arc::new(grammar),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    )
}

/// The class of a choice says `properNoun` only for a POS the grammar flags; the XML grammar carries no flag at all.
#[test]
fn a_choice_class_is_a_proper_noun_only_where_the_grammar_flags_its_part_of_speech() {
    let plain = ask(&session(GUESSING), "stems", json!({"word": "dad"}));
    for choice in choices(&plain) {
        assert!(choice["class"].get("properNoun").is_none(), "{plain}");
    }
    let flagged = ask(&flagged_session(&["posN"]), "stems", json!({"word": "dad"}));
    let list = choices(&flagged);
    assert!(!list.is_empty(), "{flagged}");
    for choice in list {
        assert_eq!(choice["class"]["properNoun"], true, "{flagged}");
        // The flag rides beside the class fields, not instead of them.
        assert!(choice["class"]["id"].is_string(), "{flagged}");
    }
    let other = ask(&flagged_session(&["posV"]), "stems", json!({"word": "dad"}));
    for choice in choices(&other) {
        assert!(choice["class"].get("properNoun").is_none(), "{other}");
    }
    // A preview carries it too.
    let class = choices(&flagged)[0]["class"]["id"].clone();
    let preview = ask(
        &flagged_session(&["posN"]),
        "stems",
        json!({"word": "dad", "stem": "da", "class": class}),
    );
    assert_eq!(
        choices(&preview)[0]["class"]["properNoun"],
        true,
        "{preview}"
    );
}
