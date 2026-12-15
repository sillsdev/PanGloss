//! `suggest` with the template stage as a second screen against `suggest` without it.

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use super::ball_tests::request_with;
use super::ScreenState;
use crate::{CancelToken, Session};

/// Stem `ta` and suffixes `k`, `s`, `m`, each allowed in one slot of one template: the plain screen reads any order, the stage only `k` then `s` then `m`.
const GRAMMAR: &str = include_str!("../../tests/data/screen-template-stage-grammar.xml");

/// Typos of the grammar's words, some of them parse only in an order the template forbids.
const WORDS: [&str; 10] = [
    "tsk", "tma", "tkasm", "taskm", "tamk", "ta", "tk", "mt", "taks", "kast",
];

/// A session whose screen, and for `staged` its template stage, is built.
fn session(staged: bool) -> Session {
    let session = Session::open_hc_xml(GRAMMAR, EngineConfig::cli()).unwrap();
    if staged {
        session.prebuild_screen();
    }
    session
        .screen(&pg_cascade::Interrupt::never())
        .expect("the screen builds");
    if staged {
        for _ in 0..2000 {
            if session.stage_screen().is_some() {
                return session;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the template stage was not built in 10 s");
    }
    session
}

fn answers(session: &Session, stage: bool) -> Vec<super::SuggestAnswer> {
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    WORDS
        .iter()
        .flat_map(|word| (1..=2u64).map(move |edits| (*word, edits)))
        .map(|(word, edits)| {
            let request = request_with(word, edits, None);
            super::run_pooled(
                session,
                &request,
                &bounds,
                true,
                crate::candidates::MAX_COSTED_CANDIDATES,
                stage,
            )
            .unwrap()
        })
        .collect()
}

/// What an answer says about its suggestions, without the counters the stage changes.
fn ranked(answer: &super::SuggestAnswer) -> Value {
    let group = &answer.results[0];
    json!({
        "suggestions": serde_json::to_value(&group.suggestions).unwrap(),
        "complete": group.complete,
        "stopReason": serde_json::to_value(group.stop_reason).unwrap(),
        "tried": group.candidates_tried,
    })
}

#[test]
fn the_template_stage_leaves_every_ranked_suggestion_as_it_was_and_screens_out_more() {
    let off_session = session(false);
    let on_session = session(true);
    let off = answers(&off_session, false);
    let on = answers(&on_session, true);
    let mut found = 0;
    for (off, on) in off.iter().zip(&on) {
        assert_eq!(off.screen, Some(ScreenState::Used));
        assert_eq!(ranked(off), ranked(on), "{}", off.word);
        found += off.results[0].suggestions.len();
    }
    assert!(found > 0, "the words have suggestions to lose");
    let out = |all: &[super::SuggestAnswer]| -> (u64, u64) {
        all.iter().fold((0, 0), |(s, v), a| {
            (s + a.results[0].screened_out, v + a.results[0].verified)
        })
    };
    let ((off_out, off_verified), (on_out, on_verified)) = (out(&off), out(&on));
    assert!(
        on_out > off_out,
        "the stage screens out {on_out} vs {off_out}"
    );
    assert!(
        on_verified < off_verified,
        "and the parser verifies {on_verified} vs {off_verified}"
    );
    assert_eq!(on_out - off_out, off_verified - on_verified);
}

#[test]
fn the_stage_is_left_out_when_the_plain_screen_is_the_stage() {
    let session = Session::open_hc_xml(GRAMMAR, EngineConfig::cli()).unwrap();
    session.use_template_stage();
    session
        .screen(&pg_cascade::Interrupt::never())
        .expect("the staged screen builds");
    assert!(session.stage_screen().is_none());
    assert!(session.stage_screen().is_none());
}

#[test]
fn a_session_with_no_stage_that_binds_has_none() {
    let plain = include_str!("../../tests/data/screen-guess-roots-grammar.xml");
    let session = Session::open_hc_xml(plain, EngineConfig::cli()).unwrap();
    session.prebuild_screen();
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    // with no template to stage the prebuilt stage is never reported
    for _ in 0..200 {
        assert!(session.stage_screen().is_none());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn only_a_prebuild_builds_the_stage_and_the_screen_op_never_sees_it() {
    let session = Session::open_hc_xml(GRAMMAR, EngineConfig::cli()).unwrap();
    let plain = session
        .screen(&pg_cascade::Interrupt::never())
        .expect("the screen builds");
    // `--template-stage` is off: the shared plain screen carries no stage, and asking for the stage starts nothing
    assert!(*plain.template_stage() != crate::screen::StageStatus::Built);
    for _ in 0..100 {
        assert!(session.stage_screen().is_none());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
