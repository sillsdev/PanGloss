use std::sync::Arc;

use pg_cascade::screen::ScreenCaps;
use pg_cascade::QueryCaps;
use pg_foma::cascade_intersect::query::{resolve, QueryObject, QuerySpec};
use pg_grammar::model::Grammar;
use pg_parse::{Morpher, ParseOptions};

use super::query_run::{run_queries, Cell, Reasons, CELLS_BUDGET, CELL_BYTES, MAX_CELL_BYTES};
use super::{BuildLimits, ScreenSession, StageChoice, Verdict, Word};

const ROOTS_GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");
const STAGE_GRAMMAR: &str = include_str!("../../tests/data/screen-template-stage-grammar.xml");
const PATTERN_GRAMMAR: &str = include_str!("../../tests/data/screen-guess-pattern-grammar.xml");
const REFUSED_GRAMMAR: &str = include_str!("../../tests/data/screen-refused-pattern-grammar.xml");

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

/// A grammar without a lexical pattern: guessing roots finds nothing, so a guess-roots project builds and answers as with guessing off.
#[test]
fn a_guess_roots_grammar_without_patterns_builds_and_answers_as_with_guessing_off() {
    let mut g = grammar(ROOTS_GRAMMAR);
    g.guess_roots = true;
    let g = Arc::new(g);
    let session = ScreenSession::build(Arc::clone(&g));
    assert!(session.refusal().is_none());
    assert_eq!(session.build_json()["status"], "built");
    let probe = ["kat", "zzz", "tak", "ka", "katk", "a"];
    let on = answers(&session, &probe);
    let mut off_grammar = grammar(ROOTS_GRAMMAR);
    off_grammar.guess_roots = false;
    let off = answers(&ScreenSession::build(Arc::new(off_grammar)), &probe);
    assert_eq!(on, off);
    assert!(on.iter().any(|(v, _)| *v == Verdict::No));
}

/// A GuessRoots-on project with a lexical pattern: HC parses `gag` through a guessed root and the screen keeps the guessed-root overlay, so no such word is a `no`.
#[test]
fn a_pattern_root_grammar_keeps_a_guessed_word_out_of_no() {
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
    // the guessed-root overlay keeps every word HC parses through a guessed root out of `no`
    let screen = ScreenSession::build(Arc::clone(&g));
    assert!(screen.refusal().is_none(), "a pattern root builds a screen");
    for (word, (verdict, _)) in probe.iter().zip(answers(&screen, &probe)) {
        if guessed.contains(word) {
            assert_ne!(
                verdict,
                Verdict::No,
                "{word}: HC parses it with guessing on"
            );
        }
    }

    // without a pattern guessing finds nothing, so the guess-roots project screens with guessing off and a no is a word HC rejects with guessing on or off
    let mut g = grammar(ROOTS_GRAMMAR);
    g.guess_roots = true;
    let g = Arc::new(g);
    let session = ScreenSession::build(Arc::clone(&g));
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
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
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
    let phonology = &session.analyzer.get().unwrap().phonology;
    let mut reasons = Reasons::default();
    // room for exactly one query's answers (1 B/cell)
    let one_query = 2 * CELL_BYTES as u64;
    let runs = run_queries(
        &session,
        &specs,
        |s| resolve(&session.grammar, phonology, s),
        &words(&["kat", "tak"]),
        &[],
        &mut reasons,
        one_query,
        1,
        &pg_cascade::Interrupt::never(),
    )
    .0;
    assert!(runs[0].refusal.is_none());
    assert_eq!(runs[1].refusal.as_deref(), Some(CELLS_BUDGET));
    for row in 0..2 {
        let (cell, reason) = runs[1].cell_code(row, &reasons, false);
        assert_eq!(cell, Cell::Undecided);
        assert_eq!(reason, Some(CELLS_BUDGET));
    }
}

