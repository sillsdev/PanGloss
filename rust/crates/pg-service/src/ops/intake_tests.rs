use std::sync::Arc;

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use super::*;
use crate::rich_trace::TraceMetadata;
use crate::{
    CallCtx, CancelToken, GrammarInput, GrammarSource, LoadReport, Request, Session,
    TextPolicyDelta,
};

const GRAMMAR: &str = include_str!("../../../pg-parse/tests/data/trace-family.xml");

fn open_session(language: Option<&str>) -> Session {
    let grammar = Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    let report = LoadReport {
        metadata: TraceMetadata {
            vernacular_writing_systems: language.into_iter().map(str::to_string).collect(),
            ..TraceMetadata::default()
        },
        ..LoadReport::default()
    };
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: language.map(|_| "cd".repeat(32)),
        },
        EngineConfig::cli(),
        report,
    )
}

fn open_multi_session() -> Session {
    let grammar = Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    let make = |hex: &str, lang: &str| GrammarInput {
        grammar: Arc::clone(&grammar),
        source: GrammarSource {
            semantic_hash: hex.repeat(32),
            writing_system_digest: Some(hex.repeat(32)),
        },
        config: EngineConfig::cli(),
        report: LoadReport {
            metadata: TraceMetadata {
                vernacular_writing_systems: vec![lang.to_string()],
                ..TraceMetadata::default()
            },
            ..LoadReport::default()
        },
        language_override: Some(lang.to_string()),
    };
    Session::open_multi(vec![make("11", "tr"), make("22", "en")]).expect("multi session opens")
}

fn set_policy(session: &Session, toml: &str) {
    let delta = TextPolicyDelta::from_text(toml).expect("valid policy");
    session
        .set_workspace_text_policy_of(0, delta)
        .expect("workspace policy sets");
}

fn ask(session: &Session, payload: Value) -> Value {
    let cancel = CancelToken::new();
    ask_with_cancel(session, payload, &cancel)
}

fn ask_with_cancel(session: &Session, payload: Value, cancel: &CancelToken) -> Value {
    let response = match Request::from_value(payload) {
        Ok(req) => crate::handle(
            session,
            req,
            &CallCtx {
                cancel,
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).expect("response serializes")
}

#[test]
fn describe_declares_every_case_verdict_and_limit() {
    let doc = describe();
    assert_eq!(doc["readOnly"], json!(true));
    assert_eq!(doc["serveOnly"], json!(true));
    assert_eq!(doc["limits"]["words"], json!(MAX_WORDS));
    let emitted: Vec<Value> = [
        IntakeCaseVerdict::Written,
        IntakeCaseVerdict::Lowercase,
        IntakeCaseVerdict::TitleCase,
        IntakeCaseVerdict::Exact,
    ]
    .into_iter()
    .map(|v| {
        match v {
            IntakeCaseVerdict::Written
            | IntakeCaseVerdict::Lowercase
            | IntakeCaseVerdict::TitleCase
            | IntakeCaseVerdict::Exact => {}
        }
        serde_json::to_value(v).unwrap()
    })
    .collect();
    assert_eq!(doc["caseVerdicts"], Value::Array(emitted));
}

#[test]
fn turkic_locales_fold_dotted_and_dotless_i_without_parsing() {
    for locale in ["tr", "az"] {
        let session = open_session(Some(locale));
        let reply = ask(
            &session,
            json!({
                "id": "t1",
                "op": "intake",
                "words": [
                    "\u{0130}stanbul",
                    "I\u{0307}stanbul",
                    "I\u{015f}\u{0131}k",
                    "ISIK",
                    "\u{0130}S\u{0130}K",
                    "ev",
                ]
            }),
        );
        assert_eq!(reply["type"], "result", "{reply}");
        assert_eq!(reply["op"], "intake");
        assert_eq!(reply["casePolicy"], "written-then-lower");
        assert_eq!(reply["titleCaseOnly"], false);
        assert_eq!(reply["locale"], locale);
        assert_eq!(session.parse_runs(), 0);

        let rows = reply["results"].as_array().unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0]["written"], "\u{0130}stanbul");
        assert_eq!(rows[0]["foldedKey"], "istanbul");
        assert_eq!(rows[0]["caseVerdict"], "lowercase");
        assert_eq!(rows[0]["form"], "lowercase");

        // Decomposed `I` + combining dot above normalizes to NFC `İ` before folding.
        assert_eq!(rows[1]["written"], "\u{0130}stanbul");
        assert_eq!(rows[1]["foldedKey"], "istanbul");
        assert_eq!(rows[1]["caseVerdict"], "lowercase");

        assert_eq!(rows[2]["written"], "I\u{015f}\u{0131}k");
        assert_eq!(rows[2]["foldedKey"], "\u{0131}\u{015f}\u{0131}k");
        assert_eq!(rows[2]["caseVerdict"], "lowercase");

        assert_eq!(rows[3]["foldedKey"], "\u{0131}s\u{0131}k");
        assert_eq!(rows[4]["foldedKey"], "isik");
        assert_ne!(rows[3]["foldedKey"], rows[4]["foldedKey"]);

        assert_eq!(rows[5]["written"], "ev");
        assert_eq!(rows[5]["foldedKey"], "ev");
        assert_eq!(rows[5]["caseVerdict"], "written");
        assert_eq!(rows[5]["form"], "written");
    }
}

