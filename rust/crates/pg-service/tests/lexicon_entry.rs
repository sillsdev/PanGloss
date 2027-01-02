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

fn call_parse_trace(session: &Session, word: &str) -> Value {
    let req = json!({
        "id": "pt1",
        "op": "parse",
        "word": word,
        "traceDetails": true,
    });
    let response = pg_service::handle(
        session,
        Request::from_value(req).unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    let val = serde_json::to_value(response).unwrap();
    assert_eq!(val["type"], "result", "{val}");
    val["result"].clone()
}

fn build_pack_bytes_from_snapshot(
    snapshot: &pg_snapshot::Snapshot,
    mutate_meta: Option<&dyn Fn(&mut Value)>,
) -> Vec<u8> {
    let (grammar, _) = pg_grammar::compile::test_support::compile_grammar(snapshot).unwrap();
    let encoded = pg_service::encode_runtime_payload(&grammar).unwrap();
    let sem = snapshot.grammar_hash();
    let ws_digest = snapshot.writing_system_digest();
    let grammar_id = format!(
        "pg1:{}:{}:0.61.0+000000000000",
        &sem[..32],
        &ws_digest[..16]
    );
    let source = GrammarSource {
        semantic_hash: sem,
        writing_system_digest: Some(ws_digest),
    };
    let trace_meta = pg_service::rich_trace::metadata_from_snapshot(snapshot.clone(), "snapshot");
    let pack_meta =
        pg_service::build_pack_metadata(grammar_id.clone(), &source, &trace_meta, encoded.catalog);
    let mut meta_bytes = pg_service::encode_pack_metadata(&pack_meta).unwrap();
    if let Some(f) = mutate_meta {
        let mut val: Value = serde_json::from_slice(&meta_bytes).unwrap();
        f(&mut val);
        meta_bytes = serde_json::to_vec(&val).unwrap();
    }
    let manifest = pg_pack::PackManifest {
        manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
        grammar_id,
        package_fingerprint: pg_pack::fingerprint_v2_hex(
            &encoded.bytes,
            b"",
            Some(&meta_bytes),
            None,
            None,
        ),
        required_runtime_features: pg_pack::RequiredRuntimeFeatures {
            payload_format_version: pg_service::RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 61, 0),
            extensions: vec![],
        },
        fst_health: pg_health::health::HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "test".to_string(),
        created_at: String::new(),
        text_policy: None,
        signature: None,
    };
    pg_pack::write_pack_v2(
        &manifest,
        &pg_pack::PackV2Sections {
            runtime_payload: &encoded.bytes,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(&meta_bytes),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap()
}

fn snapshot_with_stem_class_and_features() -> pg_snapshot::Snapshot {
    use pg_snapshot::feature::{
        ClosedFeature, ComplexFeature, FeatureStructure, FeatureValue, FeatureValueKind,
        FeatureValueSymbol,
    };
    use pg_snapshot::morphology::InflectionClass;

    let mut snapshot = load_kat_snapshot();
    snapshot.lexicon.msa_equality = Some(Vec::new());
    let ic_guid = "00000000-0000-0000-0000-000000000901".to_string();
    let gen_feat = "00000000-0000-0000-0000-000000000910".to_string();
    let gen_c1 = "00000000-0000-0000-0000-000000000911".to_string();
    let agr_feat = "00000000-0000-0000-0000-000000000920".to_string();
    let num_feat = "00000000-0000-0000-0000-000000000930".to_string();
    let num_sg = "00000000-0000-0000-0000-000000000931".to_string();

    let noun = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "00000000-0000-0000-0000-00000000000b")
        .unwrap();
    noun.inflection_classes.push(InflectionClass {
        guid: ic_guid.clone(),
        name: "Class 1/2".into(),
        abbreviation: "1/2".into(),
        children: vec![],
    });
    snapshot
        .feature_systems
        .morphosyntactic
        .closed_features
        .push(ClosedFeature {
            guid: gen_feat.clone(),
            name: "Gender".into(),
            abbreviation: "gen".into(),
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
            values: vec![FeatureValueSymbol {
                guid: gen_c1.clone(),
                name: "Class 1".into(),
                abbreviation: "c1".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            }],
        });
    snapshot
        .feature_systems
        .morphosyntactic
        .closed_features
        .push(ClosedFeature {
            guid: num_feat.clone(),
            name: "Number".into(),
            abbreviation: "num".into(),
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
            values: vec![FeatureValueSymbol {
                guid: num_sg.clone(),
                name: "Singular".into(),
                abbreviation: "sg".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            }],
        });
    snapshot
        .feature_systems
        .morphosyntactic
        .complex_features
        .push(ComplexFeature {
            guid: agr_feat.clone(),
            name: "Agreement".into(),
            abbreviation: "agr".into(),
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
            feature_type: None,
        });

    let kat = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000030")
        .unwrap();
    let Msa::Stem {
        inflection_class,
        features,
        ..
    } = &mut kat.msas[0]
    else {
        panic!("expected stem MSA");
    };
    *inflection_class = Some(ic_guid);
    *features = Some(FeatureStructure {
        values: vec![
            FeatureValue {
                feature: gen_feat,
                value: FeatureValueKind::Closed { value: gen_c1 },
            },
            FeatureValue {
                feature: agr_feat,
                value: FeatureValueKind::Complex {
                    value: FeatureStructure {
                        values: vec![FeatureValue {
                            feature: num_feat,
                            value: FeatureValueKind::Closed { value: num_sg },
                        }],
                    },
                },
            },
        ],
    });
    snapshot
}

#[test]
fn pack_roundtrip_preserves_stem_inflection_class_and_features() {
    let snapshot = snapshot_with_stem_class_and_features();
    let (grammar, _) = pg_grammar::compile::test_support::compile_grammar(&snapshot).unwrap();
    let fw_session = Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli(),
        LoadReport {
            metadata: pg_service::rich_trace::metadata_from_snapshot(snapshot.clone(), "fwdata"),
            ..Default::default()
        },
    );

    let pack_bytes = build_pack_bytes_from_snapshot(&snapshot, None);
    let read = pg_pack::read_pack(&pack_bytes).unwrap();
    let pack_session = Session::open_pack(
        &read,
        &pg_pack::PackLimits::untrusted_native(),
        EngineConfig::cli(),
    )
    .unwrap();

    // `lexiconEntry` returns identical stem inflection class and features (with names) on both sessions.
    let fw_entry = call_op(
        &fw_session,
        json!({"entryIds": ["00000000-0000-0000-0000-000000000030"]}),
    );
    let pack_entry = call_op(
        &pack_session,
        json!({"entryIds": ["00000000-0000-0000-0000-000000000030"]}),
    );
    assert_eq!(pack_entry, fw_entry);
    let msa = &pack_entry["entries"][0]["msas"][0];
    assert_eq!(
        msa["inflectionClass"],
        json!({
            "id": "00000000-0000-0000-0000-000000000901",
            "name": "Class 1/2",
            "abbreviation": "1/2"
        })
    );
    assert_eq!(
        msa["features"],
        json!([
            {
                "feature": {
                    "id": "00000000-0000-0000-0000-000000000910",
                    "name": "Gender",
                    "abbreviation": "gen"
                },
                "value": {
                    "kind": "closed",
                    "value": {
                        "id": "00000000-0000-0000-0000-000000000911",
                        "name": "Class 1",
                        "abbreviation": "c1"
                    }
                }
            },
            {
                "feature": {
                    "id": "00000000-0000-0000-0000-000000000920",
                    "name": "Agreement",
                    "abbreviation": "agr"
                },
                "value": {
                    "kind": "complex",
                    "values": [
                        {
                            "feature": {
                                "id": "00000000-0000-0000-0000-000000000930",
                                "name": "Number",
                                "abbreviation": "num"
                            },
                            "value": {
                                "kind": "closed",
                                "value": {
                                    "id": "00000000-0000-0000-0000-000000000931",
                                    "name": "Singular",
                                    "abbreviation": "sg"
                                }
                            }
                        }
                    ]
                }
            }
        ])
    );

    // `parse` with `traceDetails: true` matches on stem display fields, inflection class, and features.
    let fw_trace = call_parse_trace(&fw_session, "kad");
    let pack_trace = call_parse_trace(&pack_session, "kad");
    assert!(
        !fw_trace["result"]["analyses"]
            .as_array()
            .unwrap()
            .is_empty(),
        "expected analysis for 'kad': {fw_trace}"
    );
    let fw_morph = &fw_trace["result"]["analyses"][0]["morphs"][0];
    let pack_morph = &pack_trace["result"]["analyses"][0]["morphs"][0];
    assert_eq!(pack_morph["identity"], fw_morph["identity"]);
    assert_eq!(pack_morph["form"], fw_morph["form"]);
    assert_eq!(pack_morph["headword"], fw_morph["headword"]);
    assert_eq!(pack_morph["gloss"], fw_morph["gloss"]);
    assert_eq!(pack_morph["inflectionClass"], fw_morph["inflectionClass"]);
    assert_eq!(pack_morph["features"], fw_morph["features"]);
    assert_eq!(pack_morph["msa"]["id"], fw_morph["msa"]["id"]);
    assert_eq!(pack_morph["msa"]["kind"], fw_morph["msa"]["kind"]);
    assert_eq!(pack_morph["msa"]["category"], fw_morph["msa"]["category"]);
    assert_eq!(
        pack_morph["msa"]["inflectionClass"],
        fw_morph["msa"]["inflectionClass"]
    );
    assert_eq!(pack_morph["msa"]["features"], fw_morph["msa"]["features"]);
    assert_eq!(pack_morph["features"]["status"], "captured");
    assert_eq!(pack_morph["slot"], Value::Null);
}

