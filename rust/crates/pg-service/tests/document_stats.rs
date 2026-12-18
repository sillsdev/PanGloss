//! Service-level integration tests for `documentStats` and `DocumentStatsLimits` (#1339).

use std::sync::Arc;

use pg_parse::EngineConfig;
use pg_service::morpheme_stats::count_texts;
use pg_service::{
    CallCtx, CancelToken, DocumentStatsLimits, GrammarSource, LoadReport, Request, Session,
};
use serde_json::{json, Value};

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

    let run = |v: Value| {
        serde_json::to_value(pg_service::handle(
            &session,
            Request::from_value(v).unwrap(),
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ))
        .unwrap()
    };

    let check_before = run(check_req.clone());
    let suggest_before = run(suggest_req.clone());
    let parse_before = run(parse_req.clone());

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
