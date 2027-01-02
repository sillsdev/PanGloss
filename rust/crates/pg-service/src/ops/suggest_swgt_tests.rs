//! End-to-end tests activating pack-embedded `SWGT` speller weights per slot in `suggest`.

use std::collections::BTreeMap;
use std::sync::Arc;

use pg_pack::PackLimits;
use serde_json::{json, Value};

use crate::pack_payload::{
    attach_pack_bundle_to_session, decode_pack_bundle, encode_runtime_payload, PackMetadata,
    PACK_METADATA_VERSION, RUNTIME_PAYLOAD_FORMAT_VERSION,
};
use crate::session_slot::GrammarInput;
use crate::{AnswerBody, CallCtx, CancelToken, LoadReport, Op, Request, Response, Session};

const XML: &str = include_str!("../../../pg-parse/tests/data/trace-family.xml");

fn build_pack_bytes(swgt: Option<&[u8]>) -> Vec<u8> {
    let grammar = pg_grammar::load(XML).expect("grammar loads");
    let encoded = encode_runtime_payload(&grammar).expect("encode runtime");
    let sem_hex = "a".repeat(64);
    let grammar_id = format!("pg1:{}:none:0.67.0+0", &sem_hex[..32]);
    let metadata = PackMetadata {
        metadata_version: PACK_METADATA_VERSION,
        grammar_id: grammar_id.clone(),
        semantic_hash: sem_hex,
        grammar_hash_semantics: Some("snapshot".to_string()),
        writing_system_digest: None,
        source_kind: "snapshot".to_string(),
        grammar_name: None,
        project_name: None,
        vernacular_writing_systems: vec![],
        analysis_writing_systems: vec![],
        writing_systems: vec![],
        exemplar_characters: vec![],
        sense_glosses: BTreeMap::new(),
        entry_citation_forms: BTreeMap::new(),
        lexicon_catalog: None,
    };
    let meta_bytes = serde_json::to_vec(&metadata).expect("serialize metadata");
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
            payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 67, 0),
            extensions: vec![],
        },
        fst_health: pg_health::health::HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "test".to_string(),
        created_at: "2027-01-01T00:00:00Z".to_string(),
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
            speller_weights_payload: swgt,
        },
    )
    .expect("write pack")
}

fn open_pack_session(swgt: Option<&str>) -> Session {
    let bytes = build_pack_bytes(swgt.map(str::as_bytes));
    let limits = PackLimits::untrusted_native();
    let read = pg_pack::read_pack_with_limits(&bytes, limits).expect("read pack");
    Session::open_pack(&read, &limits, pg_parse::EngineConfig::cli()).expect("open pack")
}

fn custom_weights(language: &str, substitute: &str, doc_word_weight: &str) -> String {
    let out = include_str!("../../weights/default.toml")
        .replace(
            "language = \"default\"",
            &format!("language = \"{language}\""),
        )
        .replace("sub = 1.0", &format!("sub = {substitute}"))
        .replace(
            "doc_word_weight = 0.032",
            &format!("doc_word_weight = {doc_word_weight}"),
        );
    assert!(out.contains(&format!("sub = {substitute}")));
    out
}

fn ask_suggest(session: &Session, body: Value) -> crate::ops::suggest::SuggestAnswer {
    let req: crate::ops::suggest::SuggestRequest =
        serde_json::from_value(body).expect("valid suggest request");
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    match crate::handle(
        session,
        Request {
            id: "swgt".to_string(),
            schema_version: None,
            max_work: None,
            word_timeout_ms: None,
            max_mem_mib: None,
            op: Op::Suggest(req),
        },
        &ctx,
    ) {
        Response::Result(ans) => match ans.body {
            AnswerBody::Suggest(body) => body,
            other => panic!("unexpected answer body: {other:?}"),
        },
        other => panic!("unexpected response: {other:?}"),
    }
}

fn ask_doc_stats(session: &Session, body: Value) {
    let req: crate::ops::document_stats::DocumentStatsRequest =
        serde_json::from_value(body).expect("valid documentStats request");
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    match crate::handle(
        session,
        Request {
            id: "doc".to_string(),
            schema_version: None,
            max_work: None,
            word_timeout_ms: None,
            max_mem_mib: None,
            op: Op::DocumentStats(req),
        },
        &ctx,
    ) {
        Response::Result(_) => {}
        other => panic!("unexpected documentStats response: {other:?}"),
    }
}

#[test]
fn suggest_uses_pack_swgt_and_falls_back_without_swgt() {
    let pack_toml = custom_weights("pack-swgt", "3.0", "0.0");
    let s_none = open_pack_session(None);
    let s_pack = open_pack_session(Some(&pack_toml));
    assert!(s_none.speller_weights().is_none());
    assert!(s_pack.speller_weights().is_some());

    let req = json!({"word": "vom", "maxEdits": 1, "maxSuggestions": 5});
    let g_none = ask_suggest(&s_none, req.clone())
        .results
        .into_iter()
        .next()
        .unwrap();
    let g_pack = ask_suggest(&s_pack, req)
        .results
        .into_iter()
        .next()
        .unwrap();

    assert_eq!(g_none.weights.language, "default");
    assert_eq!(g_pack.weights.language, "pack-swgt");
    assert_eq!(
        g_pack.weights.sha,
        crate::suggest_weights::SuggestWeights::from_text(&pack_toml)
            .unwrap()
            .sha()
    );
    assert!(!g_pack.suggestions.is_empty());
    assert_ne!(
        g_none.suggestions[0].cost_units, g_pack.suggestions[0].cost_units,
        "pack SWGT substitute=3.0 must change edit-1 suggestion cost"
    );
}

