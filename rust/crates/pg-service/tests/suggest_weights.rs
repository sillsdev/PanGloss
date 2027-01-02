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
    // Default `vouched_cost_scale = 1.0` charges full edit cost so grammar wins edit-1 ties.
    assert_eq!(
        words(&default),
        ["Vom", "fom", "vem", "kom", "vim"],
        "{default}"
    );
    assert_eq!(costs(&default), [0.0, 1.0, 1.0, 1.0, 1.0]);
    let mut own = base.clone();
    own["suggestWeights"] = json!(tuned(
        "vouched_cost_scale = 1.0",
        "vouched_cost_scale = 0.0"
    ));
    let answer = ask(&session, "suggest", own.clone());
    assert_eq!(
        words(&answer),
        ["Vom", "kom", "vim", "fom", "vem"],
        "{answer}"
    );
    assert_eq!(costs(&answer), [0.0, 0.0, 0.0, 1.0, 1.0]);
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

fn tried(answer: &Value) -> u64 {
    answer["results"][0]["candidatesTried"].as_u64().unwrap()
}

#[test]
fn counts_stop_the_search_at_max_only_when_no_unseen_word_can_beat_what_is_held() {
    let session = dada_session();
    let doc =
        pg_service::morpheme_stats::count_texts(&session, ["dada dada dada da\n".as_bytes()], 1)
            .unwrap();
    ask(
        &session,
        "morphemeStats",
        json!({"document": serde_json::to_value(doc).unwrap()}),
    );
    let lowered = tuned("units_per_nat = 0.033", "units_per_nat = 10.0")
        .replace("edit2_offset = 101.0", "edit2_offset = 0.0");
    for (label, file, max_n, stops) in [
        // Default weights stop after edit-1 finds `da` (`max_suggestions` at `maxSuggestions = 1`), since no edit-2 candidate can beat `stage_floors[2]`.
        ("default", DEFAULT.to_string(), 1, true),
        // With `stage_floors[2] = offset[2] + 2 * min_edit = 2.0`, finding zero-penalty `dada` (cost 2.0) proves no unseen edit-2 candidate can beat it.
        ("lowered", lowered.clone(), 1, true),
        // At `maxSuggestions = 2`, the second held word (`da`) has frequency penalty pushing its cost above `stage_floors[2] = 2.0`, so search must not stop early.
        ("lowered_max2", lowered, 2, false),
    ] {
        let ask_n = |n: u64| {
            ask(
                &session,
                "suggest",
                json!({"word": "dax", "maxSuggestions": n, "suggestWeights": file}),
            )
        };
        let (few, all) = (ask_n(max_n), ask_n(5));
        assert_eq!(words(&few)[0], words(&all)[0], "{label}: {few} {all}");
        let reached = |a: &Value| tried(a) + a["results"][0]["screenedOut"].as_u64().unwrap_or(0);
        let stopped_early = |a: &Value| {
            a["results"][0]["complete"] == false
                && a["results"][0]["stopReason"] == "max_suggestions"
        };
        assert!(reached(&few) <= reached(&all), "{label}: {few} {all}");
        assert_eq!(stopped_early(&few), stops, "{label}: {few} {all}");
        assert_eq!(all["results"][0]["complete"], true, "{label}: {all}");
    }
}

