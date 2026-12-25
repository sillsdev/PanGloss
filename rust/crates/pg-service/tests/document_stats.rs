//! Service-level integration tests for `documentStats` and `DocumentStatsLimits` (#1339).

use std::sync::Arc;

use pg_lexicon::{AddRequest, LexiconDocument};
use pg_parse::EngineConfig;
use pg_service::morpheme_stats::{count_texts, SPLIT_SCALE};
use pg_service::{
    CallCtx, CancelToken, DocumentStatsLimits, GrammarSource, LoadReport, Request, Session,
};
use serde_json::{json, Value};

const LEXICON_TOY_XML: &str =
    include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

fn lexicon_toy_session() -> Session {
    Session::open_hc_xml(LEXICON_TOY_XML, EngineConfig::cli()).unwrap()
}

fn lexicon_doc_with(stems: &[(&str, &str)]) -> LexiconDocument {
    let scratch = lexicon_toy_session();
    let lexicon = scratch.lexicon().unwrap();
    for &(stem, sig_id) in stems {
        let sig = lexicon
            .catalog()
            .signatures()
            .iter()
            .find(|s| s.id.as_str() == sig_id)
            .unwrap_or_else(|| panic!("missing signature {sig_id}"))
            .id
            .clone();
        lexicon
            .add(AddRequest {
                stem: stem.into(),
                gloss: String::new(),
                signatures: vec![sig],
                expected_revision: None,
            })
            .unwrap();
    }
    lexicon.export_document()
}

