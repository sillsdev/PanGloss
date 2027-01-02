//! Word translation through `PanGlossSession` loaded from a compiled `.pgpack`.

use std::path::Path;
use std::sync::Arc;

use pg_load::{load, LoadOptions, Source};
use pg_pack::{
    fingerprint_v2_hex, read_pack, write_pack_v2, PackLimits, PackManifest, PackV2Sections,
    RequiredRuntimeFeatures, MANIFEST_SCHEMA_VERSION,
};
use pg_parse::EngineConfig;
use pg_service::pack_payload::{
    build_pack_metadata, encode_pack_metadata, encode_runtime_payload,
    RUNTIME_PAYLOAD_FORMAT_VERSION,
};
use pg_service::rich_trace::TraceMetadata;
use pg_service::{CallCtx, CancelToken, GrammarIdParts, GrammarSource, LoadReport, Session};
use pg_wasm::session::{PanGlossSession, PanGlossSessionBuilder};
use serde_json::{json, Value};

fn word_translation_pack() -> (Vec<u8>, Session) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let loaded = load(Source::Path(&path), &LoadOptions::default()).expect("example project loads");
    let grammar = Arc::new(loaded.grammar);
    let encoded = encode_runtime_payload(&grammar).expect("runtime encodes");
    let source = GrammarSource {
        semantic_hash: "word-translation".to_string(),
        writing_system_digest: None,
    };
    let direct = Session::open(
        Arc::clone(&grammar),
        source.clone(),
        EngineConfig::browser(),
        LoadReport::default(),
    );
    let id = GrammarIdParts::new(&source, &direct.ready().engine).id();
    let meta = build_pack_metadata(
        id.clone(),
        &source,
        &TraceMetadata::default(),
        encoded.catalog,
    );
    let meta_bytes = encode_pack_metadata(&meta).expect("metadata encodes");
    let manifest = PackManifest {
        manifest_schema_version: MANIFEST_SCHEMA_VERSION,
        grammar_id: id,
        package_fingerprint: fingerprint_v2_hex(&encoded.bytes, b"", Some(&meta_bytes), None, None),
        required_runtime_features: RequiredRuntimeFeatures {
            payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 47, 0),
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
    let pack_bytes = write_pack_v2(
        &manifest,
        &PackV2Sections {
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
    .expect("pack writes");
    let read = read_pack(&pack_bytes).expect("pack reads");
    let reference = Session::open_pack(
        &read,
        &PackLimits::untrusted_native(),
        EngineConfig::browser(),
    )
    .expect("reference session opens");
    (pack_bytes, reference)
}

fn call_and_match(wasm: &PanGlossSession, reference: &Session, request: &Value) -> Value {
    let line = request.to_string();
    let wasm_json: Value = serde_json::from_str(&wasm.call(&line, None)).expect("wasm JSON");
    let cancel = CancelToken::new();
    let expected = pg_service::handle_line(
        reference,
        &line,
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    let expected_json = serde_json::to_value(&expected).expect("service JSON");
    assert_eq!(wasm_json, expected_json, "parity mismatch for {line}");
    wasm_json
}

#[test]
fn word_translation_in_wasm_session_matches_service() {
    let (pack_bytes, reference) = word_translation_pack();
    let wasm = PanGlossSessionBuilder::new()
        .pack(&pack_bytes, None)
        .expect("pack accepted")
        .open()
        .expect("wasm session opens");

    let plank = call_and_match(
        &wasm,
        &reference,
        &json!({"id": "1", "op": "parse", "word": "klybeq", "analyses": true, "translation": true}),
    );
    let texts: Vec<&str> = plank["translation"]["readings"]
        .as_array()
        .expect("readings")
        .iter()
        .map(|r| r["text"].as_str().expect("text"))
        .collect();
    assert_eq!(texts, ["plank", "bench"]);
    assert_eq!(plank["translation"]["status"], "ok");

    let sang = call_and_match(
        &wasm,
        &reference,
        &json!({"id": "2", "op": "parse", "word": "zedwezim", "analyses": true, "translation": true}),
    );
    assert_eq!(sang["translation"]["readings"][0]["text"], "I sang");
    assert_eq!(sang["translation"]["readings"][0]["source"], "composed");

    let explained = call_and_match(
        &wasm,
        &reference,
        &json!({"id": "3", "op": "parse", "word": "zedwezimix", "analyses": true, "translation": "explain"}),
    );
    assert_eq!(explained["translation"]["readings"][0]["source"], "literal");
    assert!(explained["translation"]["readings"][0]["explain"].is_object());

    let name = call_and_match(
        &wasm,
        &reference,
        &json!({"id": "4", "op": "parse", "word": "Kelnor", "analyses": true, "translation": true, "name": true}),
    );
    assert_eq!(name["translation"]["readings"][0]["text"], "Kelnor");
    assert_eq!(name["translation"]["readings"][0]["source"], "name");

    let off = call_and_match(
        &wasm,
        &reference,
        &json!({"id": "5", "op": "parse", "word": "klybeq", "analyses": true, "translation": false}),
    );
    assert!(off.get("translation").is_none());

    let bad = call_and_match(
        &wasm,
        &reference,
        &json!({"id": "6", "op": "parse", "word": "klybeq", "translation": true}),
    );
    assert_eq!(bad["type"], "error");
    assert_eq!(bad["code"], "bad_request");
}