#[test]
fn explicit_request_weights_override_pack_swgt_without_cache_collision() {
    let pack_toml = custom_weights("pack-swgt", "3.0", "0.0");
    let host_toml = custom_weights("host-override", "4.0", "0.0");
    let session = open_pack_session(Some(&pack_toml));

    let g_pack_1 = ask_suggest(
        &session,
        json!({"word": "vom", "maxEdits": 1, "maxSuggestions": 5}),
    )
    .results
    .into_iter()
    .next()
    .unwrap();
    let g_host = ask_suggest(
        &session,
        json!({"word": "vom", "maxEdits": 1, "maxSuggestions": 5, "suggestWeights": host_toml}),
    )
    .results
    .into_iter()
    .next()
    .unwrap();
    let hits_before = session.overlay.suggestions.lock().unwrap().stats().hits;
    let g_pack_2 = ask_suggest(
        &session,
        json!({"word": "vom", "maxEdits": 1, "maxSuggestions": 5}),
    )
    .results
    .into_iter()
    .next()
    .unwrap();
    let hits_after = session.overlay.suggestions.lock().unwrap().stats().hits;

    assert_eq!(g_pack_1.weights.language, "pack-swgt");
    assert_eq!(g_host.weights.language, "host-override");
    assert_eq!(g_pack_2.weights.language, "pack-swgt");
    assert_ne!(
        g_pack_1.suggestions[0].cost_units,
        g_host.suggestions[0].cost_units
    );
    assert_eq!(
        g_pack_1.suggestions[0].cost_units,
        g_pack_2.suggestions[0].cost_units
    );
    assert_eq!(hits_after, hits_before + 1);
}

#[test]
fn multi_slot_session_isolates_pack_swgt_per_slot() {
    let grammar = Arc::new(pg_grammar::load(XML).expect("grammar loads"));
    let input = |tag: &str| GrammarInput {
        grammar: Arc::clone(&grammar),
        source: crate::GrammarSource {
            semantic_hash: "a".repeat(64),
            writing_system_digest: None,
        },
        config: pg_parse::EngineConfig::cli(),
        report: LoadReport::default(),
        language_override: Some(tag.to_string()),
    };
    let session = Session::open_multi(vec![input("s0"), input("s1")]).expect("open multi");

    let slot0_toml = custom_weights("slot-zero", "3.0", "0.0");
    let bytes = build_pack_bytes(Some(slot0_toml.as_bytes()));
    let limits = PackLimits::untrusted_native();
    let read = pg_pack::read_pack_with_limits(&bytes, limits).expect("read pack");
    let bundle = decode_pack_bundle(&read, &limits).expect("decode bundle");
    let session = attach_pack_bundle_to_session(session, 0, &bundle).expect("attach slot 0");
    assert!(session.speller_weights_of(0).is_some());
    assert!(session.speller_weights_of(1).is_none());

    let ans = ask_suggest(
        &session,
        json!({"word": "vom", "maxEdits": 1, "languages": ["s0", "s1"]}),
    );
    assert_eq!(ans.results.len(), 2);
    let g0 = ans
        .results
        .iter()
        .find(|g| g.language.as_deref() == Some("s0"))
        .unwrap();
    let g1 = ans
        .results
        .iter()
        .find(|g| g.language.as_deref() == Some("s1"))
        .unwrap();
    assert_eq!(g0.weights.language, "slot-zero");
    assert_eq!(g1.weights.language, "default");
    assert_ne!(g0.suggestions[0].cost_units, g1.suggestions[0].cost_units);

    let host_toml = custom_weights("host-override", "4.0", "0.0");
    let override_ans = ask_suggest(
        &session,
        json!({"word": "vom", "maxEdits": 1, "languages": ["s0", "s1"], "suggestWeights": host_toml}),
    );
    for g in &override_ans.results {
        assert_eq!(g.weights.language, "host-override");
    }
}

