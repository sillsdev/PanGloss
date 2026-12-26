//! `queryWords` through `PanGlossGrammar::call` (`#1747`): identical wire contract on `pg-wasm`.

use pg_wasm::PanGlossGrammar;
use serde_json::{json, Value};

const ROOTS_XML: &str = include_str!("../../pg-service/tests/data/screen-guess-roots-grammar.xml");

#[test]
fn query_words_runs_through_wasm_grammar_and_hits_index_on_repeat() {
    let grammar = PanGlossGrammar::new(ROOTS_XML).expect("roots grammar loads");
    let ready: Value = serde_json::from_str(&grammar.ready()).expect("ready json");
    let caps = ready["capabilities"]
        .as_array()
        .expect("capabilities array");
    assert!(
        caps.iter().any(|v| v == "queryWords"),
        "ready.capabilities must list queryWords: {caps:?}"
    );

    let g = pg_grammar::load(ROOTS_XML).expect("parse roots xml");
    let entry_id = g.entries[0]
        .source_guid
        .as_deref()
        .unwrap_or(&g.entries[0].authored_id);
    let req = json!({
        "id": "qw1",
        "op": "queryWords",
        "query": {
            "version": "motif.query.v2",
            "from": "wordforms",
            "where": { "morph": format!("entry:{entry_id}") }
        },
        "words": ["kat", "zzz"]
    });

    let first: Value = serde_json::from_str(&grammar.call(&req.to_string(), None)).unwrap();
    assert_eq!(first["type"], "result", "{first}");
    assert_eq!(first["op"], "queryWords");
    assert!(first["inputsStamp"].is_string());
    assert_eq!(first["queryStatus"]["state"], "followed");
    assert_eq!(first["counts"]["used"], 1);
    assert_eq!(first["counts"]["notUsed"], 1);
    assert_eq!(first["rows"][0]["answer"], "used");
    assert!(first["rows"][0].get("analyses").is_none());
    assert_eq!(first["rows"][1]["answer"], "not-used");

    let second: Value = serde_json::from_str(&grammar.call(&req.to_string(), None)).unwrap();
    assert_eq!(second["type"], "result", "{second}");
    assert_eq!(second["cacheStats"]["parsed"], 0, "{second}");
    assert!(
        second["cacheStats"]["indexHits"].as_u64().unwrap() >= 1,
        "{second}"
    );
    assert_eq!(second["rows"][0]["source"], "index");
    assert!(
        second["rows"][1]["source"] == "index" || second["rows"][1]["source"] == "screen",
        "{second}"
    );
    if cfg!(target_arch = "wasm32") {
        assert_eq!(second["cacheStats"]["screened"], 0, "{second}");
        assert_eq!(second["cacheStats"]["indexHits"], 2, "{second}");
        assert_eq!(second["rows"][1]["source"], "index");
    }
}

#[test]
fn query_words_refuses_unsupported_and_unknown_ids_on_wasm() {
    let grammar = PanGlossGrammar::new(ROOTS_XML).expect("roots grammar loads");
    let bad = json!({
        "id": "q1",
        "op": "queryWords",
        "query": {
            "version": "motif.query.v2",
            "from": "wordforms",
            "where": { "and": [] }
        },
        "words": ["kat"]
    });
    let err: Value = serde_json::from_str(&grammar.call(&bad.to_string(), None)).unwrap();
    assert_eq!(err["type"], "error");
    assert_eq!(err["code"], "unsupported_query");

    let missing = json!({
        "id": "q2",
        "op": "queryWords",
        "query": {
            "version": "motif.query.v2",
            "from": "wordforms",
            "where": { "morph": "entry:00000000-0000-0000-0000-000000000099" }
        },
        "words": ["kat"]
    });
    let err2: Value = serde_json::from_str(&grammar.call(&missing.to_string(), None)).unwrap();
    assert_eq!(err2["type"], "error");
    assert_eq!(err2["code"], "query_refused");
    assert_eq!(err2["reason"], "mark.unknown-id");
}
