//! The keyboard cost tables of `pg-keyboard` through `suggest` (#1052 slice 1).

use pg_keyboard::{build_cost_table, layout, layout_ids};
use pg_parse::EngineConfig;
use pg_service::cost_table::CostTableWire;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("data/suggest-diacritic.xml");

fn table(id: &str) -> Value {
    serde_json::to_value(build_cost_table(&layout(id).expect("layout"))).unwrap()
}

#[test]
fn every_embedded_layout_passes_cost_table_validation() {
    let ids = layout_ids();
    assert!(ids.len() >= 60, "{} layouts", ids.len());
    for id in ids {
        let wire: CostTableWire =
            serde_json::from_value(table(id)).unwrap_or_else(|e| panic!("{id}: {e}"));
        wire.validate().unwrap_or_else(|e| panic!("{id}: {e}"));
    }
}

fn session() -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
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

fn suggest(session: &Session, table: Option<Value>) -> Vec<(String, f64)> {
    let mut line =
        json!({"id": "s", "op": "suggest", "word": "vom", "maxEdits": 1, "maxSuggestions": 10});
    if let Some(table) = table {
        line["costTable"] = table;
    }
    let response = pg_service::handle(
        session,
        Request::from_value(line).unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    let answer = serde_json::to_value(response).unwrap();
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| {
            (
                s["word"].as_str().unwrap().to_string(),
                s["cost"].as_f64().unwrap_or(f64::NAN),
            )
        })
        .collect()
}

/// "vom" is one edit from `fom` (`f` beside `v` on QWERTY, a diagonal neighbour) and from `vem` (`e` and `o` are four keys apart): the keyboard table puts the near-key fix first, and charges it less than the far one.
#[test]
fn a_near_key_fix_outranks_a_far_one() {
    let session = session();
    let ranked = suggest(&session, Some(table("en-windows")));
    let at = |w: &str| {
        ranked
            .iter()
            .position(|(x, _)| x == w)
            .unwrap_or_else(|| panic!("{w} missing: {ranked:?}"))
    };
    assert!(at("fom") < at("vem"), "near key first: {ranked:?}");
    let cost = |w: &str| ranked[at(w)].1;
    assert!(cost("fom") < cost("vem"), "{ranked:?}");
    assert!(
        (cost("fom") - 0.559).abs() < 0.001 && (cost("vem") - 1.0).abs() < 0.001,
        "{ranked:?}"
    );
}

#[test]
fn the_keyboard_table_only_reorders() {
    let session = session();
    let mut with: Vec<String> = suggest(&session, Some(table("fr-windows")))
        .into_iter()
        .map(|s| s.0)
        .collect();
    let mut without: Vec<String> = suggest(&session, None).into_iter().map(|s| s.0).collect();
    with.sort();
    without.sort();
    assert_eq!(with, without);
}

fn ask(session: &Session, line: Value) -> Value {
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

fn op(session: &Session, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("k");
    line["op"] = json!("keyboardCostTable");
    ask(session, line)
}

/// The table the op answers is the table `suggest` takes, unchanged: a near-key fix outranks a far one, and the table is the one the builder makes.
#[test]
fn the_ops_table_goes_straight_into_suggest() {
    let session = session();
    let answer = op(&session, json!({"layout": "en-windows"}));
    assert_eq!(answer["type"], "result", "{answer}");
    assert_eq!(answer["costTable"], table("en-windows"));
    let mut line =
        json!({"id": "s", "op": "suggest", "word": "vom", "maxEdits": 1, "maxSuggestions": 10});
    line["costTable"] = answer["costTable"].clone();
    let suggested = ask(&session, line);
    let words: Vec<(&str, f64)> = suggested["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("{suggested}"))
        .iter()
        .map(|s| (s["word"].as_str().unwrap(), s["cost"].as_f64().unwrap()))
        .collect();
    let at = |w: &str| words.iter().position(|(x, _)| *x == w).expect(w);
    assert!(at("fom") < at("vem"), "near key first: {words:?}");
    assert!(words[at("fom")].1 < words[at("vem")].1, "{words:?}");
}

#[test]
fn no_field_means_us_qwerty_and_a_language_picks_its_layout() {
    let session = session();
    let default = op(&session, json!({}));
    assert_eq!(default["layout"], "en-windows", "{default}");
    assert_eq!(default["chosenBy"], "default");
    assert_eq!(default["uncertain"], false);
    assert_eq!(default["costTable"], table("en-windows"));
    let french = op(&session, json!({"language": "fr-fr"}));
    assert_eq!(french["layout"], "fr-windows", "{french}");
    assert_eq!(french["chosenBy"], "language");
    assert_eq!(french["costTable"], table("fr-windows"));
    let guess = op(&session, json!({"language": "pt"}));
    assert_eq!(guess["uncertain"], true, "{guess}");
}

#[test]
fn an_unknown_layout_or_language_is_refused_naming_the_field() {
    let session = session();
    for (fields, field) in [
        (json!({"layout": "qwertz-9000"}), "layout"),
        (json!({"language": "xx"}), "language"),
        (json!({"language": "not a tag"}), "language"),
    ] {
        let answer = op(&session, fields.clone());
        assert_eq!(answer["type"], "error", "{fields}: {answer}");
        assert_eq!(answer["code"], "unknown_keyboard", "{answer}");
        assert_eq!(answer["field"], field, "{answer}");
        assert!(answer["hint"].is_string(), "{answer}");
    }
}

#[test]
fn both_fields_an_empty_field_and_an_unknown_field_are_bad_requests() {
    let session = session();
    for fields in [
        json!({"layout": "en-windows", "language": "en"}),
        json!({"layout": ""}),
        json!({"language": ""}),
        json!({"layout": "x".repeat(65)}),
        json!({"layout": 3}),
        json!({"keyboard": "en-windows"}),
    ] {
        let answer = op(&session, fields.clone());
        assert_eq!(answer["type"], "error", "{fields}: {answer}");
        assert_eq!(answer["code"], "bad_request", "{fields}: {answer}");
    }
}