fn call_op(session: &Session, op: &str, mut req: Value) -> Value {
    req["id"] = json!("op-1");
    req["op"] = json!(op);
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

fn trace_session() -> Session {
    let xml = include_str!("../../pg-parse/tests/data/trace-family.xml");
    Session::open_hc_xml(xml, EngineConfig::cli().with_work_cap(5_000_000)).unwrap()
}

fn shape_session() -> Session {
    let xml = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "convergent-stemname-mpr-homophones",
    )
    .load_grammar_xml();
    let grammar = Arc::new(pg_grammar::load(&xml).unwrap());
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn ask(session: &Session, req: Value) -> Value {
    ask_with(session, req, &CancelToken::new())
}

fn ask_with(session: &Session, mut req: Value, cancel: &CancelToken) -> Value {
    req["id"] = json!("ds-1");
    req["op"] = json!("documentStats");
    let response = match Request::from_value(req) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel,
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

#[test]
fn lifecycle_edits_replace_step_query_and_close_match_fresh_count_byte_for_byte() {
    let session = shape_session();

    // Open via edits.
    let r1 = ask(
        &session,
        json!({
            "documentId": "doc1",
            "edits": [{"removed": "", "added": "bolu boluit xyz"}],
            "include": "stats"
        }),
    );
    assert_eq!(r1["type"], "result", "{r1}");
    assert_eq!(r1["documentId"], "doc1");
    assert_eq!(r1["open"], true);
    assert_eq!(r1["openDocs"], 1);
    assert_eq!(r1["coverage"]["state"], "complete");
    assert_eq!(r1["coverage"]["reason"], Value::Null);
    assert_eq!(r1["coverage"]["tokens"], 3);
    assert_eq!(r1["coverage"]["types"], 3);
    assert_eq!(r1["coverage"]["checkedTypes"], 3);
    assert_eq!(r1["coverage"]["pendingTypes"], 0);
    assert_eq!(r1["coverage"]["unparsedTypes"], 1);
    assert_eq!(r1["totals"]["parsedTypes"], 2);
    assert_eq!(r1["totals"]["unparsedTypes"], 1);

    let fresh1 =
        serde_json::to_value(count_texts(&session, [&b"bolu boluit xyz"[..]], 1).unwrap()).unwrap();
    assert_eq!(r1["stats"], fresh1);

    // Incremental update.
    let r2 = ask(
        &session,
        json!({
            "documentId": "doc1",
            "edits": [{"removed": "boluit xyz", "added": "keli keli"}],
            "include": "stats"
        }),
    );
    assert_eq!(r2["type"], "result", "{r2}");
    let fresh2 =
        serde_json::to_value(count_texts(&session, [&b"bolu keli keli"[..]], 1).unwrap()).unwrap();
    assert_eq!(r2["stats"], fresh2);

    // Replace clears when empty, then resyncs.
    let r_clear = ask(
        &session,
        json!({"documentId": "doc1", "replace": "", "include": "stats"}),
    );
    assert_eq!(r_clear["coverage"]["tokens"], 0);
    assert_eq!(r_clear["coverage"]["types"], 0);
    let fresh_empty = serde_json::to_value(count_texts(&session, [&b""[..]], 1).unwrap()).unwrap();
    assert_eq!(r_clear["stats"], fresh_empty);

    // Close frees tracked bytes and is idempotent.
    let r_close = ask(&session, json!({"documentId": "doc1", "close": true}));
    assert_eq!(r_close["open"], false);
    assert_eq!(r_close["openDocs"], 0);
    assert_eq!(r_close["usedBytes"], 0);
    assert!(r_close.get("coverage").is_none(), "{r_close}");
    assert!(r_close.get("totals").is_none(), "{r_close}");
    assert!(r_close.get("stats").is_none(), "{r_close}");

    let r_close_again = ask(&session, json!({"documentId": "doc1", "close": true}));
    assert_eq!(r_close_again["type"], "result");
    assert_eq!(r_close_again["open"], false);
}

#[test]
fn stepping_with_max_checks_and_cancel_reports_pending_then_completes() {
    let session = shape_session();

    // Add 3 distinct words with maxChecks: 1 so 2 remain pending.
    let r1 = ask(
        &session,
        json!({
            "documentId": "step-doc",
            "replace": "bolu boluit keli",
            "maxChecks": 1
        }),
    );
    assert_eq!(r1["type"], "result", "{r1}");
    assert_eq!(r1["coverage"]["state"], "partial");
    assert_eq!(r1["coverage"]["reason"], "pending");
    assert_eq!(r1["coverage"]["checkedTypes"], 1);
    assert_eq!(r1["coverage"]["pendingTypes"], 2);

    // Step 1 more via empty edits.
    let r2 = ask(
        &session,
        json!({
            "documentId": "step-doc",
            "edits": [],
            "maxChecks": 1
        }),
    );
    assert_eq!(r2["coverage"]["state"], "partial");
    assert_eq!(r2["coverage"]["reason"], "pending");
    assert_eq!(r2["coverage"]["checkedTypes"], 2);
    assert_eq!(r2["coverage"]["pendingTypes"], 1);

    // Cancelled step reports stopReason: cancelled and keeps remaining word pending.
    let cancel = CancelToken::new();
    cancel.cancel();
    let r_cancel = ask_with(&session, json!({"documentId": "step-doc"}), &cancel);
    assert_eq!(r_cancel["type"], "result", "{r_cancel}");
    assert_eq!(r_cancel["stopReason"], "cancelled");
    assert_eq!(r_cancel["coverage"]["state"], "partial");
    assert_eq!(r_cancel["coverage"]["reason"], "pending");
    assert_eq!(r_cancel["coverage"]["pendingTypes"], 1);

    // Final step without maxChecks completes and matches count_texts.
    let r3 = ask(
        &session,
        json!({"documentId": "step-doc", "include": "stats"}),
    );
    assert_eq!(r3["coverage"]["state"], "complete");
    assert_eq!(r3["coverage"]["reason"], Value::Null);
    assert_eq!(r3["coverage"]["pendingTypes"], 0);
    assert!(r3.get("stopReason").is_none(), "{r3}");
    let fresh = serde_json::to_value(count_texts(&session, [&b"bolu boluit keli"[..]], 1).unwrap())
        .unwrap();
    assert_eq!(r3["stats"], fresh);

    // Per-word maxWork interruption propagates stopReason: "work_limit" and leaves words pending.
    let trace = trace_session();
    let r_work = ask(
        &trace,
        json!({"documentId": "work-doc", "replace": "vem zodut", "maxWork": 1}),
    );
    assert_eq!(r_work["type"], "result", "{r_work}");
    assert_eq!(r_work["stopReason"], "work_limit", "{r_work}");
    assert_eq!(r_work["coverage"]["state"], "partial", "{r_work}");
    assert_eq!(r_work["coverage"]["reason"], "pending", "{r_work}");
    assert_eq!(r_work["coverage"]["pendingTypes"], 2, "{r_work}");

    // Stepping without maxWork finishes the pending words.
    let r_finish = ask(&trace, json!({"documentId": "work-doc"}));
    assert_eq!(r_finish["type"], "result", "{r_finish}");
    assert!(r_finish.get("stopReason").is_none(), "{r_finish}");
    assert_eq!(r_finish["coverage"]["state"], "complete", "{r_finish}");
    assert_eq!(r_finish["coverage"]["pendingTypes"], 0, "{r_finish}");
}

#[test]
fn tunable_limits_enforce_byte_cap_doc_cap_and_disabled_mode_explicitly() {
    // 1. Disabled limits (0) refuse opening any document explicitly.
    let disabled = trace_session().with_document_stats_limits(DocumentStatsLimits::disabled());
    assert_eq!(
        disabled.document_stats_limits(),
        DocumentStatsLimits::new(0, 0)
    );
    let r_dis = ask(&disabled, json!({"documentId": "d1", "replace": "vem"}));
    assert_eq!(r_dis["type"], "error");
    assert_eq!(r_dis["code"], "bad_request");
    assert_eq!(r_dis["reason"], "documents_full");
    assert_eq!(r_dis["maxBytes"], 0);
    assert_eq!(r_dis["maxDocs"], 0);

    // 2. Small max_docs = 1 allows one open doc, refuses a second until first closes.
    let one_doc =
        trace_session().with_document_stats_limits(DocumentStatsLimits::new(1024 * 1024, 1));
    assert_eq!(
        ask(&one_doc, json!({"documentId": "d1", "replace": "vem"}))["type"],
        "result"
    );
    let r_full = ask(&one_doc, json!({"documentId": "d2", "replace": "zodut"}));
    assert_eq!(r_full["type"], "error");
    assert_eq!(r_full["code"], "bad_request");
    assert_eq!(r_full["reason"], "documents_full");
    assert_eq!(r_full["openDocs"], 1);
    assert_eq!(r_full["maxDocs"], 1);

    // Closing d1 allows opening d2.
    assert_eq!(
        ask(&one_doc, json!({"documentId": "d1", "close": true}))["open"],
        false
    );
    assert_eq!(
        ask(&one_doc, json!({"documentId": "d2", "replace": "zodut"}))["type"],
        "result"
    );

    // 3. Tight max_bytes marks over-cap words explicit partial(cap) without silent eviction.
    let probe = shape_session();
    let base = ask(&probe, json!({"documentId": "d1", "replace": "keli bolu"}));
    let tight_bytes = base["usedBytes"].as_u64().unwrap() as usize + 30;
    let tight =
        shape_session().with_document_stats_limits(DocumentStatsLimits::new(tight_bytes, 8));

    let r_fit = ask(&tight, json!({"documentId": "d1", "replace": "keli bolu"}));
    assert_eq!(r_fit["coverage"]["state"], "complete");
    assert_eq!(r_fit["limits"]["maxBytes"], tight_bytes);

    let r_cap = ask(
        &tight,
        json!({
            "documentId": "d1",
            "edits": [{"removed": "", "added": "boluitma kelesu bolu"}]
        }),
    );
    assert_eq!(r_cap["type"], "result");
    assert_eq!(r_cap["coverage"]["state"], "partial");
    assert_eq!(r_cap["coverage"]["reason"], "cap");
    assert_eq!(r_cap["coverage"]["uncountedTypes"], 2);
    assert_eq!(r_cap["coverage"]["tokens"], 5);
    assert_eq!(r_cap["coverage"]["types"], 4);
    assert!(r_cap["usedBytes"].as_u64().unwrap() as usize <= tight_bytes);
}

#[test]
fn refusals_cover_drift_unknown_doc_bad_combination_too_large_and_validation() {
    let session = trace_session();

    // Unknown document on query/step.
    let r_unk = ask(&session, json!({"documentId": "missing"}));
    assert_eq!(r_unk["type"], "error");
    assert_eq!(r_unk["code"], "bad_request");
    assert_eq!(r_unk["reason"], "document_unknown");

    // Bad combinations.
    for req in [
        json!({"documentId": "d1", "edits": [], "replace": "vem"}),
        json!({"documentId": "d1", "close": true, "edits": []}),
        json!({"documentId": "d1", "close": true, "replace": ""}),
        json!({"documentId": "d1", "close": true, "include": "stats"}),
        json!({"documentId": "d1", "close": true, "maxChecks": 1}),
    ] {
        let r = ask(&session, req.clone());
        assert_eq!(r["type"], "error", "{req}");
        assert_eq!(r["code"], "bad_request", "{req}");
        assert_eq!(r["reason"], "bad_combination", "{req}: {r}");
    }

    // Too large text payload (> 1 MiB).
    let huge = "a".repeat(pg_service::ops::document_stats::MAX_TEXT_BYTES + 1);
    let r_huge = ask(&session, json!({"documentId": "d1", "replace": huge}));
    assert_eq!(r_huge["type"], "error");
    assert_eq!(r_huge["code"], "bad_request");
    assert_eq!(r_huge["reason"], "too_large");

    // Document drift leaves prior state intact.
    ask(&session, json!({"documentId": "d1", "replace": "vem"}));
    let r_drift = ask(
        &session,
        json!({
            "documentId": "d1",
            "edits": [{"removed": "zodut", "added": "vem"}]
        }),
    );
    assert_eq!(r_drift["type"], "error");
    assert_eq!(r_drift["code"], "bad_request");
    assert_eq!(r_drift["reason"], "document_drift");
    assert_eq!(r_drift["word"], "zodut");

    let r_after = ask(&session, json!({"documentId": "d1"}));
    assert_eq!(r_after["coverage"]["tokens"], 1);
    assert_eq!(r_after["coverage"]["types"], 1);

    // Envelope / field validation errors.
    for bad in [
        json!({"documentId": ""}),
        json!({"documentId": "x".repeat(257)}),
        json!({"documentId": "d1", "close": false}),
        json!({"documentId": "d1", "maxChecks": 4097}),
        json!({"documentId": "d1", "include": "unknown"}),
        json!({"documentId": "d1", "extra": 1}),
    ] {
        let r = ask(&session, bad.clone());
        assert_eq!(r["type"], "error", "{bad}");
        assert_eq!(r["code"], "bad_request", "{bad}");
    }
}

#[test]
fn live_document_stats_leaves_check_suggest_and_stems_unchanged() {
    let session = trace_session();
    let check_req =
        json!({"id": "c1", "op": "check", "checks": [{"word": "vem"}, {"word": "zzzz"}]});
    let suggest_req = json!({"id": "s1", "op": "suggest", "word": "vme", "maxCandidates": 500});
    let parse_req = json!({"id": "p1", "op": "parse", "word": "vem"});

    let run = |v: Value| super::stems::run_without_deadline(&session, v);

    let check_before = run(check_req.clone());
    let suggest_before = run(suggest_req.clone());
    let parse_before = run(parse_req.clone());
    assert!(
        !suggest_before.to_string().contains("\"deadline\""),
        "{suggest_before}"
    );

    assert_eq!(
        ask(
            &session,
            json!({"documentId": "d1", "replace": "vem vem zodut"})
        )["type"],
        "result"
    );

    assert_eq!(run(check_req), check_before);
    assert_eq!(run(suggest_req), suggest_before);
    assert_eq!(run(parse_req), parse_before);
}

fn c1_signature_id(session: &Session) -> String {
    let e_house = session
        .grammar()
        .entries
        .iter()
        .find(|e| session.grammar().morphemes[e.morpheme.0 as usize].xml_key == "eHouse")
        .expect("eHouse entry exists");
    session
        .lexicon()
        .unwrap()
        .catalog()
        .exact_for_pattern_entry(session.grammar(), e_house)
        .expect("eHouse has a stem class")
        .id
        .as_str()
        .to_string()
}

fn class_row_counts(stats: &Value, class_key: &str) -> Vec<(Vec<String>, u64)> {
    let classes = stats["classes"].as_array().unwrap();
    let Some(class_idx) = classes.iter().position(|c| c.as_str() == Some(class_key)) else {
        return Vec::new();
    };
    let affixes = stats["affixes"].as_array().unwrap();
    let seqs = stats["seqs"].as_array().unwrap();
    let mut rows = Vec::new();
    for entry in stats["classRows"].as_array().unwrap() {
        if entry[0].as_u64() == Some(class_idx as u64) {
            for pair in entry[1].as_array().unwrap() {
                let seq_idx = pair[0].as_u64().unwrap() as usize;
                let count = pair[1].as_u64().unwrap();
                let seq_names = seqs[seq_idx]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| {
                        affixes[a.as_u64().unwrap() as usize]
                            .as_str()
                            .unwrap()
                            .to_string()
                    })
                    .collect();
                rows.push((seq_names, count));
            }
        }
    }
    rows.sort();
    rows
}

#[test]
fn added_stem_recount_counts_class_and_affixes_and_removal_restores_byte_identical_stats() {
    let session = lexicon_toy_session();
    let sig_c1 = c1_signature_id(&session);
    let stamp_initial = session.ready().inputs_stamp;

    // 1. Open document before adding the stem: milu parses (eHouse), kalu/kalusi/unknownxyz do not.
    let r_before = ask(
        &session,
        json!({
            "documentId": "doc1",
            "replace": "milu kalu kalusi unknownxyz",
            "include": "stats"
        }),
    );
    assert_eq!(r_before["type"], "result", "{r_before}");
    assert_eq!(r_before["coverage"]["state"], "complete");
    assert_eq!(r_before["coverage"]["reason"], Value::Null);
    assert_eq!(r_before["totals"]["parsedTypes"], 1);
    assert_eq!(r_before["totals"]["unparsedTypes"], 3);
    let rev_before = r_before["coverage"]["revision"].clone();
    let stats_before = r_before["stats"].clone();
    let digest_before = stats_before["inventoryDigest"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(stats_before["roots"], json!(["eHouse"]));
    assert_eq!(session.ready().inputs_stamp, stamp_initial);

    // 2. Add stem "kalu" in C1 via `lexicon` op: updates inputsStamp, invalidates doc on next call.
    let lex_add = call_op(
        &session,
        "lexicon",
        json!({"document": lexicon_doc_with(&[("kalu", &sig_c1)])}),
    );
    assert_eq!(lex_add["type"], "result", "{lex_add}");
    let stamp_with_kalu = lex_add["inputsStamp"].as_str().unwrap().to_string();
    assert_ne!(stamp_with_kalu, stamp_initial);

    // Step across multiple calls with maxChecks: 1 during recount.
    let step1 = ask(
        &session,
        json!({"documentId": "doc1", "edits": [], "maxChecks": 1}),
    );
    assert_eq!(step1["type"], "result", "{step1}");
    assert_eq!(step1["coverage"]["state"], "partial", "{step1}");
    assert_eq!(step1["coverage"]["reason"], "recount", "{step1}");
    assert_eq!(step1["coverage"]["checkedTypes"], 1);
    assert_eq!(step1["coverage"]["pendingTypes"], 3);
    assert_ne!(step1["coverage"]["revision"], rev_before);
    assert_eq!(session.ready().inputs_stamp, stamp_with_kalu);

    let step2 = ask(&session, json!({"documentId": "doc1", "maxChecks": 1}));
    assert_eq!(step2["coverage"]["state"], "partial");
    assert_eq!(step2["coverage"]["reason"], "recount");
    assert_eq!(step2["coverage"]["checkedTypes"], 2);
    assert_eq!(step2["coverage"]["pendingTypes"], 2);

    let step3 = ask(&session, json!({"documentId": "doc1", "maxChecks": 1}));
    assert_eq!(step3["coverage"]["state"], "partial");
    assert_eq!(step3["coverage"]["reason"], "recount");
    assert_eq!(step3["coverage"]["checkedTypes"], 3);
    assert_eq!(step3["coverage"]["pendingTypes"], 1);

    let step_done = ask(
        &session,
        json!({"documentId": "doc1", "maxChecks": 1, "include": "stats"}),
    );
    assert_eq!(step_done["coverage"]["state"], "complete", "{step_done}");
    assert_eq!(step_done["coverage"]["reason"], Value::Null);
    assert_eq!(step_done["coverage"]["pendingTypes"], 0);
    assert_eq!(step_done["totals"]["tokens"], 4);
    assert_eq!(step_done["totals"]["types"], 4);
    assert_eq!(step_done["totals"]["parsedTypes"], 3);
    assert_eq!(step_done["totals"]["unparsedTypes"], 1);

    // Added stem counts into its class group & affixes without changing inventoryDigest or roots.
    let stats_with_kalu = &step_done["stats"];
    assert_eq!(stats_with_kalu["inventoryDigest"], digest_before);
    assert_eq!(stats_with_kalu["roots"], json!(["eHouse"]));
    assert_eq!(stats_with_kalu["singleReadings"], json!(3 * SPLIT_SCALE));
    assert_eq!(
        class_row_counts(stats_with_kalu, &sig_c1),
        vec![
            (vec![], 2 * SPLIT_SCALE),
            (vec!["mrPl".to_string()], SPLIT_SCALE),
        ]
    );
    let fresh_with_kalu = serde_json::to_value(
        count_texts(&session, [&b"milu kalu kalusi unknownxyz"[..]], 1).unwrap(),
    )
    .unwrap();
    assert_eq!(stats_with_kalu, &fresh_with_kalu);
    assert_eq!(session.ready().inputs_stamp, stamp_with_kalu);

    // 3. Remove the added stem via `lexicon` op -> recount -> exact byte-for-byte restoration.
    let lex_clear = call_op(
        &session,
        "lexicon",
        json!({"document": lexicon_doc_with(&[])}),
    );
    assert_eq!(lex_clear["type"], "result", "{lex_clear}");
    assert_eq!(lex_clear["inputsStamp"], stamp_initial);

    let recount_zero = ask(&session, json!({"documentId": "doc1", "maxChecks": 0}));
    assert_eq!(recount_zero["coverage"]["state"], "partial");
    assert_eq!(recount_zero["coverage"]["reason"], "recount");
    assert_eq!(recount_zero["coverage"]["pendingTypes"], 4);

    let restored = ask(&session, json!({"documentId": "doc1", "include": "stats"}));
    assert_eq!(restored["coverage"]["state"], "complete");
    assert_eq!(restored["coverage"]["reason"], Value::Null);
    assert_eq!(
        serde_json::to_vec(&restored["stats"]).unwrap(),
        serde_json::to_vec(&stats_before).unwrap(),
        "removing the added stem must restore byte-identical MorphemeStats"
    );
    assert_eq!(session.ready().inputs_stamp, stamp_initial);
}

#[test]
fn lexicon_add_remove_clear_and_added_stem_edits_recount_accurately() {
    let session = lexicon_toy_session();
    let sig_c1 = c1_signature_id(&session);
    let stamp_initial = session.ready().inputs_stamp;

    let before = ask(
        &session,
        json!({"documentId": "d1", "replace": "milu kalusi zzz", "include": "stats"}),
    );
    let stats_before_bytes = serde_json::to_vec(&before["stats"]).unwrap();

    // Add via session.lexicon().add() -> triggers recount on next documentStats call.
    let added = session
        .lexicon()
        .unwrap()
        .add(AddRequest {
            stem: "kalu".into(),
            gloss: String::new(),
            signatures: vec![pg_lexicon::SignatureId::parse(&sig_c1).unwrap()],
            expected_revision: None,
        })
        .unwrap();
    let mid = ask(&session, json!({"documentId": "d1", "maxChecks": 1}));
    assert_eq!(mid["coverage"]["state"], "partial");
    assert_eq!(mid["coverage"]["reason"], "recount");

    let done = ask(&session, json!({"documentId": "d1", "include": "stats"}));
    assert_eq!(done["coverage"]["state"], "complete");
    assert_eq!(done["totals"]["parsedTypes"], 2);
    assert_eq!(done["totals"]["unparsedTypes"], 1);
    assert_eq!(
        class_row_counts(&done["stats"], &sig_c1),
        vec![
            (vec![], SPLIT_SCALE),
            (vec!["mrPl".to_string()], SPLIT_SCALE),
        ]
    );

    // Edit out the added-stem word while stem is active: class row for mrPl disappears cleanly.
    let edited = ask(
        &session,
        json!({
            "documentId": "d1",
            "edits": [{"removed": "kalusi", "added": ""}],
            "include": "stats"
        }),
    );
    assert_eq!(edited["coverage"]["state"], "complete");
    assert_eq!(
        class_row_counts(&edited["stats"], &sig_c1),
        vec![(vec![], SPLIT_SCALE)]
    );

    // Re-add kalusi, then clear lexicon: restores exact initial stats.
    ask(
        &session,
        json!({"documentId": "d1", "edits": [{"removed": "", "added": "kalusi"}]}),
    );
    let mut without = session.lexicon().unwrap().export_document();
    without.entries.retain(|entry| entry.id != added.value.id);
    session.lexicon().unwrap().import_document(without).unwrap();
    let after_remove = ask(&session, json!({"documentId": "d1", "include": "stats"}));
    assert_eq!(
        serde_json::to_vec(&after_remove["stats"]).unwrap(),
        stats_before_bytes
    );

    // Adding again then replacing with no entries also triggers recount and restores exact initial stats.
    session
        .lexicon()
        .unwrap()
        .add(AddRequest {
            stem: "kalu".into(),
            gloss: String::new(),
            signatures: vec![pg_lexicon::SignatureId::parse(&sig_c1).unwrap()],
            expected_revision: None,
        })
        .unwrap();
    ask(&session, json!({"documentId": "d1"}));
    let mut empty = session.lexicon().unwrap().export_document();
    empty.entries.clear();
    empty.signatures.clear();
    session.lexicon().unwrap().import_document(empty).unwrap();
    let after_clear = ask(&session, json!({"documentId": "d1", "include": "stats"}));
    assert_eq!(
        serde_json::to_vec(&after_clear["stats"]).unwrap(),
        stats_before_bytes
    );
    assert_eq!(session.ready().inputs_stamp, stamp_initial);
}

fn suggest_diacritic_session() -> Session {
    let xml = include_str!("data/suggest-diacritic.xml");
    Session::open_hc_xml(xml, EngineConfig::cli().with_work_cap(5_000_000)).unwrap()
}

fn suggest_words_of(answer: &Value) -> Vec<String> {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| s["word"].as_str().unwrap().to_string())
        .collect()
}

fn suggest_costs_of(answer: &Value) -> Vec<(String, f64)> {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| {
            (
                s["word"].as_str().unwrap().to_string(),
                s["cost"].as_f64().unwrap(),
            )
        })
        .collect()
}

