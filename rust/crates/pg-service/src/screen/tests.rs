use std::sync::Arc;

use pg_cascade::screen::ScreenCaps;
use pg_cascade::QueryCaps;
use pg_foma::cascade_intersect::query::{resolve, QueryObject, QuerySpec, ResolvedQuery};
use pg_grammar::model::Grammar;
use pg_parse::{Morpher, ParseOptions};

use super::query_run::{run_queries, Cell, Reasons, CELLS_BUDGET};
use super::{BuildLimits, ScreenSession, Verdict, Word};

const ROOTS_GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");
const PATTERN_GRAMMAR: &str = include_str!("../../tests/data/screen-guess-pattern-grammar.xml");

fn grammar(xml: &str) -> Grammar {
    pg_grammar::load(xml).expect("the fixture grammar loads")
}

fn words(list: &[&str]) -> Vec<Word> {
    list.iter()
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: (*w).to_string(),
            count: 1,
        })
        .collect()
}

/// The outcome and reason of each word, from one run.
fn answers(session: &ScreenSession, list: &[&str]) -> Vec<(Verdict, Option<String>)> {
    let mut out = Vec::new();
    session
        .run(
            &words(list),
            &[],
            1,
            None,
            |_| false,
            |row| {
                out.push((row.outcome, row.reason));
                Ok(())
            },
        )
        .unwrap();
    out
}

#[test]
fn construct_codes_are_slugs() {
    assert_eq!(
        super::construct_code("phonology rules"),
        "construct.phonology-rules"
    );
    assert_eq!(
        super::construct_code("class Modify without feature lanes"),
        "construct.class-modify-without-feature-lanes"
    );
}

#[test]
fn a_grammar_that_guesses_roots_is_undecided_for_every_wordform_never_no() {
    let g = Arc::new(grammar(ROOTS_GRAMMAR));
    assert!(!g.guess_roots, "HC XML cannot guess roots");
    let session = ScreenSession::build(Arc::clone(&g), true);
    let refusal = session.refusal().expect("guess roots refuses");
    assert_eq!(refusal.code, "construct.guess-roots");
    let build = session.build_json();
    assert_eq!(build["status"], "refused");
    assert_eq!(build["reason"], "construct.guess-roots");
    for (verdict, reason) in answers(&session, &["kat", "zzz", "tak"]) {
        assert_eq!(
            (verdict, reason.as_deref()),
            (Verdict::Undecided, Some("construct.guess-roots"))
        );
    }
}

#[test]
fn guess_false_lets_a_guess_roots_grammar_build() {
    let g = Arc::new(grammar(ROOTS_GRAMMAR));
    assert!(ScreenSession::build(Arc::clone(&g), true)
        .refusal()
        .is_some());
    let session = ScreenSession::build(g, false);
    assert!(session.refusal().is_none());
    assert_eq!(session.build_json()["status"], "built");
}

