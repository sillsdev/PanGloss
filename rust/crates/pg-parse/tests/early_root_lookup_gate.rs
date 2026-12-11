//! The early root check of the last-analysed stratum changes no word at any work cap: the same analyses in the same order, for the same work.

use pg_conformance_fixtures::discover;
use pg_parse::{Morpher, ParseOptions};
use pg_rules::trace::TreeTraceSink;

#[test]
fn every_conformance_word_parses_the_same_with_and_without_the_early_lookup() {
    let (mut words, mut with_analyses, mut fixtures) = (0, 0, 0);
    for fixture in discover() {
        let yaml = fixture.load_words_yaml();
        if yaml.skip_in_generic_replay().is_some() {
            continue;
        }
        let grammar = std::sync::Arc::new(fixture.load_grammar_with_settings(&yaml.morpher));
        let early = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                early_root_check_from: Some(0),
                ..Default::default()
            })
            .build(grammar.clone());
        let late = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                early_root_check_from: None,
                ..Default::default()
            })
            .build(grammar.clone());
        fixtures += 1;
        for entry in &yaml.words {
            for guess_root in [false, true] {
                let opts = ParseOptions::default().with_guess_root(guess_root);
                let a = early.parse_word_opts(&entry.word, &opts);
                let b = late.parse_word_opts(&entry.word, &opts);
                let at = format!(
                    "{} `{}` guess_root={guess_root}",
                    fixture.label(),
                    entry.word
                );
                assert_eq!(a.analyses, b.analyses, "{at}");
                assert_eq!(a.structured, b.structured, "{at}");
                assert_eq!(a.work_steps, b.work_steps, "{at}");
                assert_eq!(
                    (a.capped, a.invalid_shape, a.guessed, a.candidates_generated),
                    (b.capped, b.invalid_shape, b.guessed, b.candidates_generated),
                    "{at}"
                );
                words += 1;
                with_analyses += usize::from(!a.analyses.is_empty());
            }
            let counted = |morpher: &Morpher| {
                let (outcome, mut rows) = {
                    let stats = morpher.stats_collector();
                    let out = morpher
                        .parse_word_run(
                            &entry.word,
                            &ParseOptions::default(),
                            &pg_parse::ParseRun::default().stats(&stats),
                        )
                        .0;
                    (out, stats.rows())
                };
                rows.iter_mut()
                    .for_each(|row| row.counters.self_time_ns = 0);
                (outcome, rows)
            };
            let ((a, a_rows), (b, b_rows)) = (counted(&early), counted(&late));
            assert_eq!(
                a.analyses,
                b.analyses,
                "{} `{}`",
                fixture.label(),
                entry.word
            );
            assert_eq!(a_rows, b_rows, "{} `{}`", fixture.label(), entry.word);
        }
    }
    assert!(
        fixtures > 100 && words > 1000 && with_analyses > 500,
        "the sweep covered {fixtures} fixtures, {words} parses, {with_analyses} with analyses"
    );
}

#[test]
fn a_capped_word_gives_the_same_partial_result_either_way() {
    let (mut capped, mut finished) = (0, 0);
    for fixture in discover() {
        let yaml = fixture.load_words_yaml();
        if yaml.skip_in_generic_replay().is_some() {
            continue;
        }
        let grammar = std::sync::Arc::new(fixture.load_grammar_with_settings(&yaml.morpher));
        for entry in yaml.words.iter().take(3) {
            let full = Morpher::new(grammar.clone(), usize::MAX)
                .parse_word(&entry.word)
                .work_steps;
            let near =
                (full.saturating_sub(3)..full + 2).chain([1, 8, 40, 200, full / 2, full * 3 / 4]);
            for cap in near.filter(|&cap| cap > 0) {
                let a = pg_parse::EngineConfig::cli()
                    .with_work_cap(cap)
                    .with_switches(pg_parse::engine_config::EngineSwitches {
                        early_root_check_from: Some(0),
                        ..Default::default()
                    })
                    .build(grammar.clone())
                    .parse_word(&entry.word);
                let b = pg_parse::EngineConfig::cli()
                    .with_work_cap(cap)
                    .with_switches(pg_parse::engine_config::EngineSwitches {
                        early_root_check_from: None,
                        ..Default::default()
                    })
                    .build(grammar.clone())
                    .parse_word(&entry.word);
                let at = format!("{} `{}` cap {cap}", fixture.label(), entry.word);
                assert_eq!(a.capped, b.capped, "{at}");
                assert_eq!(a.analyses, b.analyses, "{at}");
                assert_eq!(a.work_steps, b.work_steps, "{at}");
                capped += usize::from(a.capped);
                finished += usize::from(!a.capped);
            }
        }
    }
    assert!(
        capped > 100 && finished > 100,
        "{capped} capped and {finished} finished parses were compared"
    );
}