#[test]
fn a_session_answers_the_same_list_the_same_way_each_time_and_counts_each_run_alone() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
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
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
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
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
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
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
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
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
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
fn a_word_over_the_step_cap_is_undecided_with_its_reason_never_a_guess() {
    let caps = ScreenCaps {
        max_steps: 1,
        ..ScreenCaps::default()
    };
    let session =
        ScreenSession::build_capped(Arc::new(grammar(ROOTS_GRAMMAR)), caps, QueryCaps::default());
    let mut rows = Vec::new();
    session
        .run(
            &words(&["kat"]),
            &[],
            1,
            None,
            |_| false,
            |row| {
                rows.push((row.outcome, row.reason));
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    for (verdict, reason) in rows {
        assert_eq!(
            (verdict, reason.as_deref()),
            (Verdict::Undecided, Some("budget.screen-steps"))
        );
    }
}

#[test]
fn a_screen_refused_after_a_good_build_is_refused_in_the_summary() {
    let caps = ScreenCaps {
        max_bytes: 1,
        ..ScreenCaps::default()
    };
    let g = Arc::new(grammar(ROOTS_GRAMMAR));
    let session = ScreenSession::build_capped(g, caps, QueryCaps::default());
    assert!(session.analyzer.get().is_some(), "the cascade itself built");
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
    let fits = ScreenSession::build_within(g, BuildLimits::default()).unwrap();
    assert!(fits.refusal().is_none());
}

#[test]
fn a_query_has_no_carrier_limit_and_is_followed() {
    let g = Arc::new(grammar(ROOTS_GRAMMAR));
    let followed = ScreenSession::build(Arc::clone(&g));
    let (queries, refused, whole_corpus, _) = queried(&followed);
    assert_eq!(queries["q"]["status"], "followed");
    assert_eq!((refused, whole_corpus), (0, false));
    assert!(queries["q"]["carrierLayers"].as_u64().unwrap() > 0);
}

#[test]
fn a_refused_query_adds_nothing_to_any_row() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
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
    let session = ScreenSession::build(Arc::new(grammar(REFUSED_GRAMMAR)));
    assert!(session.refusal().is_some());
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

/// An interrupt that says `Cancelled` from its `n`th ask on, so a stop lands at the same point every run.
fn after_asks(n: usize) -> pg_cascade::Interrupt {
    let asks = std::sync::atomic::AtomicUsize::new(0);
    pg_cascade::Interrupt::from_poll(move || {
        (asks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= n)
            .then_some(pg_cascade::InterruptReason::Cancelled)
    })
}

fn many_words(count: usize) -> Vec<Word> {
    (0..count)
        .map(|index| Word {
            index,
            wordform: ["kat", "tak", "zzz", "ka"][index % 4].to_string(),
            count: 1,
        })
        .collect()
}

fn full_outcomes(session: &ScreenSession, list: &[Word]) -> Vec<(Verdict, Option<String>)> {
    let mut out = Vec::new();
    session
        .run(
            list,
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
fn an_interrupt_in_the_word_loop_leaves_exactly_the_words_before_it() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
    let list = many_words(200);
    let interrupt = after_asks(37);
    let mut rows = Vec::new();
    let run = session
        .run_until(
            &list,
            &[],
            1,
            None,
            &interrupt,
            |_| false,
            |row| {
                rows.push(row.index);
                Ok(())
            },
        )
        .unwrap();
    assert!(run.stopped);
    assert_eq!(rows, (0..37).collect::<Vec<_>>());
    assert_eq!(run.tally.rows.iter().sum::<u64>(), 37);
}

#[test]
fn every_worker_thread_observes_the_interrupt_and_the_rows_are_a_prefix_of_the_full_answer() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
    let list = many_words(4000);
    let full = full_outcomes(&session, &list);
    let interrupt = after_asks(300);
    let mut rows = Vec::new();
    let run = session
        .run_until(
            &list,
            &[],
            4,
            None,
            &interrupt,
            |_| interrupt.why().is_some(),
            |row| {
                rows.push((row.index, row.outcome, row.reason));
                Ok(())
            },
        )
        .unwrap();
    assert!(run.stopped, "the workers stopped before the last word");
    assert!(rows.len() < list.len());
    for (position, (index, outcome, reason)) in rows.iter().enumerate() {
        assert_eq!(*index, position, "the rows are a prefix in input order");
        assert_eq!((*outcome, reason), (full[position].0, &full[position].1));
    }
}

#[test]
fn an_interrupt_in_the_query_phase_refuses_the_queries_it_did_not_answer_and_never_says_no() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
    let spec = |name: &str| QuerySpec {
        name: name.to_string(),
        objects: vec![QueryObject {
            kind: "root".to_string(),
            id: Some("le1".to_string()),
            may_be_absent: false,
        }],
    };
    let specs = vec![spec("a"), spec("b")];
    let list = many_words(8);
    let (mut stopped_runs, mut finished_runs) = (0, 0);
    for asks in 0..60 {
        let interrupt = after_asks(asks);
        let mut rows = 0;
        let run = session
            .run_until(
                &list,
                &specs,
                1,
                None,
                &interrupt,
                |_| false,
                |_| {
                    rows += 1;
                    Ok(())
                },
            )
            .unwrap();
        let queries = run.queries.expect("the run had queries");
        let stopped_queries: Vec<&serde_json::Value> = queries
            .as_object()
            .unwrap()
            .values()
            .filter(|q| {
                q["code"]
                    .as_str()
                    .is_some_and(|c| c.starts_with("stopped."))
            })
            .collect();
        for q in &stopped_queries {
            assert_eq!(q["status"], "refused");
            assert_eq!(q["code"], "stopped.cancelled");
            assert_eq!(q["counts"]["no"], 0, "a stopped query never says no");
            assert_eq!(q["counts"]["maybe"], 0);
        }
        if stopped_queries.is_empty() {
            finished_runs += 1;
        } else {
            stopped_runs += 1;
            assert!(run.stopped);
            assert_eq!(rows, 0, "no word is answered after a stopped query phase");
            assert!(run.whole_corpus);
        }
    }
    assert!(
        stopped_runs > 0 && finished_runs > 0,
        "{stopped_runs} stopped, {finished_runs} finished"
    );
}

#[test]
fn a_stop_after_the_first_words_of_a_long_query_phase_still_refuses_the_query() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
    let specs = vec![QuerySpec {
        name: "a".to_string(),
        objects: vec![QueryObject {
            kind: "root".to_string(),
            id: Some("le1".to_string()),
            may_be_absent: false,
        }],
    }];
    let list = many_words(1000);
    // the asks a run that is never stopped makes
    let counted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let probe = {
        let counted = Arc::clone(&counted);
        pg_cascade::Interrupt::from_poll(move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            None
        })
    };
    let mut full = Vec::new();
    session
        .run_until(
            &list,
            &specs,
            1,
            None,
            &probe,
            |_| false,
            |row| {
                full.push(serde_json::to_value(&row).unwrap());
                Ok(())
            },
        )
        .unwrap();
    let total = counted.load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        total > 4,
        "the query phase polls inside its word loop: {total} asks"
    );
    let mut refused_mid_loop = 0;
    for asks in 0..total {
        let interrupt = after_asks(asks);
        let mut rows = Vec::new();
        let run = session
            .run_until(
                &list,
                &specs,
                1,
                None,
                &interrupt,
                |_| false,
                |row| {
                    rows.push(serde_json::to_value(&row).unwrap());
                    Ok(())
                },
            )
            .unwrap();
        let q = &run.queries.as_ref().unwrap()["a"];
        assert!(run.stopped, "asks={asks}");
        // A stop in the plain screen comes after the query answered: its rows are a prefix.
        if q["code"].is_null() {
            assert!(rows.len() < full.len(), "asks={asks}: {}", rows.len());
            assert_eq!(rows, full[..rows.len()], "asks={asks}");
            continue;
        }
        assert!(
            rows.is_empty(),
            "asks={asks}: no word is answered after a stop"
        );
        assert_eq!(q["code"], "stopped.cancelled", "asks={asks}: {q}");
        assert_eq!(q["counts"]["no"], 0);
        assert_eq!(q["counts"]["maybe"], 0);
        refused_mid_loop += 1;
    }
    assert!(refused_mid_loop > 4, "{refused_mid_loop} of {total}");
}