/// A GuessRoots-on project with a lexical pattern: with guessing on HC parses `gad` through a guessed root and the screen is refused; with guessing off the screen builds, and every `no` is a word HC parses to nothing with guessing off (#734).
#[test]
fn a_no_under_guess_false_is_never_a_word_hc_parses_with_guessing_off() {
    let mut g = grammar(PATTERN_GRAMMAR);
    g.guess_roots = true;
    let g = Arc::new(g);
    let guessing = Morpher::new(Arc::clone(&g), usize::MAX);
    assert!(!guessing.lexical_patterns().is_empty());
    let probe = ["ga", "gad", "gag", "dad", "ddd", "gagd", "a", "da", "agd"];
    let guessed: Vec<&str> = probe
        .iter()
        .copied()
        .filter(|w| {
            !guessing
                .parse_word_opts(w, &guessing.project_parse_options())
                .analyses
                .is_empty()
        })
        .collect();
    let off_opts = ParseOptions::default().with_guess_root(false);
    let only_guessed: Vec<&str> = guessed
        .iter()
        .copied()
        .filter(|w| guessing.parse_word_opts(w, &off_opts).analyses.is_empty())
        .collect();
    assert!(
        !only_guessed.is_empty(),
        "control: some word parses only through a guessed root"
    );
    assert!(ScreenSession::build(Arc::clone(&g), true)
        .refusal()
        .is_some());
    // the cascade has no node for a lexical-pattern root, so such a grammar is refused (undecided, never no) even with guessing off
    let refused = ScreenSession::build(Arc::clone(&g), false);
    assert_eq!(
        refused.refusal().expect("a pattern root is refused").code,
        "construct.root-natural-class-node"
    );

    // without a pattern guessing finds nothing, so the guess-roots project screens with guessing off and a no is a word HC rejects with guessing on or off
    let mut g = grammar(ROOTS_GRAMMAR);
    g.guess_roots = true;
    let g = Arc::new(g);
    let session = ScreenSession::build(Arc::clone(&g), false);
    assert!(session.refusal().is_none());
    let off = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_guess(Some(false))
        .build(Arc::clone(&g));
    let on = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_guess(Some(true))
        .build(Arc::clone(&g));
    let list = ["kat", "tak", "zzz", "ka", "katk", "a"];
    let mut nos = 0;
    for (word, (verdict, _)) in list.iter().zip(answers(&session, &list)) {
        if verdict == Verdict::No {
            nos += 1;
            assert!(
                off.parse_word_opts(word, &off.project_parse_options())
                    .analyses
                    .is_empty(),
                "{word}: screen no, HC parses with guessing off"
            );
            assert!(
                on.parse_word_opts(word, &on.project_parse_options())
                    .analyses
                    .is_empty(),
                "{word}: screen no, HC parses with guessing on"
            );
        }
    }
    assert!(nos > 0, "the screen answered no for some word");
}

#[test]
fn answers_past_the_budget_are_undecided_with_a_code_never_no() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)), false);
    assert!(session.refusal().is_none(), "the grammar builds");
    let spec = |name: &str| QuerySpec {
        name: name.to_string(),
        objects: vec![QueryObject {
            kind: "root".to_string(),
            id: Some("le1".to_string()),
            may_be_absent: false,
        }],
    };
    let specs = vec![spec("a"), spec("b")];
    let phonology = &session.analyzer.as_ref().unwrap().phonology;
    let resolved: Vec<ResolvedQuery> = specs
        .iter()
        .map(|s| resolve(&session.grammar, phonology, s))
        .collect();
    let mut reasons = Reasons::default();
    // room for exactly one query's answers
    let one_query = 2 * std::mem::size_of::<(Cell, Option<u32>)>() as u64;
    let runs = run_queries(
        &session,
        &specs,
        resolved,
        &words(&["kat", "tak"]),
        &mut reasons,
        one_query,
    );
    assert!(runs[0].refusal.is_none());
    assert_eq!(runs[1].refusal.as_deref(), Some(CELLS_BUDGET));
    for row in 0..2 {
        let (cell, reason) = runs[1].cell(row);
        assert_eq!(cell, Cell::Undecided);
        assert_eq!(reasons.code(reason.unwrap()), CELLS_BUDGET);
    }
}

#[test]
fn a_session_answers_the_same_list_the_same_way_each_time_and_counts_each_run_alone() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)), false);
    let list = ["kat", "tak", "zzz", "ka"];
    let run = |session: &ScreenSession| {
        let mut rows = Vec::new();
        let run = session
            .run(
                &words(&list),
                &[],
                1,
                None,
                |_| false,
                |row| {
                    rows.push(serde_json::to_string(&row).unwrap());
                    Ok(())
                },
            )
            .unwrap();
        (rows, run.stats.unwrap())
    };
    let (first, first_stats) = run(&session);
    let (second, second_stats) = run(&session);
    assert_eq!(first, second);
    assert_eq!(
        first_stats, second_stats,
        "the second run starts its counters at zero"
    );
    assert_eq!(
        first_stats.yes + first_stats.no + first_stats.undecided,
        3,
        "the shape-invalid word never reaches the screen"
    );
}

#[test]
fn threads_give_the_rows_and_counters_of_one_thread_in_the_same_order() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)), false);
    let pool = ["kat", "tak", "zzz", "ka", "kat", "kax", "tat"];
    let list: Vec<&str> = (0..300)
        .map(|i| pool[(i * 7 + i / 3) % pool.len()])
        .collect();
    let run = |threads: usize| {
        let mut rows = Vec::new();
        let run = session
            .run(
                &words(&list),
                &[],
                threads,
                None,
                |_| false,
                |row| {
                    rows.push(serde_json::to_string(&row).unwrap());
                    Ok(())
                },
            )
            .unwrap();
        (rows, run.stats.unwrap())
    };
    let (one, one_stats) = run(1);
    for threads in [2, 4, 8] {
        let (many, stats) = run(threads);
        assert_eq!(many, one, "{threads} threads");
        assert_eq!(stats, one_stats, "{threads} threads");
    }
}

