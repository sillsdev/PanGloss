//! The order of `suggest` answers over a matrix of requests (plain, costTable, vouched words, counts loaded, with and without the screen), compared with a file recorded from main's code before weights existed (269232f05): the default weights change `cost` values (#1383) and never the order. `tests/data/suggest-order-golden*.txt` was captured on main with `UPDATE_GOLDEN=1`; the word-list input there was the v1 JSON document and here it is the v2 TOML one (#1385), with the same words. The costs beside it (`suggest-costs-golden*.txt`) are this build's own, to show a `cost` change in review.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Request, Session};
use serde_json::{json, Value};

const DIACRITIC: &str = include_str!("data/suggest-diacritic.xml");
const GUESSING: &str = include_str!("data/screen-guess-roots-grammar.xml");
const WRONG_SCRIPT: &str = include_str!("data/wrong-script.xml");
const TABLE: &str = r#"{"schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
    "defaultCosts": {"sub": 0.5, "ins": 0.5, "del": 0.5, "trans": 0.5},
    "sub": {"e": {"o": 0.2}, "f": {"v": 0.25}, "m": {"n": 3.0}}}"#;

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("g");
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

fn order(answer: &Value) -> (String, String, String) {
    let list = answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"));
    let costs: Vec<f64> = list.iter().map(|s| s["cost"].as_f64().unwrap()).collect();
    assert!(
        costs.windows(2).all(|w| w[0] <= w[1]),
        "cost is not the order sent: {answer}"
    );
    let shown = |with_cost: bool| {
        list.iter()
            .map(|s| {
                let base = format!(
                    "{}:{}:{}",
                    s["word"].as_str().unwrap(),
                    s["kind"].as_str().unwrap(),
                    s["edits"]
                );
                if with_cost {
                    format!("{base}@{}", s["cost"])
                } else {
                    base
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let group = &answer["results"][0];
    let tried = format!(
        "tried={} made={}",
        group["candidatesTried"], group["candidatesMade"]
    );
    (shown(false), shown(true), tried)
}

/// The recorded order, and the same answers with their `cost`.
fn matrix() -> (String, String, String) {
    let mut out = String::new();
    let mut costed = String::new();
    let mut tried = String::new();
    let table: Value = serde_json::from_str(TABLE).unwrap();
    for (name, xml, words) in [
        (
            "guessing",
            GUESSING,
            ["kta", "tka", "kt", "kaat", "ktaa", "aktt"],
        ),
        (
            "diacritic",
            DIACRITIC,
            ["vom", "kem", "vem", "fim", "vomm", "zxd"],
        ),
        (
            "wrong-script",
            WRONG_SCRIPT,
            ["t\u{430}y", "tay", "tya", "tyy", "ta", "t"],
        ),
    ] {
        let session = Session::open_hc_xml(
            xml,
            EngineConfig::cli()
                .with_work_cap(5_000_000)
                .with_guess((name == "guessing").then_some(true)),
        )
        .unwrap();
        #[cfg(feature = "screen")]
        session.screen(&pg_cascade::Interrupt::never()).unwrap();
        for word in words {
            let variants = [
                ("plain", json!({})),
                ("max1", json!({"maxEdits": 1})),
                ("top3", json!({"maxSuggestions": 3})),
                ("table", json!({"costTable": table})),
                (
                    "table-top4",
                    json!({"costTable": table, "maxSuggestions": 4}),
                ),
                ("table-maxcost", json!({"costTable": table, "maxCost": 0.6})),
            ];
            for (label, extra) in variants {
                let mut request = json!({"word": word, "maxSuggestions": 50, "timeoutMs": 10000});
                for (k, v) in extra.as_object().unwrap() {
                    request[k] = v.clone();
                }
                let (plain, with_cost, work) = order(&ask(&session, "suggest", request.clone()));
                out.push_str(&format!("{name} {word} {label}: {plain}\n"));
                costed.push_str(&format!("{name} {word} {label}: {with_cost}\n"));
                tried.push_str(&format!("{name} {word} {label}: {work}\n"));
                // The same request with people's own words: a vouched word of each kind and edit count.
                let lists = ask(
                    &session,
                    "wordLists",
                    json!({"document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"xx\"\naccepted = [\"vim\", \"kom\", \"vemm\", \"Vom\", \"vo\", \"tya\", \"tyay\"]\nignored = []\n"}),
                );
                assert_eq!(lists["type"], "result", "{lists}");
                request["languages"] = json!(["xx"]);
                let (plain, with_cost, work) = order(&ask(&session, "suggest", request));
                out.push_str(&format!("{name} {word} {label} +words: {plain}\n"));
                costed.push_str(&format!("{name} {word} {label} +words: {with_cost}\n"));
                tried.push_str(&format!("{name} {word} {label} +words: {work}\n"));
                ask(
                    &session,
                    "wordLists",
                    json!({"document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"xx\"\naccepted = []\nignored = []\n"}),
                );
            }
            // The same request with counts loaded (every word of the matrix, and the grammar's own words, seen once or more).
            for (label, extra) in [
                ("plain", json!({})),
                ("max1", json!({"maxEdits": 1})),
                ("top3", json!({"maxSuggestions": 3})),
                ("table", json!({"costTable": table})),
            ] {
                let text = format!("{} vem fom vem kat tay kem\n", words.join(" "));
                let counted =
                    pg_service::morpheme_stats::count_texts(&session, [text.as_bytes()], 1)
                        .unwrap();
                let loaded = ask(
                    &session,
                    "morphemeStats",
                    json!({"document": serde_json::to_value(counted).unwrap()}),
                );
                assert_eq!(loaded["type"], "result", "{loaded}");
                let mut request = json!({"word": word, "maxSuggestions": 50, "timeoutMs": 10000});
                for (k, v) in extra.as_object().unwrap() {
                    request[k] = v.clone();
                }
                let (plain, with_cost, work) = order(&ask(&session, "suggest", request));
                out.push_str(&format!("{name} {word} {label} +counts: {plain}\n"));
                costed.push_str(&format!("{name} {word} {label} +counts: {with_cost}\n"));
                tried.push_str(&format!("{name} {word} {label} +counts: {work}\n"));
                ask(&session, "morphemeStats", json!({"clear": true}));
            }
        }
    }
    (out, costed, tried)
}

#[test]
fn the_order_of_every_answer_is_the_one_recorded_before_weights() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let (order_file, cost_file, work_file) = if cfg!(feature = "screen") {
        (
            "suggest-order-golden-screen.txt",
            "suggest-costs-golden-screen.txt",
            "suggest-work-golden-screen.txt",
        )
    } else {
        (
            "suggest-order-golden.txt",
            "suggest-costs-golden.txt",
            "suggest-work-golden.txt",
        )
    };
    let (order, costs, work) = matrix();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(dir.join(order_file), &order).unwrap();
        std::fs::write(dir.join(cost_file), &costs).unwrap();
        std::fs::write(dir.join(work_file), &work).unwrap();
        return;
    }
    let want = std::fs::read_to_string(dir.join(order_file)).expect("the order golden");
    assert_eq!(order, want, "the order of a suggest answer changed");
    let want = std::fs::read_to_string(dir.join(cost_file)).expect("the cost golden");
    assert_eq!(
        costs, want,
        "a cost changed: review it, then UPDATE_GOLDEN=1"
    );
}
