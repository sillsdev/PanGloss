//! A root a user added through the `lexicon` op parses with affixes, is marked `supplied` in `analyses`, and generates; an unknown `pgl_` id is refused by name.

use pg_lexicon::{AddRequest, LexiconDocument};
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Request, Session};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

fn session() -> Session {
    Session::open_hc_xml(TOY_XML, EngineConfig::cli()).expect("the fixture loads")
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("g5");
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

/// A document with `stem` in the class whose canonical encoding mentions `mprC1` (the plural's class).
fn document_with(stem: &str) -> LexiconDocument {
    let scratch = session();
    let lexicon = scratch.lexicon().unwrap();
    let signature = lexicon
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.canonical_encoding.contains("mprC1"))
        .expect("a class with mprC1")
        .id
        .clone();
    lexicon
        .add(AddRequest {
            stem: stem.into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    lexicon.export_document()
}

fn loaded(stem: &str) -> (Session, String) {
    let session = session();
    let document = document_with(stem);
    let added = ask(&session, "lexicon", json!({"document": document}));
    assert_eq!(added["type"], "result", "{added}");
    let id = document.entries[0].id.as_str().to_string();
    (session, id)
}

fn supplied_morph(answer: &Value) -> Vec<Value> {
    answer["analyses"]
        .as_array()
        .unwrap_or_else(|| panic!("no analyses: {answer}"))
        .iter()
        .flat_map(|reading| reading["morphs"].as_array().cloned().unwrap_or_default())
        .filter(|morph| morph.get("provenance").is_some())
        .collect()
}

#[test]
fn a_supplied_root_parses_with_its_affix_and_is_marked() {
    let (session, id) = loaded("lumi");
    for word in ["lumi", "lumisi"] {
        let answer = ask(&session, "parse", json!({"word": word, "analyses": true}));
        assert_eq!(answer["type"], "result", "{answer}");
        assert_eq!(answer["unavailable"], json!([]), "{answer}");
        let morphs = supplied_morph(&answer);
        assert_eq!(morphs.len(), 1, "{word}: {answer}");
        assert_eq!(morphs[0]["provenance"], "supplied");
        assert_eq!(morphs[0]["entry"], id);
        assert!(morphs[0].get("form").is_none_or(Value::is_null));
        assert!(morphs[0].get("msa").is_none_or(Value::is_null));
    }
    let plural = ask(
        &session,
        "parse",
        json!({"word": "lumisi", "analyses": true}),
    );
    let reading = &plural["analyses"][0]["morphs"];
    assert_eq!(
        reading.as_array().unwrap().len(),
        2,
        "root and plural: {plural}"
    );
}

#[test]
fn without_a_lexicon_no_morph_carries_provenance() {
    let session = session();
    let answer = ask(&session, "parse", json!({"word": "lumi", "analyses": true}));
    assert_eq!(answer["analyses"], json!([]));
    assert!(!answer.to_string().contains("provenance"));
    assert!(!answer.to_string().contains("pgl_"));
}

#[test]
fn a_supplied_root_generates_and_an_unknown_id_is_refused_by_name() {
    let (session, id) = loaded("lumi");
    let answer = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id, "msaClass": "MoStemMsa"}, "morphemes": []}}),
    );
    assert_eq!(answer["type"], "result", "{answer}");
    let surfaces = answer.to_string();
    assert!(surfaces.contains("\"lumi\""), "{answer}");
    assert!(surfaces.contains(&id), "{answer}");

    let missing = "pgl_00000000000000000000000000";
    let refused = ask(
        &session,
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": missing}, "morphemes": []}}),
    );
    assert_eq!(refused["type"], "error", "{refused}");
    assert_eq!(refused["code"], "bad_request");
    assert!(refused.to_string().contains(missing), "{refused}");

    let none = ask(
        &self::session(),
        "generate",
        json!({"request": {"schemaVersion": 1, "root": {"entryGuid": id}, "morphemes": []}}),
    );
    assert_eq!(none["code"], "bad_request", "no lexicon loaded: {none}");
    assert!(none.to_string().contains(&id), "{none}");
}
