//! A grammar with a lexical-pattern root screens with guessing off, and keeps every guessed word out of `no` with guessing on.

use std::sync::Arc;

use pg_grammar::model::Grammar;
use pg_parse::{Morpher, ParseOptions};

use super::{BuildLimits, ScreenSession, Verdict, Word};

const PATTERN_GRAMMAR: &str = include_str!("../../tests/data/screen-guess-pattern-grammar.xml");

const PROBE: [&str; 14] = [
    "ga", "gad", "gag", "dad", "ddd", "gagd", "a", "da", "agd", "gaga", "ag", "d", "gagad", "dd",
];

fn grammar(guess_roots: bool) -> Arc<Grammar> {
    let mut g = pg_grammar::load(PATTERN_GRAMMAR).expect("the fixture grammar loads");
    g.guess_roots = guess_roots;
    Arc::new(g)
}

fn parses(g: &Arc<Grammar>, word: &str, guess: bool) -> bool {
    let morpher = Morpher::new(Arc::clone(g), usize::MAX);
    let opts = ParseOptions::default().with_guess_root(guess);
    !morpher.parse_word_opts(word, &opts).analyses.is_empty()
}

fn verdicts(session: &ScreenSession) -> Vec<Verdict> {
    let words: Vec<Word> = PROBE
        .iter()
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: (*w).to_string(),
            count: 1,
        })
        .collect();
    let mut out = Vec::new();
    session
        .run(
            &words,
            &[],
            1,
            None,
            |_| false,
            |row| {
                out.push(row.outcome);
                Ok(())
            },
        )
        .unwrap();
    out
}

fn build(g: &Arc<Grammar>, guess: Option<bool>) -> ScreenSession {
    ScreenSession::build_within(
        Arc::clone(g),
        BuildLimits {
            guess,
            ..BuildLimits::default()
        },
    )
    .expect("an uninterrupted build")
}

#[test]
fn a_pattern_root_grammar_builds_a_screen_and_rejects_guess_only_words_with_guessing_off() {
    let g = grammar(false);
    let session = build(&g, None);
    assert!(session.refusal().is_none(), "a pattern root is not refused");
    assert!(!session.guess_overlay);
    let mut guess_only_no = 0;
    for (word, verdict) in PROBE.iter().zip(verdicts(&session)) {
        if parses(&g, word, false) {
            assert_ne!(
                verdict,
                Verdict::No,
                "{word}: HC parses it with guessing off"
            );
        } else if verdict == Verdict::No && parses(&g, word, true) {
            guess_only_no += 1;
        }
    }
    assert!(
        guess_only_no > 0,
        "a word that only a guessed root parses is a no when roots are not guessed"
    );
}

#[test]
fn a_pattern_root_grammar_never_says_no_to_a_guessed_word_with_guessing_on() {
    let g = grammar(false);
    for session in [build(&g, Some(true)), build(&grammar(true), None)] {
        assert!(session.refusal().is_none());
        assert!(session.guess_overlay, "the guessed-root overlay is kept");
        let mut guess_only = 0;
        for (word, verdict) in PROBE.iter().zip(verdicts(&session)) {
            if parses(&g, word, true) {
                assert_ne!(
                    verdict,
                    Verdict::No,
                    "{word}: HC parses it with guessing on"
                );
                guess_only += usize::from(!parses(&g, word, false));
            }
        }
        assert!(guess_only > 0, "control: some word parses only by guessing");
    }
}

#[test]
fn the_session_setting_overrides_the_grammars_guess_roots() {
    let off = build(&grammar(true), Some(false));
    assert!(!off.guess_overlay);
    let on = build(&grammar(false), Some(true));
    assert!(on.guess_overlay);
    assert!(off.refusal().is_none() && on.refusal().is_none());
}
