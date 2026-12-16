//! `suggest` with a weights file the request brings: the order it gives and the refusals it makes.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Request, Session};
use serde_json::{json, Value};

const DIACRITIC: &str = include_str!("data/suggest-diacritic.xml");
const DEFAULT: &str = include_str!("../weights/default.toml");

fn session() -> Session {
    Session::open_hc_xml(DIACRITIC, EngineConfig::cli().with_work_cap(5_000_000)).unwrap()
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("w");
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

fn tuned(from: &str, to: &str) -> String {
    assert!(DEFAULT.contains(from), "{from}");
    DEFAULT.replace(from, to)
}

fn words(answer: &Value) -> Vec<String> {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| s["word"].as_str().unwrap().to_string())
        .collect()
}

fn costs(answer: &Value) -> Vec<f64> {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["cost"].as_f64().unwrap())
        .collect()
}

fn vouch(session: &Session) {
    let answer = ask(
        session,
        "wordLists",
        json!({"document": "format = \"pangloss-word-lists/v2\"
language = \"xx\"
accepted = [\"Vom\", \"kom\", \"vim\"]
ignored = []
"}),
    );
    assert_eq!(answer["type"], "result", "{answer}");
}

#[test]
fn a_file_of_the_requests_own_reorders_the_answer_and_the_cache_tells_it_from_the_default() {
    let session = session();
    vouch(&session);
    let base = json!({"word": "vom", "maxEdits": 1, "languages": ["xx"]});
    let default = ask(&session, "suggest", base.clone());
    assert_eq!(
        words(&default),
        ["Vom", "kom", "vim", "fom", "vem"],
        "{default}"
    );
    assert_eq!(costs(&default), [0.0, 0.0, 0.0, 1.0, 1.0]);
    let mut own = base.clone();
    own["suggestWeights"] = json!(tuned(
        "vouched_cost_scale = 0.0",
        "vouched_cost_scale = 2.0"
    ));
    let answer = ask(&session, "suggest", own.clone());
    assert_eq!(
        words(&answer),
        ["Vom", "fom", "vem", "kom", "vim"],
        "{answer}"
    );
    assert_eq!(costs(&answer), [0.0, 1.0, 1.0, 2.0, 2.0]);
    assert_eq!(words(&ask(&session, "suggest", base)), words(&default));
    // The same file read from disk answers the same.
    let path = std::env::temp_dir().join(format!("pg-suggest-weights-{}.toml", std::process::id()));
    std::fs::write(&path, own["suggestWeights"].as_str().unwrap()).unwrap();
    let mut by_path = own;
    by_path.as_object_mut().unwrap().remove("suggestWeights");
    by_path["suggestWeightsPath"] = json!(path.to_str().unwrap());
    let from_file = ask(&session, "suggest", by_path);
    std::fs::remove_file(&path).ok();
    assert_eq!(words(&from_file), words(&answer));
}

#[test]
fn edit_prices_apply_to_a_request_with_no_cost_table() {
    let session = session();
    let mut request = json!({"word": "vom", "maxEdits": 1});
    request["suggestWeights"] = json!(tuned("sub = 1.0", "sub = 0.5"));
    let answer = ask(&session, "suggest", request);
    assert_eq!(words(&answer), ["fom", "vem"], "{answer}");
    assert_eq!(costs(&answer), [0.5, 0.5]);
}

#[test]
fn a_one_edit_offset_moves_every_one_edit_cost() {
    let session = session();
    let mut request = json!({"word": "vom", "maxEdits": 1});
    request["suggestWeights"] = json!(tuned("edit1_offset = 0.0", "edit1_offset = 3.0"));
    assert_eq!(costs(&ask(&session, "suggest", request)), [4.0, 4.0]);
}

#[test]
fn a_bad_or_doubled_file_is_a_refusal_that_names_the_fault() {
    let session = session();
    let refused = |extra: Value| {
        let mut request = json!({"word": "vom"});
        for (k, v) in extra.as_object().unwrap() {
            request[k] = v.clone();
        }
        let answer = ask(&session, "suggest", request);
        assert_eq!(answer["type"], "error", "{answer}");
        assert_eq!(answer["code"], "bad_request", "{answer}");
        answer["message"].as_str().unwrap().to_string()
    };
    let both = refused(json!({"suggestWeights": DEFAULT, "suggestWeightsPath": "/x"}));
    assert!(
        both.contains("suggestWeights") && both.contains("suggestWeightsPath"),
        "{both}"
    );
    assert!(refused(json!({"suggestWeightsPath": ""})).contains("suggestWeightsPath"));
    let unknown = refused(json!({"suggestWeights": tuned("sub = 1.0", "sub = 1.0\nsup = 1")}));
    assert!(unknown.contains("sup"), "{unknown}");
    let missing = refused(json!({"suggestWeights": tuned("trans = 1.0", "")}));
    assert!(missing.contains("edit.trans"), "{missing}");
    let wrong = refused(json!({"suggestWeights": tuned("sub = 1.0", "sub = \"x\"")}));
    assert!(wrong.contains("sub"), "{wrong}");
    let absent = refused(json!({"suggestWeightsPath": "/no/such/weights.toml"}));
    assert!(absent.contains("/no/such/weights.toml"), "{absent}");
}

#[cfg(feature = "screen")]
fn dada_session() -> Session {
    let project =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/screen-no-guess.fwdata");
    let loaded = pg_load::load(
        pg_load::Source::Path(&project),
        &pg_load::LoadOptions::default(),
    )
    .unwrap();
    let snapshot = loaded
        .snapshot
        .expect("a FieldWorks load returns its snapshot");
    let metadata = pg_service::rich_trace::metadata_from_snapshot(snapshot, "fwdata");
    let source = pg_service::session::GrammarSource {
        semantic_hash: metadata.grammar_hash.clone().expect("a snapshot hashes"),
        writing_system_digest: metadata.writing_system_digest.clone(),
    };
    let session = Session::open(
        loaded.grammar,
        source,
        EngineConfig::cli(),
        pg_service::session::LoadReport {
            metadata,
            ..Default::default()
        },
    );
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    session
}

#[cfg(feature = "screen")]
fn tried(answer: &Value) -> u64 {
    answer["results"][0]["candidatesTried"].as_u64().unwrap()
}

#[cfg(feature = "screen")]
#[test]
fn counts_that_can_pass_a_dearer_word_keep_the_search_from_stopping_at_max() {
    let session = dada_session();
    let doc =
        pg_service::morpheme_stats::count_texts(&session, ["dada dada dada da\n".as_bytes()], 1)
            .unwrap();
    ask(
        &session,
        "morphemeStats",
        json!({"document": serde_json::to_value(doc).unwrap()}),
    );
    let loose = tuned(
        "stays_inside_cost_step = true",
        "stays_inside_cost_step = false",
    )
    .replace("max_penalty = 0.999999", "max_penalty = 100.0");
    for (label, file, stops) in [
        ("default", DEFAULT.to_string(), true),
        ("loose", loose, false),
    ] {
        let ask_n = |n: u64| {
            ask(
                &session,
                "suggest",
                json!({"word": "dax", "maxSuggestions": n, "suggestWeights": file}),
            )
        };
        let (one, all) = (ask_n(1), ask_n(5));
        assert_eq!(words(&one)[0], words(&all)[0], "{label}: {one} {all}");
        assert_eq!(tried(&one) < tried(&all), stops, "{label}: {one} {all}");
    }
}

/// `dax` is one edit from `da` and two from `dada`: lowered offsets put the two-edit word first, with and without a costTable, and the cost is the order sent.
#[cfg(feature = "screen")]
#[test]
fn lowered_offsets_put_a_two_edit_word_ahead_of_a_one_edit_word() {
    let session = dada_session();
    let table = json!({"schema":"pangloss.costTable","schemaVersion":1,"id":"x-is-far","version":"1","source":"user","ins":{"x":2.0},"sub":{"d":{"x":0.1}},"del":{"a":0.1}});
    let default = ask(&session, "suggest", json!({"word": "dax"}));
    assert_eq!(words(&default), ["da", "dada"], "{default}");
    let plain = ask(
        &session,
        "suggest",
        json!({"word": "dax", "suggestWeights": tuned("edit1_offset = 0.0", "edit1_offset = 5.0").replace("edit2_offset = 101.0", "edit2_offset = 0.0")}),
    );
    assert_eq!(words(&plain), ["dada", "da"], "{plain}");
    assert_eq!(costs(&plain), [2.0, 6.0]);
    let first_plain = ask(
        &session,
        "suggest",
        json!({"word": "dax", "maxSuggestions": 1, "suggestWeights": tuned("edit1_offset = 0.0", "edit1_offset = 5.0").replace("edit2_offset = 101.0", "edit2_offset = 0.0")}),
    );
    assert_eq!(words(&first_plain), ["dada"], "{first_plain}");
    let costed = ask(
        &session,
        "suggest",
        json!({"word": "dax", "costTable": table, "suggestWeights": tuned("edit2_offset = 101.0", "edit2_offset = 0.0")}),
    );
    assert_eq!(words(&costed), ["dada", "da"], "{costed}");
    let sent = costs(&costed);
    assert!(sent[0] < sent[1], "{costed}");
    // Stopping at one suggestion still gives the same first word.
    let first = ask(
        &session,
        "suggest",
        json!({"word": "dax", "maxSuggestions": 1, "costTable": table, "suggestWeights": tuned("edit2_offset = 101.0", "edit2_offset = 0.0")}),
    );
    assert_eq!(words(&first), ["dada"], "{first}");
}