#[test]
fn suggest_and_stems_absent_document_id_are_byte_identical_even_with_open_documents() {
    let session = suggest_diacritic_session();
    let default_toml = include_str!("../weights/default.toml");
    let weighted_toml = default_toml.replace("document_weight = 0.0", "document_weight = 0.75");

    let suggest_req_default = json!({"word": "vom", "maxEdits": 1});
    let suggest_req_weighted =
        json!({"word": "vom", "maxEdits": 1, "suggestWeights": weighted_toml});
    let stems_req = json!({"words": ["voma"]});

    let suggest_before_default =
        serde_json::to_vec(&call_op(&session, "suggest", suggest_req_default.clone())).unwrap();
    let suggest_before_weighted =
        serde_json::to_vec(&call_op(&session, "suggest", suggest_req_weighted.clone())).unwrap();
    let stems_before = serde_json::to_vec(&call_op(&session, "stems", stems_req.clone())).unwrap();

    // Open and populate a document with repeated parsed words.
    assert_eq!(
        ask(
            &session,
            json!({"documentId": "doc1", "replace": "vem vem vem vem fom"})
        )["type"],
        "result"
    );

    // Absent documentId remains byte-identical on both suggest and stems.
    assert_eq!(
        serde_json::to_vec(&call_op(&session, "suggest", suggest_req_default)).unwrap(),
        suggest_before_default
    );
    assert_eq!(
        serde_json::to_vec(&call_op(&session, "suggest", suggest_req_weighted)).unwrap(),
        suggest_before_weighted
    );
    assert_eq!(
        serde_json::to_vec(&call_op(&session, "stems", stems_req)).unwrap(),
        stems_before
    );
}