#[test]
fn case_policy_outcomes_cover_written_lowercase_title_case_and_exact() {
    let session = open_session(None);
    set_policy(
        &session,
        r#"
format = "pangloss-text-policy/v1"
language = "tr"

[normalization]
case_policy = "title-case"
case_locale = "tr"
"#,
    );

    let title = ask(
        &session,
        json!({
            "id": "c1",
            "op": "intake",
            "words": ["\u{0130}stanbul", "I\u{015f}\u{0131}k", "\u{0130}STANBUL", "ev"]
        }),
    );
    assert_eq!(title["type"], "result", "{title}");
    assert_eq!(title["casePolicy"], "written-then-lower");
    assert_eq!(title["titleCaseOnly"], true);
    assert_eq!(title["locale"], "tr");
    let rows = title["results"].as_array().unwrap();
    assert_eq!(rows[0]["foldedKey"], "istanbul");
    assert_eq!(rows[0]["caseVerdict"], "titleCase");
    assert_eq!(rows[0]["form"], "lowercase");
    assert_eq!(rows[1]["foldedKey"], "\u{0131}\u{015f}\u{0131}k");
    assert_eq!(rows[1]["caseVerdict"], "titleCase");
    assert_eq!(rows[2]["foldedKey"], "\u{0130}STANBUL");
    assert_eq!(rows[2]["caseVerdict"], "written");
    assert_eq!(rows[2]["form"], "written");
    assert_eq!(rows[3]["foldedKey"], "ev");
    assert_eq!(rows[3]["caseVerdict"], "written");

    let forced_lower = ask(
        &session,
        json!({
            "id": "c2",
            "op": "intake",
            "casePolicy": "written-then-lower",
            "words": ["\u{0130}STANBUL"]
        }),
    );
    assert_eq!(forced_lower["titleCaseOnly"], false);
    assert_eq!(forced_lower["results"][0]["foldedKey"], "istanbul");
    assert_eq!(forced_lower["results"][0]["caseVerdict"], "lowercase");

    let exact = ask(
        &session,
        json!({
            "id": "c3",
            "op": "intake",
            "casePolicy": "exact",
            "words": ["\u{0130}stanbul", "I\u{015f}\u{0131}k"]
        }),
    );
    assert_eq!(exact["casePolicy"], "exact");
    assert_eq!(exact["results"][0]["written"], "\u{0130}stanbul");
    assert_eq!(exact["results"][0]["foldedKey"], "\u{0130}stanbul");
    assert_eq!(exact["results"][0]["caseVerdict"], "exact");
    assert_eq!(exact["results"][0]["form"], "written");
    assert_eq!(exact["results"][1]["foldedKey"], "I\u{015f}\u{0131}k");
    assert_eq!(exact["results"][1]["caseVerdict"], "exact");
}