#[test]
fn a_stop_between_the_query_phase_and_the_plain_screen_keeps_a_correct_prefix() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
    let specs = vec![root_query("q")];
    let list = many_words(1000);
    for threads in [1, 4] {
        // `stop` is asked only after the queries have answered; `limit` 0 stops between the two.
        let run_to = |limit: usize| {
            let mut asks = 0;
            let mut rows = Vec::new();
            let run = session
                .run(
                    &list,
                    &specs,
                    threads,
                    None,
                    |_| {
                        asks += 1;
                        asks > limit
                    },
                    |row| {
                        rows.push(serde_json::to_value(&row).unwrap());
                        Ok(())
                    },
                )
                .unwrap();
            (rows, run)
        };
        let (full, _) = run_to(usize::MAX);
        assert_eq!(full.len(), list.len());
        for limit in [0, 1, 40] {
            let (rows, run) = run_to(limit);
            assert!(run.stopped, "limit={limit} on {threads}");
            assert_eq!(run.queries_refused, 0, "the queries had finished");
            assert!(rows.len() >= limit && rows.len() < full.len());
            assert_eq!(rows, full[..rows.len()], "limit={limit} on {threads}");
        }
    }
}

#[test]
fn query_answers_on_several_threads_equal_those_on_one_in_the_same_order() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
    let spec = |name: &str, id: &str| QuerySpec {
        name: name.to_string(),
        objects: vec![QueryObject {
            kind: "root".to_string(),
            id: Some(id.to_string()),
            may_be_absent: false,
        }],
    };
    let specs = vec![spec("a", "le1"), spec("b", "le1")];
    let base = ["kat", "tak", "zzz", "ka", "katk", "a"];
    let list: Vec<&str> = (0..200).map(|i| base[i * 7 % base.len()]).collect();
    let phonology = &session.analyzer.get().unwrap().phonology;
    let run = |threads: usize| {
        let mut reasons = Reasons::default();
        let runs = run_queries(
            &session,
            &specs,
            |s| resolve(&session.grammar, phonology, s),
            &words(&list),
            &[],
            &mut reasons,
            MAX_CELL_BYTES,
            threads,
            &pg_cascade::Interrupt::never(),
        )
        .0;
        runs.iter()
            .map(|r| {
                (
                    (0..list.len())
                        .map(|i| {
                            let (c, code) = r.cell_code(i, &reasons, false);
                            (c, code.map(str::to_string))
                        })
                        .collect::<Vec<_>>(),
                    r.stats,
                )
            })
            .collect::<Vec<_>>()
    };
    let one = run(1);
    assert!(
        one[0].0.iter().any(|c| c.0 == Cell::Maybe),
        "some word uses le1"
    );
    for threads in [2, 4, 8] {
        assert_eq!(run(threads), one, "{threads} threads");
    }
}

#[test]
fn a_stop_during_the_query_phase_on_several_threads_refuses_the_query_and_answers_no_word() {
    let session = ScreenSession::build(Arc::new(grammar(ROOTS_GRAMMAR)));
    let specs = vec![QuerySpec {
        name: "a".to_string(),
        objects: vec![QueryObject {
            kind: "root".to_string(),
            id: Some("le1".to_string()),
            may_be_absent: false,
        }],
    }];
    // 1000 words are four blocks of the query phase, so any of the first four asks lands before it ends
    let list = many_words(1000);
    for threads in [2, 4, 8] {
        for asks in 0..4 {
            let mut rows = 0;
            let run = session
                .run_until(
                    &list,
                    &specs,
                    threads,
                    None,
                    &after_asks(asks),
                    |_| false,
                    |_| {
                        rows += 1;
                        Ok(())
                    },
                )
                .unwrap();
            let q = &run.queries.as_ref().unwrap()["a"];
            assert_eq!(rows, 0, "{threads} threads, asks={asks}");
            assert!(run.stopped, "{threads} threads, asks={asks}");
            assert_eq!(q["code"], "stopped.cancelled", "{q}");
            assert_eq!(q["counts"]["no"], 0);
            assert_eq!(q["counts"]["maybe"], 0);
        }
    }
}

/// Words over the stage grammar with the root query, as the rows' JSON and the run's summary.
fn stage_run(session: &ScreenSession) -> (Vec<serde_json::Value>, serde_json::Value) {
    let mut rows = Vec::new();
    let run = session
        .run(
            &words(&["taks", "task", "ta"]),
            &[root_query("q")],
            1,
            None,
            |_| false,
            |row| {
                rows.push(serde_json::to_value(&row).unwrap());
                Ok(())
            },
        )
        .unwrap();
    (rows, run.queries.unwrap())
}

/// A session built with the template stage on, as `screen --template-stage on` builds it.
fn staged(xml: &str) -> ScreenSession {
    ScreenSession::build_within(
        Arc::new(grammar(xml)),
        BuildLimits {
            template_stage: StageChoice::On,
            ..BuildLimits::default()
        },
    )
    .unwrap()
}