#[test]
fn suggest_and_stems_reject_unknown_or_closed_document_id_with_document_unknown() {
    let session = suggest_diacritic_session();

    for (op, req) in [
        ("suggest", json!({"word": "vom", "documentId": "missing"})),
        ("stems", json!({"words": ["voma"], "documentId": "missing"})),
        (
            "stems",
            json!({
                "word": "voma",
                "stem": "vom",
                "class": "sig_0000000000000000000000000000000000000000000000000000000000000000",
                "documentId": "missing"
            }),
        ),
    ] {
        let err = call_op(&session, op, req);
        assert_eq!(err["type"], "error", "{op}: {err}");
        assert_eq!(err["code"], "bad_request", "{op}: {err}");
        assert_eq!(err["reason"], "document_unknown", "{op}: {err}");
        assert_eq!(err["documentId"], "missing", "{op}: {err}");
    }

    // Empty or overlong documentId is rejected as bad_request.
    for bad in ["", &"x".repeat(257)] {
        let err_s = call_op(
            &session,
            "suggest",
            json!({"word": "vom", "documentId": bad}),
        );
        assert_eq!(err_s["code"], "bad_request", "{err_s}");
        let err_st = call_op(
            &session,
            "stems",
            json!({"words": ["voma"], "documentId": bad}),
        );
        assert_eq!(err_st["code"], "bad_request", "{err_st}");
    }

    // Open then close -> subsequent suggest/stems must refuse with document_unknown even after a cache hit!
    let open = ask(
        &session,
        json!({"documentId": "ephemeral", "replace": "vem vem"}),
    );
    assert_eq!(open["type"], "result");
    let hit = call_op(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "documentId": "ephemeral"}),
    );
    assert_eq!(hit["type"], "result");
    assert_eq!(hit["documentCoverage"], "complete");

    assert_eq!(
        ask(&session, json!({"documentId": "ephemeral", "close": true}))["open"],
        false
    );
    let after_close_suggest = call_op(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "documentId": "ephemeral"}),
    );
    assert_eq!(after_close_suggest["code"], "bad_request");
    assert_eq!(after_close_suggest["reason"], "document_unknown");

    let after_close_stems = call_op(
        &session,
        "stems",
        json!({"words": ["voma"], "documentId": "ephemeral"}),
    );
    assert_eq!(after_close_stems["code"], "bad_request");
    assert_eq!(after_close_stems["reason"], "document_unknown");
}

