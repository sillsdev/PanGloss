//! `parse` with `translation`, over the invented word-translation project and the real parser.

use std::path::Path;
use std::sync::Arc;

use pg_grammar::model::Grammar;
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

fn example() -> Grammar {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let (snapshot, _) = pg_fwdata::import_file(&path).expect("the example project imports");
    pg_grammar::compile::test_support::compile_grammar(&snapshot)
        .expect("the example project compiles")
        .0
}

fn session(grammar: Grammar) -> Session {
    let source = GrammarSource {
        semantic_hash: "example".to_string(),
        writing_system_digest: None,
    };
    Session::open(
        Arc::new(grammar),
        source,
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn ask(session: &Session, request: &Value) -> Value {
    let response = match Request::from_value(request.clone()) {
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
    serde_json::to_value(response).expect("a response serializes")
}

fn translated(session: &Session, word: &str) -> Value {
    let request = json!({"id": "1", "op": "parse", "word": word, "analyses": true,
        "morphOccurrences": true, "translation": true});
    ask(session, &request)
}

fn readings(answer: &Value) -> &[Value] {
    assert_eq!(answer["translation"]["status"], "ok", "{answer}");
    answer["translation"]["readings"]
        .as_array()
        .unwrap_or_else(|| panic!("no readings in {answer}"))
}

fn texts(answer: &Value) -> Vec<&str> {
    readings(answer)
        .iter()
        .map(|r| r["text"].as_str().expect("a text"))
        .collect()
}

#[test]
fn a_linked_entry_gives_the_parsed_word_its_meaning() {
    let session = session(example());
    let plank = translated(&session, "klybeq");
    assert_eq!(texts(&plank), ["plank", "bench"]);
    for row in readings(&plank) {
        assert_eq!(row["source"], "entry");
        assert_eq!(row["analyses"], json!([0]));
        assert!(row.get("uncertain").is_none() && row.get("notSaid").is_none());
    }
    assert_eq!(texts(&translated(&session, "klyboy")), ["planks"]);
    let fight = translated(&session, "zevropabem");
    assert_eq!(texts(&fight), ["fight"]);
    let row = &readings(&fight)[0];
    assert_eq!(row["uncertain"], json!(["not-said"]));
    assert_eq!(
        row["notSaid"],
        json!([{"piece": 0, "why": "not-composed"}, {"piece": 3, "why": "not-composed"}])
    );
}

#[test]
fn a_doubled_affix_reaches_the_translation_as_two_occurrences() {
    let answer = translated(&session(example()), "zedwezokokim");
    let analysis = &answer["analyses"][0];
    assert_eq!(analysis["morphs"].as_array().map(Vec::len), Some(4));
    assert_eq!(
        analysis["morphOccurrences"].as_array().map(Vec::len),
        Some(5)
    );
    let row = &readings(&answer)[0];
    assert_eq!(row["source"], "literal");
    assert_eq!(row["uncertain"], json!(["literal"]));
    assert_eq!(row["dropped"], json!([{"piece": 3, "why": "repeated"}]));
}

/// The composed phrases of these words come with later parts of the translation.
#[test]
fn a_word_with_no_entry_is_literal_and_uncertain() {
    let session = session(example());
    for word in ["zedwezim", "zedwezol", "zedwezimix", "wemim"] {
        let answer = translated(&session, word);
        let rows = readings(&answer);
        assert!(!rows.is_empty(), "{word}: {answer}");
        for row in rows {
            assert_eq!(row["source"], "literal", "{word}");
            assert!(row["uncertain"]
                .as_array()
                .is_some_and(|u| u.contains(&json!("literal"))));
        }
    }
    let none = translated(&session, "tavrik");
    assert!(readings(&none).is_empty());
}

#[test]
fn a_catalog_from_before_links_were_kept_answers_unavailable() {
    let mut grammar = example();
    grammar
        .lexicon_catalog
        .as_mut()
        .expect("a project has a catalog")
        .links_kept = false;
    let answer = translated(&session(grammar), "klybeq");
    assert_eq!(answer["translation"]["status"], "unavailable", "{answer}");
    assert_eq!(
        answer["translation"]["reason"],
        "the pack was made before complex-form links were kept"
    );
    assert_eq!(answer["translation"]["readings"], json!([]));
}

#[test]
fn without_the_option_the_answer_and_its_work_are_as_before() {
    let plain = json!({"id": "1", "op": "parse", "word": "klybeq", "analyses": true});
    let mut asked = plain.clone();
    asked["translation"] = json!(false);
    let without = ask(&session(example()), &plain);
    assert!(without.get("translation").is_none(), "{without}");
    assert_eq!(ask(&session(example()), &asked), without);
    let mut with = ask(&session(example()), &{
        let mut on = plain.clone();
        on["translation"] = json!(true);
        on
    });
    let removed = with
        .as_object_mut()
        .and_then(|members| members.remove("translation"));
    assert!(removed.is_some());
    assert_eq!(with, without);
}

#[test]
fn translation_needs_analyses() {
    let request = json!({"id": "1", "op": "parse", "word": "klybeq", "translation": true});
    let answer = ask(&session(example()), &request);
    assert_eq!(answer["code"], "bad_request", "{answer}");
}
