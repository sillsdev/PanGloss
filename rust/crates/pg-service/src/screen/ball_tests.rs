//! The ball seam driven as `suggest` will: one call per word, compared with screening every candidate on its own.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use pg_cascade::screen::ScreenCaps;
use pg_cascade::QueryCaps;
use pg_grammar::chardef::CharDefKind;
use pg_grammar::model::Grammar;

use super::ball::{Ball, Survivors, Undecided};
use super::{ScreenSession, Verdict, Word};
use crate::bounds::{Bounds, CancelToken};
use crate::candidates::{edit1, lower_nfd, units, Alphabet};

const ROOTS_GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

const PATTERN_GRAMMAR: &str = include_str!("../../tests/data/screen-refused-pattern-grammar.xml");

fn grammar() -> Grammar {
    pg_grammar::load(ROOTS_GRAMMAR).expect("the fixture grammar loads")
}

/// The fixture with two more segments: `a` with an acute accent, and `ŋ`.
fn grammar_with_marks() -> Grammar {
    let extra = "<SegmentDefinition id=\"segAcute\"><Representations><Representation>a\u{301}</Representation></Representations>\n          <FeatureValue feature=\"seg6\" symbolValues=\"idA\" /></SegmentDefinition>\n        <SegmentDefinition id=\"segEng\"><Representations><Representation>\u{14b}</Representation></Representations>\n          <FeatureValue feature=\"seg6\" symbolValues=\"idK\" /></SegmentDefinition>\n      </SegmentDefinitions>";
    let xml = ROOTS_GRAMMAR.replacen("</SegmentDefinitions>", extra, 1);
    pg_grammar::load(&xml).expect("the grammar with marks loads")
}

fn alphabet_of(g: &Grammar) -> Alphabet {
    alphabet_with(g, [])
}

/// The grammar's alphabet plus units a form of the grammar would attest.
fn alphabet_with<'a>(g: &'a Grammar, attested: impl IntoIterator<Item = &'a str>) -> Alphabet {
    let mut entries: Vec<&str> = Vec::new();
    for table in &g.char_tables {
        for (_, def) in table.iter() {
            if def.kind() == CharDefKind::Segment {
                entries.extend(def.representations_nfd().iter().map(String::as_str));
            }
        }
    }
    Alphabet::with_attested(entries, attested)
}

/// Every candidate of the ball by the string generator, `edit1` applied `k` times, without the empty word.
fn generated(word: &str, k: u8, alphabet: &Alphabet) -> BTreeSet<String> {
    let mut all: BTreeSet<String> = BTreeSet::from([lower_nfd(word, None)]);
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
    let session = ScreenSession::build(Arc::new(g));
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
    let capped = ScreenSession::build_capped(Arc::clone(&g), caps, QueryCaps::default());
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let wait = Duration::from_secs(60);
    match capped.survivors("kat", 2, &alphabet, &bounds, wait) {
        Survivors::Undecided(code) => assert!(code.starts_with("budget.screen-"), "{code}"),
        other => panic!("a capped ball must be undecided: {other:?}"),
    }
    assert!(matches!(
        capped.ball_filter("kat", 2, &alphabet, &bounds, wait),
        Ball::Undecided(Undecided::Capped)
    ));
    assert!(matches!(
        capped.ball_filter("qq", 1, &alphabet, &bounds, wait),
        Ball::Undecided(Undecided::OffAlphabet)
    ));
    // a grammar the build refuses, never answered as a ball
    let pattern = pg_grammar::load(PATTERN_GRAMMAR).expect("the refused fixture loads");
    let refused = ScreenSession::build(Arc::new(pattern));
    assert_eq!(
        refused.survivors("kat", 1, &alphabet, &bounds, wait),
        Survivors::Undecided("construct.several-character-tables".to_string())
    );
}