#[test]
fn suggest_document_ranking_updates_across_cache_hits_and_never_counts_unparsed_query_word() {
    let session = suggest_diacritic_session();
    let default_toml = include_str!("../weights/default.toml");
    // Isolate word-shape blending from Layer-1 raw doc_word_counts so unparsed words do not shift max_surface_word_bonus.
    let weighted_toml = default_toml
        .replace("document_weight = 0.0", "document_weight = 0.5")
        .replace("doc_word_weight = 0.032", "doc_word_weight = 0.0");

    let base_ans = call_op(&session, "suggest", json!({"word": "vom", "maxEdits": 1}));
    let base_words = suggest_words_of(&base_ans);
    assert_eq!(base_words.len(), 2, "{base_ans}");
    let first = base_words[0].clone();
    let second = base_words[1].clone();
    assert!(base_ans.get("documentCoverage").is_none());

    let forms_of = |root: &str| -> String {
        if root == "fom" {
            "fom fomes fomid fomut fomon fomidon".to_string()
        } else {
            "vem vemid vemut vemon vemidon".to_string()
        }
    };

    // Open doc with `second` attested across multiple parsed forms; with explicit zero doc weights, scores are identical.
    let zero_doc_toml = default_toml.replace("doc_word_weight = 0.032", "doc_word_weight = 0.0");
    assert_eq!(
        ask(
            &session,
            json!({
                "documentId": "d1",
                "replace": format!("{} {first}", forms_of(&second))
            })
        )["type"],
        "result"
    );
    let zero_weight = call_op(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "d1",
            "suggestWeights": zero_doc_toml,
        }),
    );
    assert_eq!(zero_weight["documentCoverage"], "complete");
    assert_eq!(suggest_costs_of(&zero_weight), suggest_costs_of(&base_ans));

    // With document_weight = 0.5, `second` outranks `first`!
    let rank_first = call_op(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "d1",
            "suggestWeights": weighted_toml,
        }),
    );
    assert_eq!(rank_first["documentCoverage"], "complete");
    assert_eq!(suggest_words_of(&rank_first)[0], second, "{rank_first}");

    // Edit the document via `documentStats` so `first` is attested across multiple forms; SuggestCache hit must re-rank.
    assert_eq!(
        ask(
            &session,
            json!({
                "documentId": "d1",
                "edits": [{"removed": forms_of(&second), "added": forms_of(&first)}]
            })
        )["type"],
        "result"
    );
    let rank_after_edit = call_op(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "d1",
            "suggestWeights": weighted_toml,
        }),
    );
    assert_eq!(
        suggest_words_of(&rank_after_edit)[0],
        first,
        "SuggestCache hit must re-rank after documentStats edits: {rank_after_edit}"
    );

    // Repeating an unparsed misspelled query word (`vom` or `zzzz`) in the document must NOT boost or alter scores.
    let without_unparsed = call_op(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "d1",
            "suggestWeights": weighted_toml,
        }),
    );
    assert_eq!(
        ask(
            &session,
            json!({
                "documentId": "d1",
                "edits": [{"removed": "", "added": "vom vom vom vom zzzz zzzz"}]
            })
        )["type"],
        "result"
    );
    let with_unparsed = call_op(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "d1",
            "suggestWeights": weighted_toml,
        }),
    );
    assert_eq!(
        suggest_costs_of(&with_unparsed),
        suggest_costs_of(&without_unparsed),
        "unparsed query word must never count as evidence for itself"
    );

    // And an absent-documentId call with the same `suggestWeights` must NOT inherit any document penalty or coverage!
    let without_doc = call_op(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "suggestWeights": weighted_toml,
        }),
    );
    assert!(without_doc.get("documentCoverage").is_none());
    assert_eq!(
        suggest_costs_of(&without_doc),
        suggest_costs_of(&base_ans),
        "cached entry must not be polluted by earlier document ranking"
    );
}