#[test]
fn old_pack_without_feature_tables_and_out_of_bounds_index_degrade_gracefully() {
    let snapshot = snapshot_with_stem_class_and_features();
    let old_pack = build_pack_bytes_from_snapshot(
        &snapshot,
        Some(&|meta| {
            let cat = meta["lexiconCatalog"].as_object_mut().unwrap();
            cat.remove("inflectionClasses");
            cat.remove("featureDefs");
            cat.remove("featureValues");
            cat.remove("featureSets");
            for entry in cat["entries"].as_object_mut().unwrap().values_mut() {
                for msa in entry["msas"].as_array_mut().unwrap() {
                    let obj = msa.as_object_mut().unwrap();
                    obj.remove("inflectionClass");
                    obj.remove("featureSet");
                }
            }
        }),
    );
    let read = pg_pack::read_pack(&old_pack).unwrap();
    let session = Session::open_pack(
        &read,
        &pg_pack::PackLimits::untrusted_native(),
        EngineConfig::cli(),
    )
    .unwrap();

    let entry = call_op(
        &session,
        json!({"entryIds": ["00000000-0000-0000-0000-000000000030"]}),
    );
    assert!(entry["entries"][0]["msas"][0]
        .get("inflectionClass")
        .is_none());
    assert!(entry["entries"][0]["msas"][0].get("features").is_none());
    let trace = call_parse_trace(&session, "kad");
    let morph = &trace["result"]["analyses"][0]["morphs"][0];
    assert_eq!(morph["inflectionClass"], Value::Null);
    assert_eq!(morph["features"], json!({"status": "unavailable"}));
    assert_eq!(morph["gloss"]["text"], "cat");

    let oob_pack = build_pack_bytes_from_snapshot(
        &snapshot,
        Some(&|meta| {
            let cat = meta["lexiconCatalog"].as_object_mut().unwrap();
            cat["entries"]["00000000-0000-0000-0000-000000000030"]["msas"][0]["featureSet"] =
                json!(999);
        }),
    );
    let read_oob = pg_pack::read_pack(&oob_pack).unwrap();
    let session_oob = Session::open_pack(
        &read_oob,
        &pg_pack::PackLimits::untrusted_native(),
        EngineConfig::cli(),
    )
    .unwrap();
    let entry_oob = call_op(
        &session_oob,
        json!({"entryIds": ["00000000-0000-0000-0000-000000000030"]}),
    );
    assert!(entry_oob["entries"][0]["msas"][0].get("features").is_none());
    let trace_oob = call_parse_trace(&session_oob, "kad");
    let morph_oob = &trace_oob["result"]["analyses"][0]["morphs"][0];
    assert_eq!(morph_oob["features"], json!({"status": "unavailable"}));
}