#[test]
fn a_cancel_stops_the_run() {
    let g = grammar();
    let alphabet = alphabet_of(&g);
    let session = ScreenSession::build(Arc::new(g));
    let cancel = CancelToken::new();
    cancel.cancel();
    let bounds = Bounds::unbounded(&cancel);
    assert_eq!(
        session.survivors("kat", 2, &alphabet, &bounds, Duration::from_secs(60)),
        Survivors::Stopped
    );
}

fn assert_ball_equals_one_by_one(
    session: &ScreenSession,
    alphabet: &Alphabet,
    words: &[&str],
) -> usize {
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let mut nonempty = 0;
    for word in words {
        for k in 1..=2u8 {
            let found = session.survivors(word, k, alphabet, &bounds, Duration::from_secs(120));
            let Survivors::Words(found) = found else {
                panic!("an uncapped ball is decided: {word} k={k} {found:?}");
            };
            let want = kept_one_by_one(session, &generated(word, k, alphabet));
            let got: BTreeSet<String> = found.words.into_iter().collect();
            assert_eq!(got, want, "{word:?} k={k}");
            nonempty += usize::from(!want.is_empty());
        }
    }
    nonempty
}

#[test]
fn survivors_equal_one_by_one_with_accents_and_nfd_sequences() {
    let g = grammar_with_marks();
    let alphabet = alphabet_of(&g);
    assert!(alphabet.unit_list().iter().any(|u| u == "a\u{301}"));
    let session = ScreenSession::build(Arc::new(g));
    // typed in NFC and NFD, with the accent on a base the grammar has and one it lacks
    let words = [
        "k\u{e1}t",
        "ka\u{301}t",
        "t\u{e1}k\u{e1}",
        "ka\u{14b}",
        "\u{14b}ak",
        "AK",
    ];
    let nonempty = assert_ball_equals_one_by_one(&session, &alphabet, &words);
    assert!(nonempty > 3, "the fixture accepted nothing in any ball");
}

#[test]
fn units_outside_the_grammar_are_reported_and_a_word_with_one_is_undecided() {
    let alphabet = alphabet_of(&grammar());
    let session = ScreenSession::build(Arc::new(grammar()));
    let mut entries: Vec<String> = alphabet.unit_list().to_vec();
    entries.extend(["\u{14b}".to_string(), "e\u{301}".to_string()]);
    let alphabet = Alphabet::new(entries.iter().map(String::as_str));
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let wait = Duration::from_secs(120);
    let Survivors::Words(found) = session.survivors("kat", 2, &alphabet, &bounds, wait) else {
        panic!("a word inside the grammar is decided");
    };
    assert_eq!(
        found.outside_alphabet,
        vec!["e\u{301}".to_string(), "\u{14b}".to_string()]
    );
    assert!(found
        .words
        .iter()
        .all(|w| w.chars().all(|c| "atk".contains(c))));
    // One off-alphabet unit within edit budget 1 is decided and matches per-candidate screening.
    let Survivors::Words(off1) = session.survivors("ka\u{14b}", 1, &alphabet, &bounds, wait) else {
        panic!("one off-alphabet unit at edits=1 is decided");
    };
    let want = kept_one_by_one(&session, &generated("ka\u{14b}", 1, &alphabet));
    let got: BTreeSet<String> = off1.words.into_iter().collect();
    assert_eq!(got, want);
    // Two off-alphabet units at edits=1 exceed the budget and stay undecided.
    assert_eq!(
        session.survivors("k\u{14b}\u{14b}", 1, &alphabet, &bounds, wait),
        Survivors::Undecided("construct.unknown-character".to_string())
    );
}

