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