#[test]
fn a_trace_keeps_every_node_whatever_the_setting() {
    let mut nodes = 0;
    for fixture in discover().into_iter().take(40) {
        let yaml = fixture.load_words_yaml();
        if yaml.skip_in_generic_replay().is_some() {
            continue;
        }
        let grammar = std::sync::Arc::new(fixture.load_grammar_with_settings(&yaml.morpher));
        for entry in yaml.words.iter().take(2) {
            let run = |early: bool| {
                let sink = TreeTraceSink::new();
                let switches = pg_parse::engine_config::EngineSwitches {
                    early_root_check_from: early.then_some(0),
                    ..Default::default()
                };
                let morpher = pg_parse::EngineConfig::cli()
                    .with_work_cap(usize::MAX)
                    .with_switches(switches)
                    .build(grammar.clone());
                let outcome = morpher
                    .parse_word_run(
                        &entry.word,
                        &ParseOptions::default(),
                        &pg_parse::ParseRun::default().trace(&sink),
                    )
                    .0;
                (outcome.analyses, outcome.work_steps, sink.len())
            };
            let (on, off) = (run(true), run(false));
            assert_eq!(on, off, "{} `{}`", fixture.label(), entry.word);
            nodes += on.2;
        }
    }
    assert!(nodes > 100, "the traces held {nodes} nodes");
}

/// Words whose observed parse takes a different number of work steps than the ordinary parse (PanGloss#1142), with the exact (observed, ordinary) counts; an entry whose counts change, or that stops drifting, fails, so the fixing PR deletes it. The analyses still have to be equal.
const KNOWN_STEP_DRIFT: &[(&str, &str, usize, usize)] = &[
    (
        "machine:edge-cases/compound-member-stated-plural",
        "śşÿÿúŝ",
        671,
        682,
    ),
    (
        "machine:edge-cases/compound-member-stated-plural",
        "śþÿÿúŝ",
        662,
        673,
    ),
    (
        "machine:edge-cases/compound-member-stated-plural",
        "śşÿÿúŝûû",
        1345,
        1366,
    ),
    (
        "machine:edge-cases/compound-member-stated-plural",
        "ŝûüÿúŝúú",
        1360,
        1370,
    ),
];

#[test]
fn rejection_observer_keeps_the_early_root_gate_and_ordinary_cost() {
    use pg_rules::observations::{Decision, Recorder};

    struct RootPrunes(std::cell::Cell<usize>);
    impl Recorder for RootPrunes {
        fn record(&self, decision: Decision<'_>) {
            if matches!(decision, Decision::RootNotViable { .. }) {
                self.0.set(self.0.get() + 1);
            }
        }
    }

    let witness = RootPrunes(std::cell::Cell::new(0));
    let options = ParseOptions::default();
    let mut step_drift = Vec::new();
    let mut seen_drift = vec![false; KNOWN_STEP_DRIFT.len()];
    for fixture in discover() {
        let cases = fixture.load_words_yaml();
        if cases.skip_in_generic_replay().is_some() {
            continue;
        }
        let grammar = std::sync::Arc::new(fixture.load_grammar_with_settings(&cases.morpher));
        let morpher = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                early_root_check_from: Some(0),
                ..Default::default()
            })
            .build(grammar.clone());
        for case in &cases.words {
            let ordinary = morpher.parse_word_opts(&case.word, &options);
            let (observed, stopped) = {
                let budget = morpher.word_budget();
                let out = morpher
                    .parse_word_run(
                        &case.word,
                        &options,
                        &pg_parse::ParseRun::default()
                            .observer(&witness)
                            .budget(&budget),
                    )
                    .0;
                (out, budget.work_limit_reached())
            };
            assert!(!stopped);
            assert_eq!(observed.analyses, ordinary.analyses);
            assert_eq!(observed.structured, ordinary.structured);
            let label = fixture.label();
            let known = KNOWN_STEP_DRIFT
                .iter()
                .position(|(l, w, _, _)| *l == label && *w == case.word);
            let counts = (observed.work_steps, ordinary.work_steps);
            match known {
                Some(i) => {
                    seen_drift[i] = true;
                    let (_, _, want_observed, want_ordinary) = KNOWN_STEP_DRIFT[i];
                    if counts != (want_observed, want_ordinary) {
                        step_drift.push(format!(
                            "{label} {}: observed {} steps, ordinary {}; KNOWN_STEP_DRIFT pins {want_observed} and {want_ordinary}",
                            case.word, counts.0, counts.1
                        ));
                    }
                }
                None if counts.0 != counts.1 => step_drift.push(format!(
                    "{label} {}: observed {} steps, ordinary {}",
                    case.word, counts.0, counts.1
                )),
                None => {}
            }
        }
    }
    for (seen, (label, word, _, _)) in seen_drift.iter().zip(KNOWN_STEP_DRIFT) {
        if !seen {
            step_drift.push(format!(
                "{label} {word}: listed in KNOWN_STEP_DRIFT but not replayed"
            ));
        }
    }
    assert!(
        step_drift.is_empty(),
        "the observer changed the work steps of {} words (or differs from KNOWN_STEP_DRIFT):\n{}",
        step_drift.len(),
        step_drift.join("\n")
    );
    assert!(
        witness.0.get() > 0,
        "fixtures must exercise root viability pruning"
    );
}
