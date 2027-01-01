//! What `suggest` adds on request and what it says about the counts behind its order.

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::morpheme_stats::count_texts;
use crate::{CallCtx, CancelToken, Request, Session};

/// The root `ga` and its suffix `+d`.
const GRAMMAR: &str = include_str!("../../tests/data/stems-guess.xml");

fn ask(session: &Session, op: &str, mut line: Value) -> Value {
    line["id"] = "1".into();
    line["op"] = op.into();
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let response = crate::handle(session, Request::from_value(line).unwrap(), &ctx);
    serde_json::to_value(response).unwrap()
}

fn open() -> Session {
    Session::open_hc_xml(GRAMMAR, EngineConfig::cli()).unwrap()
}

fn suggest(session: &Session, include: bool) -> Value {
    let line = json!({"word": "gaa", "maxEdits": 1, "timeoutMs": 0, "includeAnalyses": include});
    ask(session, "suggest", line)
}

fn of<'a>(answer: &'a Value, word: &str) -> &'a Value {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .find(|s| s["word"] == word)
        .unwrap_or_else(|| panic!("no {word}: {answer}"))
}

#[test]
fn readings_come_only_on_request() {
    let answer = suggest(&open(), false);
    assert!(of(&answer, "gad").get("analyses").is_none(), "{answer}");
}

#[test]
fn readings_name_each_morpheme() {
    let answer = suggest(&open(), true);
    let readings = of(&answer, "gad")["analyses"].as_array().unwrap();
    assert_eq!(readings.len(), 1, "{answer}");
    let morphs = readings[0]["morphs"].as_array().unwrap();
    assert_eq!(morphs.len(), 2, "{answer}");
    assert_eq!(
        morphs[0],
        json!({"form": "ga", "gloss": "ga", "category": "N", "entryId": "eGa"})
    );
    assert_eq!(morphs[1]["entryId"], "mrEd", "{answer}");
}

#[test]
fn asking_for_readings_parses_nothing_more_fresh_or_kept() {
    let plain = open();
    suggest(&plain, false);
    let with = open();
    suggest(&with, true);
    assert_eq!(with.parse_runs(), plain.parse_runs());

    let before = plain.parse_runs();
    let kept = suggest(&plain, true);
    assert_eq!(plain.parse_runs(), before);
    assert!(of(&kept, "gad")["analyses"].is_array(), "{kept}");
    assert!(of(&suggest(&plain, false), "gad").get("analyses").is_none());
}

#[test]
fn counts_are_reported_and_give_a_log_probability() {
    let session = open();
    let bare = suggest(&session, false);
    let group = &bare["results"][0];
    assert_eq!(group["countsLoaded"], false, "{bare}");
    assert_eq!(
        group["scoringBasis"],
        json!({"trainingShape": false, "wordCounts": false, "documentShape": false,
               "documentWords": false, "morphLm": false})
    );
    assert!(of(&bare, "gad").get("logProb").is_none(), "{bare}");

    let texts = [b"gad".as_slice(), b"gad".as_slice(), b"ga".as_slice()];
    let stats = serde_json::to_value(count_texts(&session, texts, 1).unwrap()).unwrap();
    ask(&session, "morphemeStats", json!({"document": stats}));
    let counted = suggest(&session, false);
    let group = &counted["results"][0];
    assert_eq!(group["countsLoaded"], true, "{counted}");
    assert_eq!(group["scoringBasis"]["trainingShape"], true, "{counted}");
    let log_prob = of(&counted, "gad")["logProb"].as_f64().unwrap();
    assert!(log_prob <= 0.0 && log_prob.is_finite(), "{counted}");
}