#[test]
fn suggest_reports_document_coverage_partial_and_complete_without_blocking() {
    let session = suggest_diacritic_session();
    let default_toml = include_str!("../weights/default.toml");
    let weighted_toml = default_toml.replace("document_weight = 0.0", "document_weight = 1.0");

    // 1. Pending words (`maxChecks: 0`): `suggest` reports `documentCoverage: "partial"` and does NOT step pending words.
    let pending = ask(
        &session,
        json!({"documentId": "p1", "replace": "fom vem", "maxChecks": 0}),
    );
    assert_eq!(pending["coverage"]["state"], "partial");
    assert_eq!(pending["coverage"]["pendingTypes"], 2);

    let s_pending = call_op(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "p1",
            "suggestWeights": weighted_toml,
        }),
    );
    assert_eq!(s_pending["type"], "result");
    assert_eq!(s_pending["documentCoverage"], "partial");

    // Confirm `suggest` did NOT wait for or step the pending words!
    let still_pending = ask(&session, json!({"documentId": "p1", "maxChecks": 0}));
    assert_eq!(still_pending["coverage"]["state"], "partial");
    assert_eq!(still_pending["coverage"]["pendingTypes"], 2);

    // 2. Step to complete -> cache hit on `suggest` MUST refresh `documentCoverage` to `"complete"`!
    let completed = ask(&session, json!({"documentId": "p1"}));
    assert_eq!(completed["coverage"]["state"], "complete");

    let s_complete = call_op(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "p1",
            "suggestWeights": weighted_toml,
        }),
    );
    assert_eq!(s_complete["documentCoverage"], "complete");

    // 3. Uncounted words due to byte cap also report `documentCoverage: "partial"`.
    let probe = shape_session();
    let fit = ask(&probe, json!({"documentId": "d1", "replace": "keli bolu"}));
    let tight_bytes = fit["usedBytes"].as_u64().unwrap() as usize + 30;
    let tight =
        shape_session().with_document_stats_limits(DocumentStatsLimits::new(tight_bytes, 8));
    let capped = ask(
        &tight,
        json!({"documentId": "d1", "replace": "keli bolu boluitma kelesu"}),
    );
    assert_eq!(capped["coverage"]["state"], "partial");
    assert_eq!(capped["coverage"]["reason"], "cap");
    let s_capped = call_op(
        &tight,
        "suggest",
        json!({"word": "kel", "maxEdits": 1, "documentId": "d1"}),
    );
    assert_eq!(s_capped["documentCoverage"], "partial");
}