#[test]
fn the_ball_agrees_with_the_string_path_over_a_letter_plus_mark_unit() {
    // `t` with an acute is attested by a form only; its pieces are alphabet characters, so the ball can use it.
    let g = grammar_with_marks();
    let alphabet = alphabet_with(&g, ["t\u{301}"]);
    assert!(alphabet.unit_list().iter().any(|u| u == "t\u{301}"));
    let session = ScreenSession::build(Arc::new(g));
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    for word in ["kat", "ka\u{301}t", "tak"] {
        let found = session.survivors(word, 1, &alphabet, &bounds, Duration::from_secs(60));
        let Survivors::Words(found) = found else {
            panic!("an uncapped ball is decided: {word} {found:?}");
        };
        assert!(found.outside_alphabet.is_empty());
        let want = kept_one_by_one(&session, &generated(word, 1, &alphabet));
        let got: BTreeSet<String> = found.words.into_iter().collect();
        assert_eq!(got, want, "{word}");
    }
}

#[test]
fn the_ball_keeps_a_word_one_unit_that_carries_its_own_mark_away() {
    // A final pulli is attested only by the root, and U+0B94 is two pieces; each is one substitution that the string path makes.
    let g = Arc::new(pg_grammar::load(include_str!("../../tests/data/suggest-marks.xml")).unwrap());
    let session = crate::Session::open(
        g,
        crate::GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        pg_parse::EngineConfig::cli(),
        crate::LoadReport::default(),
    );
    let alphabet = crate::ops::suggest::alphabet_of(&session);
    let screen = session.screen(&pg_cascade::Interrupt::never()).unwrap();
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    for (typo, intended) in [
        (
            "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}",
            "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}\u{bcd}",
        ),
        ("\u{b92}\u{baa}", "\u{b92}\u{bd7}\u{baa}"),
    ] {
        let found = screen.survivors(typo, 1, &alphabet, &bounds, Duration::from_secs(60));
        let Survivors::Words(found) = found else {
            panic!("an uncapped ball is decided: {typo:?} {found:?}");
        };
        assert!(
            found.words.iter().any(|w| w == intended),
            "{typo:?} ball lost {intended:?}: {:?}",
            found.words
        );
    }
}

#[test]
fn ball_filter_with_detail_reports_phase_codes() {
    use super::ball::{BallCapKind, BallDetail, BallPhaseCode};

    assert_eq!(
        BallDetail {
            phase: BallPhaseCode::Build,
            cap: Some(BallCapKind::Bytes),
        }
        .limit_code(),
        "ball_capped_build_bytes"
    );
    assert_eq!(
        BallDetail {
            phase: BallPhaseCode::Build,
            cap: None,
        }
        .limit_code(),
        "ball_stopped_build"
    );
    assert_eq!(
        BallDetail {
            phase: BallPhaseCode::Load,
            cap: Some(BallCapKind::Steps),
        }
        .limit_code(),
        "ball_capped_load_steps"
    );
    assert_eq!(
        BallDetail {
            phase: BallPhaseCode::Backward,
            cap: Some(BallCapKind::States),
        }
        .limit_code(),
        "ball_capped_backward_states"
    );
    assert_eq!(
        BallDetail {
            phase: BallPhaseCode::BackwardDet,
            cap: Some(BallCapKind::Bytes),
        }
        .limit_code(),
        "ball_capped_backward_det_bytes"
    );
    assert_eq!(
        BallDetail {
            phase: BallPhaseCode::Forward,
            cap: Some(BallCapKind::Steps),
        }
        .limit_code(),
        "ball_capped_forward_steps"
    );
    assert_eq!(
        BallDetail {
            phase: BallPhaseCode::ForwardDet,
            cap: None,
        }
        .limit_code(),
        "ball_stopped_forward_det"
    );
    assert_eq!(
        BallDetail {
            phase: BallPhaseCode::Strings,
            cap: Some(BallCapKind::Survivors),
        }
        .limit_code(),
        "ball_capped_strings"
    );
    assert_eq!(
        BallDetail {
            phase: BallPhaseCode::Strings,
            cap: None,
        }
        .limit_code(),
        "ball_stopped_strings"
    );

    let g = Arc::new(grammar());
    let alphabet = alphabet_of(&g);
    let caps = ScreenCaps {
        max_steps: 5,
        ..ScreenCaps::default()
    };
    let capped = ScreenSession::build_capped(g, caps, QueryCaps::default());
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let base = super::SuppliedOverlay::None;
    let (ball, detail) = capped.ball_filter_with_detail(
        "kat",
        2,
        &alphabet,
        &bounds,
        Duration::from_secs(60),
        &base,
    );
    assert!(matches!(ball, Ball::Undecided(Undecided::Capped)));
    let detail = detail.expect("capped ball must report detail");
    assert!(
        detail.limit_code().starts_with("ball_capped_"),
        "{detail:?}"
    );

    let (off_ball, off_detail) =
        capped.ball_filter_with_detail("qq", 1, &alphabet, &bounds, Duration::from_secs(60), &base);
    assert!(matches!(off_ball, Ball::Undecided(Undecided::OffAlphabet)));
    assert_eq!(off_detail, None);
}