#[test]
fn pack_swgt_doc_word_weight_bypasses_suggest_cache_for_open_document() {
    let pack_toml = custom_weights("pack-doc-wc", "1.0", "0.5");
    let session = open_pack_session(Some(&pack_toml));

    let doc_free = ask_suggest(
        &session,
        json!({"word": "vom", "maxEdits": 1, "maxSuggestions": 5}),
    )
    .results
    .into_iter()
    .next()
    .unwrap();
    assert_eq!(doc_free.weights.language, "pack-doc-wc");
    assert_eq!(session.overlay.suggestions.lock().unwrap().len(), 1);
    let hits_after_prime = session.overlay.suggestions.lock().unwrap().stats().hits;

    ask_doc_stats(
        &session,
        json!({"documentId": "swgt-doc", "replace": "vem vem vem", "maxChecks": 0}),
    );

    let with_doc = ask_suggest(
        &session,
        json!({"word": "vom", "maxEdits": 1, "maxSuggestions": 5, "documentId": "swgt-doc"}),
    )
    .results
    .into_iter()
    .next()
    .unwrap();
    assert_eq!(with_doc.weights.language, "pack-doc-wc");
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().stats().hits,
        hits_after_prime,
        "pack SWGT with doc_word_weight > 0 must bypass SuggestCache read when doc is open"
    );
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().len(),
        1,
        "pack SWGT with doc_word_weight > 0 must bypass SuggestCache write when doc is open"
    );
    assert!(with_doc.scoring_basis.document_words);
}

#[test]
fn unknown_language_cache_hit_keeps_shipped_weights_not_slot0_swgt() {
    let grammar = Arc::new(pg_grammar::load(XML).expect("grammar loads"));
    let input = |tag: &str| GrammarInput {
        grammar: Arc::clone(&grammar),
        source: crate::GrammarSource {
            semantic_hash: "a".repeat(64),
            writing_system_digest: None,
        },
        config: pg_parse::EngineConfig::cli(),
        report: LoadReport::default(),
        language_override: Some(tag.to_string()),
    };
    let session = Session::open_multi(vec![input("s0"), input("s1")]).expect("open multi");
    let slot0_toml = custom_weights("slot-zero", "3.0", "0.0");
    let bytes = build_pack_bytes(Some(slot0_toml.as_bytes()));
    let limits = PackLimits::untrusted_native();
    let read = pg_pack::read_pack_with_limits(&bytes, limits).expect("read pack");
    let bundle = decode_pack_bundle(&read, &limits).expect("decode bundle");
    let session = attach_pack_bundle_to_session(session, 0, &bundle).expect("attach slot 0");

    let req = json!({"word": "vom", "maxEdits": 1, "languages": ["zzz-unknown"]});
    let g_miss = ask_suggest(&session, req.clone())
        .results
        .into_iter()
        .next()
        .unwrap();
    let hits_before = session.overlay.suggestions.lock().unwrap().stats().hits;
    let g_hit = ask_suggest(&session, req)
        .results
        .into_iter()
        .next()
        .unwrap();
    let hits_after = session.overlay.suggestions.lock().unwrap().stats().hits;

    assert_eq!(
        g_miss.status,
        crate::ops::suggest::SuggestStatus::UnknownLanguage
    );
    assert_eq!(
        g_hit.status,
        crate::ops::suggest::SuggestStatus::UnknownLanguage
    );
    assert_eq!(g_miss.weights.language, "default");
    assert_eq!(g_hit.weights.language, "default");
    assert_eq!(hits_after, hits_before + 1);
}

#[test]
fn pack_swgt_doc_recency_activates_and_bypasses_suggest_cache() {
    use crate::morpheme_stats::{count_texts, Training};
    use crate::ranking::SurfaceWordCounts;

    let pack_toml = custom_weights("pack-recency", "1.0", "0.0")
        .replace("doc_recency_weight = 0.0", "doc_recency_weight = 0.5");
    assert!(pack_toml.contains("doc_recency_weight = 0.5"));
    let session = open_pack_session(Some(&pack_toml));

    let stats = count_texts(&session, [std::io::Cursor::new("fom vem")], 1).unwrap();
    let wc = SurfaceWordCounts::from_entries([("fom", 1u32), ("vem", 1u32), ("filler", 9_998u32)]);
    let training = Training::load(&session, &stats)
        .unwrap()
        .with_word_counts(Arc::new(wc));
    session.replace_training_of(0, Some(training));

    let doc_free = ask_suggest(
        &session,
        json!({"word": "vom", "maxEdits": 1, "maxSuggestions": 5}),
    )
    .results
    .into_iter()
    .next()
    .unwrap();
    assert_eq!(doc_free.weights.language, "pack-recency");
    let cache_len_after_prime = session.overlay.suggestions.lock().unwrap().len();
    let stats_after_prime = session.overlay.suggestions.lock().unwrap().stats();

    ask_doc_stats(
        &session,
        json!({"documentId": "swgt-rec", "replace": "vem filler filler filler filler filler fom", "maxChecks": 0}),
    );
    let with_doc = ask_suggest(
        &session,
        json!({"word": "vom", "maxEdits": 1, "maxSuggestions": 5, "documentId": "swgt-rec"}),
    )
    .results
    .into_iter()
    .next()
    .unwrap();
    assert_eq!(with_doc.weights.language, "pack-recency");
    let words: Vec<&str> = with_doc
        .suggestions
        .iter()
        .map(|s| s.word.as_str())
        .collect();
    assert_eq!(words, ["fom", "vem"]);
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().len(),
        cache_len_after_prime
    );
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().stats(),
        stats_after_prime,
        "pack SWGT doc_recency_weight > 0 must bypass SuggestCache"
    );
}