fn screen_no_guess_session() -> Session {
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
    let source = GrammarSource {
        semantic_hash: metadata.grammar_hash.clone().expect("a snapshot hashes"),
        writing_system_digest: metadata.writing_system_digest.clone(),
    };
    let session = Session::open(
        loaded.grammar,
        source,
        EngineConfig::cli(),
        LoadReport {
            metadata,
            ..Default::default()
        },
    );
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    session
}

#[test]
fn suggest_ranks_zero_parse_max_checks_zero_doc_word_counts_and_updates_on_edits() {
    let session = screen_no_guess_session();
    let default_toml = include_str!("../weights/default.toml");
    let weights_toml = default_toml
        .replace("edit2_offset = 101.0", "edit2_offset = 2.0")
        .replace("doc_word_weight = 0.032", "doc_word_weight = 5.0");

    // Open with maxChecks: 0 so zero words are morphologically parsed, yet `dada` (edit-2 from `dax`) occurs 10 times.
    let opened = ask(
        &session,
        json!({
            "documentId": "wc-doc",
            "replace": "dada dada dada dada dada dada dada dada dada dada",
            "maxChecks": 0,
        }),
    );
    assert_eq!(opened["type"], "result", "{opened}");
    assert_eq!(opened["coverage"]["state"], "partial");
    assert_eq!(opened["coverage"]["checkedTypes"], 0);
    assert_eq!(opened["coverage"]["pendingTypes"], 1);

    let ranked = call_op(
        &session,
        "suggest",
        json!({
            "word": "dax",
            "maxEdits": 2,
            "documentId": "wc-doc",
            "suggestWeights": weights_toml,
        }),
    );
    assert_eq!(ranked["type"], "result", "{ranked}");
    assert_eq!(ranked["documentCoverage"], "partial");
    let top = &ranked["results"][0]["suggestions"][0];
    assert_eq!(
        top["word"], "dada",
        "frequent edit-2 doc word should beat unseen edit-1: {ranked}"
    );
    assert_eq!(top["edits"], 2);

    // Confirm `suggest` still did not step pending words.
    let still_zero = ask(&session, json!({"documentId": "wc-doc", "maxChecks": 0}));
    assert_eq!(still_zero["coverage"]["checkedTypes"], 0);

    // Edits remove `dada` and add `da` -> invalidates cached snapshot and flips top suggestion to `da`.
    let edited = ask(
        &session,
        json!({
            "documentId": "wc-doc",
            "edits": [{
                "removed": "dada dada dada dada dada dada dada dada dada dada",
                "added": "da da da da da",
            }],
            "maxChecks": 0,
        }),
    );
    assert_eq!(edited["type"], "result", "{edited}");
    assert_eq!(edited["coverage"]["checkedTypes"], 0);

    let after_edit = call_op(
        &session,
        "suggest",
        json!({
            "word": "dax",
            "maxEdits": 2,
            "documentId": "wc-doc",
            "suggestWeights": weights_toml,
        }),
    );
    assert_eq!(
        after_edit["results"][0]["suggestions"][0]["word"], "da",
        "{after_edit}"
    );
}

