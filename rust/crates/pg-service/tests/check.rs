//! `check` through `handle()`: casePolicy changes which forms are asked, never what a cached form answers.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("../../pg-parse/tests/data/trace-family.xml");

fn session() -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    )
}

fn ask(session: &Session, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("c");
    line["op"] = json!("check");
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

fn statuses(answer: &Value) -> Vec<String> {
    answer["results"]
        .as_array()
        .unwrap_or_else(|| panic!("no results: {answer}"))
        .iter()
        .map(|r| r["status"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_cached_verdict_never_carries_one_requests_case_policy_into_another() {
    for exact_first in [true, false] {
        let session = session();
        let exact = json!({"casePolicy": "exact", "checks": [{"word": "Vem"}]});
        let folded = json!({"casePolicy": "written-then-lower", "checks": [{"word": "Vem"}]});
        let (first, second) = if exact_first {
            (ask(&session, exact), ask(&session, folded))
        } else {
            let folded_answer = ask(&session, folded);
            (folded_answer, ask(&session, exact))
        };
        let (exact_answer, folded_answer) = if exact_first {
            (first, second)
        } else {
            (second, first)
        };
        assert_eq!(statuses(&folded_answer), ["accepted"], "{folded_answer}");
        assert_eq!(folded_answer["results"][0]["form"], "lowercase");
        assert_ne!(
            statuses(&exact_answer),
            ["accepted"],
            "exact must not see the lowercase verdict (exact_first={exact_first}): {exact_answer}"
        );
        // Repeating either request gives the same answer from the warm cache.
        assert_eq!(
            ask(
                &session,
                json!({"casePolicy": "exact", "checks": [{"word": "Vem"}]})
            ),
            ask(
                &session,
                json!({"casePolicy": "exact", "checks": [{"word": "Vem"}]})
            )
        );
    }
}

#[test]
fn a_bound_the_request_named_does_not_leave_its_stopped_verdict_for_the_next_request() {
    let session = session();
    let tight = ask(
        &session,
        json!({"casePolicy": "exact", "maxWork": 5, "checks": [{"word": "vem"}]}),
    );
    assert_eq!(statuses(&tight), ["incomplete"], "{tight}");
    let free = ask(
        &session,
        json!({"casePolicy": "exact", "checks": [{"word": "vem"}]}),
    );
    assert_eq!(statuses(&free), ["accepted"], "{free}");
}