#[test]
fn a_run_holds_its_words_to_the_memory_bound_and_the_next_run_is_unbound() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)), false);
    let run = |mem_bytes| {
        let mut out = Vec::new();
        session
            .run(
                &words(&["kat", "tak"]),
                &[],
                1,
                mem_bytes,
                |_| false,
                |row| {
                    out.push(row.reason);
                    Ok(())
                },
            )
            .unwrap();
        out
    };
    let bound = run(Some(1));
    assert!(
        bound
            .iter()
            .all(|reason| reason.as_deref() == Some("budget.screen-bytes")),
        "{bound:?}"
    );
    let free = run(None);
    assert!(
        free.iter()
            .all(|reason| reason.as_deref() != Some("budget.screen-bytes")),
        "{free:?}"
    );
}

#[test]
fn a_stop_after_some_rows_keeps_them_and_ends_the_run() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)), false);
    let emitted = std::cell::Cell::new(0usize);
    let run = session
        .run(
            &words(&["kat", "tak", "zzz", "ka", "kat"]),
            &[],
            1,
            None,
            |_| emitted.get() >= 2,
            |_| {
                emitted.set(emitted.get() + 1);
                Ok(())
            },
        )
        .unwrap();
    assert!(run.stopped);
    assert_eq!(emitted.get(), 2);
}

#[test]
fn a_stop_on_several_threads_ends_the_run_at_the_same_word_as_on_one() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)), false);
    let pool = ["kat", "tak", "zzz", "ka", "kat", "kax", "tat"];
    let list: Vec<&str> = (0..300)
        .map(|i| pool[(i * 5 + i / 3) % pool.len()])
        .collect();
    let run = |threads: usize| {
        let mut rows = Vec::new();
        let emitted = std::cell::Cell::new(0usize);
        let run = session
            .run(
                &words(&list),
                &[],
                threads,
                None,
                |_| emitted.get() >= 100,
                |row| {
                    rows.push(serde_json::to_string(&row).unwrap());
                    emitted.set(rows.len());
                    Ok(())
                },
            )
            .unwrap();
        (rows, run.stopped)
    };
    let (one, one_stopped) = run(1);
    assert!(one_stopped);
    assert_eq!(one.len(), 100);
    for threads in [2, 4] {
        let (many, stopped) = run(threads);
        assert!(stopped, "{threads} threads");
        assert_eq!(many, one, "{threads} threads");
    }
}

fn root_query(name: &str) -> QuerySpec {
    QuerySpec {
        name: name.to_string(),
        objects: vec![QueryObject {
            kind: "root".to_string(),
            id: Some("le1".to_string()),
            may_be_absent: false,
        }],
    }
}

/// The summary's view of one run: the `queries` object, the refused count and `wholeCorpus`, and each row's outcome and reason.
fn queried(
    session: &ScreenSession,
) -> (
    serde_json::Value,
    usize,
    bool,
    Vec<(Verdict, Option<String>)>,
) {
    let mut rows = Vec::new();
    let run = session
        .run(
            &words(&["kat", "tak"]),
            &[root_query("q")],
            1,
            None,
            |_| false,
            |row| {
                rows.push((row.outcome, row.reason));
                Ok(())
            },
        )
        .unwrap();
    (
        run.queries.unwrap(),
        run.queries_refused,
        run.whole_corpus,
        rows,
    )
}

#[test]
fn a_screen_refused_after_a_good_build_is_refused_in_the_summary() {
    let caps = ScreenCaps {
        max_bytes: 1,
        ..ScreenCaps::default()
    };
    let g = Arc::new(grammar(ROOTS_GRAMMAR));
    let session = ScreenSession::build_capped(g, false, caps, QueryCaps::default());
    assert!(session.analyzer.is_some(), "the cascade itself built");
    let build = session.build_json();
    assert_eq!(build["status"], "refused");
    assert_eq!(build["reason"], "budget.screen-bytes");
    assert_eq!(session.refusal().unwrap().code, "budget.screen-bytes");
    let (queries, refused, whole_corpus, rows) = queried(&session);
    assert_eq!(queries["q"]["status"], "refused");
    assert_eq!(queries["q"]["code"], "budget.screen-bytes");
    assert_eq!(refused, 1);
    assert!(whole_corpus);
    for (verdict, reason) in rows {
        assert_eq!(
            (verdict, reason.as_deref()),
            (Verdict::Undecided, Some("budget.screen-bytes"))
        );
    }
}