#[test]
fn suggest_cache_is_isolated_across_documents_and_doc_free_requests() {
    let session = screen_no_guess_session();
    let default_toml = include_str!("../weights/default.toml");
    let weights_toml = default_toml
        .replace("edit2_offset = 101.0", "edit2_offset = 2.0")
        .replace("doc_word_weight = 0.032", "doc_word_weight = 5.0");

    assert_eq!(
        ask(
            &session,
            json!({
                "documentId": "docA",
                "replace": "dada dada dada dada dada dada dada dada dada dada",
                "maxChecks": 0,
            }),
        )["type"],
        "result"
    );
    assert_eq!(
        ask(
            &session,
            json!({
                "documentId": "docB",
                "replace": "da da da da da da da da da da",
                "maxChecks": 0,
            }),
        )["type"],
        "result"
    );

    let ask_suggest = |doc_id: Option<&str>, max: u64| {
        let mut payload = json!({
            "word": "dax",
            "maxEdits": 2,
            "maxSuggestions": max,
            "suggestWeights": weights_toml,
        });
        if let Some(id) = doc_id {
            payload["documentId"] = json!(id);
        }
        call_op(&session, "suggest", payload)
    };

    // Order 1: docA -> docB -> None (with maxSuggestions: 1).
    let a1 = ask_suggest(Some("docA"), 1);
    let b1 = ask_suggest(Some("docB"), 1);
    let n1 = ask_suggest(None, 1);
    assert_eq!(a1["results"][0]["suggestions"][0]["word"], "dada", "{a1}");
    assert_eq!(b1["results"][0]["suggestions"][0]["word"], "da", "{b1}");
    assert!(n1.get("documentCoverage").is_none());
    assert_ne!(n1["results"][0]["suggestions"][0]["word"], "dada", "{n1}");

    // Order 2: None first (primes SuggestCache), then docA and docB must NOT be overwritten by None's cached entry.
    let n5 = ask_suggest(None, 5);
    let a5 = ask_suggest(Some("docA"), 5);
    let b5 = ask_suggest(Some("docB"), 5);
    assert_eq!(a5["results"][0]["suggestions"][0]["word"], "dada", "{a5}");
    assert_eq!(b5["results"][0]["suggestions"][0]["word"], "da", "{b5}");
    assert_eq!(
        suggest_costs_of(&n5),
        suggest_costs_of(&ask_suggest(None, 5)),
        "doc-free answer must stay uncontaminated after docA and docB queries"
    );
}
