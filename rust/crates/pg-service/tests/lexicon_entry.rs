//! Service-level tests for the read-only `lexiconEntry` batch serve op.

use std::sync::Arc;

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use pg_snapshot::lexicon::{Allomorph, LexEntry, Msa, Sense};
use pg_snapshot::morphology::MorphType;
use pg_snapshot::WsForm;
use serde_json::{json, Value};

fn call_op(session: &Session, fields: Value) -> Value {
    let mut req = fields;
    req["id"] = json!("le1");
    req["op"] = json!("lexiconEntry");
    let response = match Request::from_value(req) {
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

fn ws(tag: &str, form: &str) -> WsForm {
    WsForm {
        ws: tag.to_string(),
        form: form.to_string(),
    }
}

fn load_kat_snapshot() -> pg_snapshot::Snapshot {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/divergences/evidence/071/kat-snapshot.json");
    let text = std::fs::read_to_string(&path).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn session_of_snapshot(snapshot: &pg_snapshot::Snapshot) -> Session {
    let (grammar, _) = pg_grammar::compile::test_support::compile_grammar(snapshot).unwrap();
    Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn rich_snapshot() -> pg_snapshot::Snapshot {
    let mut snapshot = load_kat_snapshot();
    snapshot.lexicon.msa_equality = Some(Vec::new());
    let noun_pos = "00000000-0000-0000-0000-00000000000b".to_string();
    let verb_pos = "00000000-0000-0000-0000-00000000000c".to_string();
    let slot_v = "00000000-0000-0000-0000-00000000000d".to_string();

    let kat = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000030")
        .unwrap();
    kat.citation_form = vec![ws("fx", "kattus")];
    kat.senses[0].gloss = vec![ws("en", "cat"), ws("fr", "chat")];
    kat.senses[0].definition = vec![ws("en", "a feline"), ws("fr", "un felin")];
    snapshot
        .lexicon
        .homograph_numbers
        .insert(kat.guid.clone(), 2);

    // Add a derivational affix entry.
    snapshot.lexicon.entries.push(LexEntry {
        guid: "00000000-0000-0000-0000-000000000070".into(),
        citation_form: Vec::new(),
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![Allomorph {
            guid: "00000000-0000-0000-0000-000000000071".into(),
            morph_type: MorphType::Suffix,
            is_abstract: false,
            forms: vec![ws("fx", "as")],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Derivational {
            guid: "00000000-0000-0000-0000-000000000072".into(),
            from_part_of_speech: Some(verb_pos.clone()),
            to_part_of_speech: Some(noun_pos.clone()),
            from_features: None,
            to_features: None,
            from_inflection_class: None,
            to_inflection_class: None,
            from_exception_features: Vec::new(),
            to_exception_features: Vec::new(),
            from_stem_name: None,
        }],
        senses: vec![Sense {
            guid: "00000000-0000-0000-0000-000000000073".into(),
            gloss: vec![ws("en", "nmlz")],
            definition: Vec::new(),
            msa: Some("00000000-0000-0000-0000-000000000072".into()),
        }],
        entry_refs: Vec::new(),
    });

    // Add an unclassified affix entry.
    snapshot.lexicon.entries.push(LexEntry {
        guid: "00000000-0000-0000-0000-000000000080".into(),
        citation_form: Vec::new(),
        lexeme_morph_type: MorphType::Prefix,
        allomorphs: vec![Allomorph {
            guid: "00000000-0000-0000-0000-000000000081".into(),
            morph_type: MorphType::Prefix,
            is_abstract: false,
            forms: vec![ws("fx", "ta")],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Unclassified {
            guid: "00000000-0000-0000-0000-000000000082".into(),
            part_of_speech: Some(verb_pos),
        }],
        senses: vec![Sense {
            guid: "00000000-0000-0000-0000-000000000083".into(),
            gloss: vec![ws("en", "uncl")],
            definition: Vec::new(),
            msa: Some("00000000-0000-0000-0000-000000000082".into()),
        }],
        entry_refs: Vec::new(),
    });

    // Ensure inflectional affix (`00000000-...-0050`) stays in `slot_v`.
    let _ = slot_v;
    snapshot
}

#[test]
fn batch_lookup_resolves_all_id_kinds_dedups_and_reports_missing() {
    let session = session_of_snapshot(&rich_snapshot());
    let ans = call_op(
        &session,
        json!({
            "entryIds": [
                "00000000-0000-0000-0000-000000000030".to_uppercase(),
                "00000000-0000-0000-0000-000000000099",
            ],
            "senseIds": [
                "00000000-0000-0000-0000-000000000033",
                "00000000-0000-0000-0000-000000000053".to_uppercase(),
            ],
            "msaIds": [
                "00000000-0000-0000-0000-000000000032",
                "00000000-0000-0000-0000-000000000072",
                "00000000-0000-0000-0000-000000000082",
                "00000000-0000-0000-0000-000000000099".to_uppercase(),
            ]
        }),
    );
    assert_eq!(ans["type"], "result", "{ans}");
    assert_eq!(ans["op"], "lexiconEntry");
    let entries = ans["entries"].as_array().unwrap();
    let ids: Vec<&str> = entries.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        vec![
            "00000000-0000-0000-0000-000000000030",
            "00000000-0000-0000-0000-000000000050",
            "00000000-0000-0000-0000-000000000070",
            "00000000-0000-0000-0000-000000000080",
        ]
    );
    // Missing IDs are deduplicated case-insensitively.
    assert_eq!(
        ans["missingIds"],
        json!(["00000000-0000-0000-0000-000000000099"])
    );

    // Check stem entry fields.
    let kat = &entries[0];
    assert_eq!(kat["headword"], json!({"fx": "kattus"}));
    assert_eq!(kat["citationForm"], json!({"fx": "kattus"}));
    assert_eq!(kat["lexemeForm"], json!({"fx": "kat"}));
    assert_eq!(kat["morphType"], json!({"en": "stem"}));
    assert_eq!(kat["homograph"], 2);
    assert_eq!(
        kat["senses"][0]["gloss"],
        json!({"en": "cat", "fr": "chat"})
    );
    assert_eq!(
        kat["senses"][0]["definition"],
        json!({"en": "a feline", "fr": "un felin"})
    );
    assert_eq!(kat["senses"][0]["posAbbr"], json!({"en": "n"}));
    assert_eq!(kat["msas"][0]["kind"], "stem");
    assert_eq!(
        kat["msas"][0]["partOfSpeech"],
        "00000000-0000-0000-0000-00000000000b"
    );

    // Check inflectional, derivational, and unclassified (affix) MSA kinds & markers.
    assert_eq!(entries[1]["msas"][0]["kind"], "inflectional");
    assert_eq!(
        entries[1]["allomorphs"][0]["markers"],
        json!({"prefix": "-"})
    );
    assert_eq!(entries[2]["msas"][0]["kind"], "derivational");
    assert_eq!(
        entries[2]["msas"][0]["fromPartOfSpeech"],
        "00000000-0000-0000-0000-00000000000c"
    );
    assert_eq!(
        entries[2]["msas"][0]["toPartOfSpeech"],
        "00000000-0000-0000-0000-00000000000b"
    );
    assert_eq!(entries[2]["senses"][0]["posAbbr"], json!({"en": "n"}));
    assert_eq!(entries[3]["msas"][0]["kind"], "affix");
    assert_eq!(
        entries[3]["allomorphs"][0]["markers"],
        json!({"postfix": "-"})
    );
}

#[test]
fn gloss_ws_filters_gloss_and_definition_and_omits_empty_missing_ids() {
    let session = session_of_snapshot(&rich_snapshot());
    let fr = call_op(
        &session,
        json!({
            "entryIds": ["00000000-0000-0000-0000-000000000030"],
            "glossWs": "FR"
        }),
    );
    assert_eq!(fr["type"], "result", "{fr}");
    assert!(fr.get("missingIds").is_none());
    assert_eq!(
        fr["entries"][0]["senses"][0]["gloss"],
        json!({"fr": "chat"})
    );
    assert_eq!(
        fr["entries"][0]["senses"][0]["definition"],
        json!({"fr": "un felin"})
    );

    let de = call_op(
        &session,
        json!({
            "entryIds": ["00000000-0000-0000-0000-000000000030"],
            "glossWs": "de"
        }),
    );
    assert_eq!(de["entries"][0]["senses"][0]["gloss"], json!({}));
    assert!(de["entries"][0]["senses"][0].get("definition").is_none());
}

#[test]
fn validation_refuses_unknown_fields_empty_ids_and_over_cap_batches() {
    let session = session_of_snapshot(&rich_snapshot());
    let bad_field = call_op(&session, json!({"entryIds": [], "bogus": true}));
    assert_eq!(bad_field["code"], "bad_request");

    let empty_id = call_op(&session, json!({"entryIds": ["  "]}));
    assert_eq!(empty_id["code"], "bad_request");

    let empty_ws = call_op(&session, json!({"glossWs": " "}));
    assert_eq!(empty_ws["code"], "bad_request");

    let too_many: Vec<String> = (0..1001).map(|i| format!("id-{i}")).collect();
    let over_cap = call_op(&session, json!({"entryIds": too_many}));
    assert_eq!(over_cap["code"], "bad_request");

    let unknown_lang = call_op(&session, json!({"language": "zz-ZZ"}));
    assert_eq!(unknown_lang["type"], "error", "{unknown_lang}");
}

#[test]
fn hc_xml_fallback_returns_available_entry_and_rule_metadata() {
    let xml = std::fs::read_to_string(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-parse/tests/data/trace-family.xml"),
    )
    .unwrap();
    let session = Session::open_hc_xml(&xml, EngineConfig::cli()).unwrap();
    let entry_id = session.grammar().entries[0].authored_id.clone();
    let ans = call_op(&session, json!({"entryIds": [entry_id, "no-such-id"]}));
    assert_eq!(ans["type"], "result", "{ans}");
    assert_eq!(ans["entries"].as_array().unwrap().len(), 1);
    assert_eq!(ans["entries"][0]["id"], entry_id);
    assert_eq!(ans["entries"][0]["morphType"], json!({"en": "stem"}));
    assert_eq!(ans["missingIds"], json!(["no-such-id"]));
}

#[test]
fn fallback_merges_multiple_msas_for_same_stem_and_affix_entry() {
    // Strip `lexicon_catalog` after compiling to exercise `build_from_grammar`.
    let mut snapshot = load_kat_snapshot();
    snapshot.lexicon.msa_equality = Some(Vec::new());
    let noun_pos = "00000000-0000-0000-0000-00000000000b".to_string();
    let verb_pos = "00000000-0000-0000-0000-00000000000c".to_string();
    let slot_v = "00000000-0000-0000-0000-00000000000d".to_string();

    let kat = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000030")
        .unwrap();
    let kat_msa2 = "00000000-0000-0000-0000-000000000332".to_string();
    kat.msas.push(Msa::Stem {
        guid: kat_msa2.clone(),
        part_of_speech: Some(verb_pos.clone()),
        inflection_class: None,
        features: None,
        exception_features: Vec::new(),
        from_parts_of_speech: Vec::new(),
        slots: Vec::new(),
    });
    kat.senses.push(Sense {
        guid: "00000000-0000-0000-0000-000000000333".into(),
        gloss: vec![ws("en", "cat.verb")],
        definition: Vec::new(),
        msa: Some(kat_msa2.clone()),
    });

    let suf = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000050")
        .unwrap();
    let suf_msa2 = "00000000-0000-0000-0000-000000000552".to_string();
    suf.msas.push(Msa::Derivational {
        guid: suf_msa2.clone(),
        from_part_of_speech: Some(verb_pos),
        to_part_of_speech: Some(noun_pos),
        from_features: None,
        to_features: None,
        from_inflection_class: None,
        to_inflection_class: None,
        from_exception_features: Vec::new(),
        to_exception_features: Vec::new(),
        from_stem_name: None,
    });
    suf.senses.push(Sense {
        guid: "00000000-0000-0000-0000-000000000553".into(),
        gloss: vec![ws("en", "nmlz.alt")],
        definition: Vec::new(),
        msa: Some(suf_msa2.clone()),
    });
    let _ = slot_v;

    let (mut grammar, _) = pg_grammar::compile::test_support::compile_grammar(&snapshot).unwrap();
    grammar.lexicon_catalog = None;
    let session = Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli(),
        LoadReport::default(),
    );

    let ans = call_op(
        &session,
        json!({
            "msaIds": [
                "00000000-0000-0000-0000-000000000032",
                kat_msa2,
                "00000000-0000-0000-0000-000000000052",
                suf_msa2,
            ]
        }),
    );
    assert_eq!(ans["type"], "result", "{ans}");
    assert!(ans.get("missingIds").is_none(), "{ans}");
    let entries = ans["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{ans}");

    let kat_msas: Vec<&str> = entries[0]["msas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(kat_msas.contains(&"00000000-0000-0000-0000-000000000032"));
    assert!(kat_msas.contains(&"00000000-0000-0000-0000-000000000332"));

    let suf_msas: Vec<&str> = entries[1]["msas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(suf_msas.contains(&"00000000-0000-0000-0000-000000000052"));
    assert!(suf_msas.contains(&"00000000-0000-0000-0000-000000000552"));
}

#[test]
fn catalog_pos_lookup_is_case_insensitive() {
    let mut snapshot = rich_snapshot();
    // Uppercase `part_of_speech` and `msa_id` references on the catalog entry.
    let (mut grammar, _) = pg_grammar::compile::test_support::compile_grammar(&snapshot).unwrap();
    let entry = grammar
        .lexicon_catalog
        .as_mut()
        .unwrap()
        .entries
        .get_mut("00000000-0000-0000-0000-000000000030")
        .unwrap();
    entry.senses[0].msa_id = Some("00000000-0000-0000-0000-000000000032".to_uppercase());
    entry.msas[0].part_of_speech = Some("00000000-0000-0000-0000-00000000000B".to_string());
    let _ = &mut snapshot;
    let session = Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli(),
        LoadReport::default(),
    );
    let ans = call_op(
        &session,
        json!({"entryIds": ["00000000-0000-0000-0000-000000000030"]}),
    );
    assert_eq!(
        ans["entries"][0]["senses"][0]["posAbbr"],
        json!({"en": "n"})
    );
}
