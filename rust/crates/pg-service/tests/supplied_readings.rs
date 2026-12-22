//! `parse` with `analyses` after the `lexicon` op: a word on a supplied stem keeps its affix ids.

use std::sync::Arc;

use pg_grammar::model::{AllomorphOwner, Grammar, MorphRuleDef, MorphemeOwner};
use pg_lexicon::{AddRequest, EntryAuthority, EntryId, LexiconDocument};
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
const OFFICIAL_BYTES: [u8; 16] = [0x11; 16];
const OFFICIAL: &str = "11111111-1111-1111-1111-111111111111";
const PLURAL_MSA: &str = "22222222-2222-4222-8222-222222222222";
const PLURAL_FORM: &str = "33333333-3333-4333-8333-333333333333";
const ROOT_MSA: &str = "44444444-4444-4444-8444-444444444444";
const ROOT_FORM: &str = "55555555-5555-4555-8555-555555555555";

/// The toy grammar with the source ids a FieldWorks compile gives, which HermitCrab XML has none of.
fn grammar() -> Arc<Grammar> {
    let xml = TOY_XML.replace("id=\"eHouse\"", &format!("id=\"{OFFICIAL}\""));
    let mut grammar = pg_grammar::load(&xml).expect("the fixture loads");
    for morpheme in &mut grammar.morphemes {
        morpheme.source_msa_guid = Some(ROOT_MSA.into());
    }
    for rule in &grammar.mrules {
        if let MorphRuleDef::AffixProcess(def) = rule {
            grammar.morphemes[def.morpheme.0 as usize].source_msa_guid = Some(PLURAL_MSA.into());
        }
    }
    for (allomorph, owner) in grammar.allomorph_owners.iter().enumerate() {
        let form = match owner {
            AllomorphOwner::Root(..) => ROOT_FORM,
            AllomorphOwner::Affix(..) => PLURAL_FORM,
        };
        grammar.allomorph_sources[allomorph].form_guids = vec![Some(form.into())];
    }
    let house = grammar
        .entries
        .iter()
        .find(|entry| entry.authored_id == OFFICIAL)
        .expect("the renamed entry")
        .morpheme;
    grammar.morphemes[house.0 as usize].owner = Some(MorphemeOwner {
        entry_guid: OFFICIAL.into(),
        keys_by_infl_type: false,
    });
    Arc::new(grammar)
}

fn open() -> Session {
    Session::open(
        grammar(),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

/// A document holding `stem` in the grammar's first noun class, or nothing.
fn document(stem: Option<&str>) -> LexiconDocument {
    let scratch = open();
    let lexicon = scratch.lexicon().unwrap();
    let signature = lexicon.catalog().signatures()[0].id.clone();
    if let Some(stem) = stem {
        lexicon
            .add(AddRequest {
                stem: stem.into(),
                gloss: String::new(),
                signatures: vec![signature],
                expected_revision: None,
            })
            .unwrap();
    }
    lexicon.export_document()
}

fn ask(session: &Session, op: &str, mut line: Value) -> Value {
    line["id"] = json!("t");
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
    let value = serde_json::to_value(response).unwrap();
    assert_eq!(value["type"], "result", "{value}");
    value
}

fn parse(session: &Session, word: &str) -> Value {
    ask(
        session,
        "parse",
        json!({"word": word, "analyses": true, "morphSpans": true}),
    )
}

fn morphs(answer: &Value) -> Vec<Value> {
    assert_eq!(answer["unavailable"], json!([]), "{answer}");
    let readings = answer["analyses"].as_array().expect("analyses");
    readings.iter().map(|r| r["morphs"].clone()).collect()
}

fn plural() -> Value {
    json!({"form": PLURAL_FORM, "msa": PLURAL_MSA, "inflType": null, "guessedString": null})
}

fn supplied_morph(entry: &EntryId) -> Value {
    json!({"form": null, "msa": null, "inflType": null, "guessedString": null,
        "suppliedEntry": entry.as_str()})
}

fn span_texts(answer: &Value) -> Vec<String> {
    answer["analyses"][0]["morphSpans"]["morphemes"]
        .as_array()
        .expect("morph spans")
        .iter()
        .map(|m| m["spans"][0]["text"].as_str().unwrap_or("?").to_string())
        .collect()
}

#[test]
fn a_supplied_stem_reads_with_its_affix_until_the_lexicon_is_cleared() {
    let session = open();
    assert_eq!(parse(&session, "lumisi")["analyses"], json!([]));

    let added = document(Some("lumi"));
    let entry = added.entries[0].id.clone();
    ask(&session, "lexicon", json!({"document": added}));
    let answer = parse(&session, "lumisi");
    assert_eq!(
        morphs(&answer),
        vec![json!([supplied_morph(&entry), plural()])]
    );
    assert_eq!(span_texts(&answer), ["lumi", "si"]);

    ask(&session, "lexicon", json!({"document": document(None)}));
    let cleared = parse(&session, "lumisi");
    assert_eq!(cleared["analyses"], json!([]));
    assert_eq!(cleared["unavailable"], json!([]));
}

#[test]
fn an_override_names_both_entries_and_trace_details_names_the_supplied_root() {
    let session = open();
    let mut replaced = document(Some("milo"));
    let entry = EntryId::from_bytes(OFFICIAL_BYTES);
    replaced.entries[0].id = entry.clone();
    replaced.entries[0].authority = EntryAuthority::SuppliedOverride {
        official_entry_id: OFFICIAL.into(),
        note: None,
    };
    ask(&session, "lexicon", json!({"document": replaced}));

    let mut root = supplied_morph(&entry);
    root["overridesEntry"] = json!(OFFICIAL);
    assert_eq!(
        morphs(&parse(&session, "milosi")),
        vec![json!([root, plural()])]
    );

    let traced = ask(
        &session,
        "parse",
        json!({"word": "milosi", "traceDetails": true}),
    );
    let identity = &traced["result"]["result"]["analyses"][0]["morphs"][0]["identity"];
    assert_eq!(identity["suppliedEntry"], entry.as_str(), "{traced}");
    assert_eq!(identity["overridesEntry"], OFFICIAL);
    assert_eq!(identity["quality"], "synthetic");
}