#[test]
fn preserves_caller_offsets_and_omits_absent_optional_fields() {
    let session = open_session(Some("en"));
    let reply = ask(
        &session,
        json!({
            "id": "o1",
            "op": "intake",
            "words": [
                {"word": "Hello", "start": 4, "end": 9},
                {"word": "world", "start": 10},
                "bare"
            ]
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    assert!(reply.get("locale").is_none());
    let rows = reply["results"].as_array().unwrap();
    assert_eq!(rows[0]["start"], 4);
    assert_eq!(rows[0]["end"], 9);
    assert_eq!(rows[0]["foldedKey"], "hello");
    assert!(rows[0].get("appliedEquivalences").is_none());
    assert!(rows[0].get("encodingDefects").is_none());
    assert!(rows[0].get("nonWordRuleId").is_none());

    assert_eq!(rows[1]["start"], 10);
    assert!(rows[1].get("end").is_none());
    assert_eq!(rows[1]["foldedKey"], "world");

    assert!(rows[2].get("start").is_none());
    assert!(rows[2].get("end").is_none());
    assert_eq!(rows[2]["foldedKey"], "bare");
}

#[test]
fn reports_equivalences_encoding_defects_and_non_word_rule_ids() {
    let session = open_session(Some("en"));
    set_policy(
        &session,
        r#"
format = "pangloss-text-policy/v1"
language = "en"

[[normalization.equivalences]]
id = "glottal"
from = "\u02BC"
to = "'"

[non_word_rules]
urls = true
"#,
    );
    let reply = ask(
        &session,
        json!({
            "id": "e1",
            "op": "intake",
            "words": ["ta\u{02bc}a", "t\u{fb1d}y", "https://example.org"]
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    let rows = reply["results"].as_array().unwrap();
    assert_eq!(rows[0]["written"], "ta'a");
    assert_eq!(rows[0]["appliedEquivalences"], json!(["glottal"]));
    assert_eq!(rows[1]["encodingDefects"].as_array().unwrap().len(), 1);
    assert_eq!(rows[2]["nonWordRuleId"], "policy.urls");
}

#[test]
fn enforces_word_bound_and_input_validation_refusals() {
    let session = open_session(Some("en"));
    let empty = ask(&session, json!({"id": "v1", "op": "intake", "words": []}));
    assert_eq!(empty["type"], "error");
    assert_eq!(empty["code"], "bad_request");

    let blank = ask(&session, json!({"id": "v2", "op": "intake", "words": [""]}));
    assert_eq!(blank["type"], "error");
    assert_eq!(blank["code"], "bad_request");

    let bad_span = ask(
        &session,
        json!({"id": "v3", "op": "intake", "words": [{"word": "a", "start": 5, "end": 2}]}),
    );
    assert_eq!(bad_span["type"], "error");
    assert_eq!(bad_span["code"], "bad_request");

    let unknown = ask(
        &session,
        json!({"id": "v4", "op": "intake", "words": [{"word": "a", "extra": true}]}),
    );
    assert_eq!(unknown["type"], "error");
    assert_eq!(unknown["code"], "bad_request");

    let over: Vec<String> = (0..=MAX_WORDS).map(|_| "a".to_string()).collect();
    let too_many = ask(&session, json!({"id": "v5", "op": "intake", "words": over}));
    assert_eq!(too_many["type"], "error");
    assert_eq!(too_many["code"], "bad_request");
    assert!(
        too_many["message"]
            .as_str()
            .unwrap()
            .contains(&MAX_WORDS.to_string()),
        "{too_many}"
    );
}

#[test]
fn multi_grammar_requires_selector_and_uses_selected_locale() {
    let session = open_multi_session();
    let missing = ask(
        &session,
        json!({"id": "m1", "op": "intake", "words": ["ISIK"]}),
    );
    assert_eq!(missing["type"], "error");
    assert_eq!(missing["code"], "bad_request");
    assert_eq!(missing["reason"], "grammar_required");

    let tr = ask(
        &session,
        json!({"id": "m2", "op": "intake", "language": "tr", "words": ["ISIK"]}),
    );
    assert_eq!(tr["type"], "result", "{tr}");
    assert_eq!(tr["locale"], "tr");
    assert_eq!(tr["results"][0]["foldedKey"], "\u{0131}s\u{0131}k");

    let en = ask(
        &session,
        json!({"id": "m3", "op": "intake", "language": "en", "words": ["ISIK"]}),
    );
    assert_eq!(en["type"], "result", "{en}");
    assert!(en.get("locale").is_none());
    assert_eq!(en["results"][0]["foldedKey"], "isik");

    // Multi-grammar `inputsStamp` matches `ready.inputsStamp` for every slot, including `slot > 0`.
    let ready = serde_json::to_value(session.ready()).expect("ready serializes");
    assert_eq!(tr["inputsStamp"], ready["inputsStamp"]);
    assert_eq!(en["inputsStamp"], ready["inputsStamp"]);
}

#[test]
fn non_default_policy_omits_locale_for_standard_unicode_and_emits_for_turkic() {
    let en_session = open_session(Some("en"));
    set_policy(
        &en_session,
        r#"
format = "pangloss-text-policy/v1"
language = "en"

[normalization]
case_policy = "case-insensitive"
"#,
    );
    let en_reply = ask(
        &en_session,
        json!({"id": "l1", "op": "intake", "words": ["Hello"]}),
    );
    assert_eq!(en_reply["type"], "result", "{en_reply}");
    assert!(en_reply.get("locale").is_none(), "{en_reply}");

    let tr_session = open_session(Some("tr"));
    set_policy(
        &tr_session,
        r#"
format = "pangloss-text-policy/v1"
language = "tr"

[normalization]
case_policy = "case-insensitive"
case_locale = "tr"
"#,
    );
    let tr_reply = ask(
        &tr_session,
        json!({"id": "l2", "op": "intake", "words": ["\u{0130}stanbul"]}),
    );
    assert_eq!(tr_reply["type"], "result", "{tr_reply}");
    assert_eq!(tr_reply["locale"], "tr");
}

#[test]
fn multi_grammar_inputs_stamp_matches_ready_when_slot_lexicon_differs() {
    let toy_xml = include_str!("../../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
    let grammar = Arc::new(pg_grammar::load(toy_xml).expect("toy grammar loads"));
    let make = |hex: &str, lang: &str| GrammarInput {
        grammar: Arc::clone(&grammar),
        source: GrammarSource {
            semantic_hash: hex.repeat(32),
            writing_system_digest: Some(hex.repeat(32)),
        },
        config: EngineConfig::cli(),
        report: LoadReport {
            metadata: TraceMetadata {
                vernacular_writing_systems: vec![lang.to_string()],
                ..TraceMetadata::default()
            },
            ..LoadReport::default()
        },
        language_override: Some(lang.to_string()),
    };
    let session =
        Session::open_multi(vec![make("11", "tr"), make("22", "en")]).expect("multi session opens");
    let lexicon = session.lexicon_of(1).expect("slot 1 lexicon opens");
    let signature = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(pg_lexicon::AddRequest {
            stem: "paka".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .expect("slot 1 stem adds");
    assert_ne!(
        session.lexicon_content_hash_of(0),
        session.lexicon_content_hash_of(1)
    );
    let ready_stamp = session.ready().inputs_stamp;
    let en_reply = ask(
        &session,
        json!({"id": "ms1", "op": "intake", "language": "en", "words": ["Hello"]}),
    );
    assert_eq!(en_reply["type"], "result", "{en_reply}");
    assert_eq!(en_reply["inputsStamp"], ready_stamp);
}

#[test]
fn stops_with_cancelled_reason_when_token_is_set() {
    let session = open_session(Some("en"));
    let cancel = CancelToken::new();
    cancel.cancel();
    let reply = ask_with_cancel(
        &session,
        json!({"id": "x1", "op": "intake", "words": ["Hello", "World"]}),
        &cancel,
    );
    assert_eq!(reply["type"], "result", "{reply}");
    assert_eq!(reply["results"].as_array().unwrap().len(), 0);
    assert_eq!(reply["stopReason"], "cancelled");
}