#[test]
fn the_template_stage_is_off_by_default_and_the_summary_says_nothing_of_it() {
    let session = ScreenSession::build(Arc::new(grammar(STAGE_GRAMMAR)));
    assert_eq!(session.build_json(), serde_json::json!({"status": "built"}));
    let (rows, _) = stage_run(&session);
    let outcomes: Vec<&str> = rows
        .iter()
        .map(|r| r["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(outcomes, ["yes", "yes", "yes"]);
}

#[test]
fn a_word_the_template_stage_turns_to_no_is_no_for_every_query() {
    let session = staged(STAGE_GRAMMAR);
    assert_eq!(session.build_json()["templateStage"], "built");
    let (rows, queries) = stage_run(&session);
    let outcomes: Vec<&str> = rows
        .iter()
        .map(|r| r["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(outcomes, ["yes", "no", "yes"]);
    assert_ne!(rows[1]["affected"], "maybe");
    assert!(rows[0]["affected"] == "maybe" && rows[2]["affected"] == "maybe");
    assert_eq!(
        queries["q"]["counts"],
        serde_json::json!({"maybe": 2, "no": 1, "undecided": 0})
    );
}

/// A stage session whose build may charge `bytes`, or `None` when the build is refused.
fn staged_within(bytes: u64) -> Option<ScreenSession> {
    let session = ScreenSession::build_within(
        Arc::new(grammar(STAGE_GRAMMAR)),
        BuildLimits {
            bytes,
            template_stage: StageChoice::On,
            ..BuildLimits::default()
        },
    )
    .ok()?;
    session.refusal().is_none().then_some(session)
}

#[test]
fn a_budget_too_small_for_the_stage_table_keeps_the_stage_and_its_rows() {
    let full = stage_run(&staged(STAGE_GRAMMAR)).0;
    let mut low = 0u64;
    let mut high = BuildLimits::default().bytes;
    while low + 1 < high {
        let mid = low + (high - low) / 2;
        match staged_within(mid) {
            Some(s) if s.build_json()["templateStage"] == "built" => high = mid,
            _ => low = mid,
        }
    }
    let mut kept = 0;
    for bytes in (high..high + 4096).step_by(8) {
        let Some(session) = staged_within(bytes) else {
            continue;
        };
        assert_eq!(session.build_json()["templateStage"], "built", "{bytes}");
        assert_eq!(stage_run(&session).0, full, "{bytes}");
        kept += 1;
    }
    assert!(kept > 20, "{kept}");
}

#[test]
fn the_build_reports_a_vacuous_template_stage_and_builds_none() {
    let vacuous = STAGE_GRAMMAR.replace(
        "morphologicalRules=\"\"",
        "morphologicalRules=\"mr0 mr1 mr2\"",
    );
    assert_ne!(vacuous, STAGE_GRAMMAR);
    let session = staged(&vacuous);
    assert_eq!(session.build_json()["templateStage"], "none (vacuous)");
    let plain = staged(ROOTS_GRAMMAR);
    assert_eq!(plain.build_json()["templateStage"], "none");
}

#[test]
fn the_build_reports_short_templates_and_builds_no_stage() {
    let short = STAGE_GRAMMAR.replace(
        "<Slot optional=\"true\" morphologicalRules=\"mr2\"><Name>s2</Name></Slot>",
        "",
    );
    assert_ne!(short, STAGE_GRAMMAR);
    let session = staged(&short);
    assert_eq!(
        session.build_json()["templateStage"],
        "none (short templates)"
    );
    let long = staged(STAGE_GRAMMAR);
    assert_eq!(long.build_json()["templateStage"], "built");
}

/// A deleting phonological rule beside partial rules: a query naming the rule is undecided for every word, with a reason.
const DELETED_MATERIAL_GRAMMAR: &str =
    include_str!("../../tests/data/screen-partial-rule-deleted-material.xml");

#[test]
fn with_the_stage_off_a_plain_no_word_keeps_a_uniform_query_reason_and_its_undecided_count() {
    let session = ScreenSession::build(Arc::new(grammar(DELETED_MATERIAL_GRAMMAR)));
    assert!(session.refusal().is_none());
    let mut query = root_query("q");
    query.objects[0].kind = "phon-rule".to_string();
    query.objects[0].id = Some("prDel".to_string());
    let mut rows = Vec::new();
    let run = session
        .run(
            &words(&["lipkt", "liptr", "r", "tr"]),
            &[query],
            1,
            None,
            |_| false,
            |row| {
                rows.push(serde_json::to_value(&row).unwrap());
                Ok(())
            },
        )
        .unwrap();
    let noes: Vec<_> = rows.iter().filter(|r| r["outcome"] == "no").collect();
    assert!(!noes.is_empty(), "the premise needs a plain no: {rows:?}");
    for row in &rows {
        assert!(row["queryReasons"]["q"].is_string(), "{row}");
    }
    let counts = &run.queries.unwrap()["q"]["counts"];
    assert_eq!(counts["undecided"], 4, "{counts}");
    assert_eq!(counts["no"], 0, "{counts}");
}

#[test]
fn a_plain_no_word_is_no_for_the_queries_and_phon_queries_still_run_their_chain() {
    let session = ScreenSession::build(Arc::new(grammar(STAGE_GRAMMAR)));
    let specs = vec![root_query("q")];
    let no_only = ["kat", "at", "katt"];
    let mut no_rows = Vec::new();
    let no_run = session
        .run(
            &words(&no_only),
            &specs,
            1,
            None,
            |_| false,
            |row| {
                no_rows.push(row);
                Ok(())
            },
        )
        .unwrap();
    for row in &no_rows {
        assert_eq!(row.outcome, Verdict::Undecided);
        assert_eq!(row.reason.as_deref(), Some("screen.not-asked"));
        assert_eq!(row.affected, Some("no"));
        assert!(row.uses.is_empty());
    }
    let no_q = &no_run.queries.unwrap()["q"];
    assert_eq!(
        no_q["counts"],
        serde_json::json!({"maybe": 0, "no": 3, "undecided": 0})
    );

    let mixed = ["taks", "kat", "tasm", "at"];
    let mut mixed_rows = Vec::new();
    let mixed_run = session
        .run(
            &words(&mixed),
            &specs,
            1,
            None,
            |_| false,
            |row| {
                mixed_rows.push(row);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(mixed_rows[0].outcome, Verdict::Yes);
    assert_eq!(mixed_rows[0].uses, vec!["q"]);
    assert_eq!(mixed_rows[1].affected, Some("no"));
    assert_eq!(mixed_rows[2].outcome, Verdict::Yes);
    assert_eq!(mixed_rows[3].affected, Some("no"));
    assert_eq!(
        mixed_run.queries.unwrap()["q"]["counts"],
        serde_json::json!({"maybe": 2, "no": 2, "undecided": 0})
    );

    let phon_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput>
  <Language>
    <Name>ObligPhon</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
      <SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="sb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="sk"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
    </SegmentDefinitions></CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="prOblig"><Name>aToB</Name>
        <PhoneticInput><PhoneticSequence><Segment segment="sa" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="sb" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="tbl" phonologicalRules="prOblig" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes">
        <Name>Main</Name>
        <LexicalEntries>
          <LexicalEntry id="leKa" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKa"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KA</MorphemeId><Gloss>ka</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let phon_session = ScreenSession::build(Arc::new(grammar(phon_xml)));
    assert!(
        phon_session.refusal().is_none(),
        "{:?}",
        phon_session.refusal()
    );
    let phon_query = QuerySpec {
        name: "pr".to_string(),
        objects: vec![QueryObject {
            kind: "phon-rule".to_string(),
            id: Some("prOblig".to_string()),
            may_be_absent: false,
        }],
    };
    let mut phon_rows = Vec::new();
    let phon_run = phon_session
        .run(
            &words(&["bb"]),
            &[phon_query],
            1,
            None,
            |_| false,
            |row| {
                phon_rows.push(row);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(phon_rows[0].affected, Some("no"), "bb is plain-no");
    assert!(phon_rows[0].uses.is_empty());
    let phon_q = &phon_run.queries.unwrap()["pr"];
    assert_eq!(
        phon_q["counts"],
        serde_json::json!({"maybe": 0, "no": 1, "undecided": 0})
    );
    assert_eq!(
        phon_q
            .get("screen")
            .and_then(|s| s["preimages"].as_u64())
            .unwrap_or(0),
        0,
        "plain-first settles plain-no words before running the phon query chain: {phon_q}"
    );
}

#[test]
fn parallel_query_build_and_run_matches_single_thread_across_many_queries() {
    let session = ScreenSession::build(Arc::new(grammar(STAGE_GRAMMAR)));
    let specs: Vec<QuerySpec> = (0..20)
        .map(|i| {
            let (kind, id) = match i % 5 {
                0 => ("root", "le1"),
                1 => ("affix", "mr0"),
                2 => ("affix", "mr1"),
                3 => ("affix", "mr2"),
                _ => ("root", "missing"),
            };
            QuerySpec {
                name: format!("q{i:02}"),
                objects: vec![QueryObject {
                    kind: kind.to_string(),
                    id: Some(id.to_string()),
                    may_be_absent: false,
                }],
            }
        })
        .collect();
    let base = ["ta", "tak", "taks", "taksm", "tas", "kat", "at"];
    let list: Vec<&str> = (0..200).map(|i| base[i * 5 % base.len()]).collect();
    let run_with = |threads: usize| {
        let mut rows = Vec::new();
        let run = session
            .run(
                &words(&list),
                &specs,
                threads,
                None,
                |_| false,
                |row| {
                    rows.push(serde_json::to_value(&row).unwrap());
                    Ok(())
                },
            )
            .unwrap();
        let mut queries = run.queries.unwrap();
        for obj in queries.as_object_mut().unwrap().values_mut() {
            let m = obj.as_object_mut().unwrap();
            m.remove("buildSeconds");
            m.remove("runSeconds");
        }
        (rows, queries, run.queries_refused, run.whole_corpus)
    };
    let one = run_with(1);
    assert_eq!(one.2, 4, "four unknown-id queries refused");
    assert!(one.3, "refused queries mark wholeCorpus");
    assert_eq!(one.1["q00"]["status"], "followed");
    assert_eq!(one.1["q01"]["status"], "followed");
    assert_eq!(one.1["q02"]["status"], "followed");
    assert_eq!(one.1["q03"]["status"], "followed");
    assert_eq!(one.1["q04"]["status"], "refused");
    for threads in [2, 4, 8] {
        assert_eq!(run_with(threads), one, "{threads} threads");
    }
}

#[test]
fn staged_session_with_phonology_shares_nets_and_matches_stage_outcomes() {
    let prule = "<PhonologicalRule id=\"pr0\" multipleApplicationOrder=\"simultaneous\"><Name>pr0</Name>\
<PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"ncK\" /></PhoneticSequence></PhoneticInput>\
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass=\"ncM\" /></PhoneticSequence></PhoneticOutput>\
<Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass=\"ncM\" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>";
    let classes = "<FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass>\
<FeatureNaturalClass id=\"ncK\"><Name>K</Name><FeatureValue feature=\"f2\" symbolValues=\"f2P\" /></FeatureNaturalClass>\
<FeatureNaturalClass id=\"ncM\"><Name>M</Name><FeatureValue feature=\"f2\" symbolValues=\"f2M\" /><FeatureValue feature=\"f4\" symbolValues=\"f4P\" /></FeatureNaturalClass>";
    let xml = STAGE_GRAMMAR
        .replace(
            "<FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass>",
            classes,
        )
        .replace(
            "<PhonologicalRuleDefinitions></PhonologicalRuleDefinitions>",
            &format!("<PhonologicalRuleDefinitions>{prule}</PhonologicalRuleDefinitions>"),
        )
        .replace(
            "<Stratum characterDefinitionTable=\"t1\"",
            "<Stratum characterDefinitionTable=\"t1\" phonologicalRules=\"pr0\"",
        );
    let session = staged(&xml);
    assert_eq!(session.build_json()["templateStage"], "built");
    let (rows, _) = stage_run(&session);
    let outcomes: Vec<&str> = rows
        .iter()
        .map(|r| r["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(outcomes, ["yes", "no", "yes"]);
}

#[test]
fn cascade_cache_hits_on_warm_build_for_plain_template_stage_and_queries() {
    let dir = tempfile::tempdir().unwrap();
    let g = Arc::new(grammar(STAGE_GRAMMAR));
    let list = ["ta", "tak", "taks", "taksm", "tas", "kat", "at", "zzz"];
    let specs = vec![
        QuerySpec {
            name: "r1".to_string(),
            objects: vec![QueryObject {
                kind: "root".to_string(),
                id: Some("le1".to_string()),
                may_be_absent: false,
            }],
        },
        QuerySpec {
            name: "m0".to_string(),
            objects: vec![QueryObject {
                kind: "affix".to_string(),
                id: Some("mr0".to_string()),
                may_be_absent: false,
            }],
        },
    ];
    let run_rows = |session: &ScreenSession| {
        let mut out = Vec::new();
        session
            .run(
                &words(&list),
                &specs,
                2,
                None,
                |_| false,
                |row| {
                    out.push(serde_json::to_string(&row).unwrap());
                    Ok(())
                },
            )
            .unwrap();
        out
    };

    let cache = super::CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));

    let cold_plain = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            cache: Some(cache.clone()),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert!(!cold_plain.plain_cache_hit);
    assert!(!cold_plain.staged_cache_hit);
    assert!(!cold_plain.plain_screen_cache_hit);
    assert!(!cold_plain.staged_screen_cache_hit);
    assert!(cold_plain.has_coreach());

    let warm_plain = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            cache: Some(cache.clone()),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert!(!warm_plain.plain_cache_hit);
    assert!(!warm_plain.staged_cache_hit);
    assert!(warm_plain.plain_screen_cache_hit);
    assert!(!warm_plain.staged_screen_cache_hit);
    assert!(warm_plain.analyzer.get().is_none());
    assert!(warm_plain.has_coreach());
    assert_eq!(run_rows(&warm_plain), run_rows(&cold_plain));

    let cold_staged = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            template_stage: StageChoice::On,
            cache: Some(cache.clone()),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert_eq!(cold_staged.template_stage(), &super::StageStatus::Built);
    assert!(cold_staged.plain_cache_hit);
    assert!(!cold_staged.staged_cache_hit);
    assert!(!cold_staged.plain_screen_cache_hit);
    assert!(!cold_staged.staged_screen_cache_hit);

    let warm_staged = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            template_stage: StageChoice::On,
            cache: Some(cache.clone()),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert_eq!(warm_staged.template_stage(), &super::StageStatus::Built);
    assert!(!warm_staged.plain_cache_hit);
    assert!(!warm_staged.staged_cache_hit);
    assert!(!warm_staged.plain_screen_cache_hit);
    assert!(warm_staged.staged_screen_cache_hit);
    assert!(warm_staged.analyzer.get().is_none());
    assert_eq!(run_rows(&warm_staged), run_rows(&cold_staged));

    let diff_reduce = ScreenSession::build_within_with_reduce_caps(
        Arc::clone(&g),
        BuildLimits {
            cache: Some(cache.clone()),
            ..BuildLimits::default()
        },
        pg_cascade::ReduceCaps {
            max_compose_states: 0,
            ..pg_cascade::ReduceCaps::default()
        },
    )
    .unwrap();
    assert!(diff_reduce.plain_cache_hit);
    assert!(!diff_reduce.plain_screen_cache_hit);
    assert_eq!(run_rows(&diff_reduce), run_rows(&cold_plain));

    // Corrupt every .pgsr entry and verify clean recovery with identical rows.
    let mut corrupted = 0;
    for entry in std::fs::read_dir(dir.path()).unwrap().flatten() {
        if entry.path().extension().and_then(|e| e.to_str()) == Some("pgsr") {
            let mut bytes = std::fs::read(entry.path()).unwrap();
            bytes[0] ^= 0xff;
            std::fs::write(entry.path(), &bytes).unwrap();
            corrupted += 1;
        }
    }
    assert!(corrupted >= 2, "expected plain and staged .pgsr entries");
    let rebuilt_plain = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            cache: Some(cache),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert!(rebuilt_plain.plain_cache_hit);
    assert!(!rebuilt_plain.plain_screen_cache_hit);
    assert!(rebuilt_plain.rebuilt_damaged_cache());
    assert!(rebuilt_plain.has_coreach());
    assert_eq!(run_rows(&rebuilt_plain), run_rows(&cold_plain));
}

#[test]
fn plain_screen_upgrades_from_v1_pgsr_key_and_does_not_loop_on_budget_refused_v2() {
    let dir = tempfile::tempdir().unwrap();
    let g = Arc::new(grammar(STAGE_GRAMMAR));
    let cache = super::CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));
    let limits = BuildLimits::default();
    let build_limits = pg_cascade::BuildMeter::new(
        limits.bytes,
        pg_cascade::BuildMeter::default_limits().limits().1,
    )
    .limits();
    let v1_key = super::cache::screen_cache_key_for_domain_and_version(
        b"pangloss-screen-tables-cache/1\n",
        &cache.grammar_sha256,
        build_limits,
        None,
        pg_cascade::ReduceCaps::default(),
        ScreenCaps::default().max_bytes,
        pg_cascade::screen::SCREEN_CODEC_VERSION - 1,
    )
    .unwrap();
    std::fs::write(dir.path().join(format!("{v1_key}.pgsr")), b"stale-v1").unwrap();

    let upgraded = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            cache: Some(cache.clone()),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert!(!upgraded.rebuilt_damaged_cache());
    assert!(!upgraded.plain_screen_cache_hit);
    assert!(upgraded.has_coreach());

    // Store a valid v2 screen without co-reachability (simulating a budget refusal).
    let v2_key = super::cache::screen_cache_key(
        &cache.grammar_sha256,
        build_limits,
        None,
        pg_cascade::ReduceCaps::default(),
        ScreenCaps::default().max_bytes,
    )
    .unwrap();
    let analyzer = upgraded.analyzer.get().unwrap();
    let reduced = analyzer.screen_layers(pg_cascade::ReduceCaps::default());
    let unpruned = pg_cascade::screen::Screen::new(&reduced.refs(), ScreenCaps::default());
    assert!(!unpruned.has_coreach());
    super::cache::store_screen_entry(&cache, &v2_key, &unpruned, &analyzer.char_ids);

    let warm = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            cache: Some(cache),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert!(warm.plain_screen_cache_hit);
    assert!(!warm.rebuilt_damaged_cache());
    assert!(!warm.has_coreach());
}

#[test]
fn plain_pgsr_hit_succeeds_without_pgcl_and_query_rebuilds_missing_pgcl() {
    let dir = tempfile::tempdir().unwrap();
    let g = Arc::new(grammar(STAGE_GRAMMAR));
    let cache = super::CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));
    let list = ["at", "ab", "zzz"];
    let specs = vec![QuerySpec {
        name: "m0".to_string(),
        objects: vec![QueryObject {
            kind: "affix".to_string(),
            id: Some("mr0".to_string()),
            may_be_absent: false,
        }],
    }];
    let run_query_rows = |session: &ScreenSession| {
        let mut out = Vec::new();
        session
            .run(
                &words(&list),
                &specs,
                1,
                None,
                |_| false,
                |row| {
                    out.push(serde_json::to_string(&row).unwrap());
                    Ok(())
                },
            )
            .unwrap();
        out
    };
    let count_pgcl = || {
        std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("pgcl"))
            .count()
    };

    let cold = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            cache: Some(cache.clone()),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    let cold_plain_rows = answers(&cold, &list);
    let cold_query_rows = run_query_rows(&cold);

    for entry in std::fs::read_dir(dir.path()).unwrap().flatten() {
        if entry.path().extension().and_then(|e| e.to_str()) == Some("pgcl") {
            std::fs::remove_file(entry.path()).unwrap();
        }
    }
    assert_eq!(count_pgcl(), 0);

    let warm = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            cache: Some(cache),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert!(warm.plain_screen_cache_hit);
    assert!(!warm.plain_cache_hit);
    assert!(!warm.rebuilt_damaged_cache());
    assert!(warm.analyzer.get().is_none());
    assert_eq!(answers(&warm, &list), cold_plain_rows);
    assert!(warm.analyzer.get().is_none());
    assert_eq!(count_pgcl(), 0);

    assert_eq!(run_query_rows(&warm), cold_query_rows);
    assert!(warm.analyzer.get().is_some());
    assert!(count_pgcl() >= 1);
}

#[test]
fn cascade_cache_invalidates_on_build_limits_or_grammar_digest_change() {
    let dir = tempfile::tempdir().unwrap();
    let g = Arc::new(grammar(ROOTS_GRAMMAR));
    let cache_a = super::CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));

    let first = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            cache: Some(cache_a.clone()),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert!(!first.plain_cache_hit);

    let diff_limit = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            bytes: BuildLimits::default().bytes - 1,
            cache: Some(cache_a),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert!(!diff_limit.plain_cache_hit);

    let cache_b = super::CascadeCacheConfig::new(dir.path().to_path_buf(), "b".repeat(64));
    let diff_grammar = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            cache: Some(cache_b),
            ..BuildLimits::default()
        },
    )
    .unwrap();
    assert!(!diff_grammar.plain_cache_hit);
}