#[test]
fn surface_nfa_forward_step_cap_and_exhaustive_phase_mapping() {
    use pg_cascade::screen::SurfaceBallPhase;

    use super::ball::{surface_stop_detail, BallCapKind, BallDetail, BallPhaseCode};

    assert_eq!(
        surface_stop_detail(Some(SurfaceBallPhase::Forward), true),
        Some(BallDetail {
            phase: BallPhaseCode::Forward,
            cap: Some(BallCapKind::States),
        })
    );
    assert_eq!(
        surface_stop_detail(Some(SurfaceBallPhase::Strings), true),
        Some(BallDetail {
            phase: BallPhaseCode::Strings,
            cap: Some(BallCapKind::Survivors),
        })
    );
    assert_eq!(surface_stop_detail(None, true), None);
    assert_eq!(
        surface_stop_detail(Some(SurfaceBallPhase::Forward), false),
        Some(BallDetail {
            phase: BallPhaseCode::Forward,
            cap: None,
        })
    );
    assert_eq!(
        surface_stop_detail(Some(SurfaceBallPhase::Strings), false),
        Some(BallDetail {
            phase: BallPhaseCode::Strings,
            cap: None,
        })
    );
    assert_eq!(surface_stop_detail(None, false), None);

    let g = Arc::new(grammar());
    let alphabet = alphabet_of(&g);
    let caps = ScreenCaps {
        max_steps: 5,
        ..ScreenCaps::default()
    };
    let capped = ScreenSession::build_capped(g, caps, QueryCaps::default());
    let has_nfa = match &capped.answerer {
        super::Answerer::Screen(screen) => screen.lock().unwrap().has_surface_nfa(),
        _ => false,
    };
    assert!(has_nfa, "fixture grammar should run on Tier-1 SurfaceNfa");
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let base = super::SuppliedOverlay::None;
    let (ball, detail) = capped.ball_filter_with_detail(
        "kat",
        2,
        &alphabet,
        &bounds,
        Duration::from_secs(60),
        &base,
    );
    assert!(matches!(ball, Ball::Undecided(Undecided::Capped)));
    assert_eq!(
        detail,
        Some(BallDetail {
            phase: BallPhaseCode::Forward,
            cap: Some(BallCapKind::Steps),
        })
    );
}

