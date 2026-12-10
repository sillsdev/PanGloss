//! The ball seam driven as `suggest` will: one call per word, compared with screening every candidate on its own.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use pg_cascade::screen::ScreenCaps;
use pg_cascade::QueryCaps;
use pg_grammar::chardef::CharDefKind;
use pg_grammar::model::Grammar;

use super::ball::Survivors;
use super::{ScreenSession, Verdict, Word};
use crate::bounds::{Bounds, CancelToken};
use crate::candidates::{edit1, lower_nfd, units, Alphabet};

const ROOTS_GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

fn grammar() -> Grammar {
    pg_grammar::load(ROOTS_GRAMMAR).expect("the fixture grammar loads")
}

fn alphabet_of(g: &Grammar) -> Alphabet {
    let mut entries: Vec<&str> = Vec::new();
    for table in &g.char_tables {
        for (_, def) in table.iter() {
            if def.kind() == CharDefKind::Segment {
                entries.extend(def.representations_nfd().iter().map(String::as_str));
            }
        }
    }
    Alphabet::new(entries)
}

/// Every candidate of the ball by the string generator, `edit1` applied `k` times, without the empty word.
fn generated(word: &str, k: u8, alphabet: &Alphabet) -> BTreeSet<String> {
    let mut all: BTreeSet<String> = BTreeSet::from([lower_nfd(word)]);
    for _ in 0..k {
        let more: Vec<String> = all
            .iter()
            .flat_map(|w| edit1(&units(w), alphabet))
            .collect();
        all.extend(more);
    }
    all.remove("");
    all
}

/// The candidates the per-candidate screen does not answer `no` for.
fn kept_one_by_one(session: &ScreenSession, candidates: &BTreeSet<String>) -> BTreeSet<String> {
    let list: Vec<Word> = candidates
        .iter()
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: w.clone(),
            count: 1,
        })
        .collect();
    let all: Vec<&String> = candidates.iter().collect();
    let mut kept = BTreeSet::new();
    session
        .run(
            &list,
            &[],
            1,
            None,
            |_| false,
            |row| {
                if row.outcome == Verdict::Yes {
                    kept.insert(all[row.index].clone());
                }
                Ok(())
            },
        )
        .unwrap();
    kept
}

#[test]
fn the_ball_survivors_are_the_candidates_the_screen_answers_yes_for() {
    let g = grammar();
    let alphabet = alphabet_of(&g);
    let session = ScreenSession::build(Arc::new(g), false);
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let mut nonempty = 0;
    for word in ["kat", "tak", "kakat", "tat", "ak", "kata"] {
        for k in 1..=2u8 {
            let found = session.survivors(word, k, &alphabet, &bounds, Duration::from_secs(60));
            let Survivors::Words(found) = found else {
                panic!("an uncapped ball is decided: {word} k={k} {found:?}");
            };
            assert!(found.outside_alphabet.is_empty());
            let want = kept_one_by_one(&session, &generated(word, k, &alphabet));
            let got: BTreeSet<String> = found.words.into_iter().collect();
            assert_eq!(got, want, "{word} k={k}");
            nonempty += usize::from(!want.is_empty());
        }
    }
    assert!(nonempty > 4, "the fixture accepted nothing in any ball");
}

#[test]
fn a_cap_is_undecided_for_the_whole_ball_and_a_refusal_carries_its_code() {
    let g = Arc::new(grammar());
    let alphabet = alphabet_of(&g);
    let caps = ScreenCaps {
        max_steps: 5,
        ..ScreenCaps::default()
    };
    let capped = ScreenSession::build_capped(Arc::clone(&g), false, caps, QueryCaps::default());
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let wait = Duration::from_secs(60);
    match capped.survivors("kat", 2, &alphabet, &bounds, wait) {
        Survivors::Undecided(code) => assert!(code.starts_with("budget.screen-"), "{code}"),
        other => panic!("a capped ball must be undecided: {other:?}"),
    }
    let refused = ScreenSession::build(g, true);
    assert_eq!(
        refused.survivors("kat", 1, &alphabet, &bounds, wait),
        Survivors::Undecided("construct.guess-roots".to_string())
    );
}

#[test]
fn a_cancel_stops_the_run() {
    let g = grammar();
    let alphabet = alphabet_of(&g);
    let session = ScreenSession::build(Arc::new(g), false);
    let cancel = CancelToken::new();
    cancel.cancel();
    let bounds = Bounds::unbounded(&cancel);
    assert_eq!(
        session.survivors("kat", 2, &alphabet, &bounds, Duration::from_secs(60)),
        Survivors::Stopped
    );
}