#[test]
fn interned_stem_metadata_stays_compact_on_large_catalog() {
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use pg_grammar::catalog::{
        CatalogAllomorph, CatalogEntry, CatalogLabel, CatalogLexicon, CatalogMsa, CatalogMsaKind,
        CatalogSense,
    };
    use pg_snapshot::feature::{FeatureStructure, FeatureValue, FeatureValueKind};
    use pg_snapshot::MorphType;
    use std::collections::BTreeMap;
    use std::io::Write;

    let gzip_len = |bytes: &[u8]| {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(bytes).unwrap();
        enc.finish().unwrap().len()
    };

    let build = |with_features: bool| {
        let mut entries = BTreeMap::new();
        for i in 0..15_000usize {
            let id = format!("00000000-0000-0000-0000-{i:012x}");
            let form = BTreeMap::from([("und".to_string(), format!("stem-{i}"))]);
            entries.insert(
                id,
                CatalogEntry {
                    citation_form: BTreeMap::new(),
                    lexeme_form: form.clone(),
                    morph_type: MorphType::Stem,
                    homograph: None,
                    allomorphs: vec![CatalogAllomorph {
                        id: format!("allo-{i}"),
                        forms: form,
                        morph_type: MorphType::Stem,
                    }],
                    senses: vec![CatalogSense {
                        id: format!("sense-{i}"),
                        gloss: BTreeMap::from([("en".to_string(), format!("gloss-{i}"))]),
                        definition: BTreeMap::new(),
                        msa_id: Some(format!("msa-{i}")),
                    }],
                    msas: vec![CatalogMsa {
                        id: format!("msa-{i}"),
                        kind: CatalogMsaKind::Stem,
                        part_of_speech: None,
                        from_part_of_speech: None,
                        to_part_of_speech: None,
                        sem_ops: None,
                        inflection_class: with_features.then(|| format!("ic-{}", i % 10)),
                        feature_set: with_features.then_some((i % 15) as u32),
                    }],
                    complex_form_links: Vec::new(),
                    is_abstract: false,
                },
            );
        }
        let mut inflection_classes = BTreeMap::new();
        let mut feature_defs = BTreeMap::new();
        let mut feature_values = BTreeMap::new();
        let mut feature_sets = Vec::new();
        if with_features {
            for k in 0..10usize {
                inflection_classes.insert(
                    format!("ic-{k}"),
                    CatalogLabel {
                        name: format!("Class {k}"),
                        abbr: format!("c{k}"),
                    },
                );
            }
            feature_defs.insert(
                "feat-nc".into(),
                CatalogLabel {
                    name: "Noun Class".into(),
                    abbr: "nc".into(),
                },
            );
            for k in 0..15usize {
                let vid = format!("val-{k}");
                feature_values.insert(
                    vid.clone(),
                    CatalogLabel {
                        name: format!("Class {k}"),
                        abbr: format!("{k}"),
                    },
                );
                feature_sets.push(FeatureStructure {
                    values: vec![FeatureValue {
                        feature: "feat-nc".into(),
                        value: FeatureValueKind::Closed { value: vid },
                    }],
                });
            }
        }
        let catalog = CatalogLexicon {
            default_analysis_ws: Some("en".into()),
            default_vernacular_ws: Some("und".into()),
            parts_of_speech: BTreeMap::new(),
            entries,
            links_kept: false,
            word_forms: None,
            translation_revision: None,
            ir_schema_version: None,
            sem_compile_warnings: vec![],
            wfi_glosses: BTreeMap::new(),
            inflection_classes,
            feature_defs,
            feature_values,
            feature_sets,
        };
        serde_json::to_vec(&catalog).unwrap()
    };

    let raw_before = build(false);
    let raw_after = build(true);
    let gz_before = gzip_len(&raw_before);
    let gz_after = gzip_len(&raw_after);
    let raw_delta = raw_after.len() - raw_before.len();
    let gz_delta = gz_after.saturating_sub(gz_before);
    eprintln!(
        "15k stem catalog META size: raw {} -> {} (+{} B), gzip {} -> {} (+{} B)",
        raw_before.len(),
        raw_after.len(),
        raw_delta,
        gz_before,
        gz_after,
        gz_delta
    );
    assert!(raw_delta < 1_000_000, "raw delta too large: {raw_delta} B");
    assert!(gz_delta < 100_000, "gzip delta too large: {gz_delta} B");
    assert!(
        (raw_after.len() as u64) < pg_pack::PackLimits::untrusted_wasm().version.max_meta_bytes
    );
}