#[test]
fn shape_invalid_rows_carry_unsegmentable_at_in_sent_coordinates() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>Synth</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem/>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="s1"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s2"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s3"><Representations><Representation>e&#x0301;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s4"><Representations><Representation>&#x03bb;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s5"><Representations><Representation>&#x0958;</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="a1"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = ScreenSession::build(Arc::new(grammar(xml)));
    let mut rows = Vec::new();
    session
        .run(
            &words(&[
                "ka",
                "ak",
                "xka",
                "kax",
                "éx",
                "e\u{0301}x",
                "e\u{0301}éx",
                "\u{0958}x",
                "λx",
            ]),
            &[],
            1,
            None,
            |_| false,
            |row| {
                rows.push(serde_json::to_value(&row).unwrap());
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(rows[0]["outcome"], "yes");
    assert!(rows[0].get("unsegmentableAt").is_none());
    assert_eq!(rows[1]["outcome"], "no");
    assert!(rows[1].get("reason").is_none());
    assert!(rows[1].get("unsegmentableAt").is_none());
    for (idx, char_index, offset) in [
        (2, 0, 0),
        (3, 2, 2),
        (4, 1, 2),
        (5, 2, 3),
        (6, 3, 5),
        (7, 1, 3),
        (8, 1, 2),
    ] {
        assert_eq!(rows[idx]["outcome"], "no");
        assert_eq!(rows[idx]["reason"], "shape.invalid");
        assert_eq!(
            rows[idx]["unsegmentableAt"],
            serde_json::json!({"charIndex": char_index, "offset": offset}),
            "{rows:?}"
        );
    }
}

#[test]
fn compact_cells_stream_identical_rows_and_summaries_for_normal_refused_stopped_and_staged_no() {
    let g = Arc::new(grammar(STAGE_GRAMMAR));
    let staged = ScreenSession::build_within(
        Arc::clone(&g),
        BuildLimits {
            template_stage: StageChoice::On,
            ..BuildLimits::default()
        },
    )
    .expect("staged session builds");
    assert_eq!(*staged.template_stage(), super::StageStatus::Built);
    let specs = vec![
        QuerySpec {
            name: "le1".to_string(),
            objects: vec![QueryObject {
                kind: "root".to_string(),
                id: Some("le1".to_string()),
                may_be_absent: false,
            }],
        },
        QuerySpec {
            name: "missing".to_string(),
            objects: vec![QueryObject {
                kind: "root".to_string(),
                id: Some("does-not-exist".to_string()),
                may_be_absent: false,
            }],
        },
        QuerySpec {
            name: "absent".to_string(),
            objects: vec![QueryObject {
                kind: "root".to_string(),
                id: Some("nope".to_string()),
                may_be_absent: true,
            }],
        },
    ];
    let list = words(&["ta", "zzz", "ta!"]);

    // Normal + refused + absent + staged-No run.
    let mut rows = Vec::new();
    let run = staged
        .run(
            &list,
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
    assert!(!run.stopped);
    assert_eq!(run.queries_refused, 1);
    assert!(run.whole_corpus);
    assert_eq!(rows[0]["outcome"], "yes");
    assert_eq!(rows[0]["uses"], serde_json::json!(["le1"]));
    assert_eq!(rows[0]["affected"], "maybe");
    assert_eq!(rows[1]["outcome"], "no");
    assert_eq!(rows[1]["affected"], "no");
    assert!(rows[1].get("uses").is_none());
    assert_eq!(rows[2]["outcome"], "no");
    assert_eq!(rows[2]["reason"], "shape.invalid");
    let q = run.queries.unwrap();
    assert_eq!(
        q["le1"]["counts"],
        serde_json::json!({"maybe": 1, "no": 2, "undecided": 0})
    );
    assert_eq!(q["missing"]["status"], "refused");
    assert_eq!(
        q["missing"]["counts"],
        serde_json::json!({"maybe": 0, "no": 0, "undecided": 3})
    );
    assert_eq!(
        q["absent"]["counts"],
        serde_json::json!({"maybe": 0, "no": 3, "undecided": 0})
    );

    // Stopped run refuses unfinished queries and emits zero rows.
    let mut stopped_rows = 0usize;
    let stop = pg_cascade::Interrupt::from_poll(|| Some(pg_cascade::InterruptReason::Cancelled));
    let stopped_run = staged
        .run_until(
            &list,
            &specs,
            1,
            None,
            &stop,
            |_| false,
            |_| {
                stopped_rows += 1;
                Ok(())
            },
        )
        .unwrap();
    assert!(stopped_run.stopped);
    assert_eq!(stopped_rows, 0);
    assert!(stopped_run.whole_corpus);
    let sq = stopped_run.queries.unwrap();
    for name in ["le1", "missing", "absent"] {
        assert_eq!(sq[name]["status"], "refused");
        assert_eq!(sq[name]["code"], "stopped.cancelled");
        assert_eq!(
            sq[name]["counts"],
            serde_json::json!({"maybe": 0, "no": 0, "undecided": 3})
        );
    }

    // `cell_code` honors `override_no` only on unrefused uniform/answer cells.
    let mut reasons = Reasons::default();
    let refused_id = reasons.id("mark.unknown-id");
    let undecided_id = reasons.id("construct.unknown");
    let unrefused_all = super::query_run::QueryRun {
        name: "u".to_string(),
        resolved: resolve(&g, &[], &specs[2]),
        refusal: None,
        cells: super::query_run::Cells::All(Cell::Undecided, Some(undecided_id)),
        build_seconds: 0.0,
        run_seconds: 0.0,
        carriers: 0,
        stats: None,
        env_gate: None,
        head: None,
    };
    assert_eq!(
        unrefused_all.cell_code(0, &reasons, false),
        (Cell::Undecided, Some("construct.unknown"))
    );
    assert_eq!(unrefused_all.cell_code(0, &reasons, true), (Cell::No, None));
    let refused_all = super::query_run::QueryRun {
        refusal: Some("mark.unknown-id".to_string()),
        cells: super::query_run::Cells::All(Cell::Undecided, Some(refused_id)),
        ..unrefused_all
    };
    assert_eq!(
        refused_all.cell_code(0, &reasons, true),
        (Cell::Undecided, Some("mark.unknown-id"))
    );
}

/// A query refused, or screened under tight caps, covers the whole list of forms, so every row still has its cell.
#[test]
fn a_cased_run_with_tight_query_caps_answers_every_row() {
    let eval = pg_analyzer::intake::CaseEval {
        policy: pg_analyzer::CasePolicy::WrittenThenLower,
        title_case_only: false,
        locale: None,
    };
    let specs: Vec<QuerySpec> = ["a", "b", "c", "d"]
        .into_iter()
        .map(|name| QuerySpec {
            name: name.to_string(),
            objects: vec![QueryObject {
                kind: "root".to_string(),
                id: Some(if name == "d" { "unknown" } else { "le1" }.to_string()),
                may_be_absent: false,
            }],
        })
        .collect();
    let cased: Vec<super::CasedWord> = words(&["Kat", "Tak", "kat"])
        .into_iter()
        .map(|word| super::CasedWord {
            nfd: word.wordform.clone(),
            word,
        })
        .collect();
    let caps = QueryCaps {
        total_table_bytes: 1,
        ..QueryCaps::default()
    };
    let session = ScreenSession::build_capped(
        Arc::new(grammar(ROOTS_GRAMMAR)),
        ScreenCaps::default(),
        caps,
    );
    let mut rows = Vec::new();
    let run = session
        .run_cased(
            &cased,
            eval,
            &specs,
            false,
            &crate::screen::SuppliedOverlay::None,
            &[],
            None,
            &pg_cascade::Interrupt::never(),
            |_| false,
            |row| {
                rows.push(serde_json::to_value(row).unwrap());
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(run.queries_refused, 1);
    assert_eq!(rows.len(), 3);
    let over_budget = serde_json::json!({
        "a": "budget.screen-bytes",
        "b": "budget.screen-bytes",
        "c": "budget.screen-bytes",
    });
    for row in &rows {
        assert_eq!(row["queryReasons"], over_budget, "{row}");
    }
    assert_eq!(rows[0]["affected"], "undecided");
    assert_eq!(rows[2]["affected"], "undecided");
}

/// The screen must not refuse a word because a sound is missing from a listed class whose features it has (#1895).
#[test]
fn the_screen_keeps_words_spelled_with_an_unlisted_sound_of_a_featured_class() {
    let xml = include_str!("../../../pg-parse/tests/data/class-union.xml");
    let session = ScreenSession::build(Arc::new(grammar(xml)));
    assert!(session.refusal().is_none(), "{:?}", session.refusal());
    let mut rows = Vec::new();
    session
        .run(
            &words(&["angon", "ango", "ongon"]),
            &[],
            1,
            None,
            |_| false,
            |row| {
                rows.push(row.outcome);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(rows, [Verdict::Yes, Verdict::Yes, Verdict::Yes]);
}
