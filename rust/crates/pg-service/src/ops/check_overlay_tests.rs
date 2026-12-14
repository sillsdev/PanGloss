//! `check` looks a word up in the FieldWorks overlay before it searches the grammar: a marked word is never judged, the answer is the same, and the verdict cache holds no mark.

use std::sync::Arc;

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::{
    CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session, SpellingMark,
    SpellingOverlay,
};

const GRAMMAR: &str = include_str!("../../../pg-parse/tests/data/trace-family.xml");

fn session() -> Session {
    let grammar = Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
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

fn check(session: &Session, words: &[&str]) -> Value {
    let checks: Vec<Value> = words.iter().map(|w| json!({"word": w})).collect();
    let request = Request::from_value(json!({"id": "c", "op": "check", "checks": checks}))
        .expect("a valid check");
    let response = crate::handle(
        session,
        request,
        &CallCtx {
            cancel: &CancelToken::new(),
        },
    );
    serde_json::to_value(response).unwrap()
}

/// `vem` parses in the fixture grammar; `zzz` does not.
#[test]
fn a_marked_word_is_never_judged_and_an_unmarked_one_still_is() {
    let session = session().with_spelling_overlay(SpellingOverlay::new([
        ("vem", SpellingMark::Rejected),
        ("zzz", SpellingMark::Approved),
    ]));
    let answer = check(&session, &["vem", "zzz"]);
    assert_eq!(answer["results"][0]["status"], "misspelled", "{answer}");
    assert_eq!(answer["results"][0]["source"], "fieldworks");
    assert_eq!(answer["results"][1]["status"], "accepted", "{answer}");
    assert_eq!(answer["results"][1]["source"], "fieldworks");
    assert_eq!(answer["wordforms"], 2, "marked words still count");
    assert_eq!(session.cached_verdicts(), 0, "no grammar search ran");
    check(&session, &["vem", "vom"]);
    assert_eq!(session.cached_verdicts(), 1, "only the unmarked word ran");
}

#[test]
fn an_overlay_change_after_a_cached_verdict_still_wins() {
    let plain = session();
    let before = check(&plain, &["vem"]);
    assert_eq!(before["results"][0]["status"], "accepted", "{before}");
    assert_eq!(plain.cached_verdicts(), 1);
    let marked =
        plain.with_spelling_overlay(SpellingOverlay::new([("vem", SpellingMark::Rejected)]));
    let after = check(&marked, &["vem"]);
    assert_eq!(after["results"][0]["status"], "misspelled", "{after}");
    assert_eq!(after["results"][0]["source"], "fieldworks");
    let cleared = marked.with_spelling_overlay(SpellingOverlay::default());
    let back = check(&cleared, &["vem"]);
    assert_eq!(
        back, before,
        "an emptied overlay gives the grammar's own answer"
    );
}

#[test]
fn the_lowercase_mark_of_a_capitalised_word_decides_without_a_search() {
    let session =
        session().with_spelling_overlay(SpellingOverlay::new([("vem", SpellingMark::Rejected)]));
    let answer = check(&session, &["Vem"]);
    assert_eq!(answer["results"][0]["status"], "misspelled", "{answer}");
    assert_eq!(answer["results"][0]["form"], "lowercase");
    assert_eq!(
        answer["wordforms"], 1,
        "the written form counts once, the lowercase form not at all"
    );
    assert_eq!(session.cached_verdicts(), 0);
}
