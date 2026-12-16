//! Training counts in `suggest`: hand-checked on `convergent-stemname-mpr-homophones`.

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::{CallCtx, CancelToken, Request, Session};

fn session() -> Session {
    let xml = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "convergent-stemname-mpr-homophones",
    )
    .load_grammar_xml();
    Session::open_hc_xml(&xml, EngineConfig::cli()).unwrap()
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("r");
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(request) => crate::handle(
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

fn stats_of(session: &Session, text: &str) -> Value {
    let stats = crate::morpheme_stats::count_texts(session, [text.as_bytes()], 1).unwrap();
    serde_json::to_value(stats).unwrap()
}

#[test]
fn explore() {
    let s = session();
    let _ = stats_of(&s, "bolu");
    for w in ["bolt", "kelu", "bol", "kel", "keli", "bolui", "kelit"] {
        let a = ask(&s, "suggest", json!({"word": w}));
        println!("{w}: {}", a["results"][0]["suggestions"]);
    }
}