/// `dax` is one edit from `da` and two from `dada`: lowered offsets put the two-edit word first, with and without a costTable, and the cost is the order sent.
#[test]
fn lowered_offsets_put_a_two_edit_word_ahead_of_a_one_edit_word() {
    let session = dada_session();
    let table = json!({"schema":"pangloss.costTable","schemaVersion":1,"id":"x-is-far","version":"1","source":"user","ins":{"x":2.0},"sub":{"d":{"x":0.1}},"del":{"a":0.1}});
    let default = ask(&session, "suggest", json!({"word": "dax"}));
    // Under default weights (`edit2_offset = 101.0`), the edit-1 hit `da` skips edit-2 cleanly.
    assert_eq!(words(&default), ["da"], "{default}");
    assert_eq!(default["results"][0]["complete"], true, "{default}");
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

fn is_lower_hex_sha256(sha: &str) -> bool {
    sha.len() == 64 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[test]
fn suggest_reply_reports_weights_language_and_sha_for_default_and_custom_files() {
    let session = session();
    let default_ans = ask(&session, "suggest", json!({"word": "vom", "maxEdits": 1}));
    let default_w = &default_ans["results"][0]["weights"];
    assert_eq!(default_w["language"], "default", "{default_ans}");
    let default_sha = default_w["sha"].as_str().expect("default weights sha");
    assert!(is_lower_hex_sha256(default_sha), "{default_sha}");

    let accepted_ans = ask(&session, "suggest", json!({"word": "vem"}));
    assert_eq!(accepted_ans["results"][0]["weights"], *default_w);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("custom.toml");
    let custom_v1 = tuned("language = \"default\"", "language = \"swh\"")
        .replace("units_per_nat = 0.033", "units_per_nat = 0.2");
    std::fs::write(&path, &custom_v1).unwrap();
    let custom_ans = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeightsPath": path.to_str().unwrap()}),
    );
    let custom_w = &custom_ans["results"][0]["weights"];
    assert_eq!(custom_w["language"], "swh", "{custom_ans}");
    let custom_sha = custom_w["sha"].as_str().expect("custom weights sha");
    assert!(is_lower_hex_sha256(custom_sha), "{custom_sha}");
    assert_ne!(custom_sha, default_sha);

    // Modifying the TOML at suggestWeightsPath changes weights.sha.
    let custom_v2 = custom_v1.replace("units_per_nat = 0.2", "units_per_nat = 0.3");
    std::fs::write(&path, &custom_v2).unwrap();
    let modified_ans = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeightsPath": path.to_str().unwrap()}),
    );
    let modified_w = &modified_ans["results"][0]["weights"];
    assert_eq!(modified_w["language"], "swh", "{modified_ans}");
    let modified_sha = modified_w["sha"].as_str().expect("modified weights sha");
    assert!(is_lower_hex_sha256(modified_sha), "{modified_sha}");
    assert_ne!(modified_sha, custom_sha);
}

#[test]
fn cache_hit_reports_the_new_files_weights_language_and_sha_when_values_match() {
    let session = session();
    let first_toml = tuned("language = \"default\"", "language = \"swh\"");
    let second_toml = format!(
        "{}\n# same numeric values, different language and comment\n",
        tuned("language = \"default\"", "language = \"sme\"")
    );
    let first = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeights": first_toml}),
    );
    let second = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeights": second_toml}),
    );
    let w1 = &first["results"][0]["weights"];
    let w2 = &second["results"][0]["weights"];
    assert_eq!(w1["language"], "swh", "{first}");
    assert_eq!(w2["language"], "sme", "{second}");
    assert_ne!(w1["sha"], w2["sha"]);
    assert!(is_lower_hex_sha256(w2["sha"].as_str().unwrap()));
}

#[test]
fn doc_recency_weight_is_accepted_on_the_wire_and_refused_when_negative() {
    let session = session();
    let ok_toml = tuned("doc_recency_weight = 0.0", "doc_recency_weight = 0.25");
    let ok = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeights": ok_toml}),
    );
    assert_eq!(ok["type"], "result", "{ok}");
    let bad_toml = tuned("doc_recency_weight = 0.0", "doc_recency_weight = -1.0");
    let bad = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeights": bad_toml}),
    );
    assert_eq!(bad["type"], "error", "{bad}");
    assert_eq!(bad["code"], "bad_request", "{bad}");
    assert!(
        bad["message"]
            .as_str()
            .unwrap()
            .contains("doc_recency_weight"),
        "{bad}"
    );
}

#[test]
fn morphlm_section_is_accepted_on_the_wire_and_refused_for_unknown_or_invalid_keys() {
    let session = session();
    let ok_toml = format!(
        "{DEFAULT}\n[morphlm]\nlm_units_per_nat = 12.5\naffix_weight = 0.5\nbayes_lift_alpha = 0.25\nentropy_gate_strength = 0.5\ntemperature = 1.5\n"
    );
    let ok = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeights": ok_toml}),
    );
    assert_eq!(ok["type"], "result", "{ok}");

    let bad_key = format!("{DEFAULT}\n[morphlm]\nunknown_knob = 1.0\n");
    let refused_key = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeights": bad_key}),
    );
    assert_eq!(refused_key["type"], "error", "{refused_key}");
    assert_eq!(refused_key["code"], "bad_request", "{refused_key}");
    assert!(
        refused_key["message"]
            .as_str()
            .unwrap()
            .contains("unknown_knob"),
        "{refused_key}"
    );

    let bad_temp = format!("{DEFAULT}\n[morphlm]\ntemperature = 0.0\n");
    let refused_temp = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeights": bad_temp}),
    );
    assert_eq!(refused_temp["type"], "error", "{refused_temp}");
    assert_eq!(refused_temp["code"], "bad_request", "{refused_temp}");
    assert!(
        refused_temp["message"]
            .as_str()
            .unwrap()
            .contains("temperature"),
        "{refused_temp}"
    );
}