#[test]
fn off_alphabet_query_chars_within_budget_match_one_by_one_without_off_alphabet_refusal() {
    let g = grammar();
    let alphabet = alphabet_of(&g);
    let session = ScreenSession::build(Arc::new(g));
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let wait = Duration::from_secs(60);
    let base = super::SuppliedOverlay::None;

    // Cover substitution (d=1, d=2), deletion (d=1), insertion+substitution (d=2), and >budget.
    for (typo, k) in [
        ("kaq", 1u8),
        ("kaq", 2u8),
        ("kqx", 2u8),
        ("katq", 1u8),
        ("kq", 2u8),
        ("qkat", 1u8),
    ] {
        let (ball, detail) =
            session.ball_filter_with_detail(typo, k, &alphabet, &bounds, wait, &base);
        let Ball::Filter(filter) = ball else {
            panic!("expected Filter for {typo:?} k={k}, got {ball:?}");
        };
        assert_eq!(detail, None);
        let want = kept_one_by_one(&session, &generated(typo, k, &alphabet));
        let got: BTreeSet<String> = filter.words().map(str::to_string).collect();
        assert_eq!(got, want, "{typo:?} k={k}");
    }

    // Specific typo forms against the fixture grammar's accepted words.
    let accepted: BTreeSet<String> = kept_one_by_one(
        &session,
        &BTreeSet::from(["kat".to_string(), "tak".to_string(), "kata".to_string()]),
    );
    assert!(
        !accepted.is_empty(),
        "fixture must accept at least one word"
    );
    for target in &accepted {
        let chars: Vec<char> = target.chars().collect();
        // Substitute last char with off-alphabet `q` (d=1).
        let mut sub1: String = chars[..chars.len() - 1].iter().collect();
        sub1.push('q');
        // Append off-alphabet `q` (d=1 deletion).
        let del1 = format!("{target}q");
        let (Ball::Filter(f_sub1), _) =
            session.ball_filter_with_detail(&sub1, 1, &alphabet, &bounds, wait, &base)
        else {
            panic!("sub1 {sub1:?} must return Filter");
        };
        assert!(
            f_sub1.words().any(|w| w == target),
            "sub1 {sub1:?} missed {target:?}"
        );
        let (Ball::Filter(f_del1), _) =
            session.ball_filter_with_detail(&del1, 1, &alphabet, &bounds, wait, &base)
        else {
            panic!("del1 {del1:?} must return Filter");
        };
        assert!(
            f_del1.words().any(|w| w == target),
            "del1 {del1:?} missed {target:?}"
        );
        if chars.len() >= 3 {
            // Substitute two chars with off-alphabet `q`, `x` (d=2).
            let mut sub2 = chars.clone();
            sub2[0] = 'q';
            sub2[chars.len() - 1] = 'x';
            let sub2: String = sub2.into_iter().collect();
            let (Ball::Filter(f_sub2), _) =
                session.ball_filter_with_detail(&sub2, 2, &alphabet, &bounds, wait, &base)
            else {
                panic!("sub2 {sub2:?} must return Filter");
            };
            assert!(
                f_sub2.words().any(|w| w == target),
                "sub2 {sub2:?} missed {target:?}"
            );
            // Drop one char and replace another with `q` (d=2 insertion + substitution).
            let mut ins_sub = chars[..chars.len() - 1].to_vec();
            ins_sub[0] = 'q';
            let ins_sub: String = ins_sub.into_iter().collect();
            let (Ball::Filter(f_is), _) =
                session.ball_filter_with_detail(&ins_sub, 2, &alphabet, &bounds, wait, &base)
            else {
                panic!("ins_sub {ins_sub:?} must return Filter");
            };
            assert!(
                f_is.words().any(|w| w == target),
                "ins_sub {ins_sub:?} missed {target:?}"
            );
        }
    }

    assert!(matches!(
        session.ball_filter("qqq", 2, &alphabet, &bounds, wait),
        Ball::Undecided(Undecided::OffAlphabet)
    ));
}