#[test]
fn a_build_over_its_byte_limit_is_refused_never_a_no_and_the_default_builds() {
    assert_eq!(BuildLimits::default().bytes, 4096 << 20);
    let g = Arc::new(grammar(ROOTS_GRAMMAR));
    let over = ScreenSession::build_within(
        Arc::clone(&g),
        false,
        BuildLimits {
            bytes: 1,
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert_eq!(
        over.refusal().expect("a 1-byte build").code,
        "budget.construction"
    );
    let fits = ScreenSession::build_within(g, false, BuildLimits::default()).unwrap();
    assert!(fits.refusal().is_none());
}

#[test]
fn a_query_stopped_by_the_carrier_limit_is_refused_in_the_summary() {
    let g = Arc::new(grammar(ROOTS_GRAMMAR));
    let followed = ScreenSession::build(Arc::clone(&g), false);
    let (queries, refused, whole_corpus, _) = queried(&followed);
    assert_eq!(queries["q"]["status"], "followed");
    assert_eq!((refused, whole_corpus), (0, false));
    assert!(queries["q"]["carrierLayers"].as_u64().unwrap() > 0);

    let query_caps = QueryCaps {
        max_carriers: 0,
        ..QueryCaps::default()
    };
    let session = ScreenSession::build_capped(g, false, ScreenCaps::default(), query_caps);
    assert!(session.refusal().is_none(), "the screen itself is built");
    let (queries, refused, whole_corpus, _) = queried(&session);
    assert_eq!(queries["q"]["status"], "refused");
    assert_eq!(queries["q"]["code"], "budget.query-carriers");
    assert_eq!(
        queries["q"]["undecidedByReason"]["budget.query-carriers"],
        2
    );
    assert_eq!(refused, 1);
    assert!(whole_corpus);
}

#[test]
fn a_refused_query_adds_nothing_to_any_row() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)), false);
    let spec = |name: &str, id: &str| QuerySpec {
        name: name.to_string(),
        objects: vec![QueryObject {
            kind: "root".to_string(),
            id: Some(id.to_string()),
            may_be_absent: false,
        }],
    };
    // `nope` names no entry, so its query is refused whole (`mark.unknown-id`); `le1` is followed.
    let specs = vec![spec("gone", "nope"), spec("kept", "le1")];
    let mut rows = Vec::new();
    let run = session
        .run(
            &words(&["kat", "tak"]),
            &specs,
            1,
            None,
            |_| false,
            |row| {
                rows.push(serde_json::to_value(&row).unwrap());
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(run.queries_refused, 1);
    for row in &rows {
        let text = row.to_string();
        assert!(
            !text.contains("gone"),
            "a refused query is in no row: {text}"
        );
        assert!(row.get("queries").is_none(), "{text}");
        if row["outcome"] != "no" {
            assert_eq!(row["affected"], "maybe", "{text}");
        }
    }
}

#[test]
fn a_refused_build_gives_rows_with_no_query_reasons() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)), true);
    let specs = vec![QuerySpec {
        name: "q".to_string(),
        objects: vec![QueryObject {
            kind: "root".to_string(),
            id: Some("le1".to_string()),
            may_be_absent: false,
        }],
    }];
    let mut rows = Vec::new();
    let run = session
        .run(
            &words(&["kat", "tak"]),
            &specs,
            1,
            None,
            |_| false,
            |row| {
                rows.push(serde_json::to_value(&row).unwrap());
                Ok(())
            },
        )
        .unwrap();
    assert!(run.whole_corpus);
    assert_eq!(rows.len(), 2, "one row per input line");
    for row in &rows {
        assert_eq!(row["outcome"], "undecided");
        assert!(row["reason"].is_string(), "{row}");
        assert!(row.get("queryReasons").is_none(), "{row}");
    }
}
