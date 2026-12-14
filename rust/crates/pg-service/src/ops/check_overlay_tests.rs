//! `check` looks a word up in the service's spelling marks before it searches the grammar: a marked word is never judged, the answer is the same, and the verdict cache holds no mark.

use std::sync::Arc;

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::{
    CallCtx, CancelToken, GrammarSource, LoadReport, MarksDocument, Request, Session, SpellingMark,
    SpellingMarks,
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

/// Marks for the fixture grammar, which stands for whichever language it is asked under.
fn marks(session: &Session, marks: &[(&str, SpellingMark)]) -> SpellingMarks {
    let document = MarksDocument::from_marks("qaa", None, marks.iter().copied());
    SpellingMarks::bind(session, vec![document]).expect("the grammar holds the language")
}

fn check(session: &Session, marks: &SpellingMarks, words: &[&str]) -> Value {
    let checks: Vec<Value> = words.iter().map(|w| json!({"word": w})).collect();
    let request = Request::from_value(json!({"id": "c", "op": "check", "checks": checks}))
        .expect("a valid check");
    let response = crate::handle(
        session,
        request,
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: Some(marks),
        },
    );
    serde_json::to_value(response).unwrap()
}

/// `vem` parses in the fixture grammar; `zzz` does not.
#[test]
fn a_marked_word_is_never_judged_and_an_unmarked_one_still_is() {
    let session = session();
    let held = marks(
        &session,
        &[
            ("vem", SpellingMark::Rejected),
            ("zzz", SpellingMark::Approved),
        ],
    );
    let answer = check(&session, &held, &["vem", "zzz"]);
    assert_eq!(answer["results"][0]["status"], "misspelled", "{answer}");
    assert_eq!(answer["results"][0]["source"], "fieldworks");
    assert_eq!(answer["results"][1]["status"], "accepted", "{answer}");
    assert_eq!(answer["results"][1]["source"], "fieldworks");
    assert_eq!(answer["wordforms"], 2, "marked words still count");
    assert_eq!(session.cached_verdicts(), 0, "no grammar search ran");
    check(&session, &held, &["vem", "vom"]);
    assert_eq!(session.cached_verdicts(), 1, "only the unmarked word ran");
}

#[test]
fn different_marks_on_one_session_answer_differently_from_one_verdict_cache() {
    let session = session();
    let none = SpellingMarks::default();
    let before = check(&session, &none, &["vem"]);
    assert_eq!(before["results"][0]["status"], "accepted", "{before}");
    assert_eq!(session.cached_verdicts(), 1);
    let rejecting = marks(&session, &[("vem", SpellingMark::Rejected)]);
    let after = check(&session, &rejecting, &["vem"]);
    assert_eq!(after["results"][0]["status"], "misspelled", "{after}");
    assert_eq!(after["results"][0]["source"], "fieldworks");
    assert_eq!(
        (&before["grammarId"], &before["configHash"]),
        (&after["grammarId"], &after["configHash"]),
        "marks are no part of the identity"
    );
    let back = check(&session, &none, &["vem"]);
    assert_eq!(
        back, before,
        "a service with no marks gives the grammar's own answer"
    );
    assert_eq!(session.cached_verdicts(), 1, "the cache never held a mark");
}

#[test]
fn the_lowercase_mark_of_a_capitalised_word_decides_without_a_search() {
    let session = session();
    let held = marks(&session, &[("vem", SpellingMark::Rejected)]);
    let answer = check(&session, &held, &["Vem"]);
    assert_eq!(answer["results"][0]["status"], "misspelled", "{answer}");
    assert_eq!(answer["results"][0]["form"], "lowercase");
    assert_eq!(
        answer["wordforms"], 1,
        "the written form counts once, the lowercase form not at all"
    );
    assert_eq!(session.cached_verdicts(), 0);
}

#[test]
fn marks_for_a_language_no_source_holds_or_given_twice_are_refused_by_language() {
    let grammar = Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    let metadata = crate::rich_trace::TraceMetadata {
        vernacular_writing_systems: vec!["swh".to_string()],
        ..Default::default()
    };
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata,
            ..LoadReport::default()
        },
    );
    let document = |language: &str| MarksDocument::from_marks(language, None, []);
    let refused = SpellingMarks::bind(&session, vec![document("tam")]).unwrap_err();
    assert_eq!(refused.fields["language"], "tam", "{}", refused.message);
    let twice = SpellingMarks::bind(&session, vec![document("swh"), document("SWH")]).unwrap_err();
    assert_eq!(twice.fields["language"], "swh", "{}", twice.message);
    let held = SpellingMarks::bind(&session, vec![document("SWH")]).expect("case is ignored");
    assert_eq!(held.entries()[0].language, "swh");
}