#[test]
fn tier1_costed_ball_uses_surface_best_first_with_exact_costs_and_stops() {
    use super::ball::CostedBallOutcome;
    use crate::cost_table::{CostTableWire, UNIT};
    use crate::ops::suggest_ball_cost::{
        is_exact_d2_table, BestFirstBallRequest, MAX_BEST_FIRST_POPS,
    };

    // Multi-word grammar over {a, t, k} that compiles to a Tier-1 SurfaceNfa.
    let xml = ROOTS_GRAMMAR.replacen(
        "</LexicalEntries>",
        "<LexicalEntry id=\"le2\" partOfSpeech=\"n\"><Allomorphs><Allomorph id=\"al2\"><PhoneticShape>tak</PhoneticShape></Allomorph></Allomorphs><Gloss>g2</Gloss></LexicalEntry>\n          <LexicalEntry id=\"le3\" partOfSpeech=\"n\"><Allomorphs><Allomorph id=\"al3\"><PhoneticShape>tat</PhoneticShape></Allomorph></Allomorphs><Gloss>g3</Gloss></LexicalEntry>\n          <LexicalEntry id=\"le4\" partOfSpeech=\"n\"><Allomorphs><Allomorph id=\"al4\"><PhoneticShape>aka</PhoneticShape></Allomorph></Allomorphs><Gloss>g4</Gloss></LexicalEntry>\n        </LexicalEntries>",
        1,
    );
    let g = pg_grammar::load(&xml).expect("grammar loads");
    let alphabet = alphabet_of(&g);
    let session = ScreenSession::build(Arc::new(g));
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let wait = Duration::from_secs(10);
    let base = super::SuppliedOverlay::None;

    let wire: CostTableWire = serde_json::from_value(serde_json::json!({
        "schema": "pangloss.costTable",
        "schemaVersion": 1,
        "id": "tier1-bf",
        "version": "1",
        "source": "user",
        "defaultCosts": { "sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 0.8 },
        "sub": { "t": { "k": 0.7 } }
    }))
    .unwrap();
    let table = wire.compiled().unwrap();
    assert!(is_exact_d2_table(&table, &alphabet, "kat"));

    let req = BestFirstBallRequest {
        table: &table,
        max_cost: 2 * UNIT,
        max_results: 32,
        max_pops: MAX_BEST_FIRST_POPS,
        exact_d2: true,
        prefer_best_first: true,
    };
    let (outcome, detail) =
        session.ball_costed_with_detail("kat", 2, &alphabet, &bounds, wait, &base, &req);
    assert_eq!(detail, None);
    let CostedBallOutcome::BestFirst(bf) = outcome else {
        panic!("expected BestFirst on Tier-1 SurfaceNfa, got {outcome:?}");
    };
    assert!(!bf.capped_results);
    // "kat" (0), "tat" (sub k->t = 0.7), "tak" (sub k->t = 0.7 + sub t->k = 1.0 = 1.7), "aka" (trans k,a = 0.8 + sub t->a = 1.0 = 1.8).
    assert_eq!(
        bf.words,
        vec![
            ("kat".to_string(), 0),
            ("tat".to_string(), (UNIT * 7) / 10),
            ("tak".to_string(), (UNIT * 17) / 10),
            ("aka".to_string(), (UNIT * 18) / 10),
        ]
    );

    // Top-2 truncation returns BestFirst with capped_results=true and exact prefix.
    let top2_req = BestFirstBallRequest {
        max_results: 2,
        ..req
    };
    let (top2_out, _) =
        session.ball_costed_with_detail("kat", 2, &alphabet, &bounds, wait, &base, &top2_req);
    let CostedBallOutcome::BestFirst(top2) = top2_out else {
        panic!("expected BestFirst top2, got {top2_out:?}");
    };
    assert!(top2.capped_results);
    assert_eq!(
        top2.words,
        vec![("kat".to_string(), 0), ("tat".to_string(), (UNIT * 7) / 10)]
    );

    // Zero pops falls through cleanly to the eager ball filter path.
    let fallback_req = BestFirstBallRequest { max_pops: 0, ..req };
    let (fb_out, _) =
        session.ball_costed_with_detail("kat", 2, &alphabet, &bounds, wait, &base, &fallback_req);
    assert!(matches!(fb_out, CostedBallOutcome::Filter(_)));

    // Cancelled token returns Stopped cleanly.
    let cancelled = CancelToken::new();
    cancelled.cancel();
    let cancel_bounds = Bounds::unbounded(&cancelled);
    let (stop_out, _) =
        session.ball_costed_with_detail("kat", 2, &alphabet, &cancel_bounds, wait, &base, &req);
    assert!(matches!(stop_out, CostedBallOutcome::Stopped));
}
