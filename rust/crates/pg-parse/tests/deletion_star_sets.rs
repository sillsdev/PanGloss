//! Where one restored segment node per gap holds a set of sounds, every reading found without the deletion filter is still found; each invented grammar loses one when one reader of such a node ignores the set.
use pg_parse::engine_config::{EngineConfig, EngineSwitches, SearchSwitches};
use pg_parse::{Morpher, ParseOptions, ParseOutcome, ParseRun};
use pg_rules::observations::{Decision, Recorder};
use pg_rules::trace::TreeTraceSink;
use std::sync::Arc;

/// What reads the node, the grammar, and a word it reads through that reader.
const CASES: &[(&str, &str, &str)] = &[
    (
        "a deletion site inside the node",
        include_str!("deletion_star_sets_cases/inside-a-star.xml"),
        "k",
    ),
    (
        "a changing rule whose target and environment come from the node",
        include_str!("deletion_star_sets_cases/target-and-context-in-a-star.xml"),
        "i",
    ),
    (
        "a second deletion joining the node",
        include_str!("deletion_star_sets_cases/joined-restorations.xml"),
        "i",
    ),
    (
        "the duplicate check of two shapes",
        include_str!("deletion_star_sets_cases/duplicate-stars.xml"),
        "ki",
    ),
];

fn morpher(xml: &str, deletion_tails: bool) -> Morpher {
    let grammar = Arc::new(pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e:?}")));
    EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(EngineSwitches {
            search: SearchSwitches {
                deletion_tails,
                ..SearchSwitches::default()
            },
            ..Default::default()
        })
        .build(grammar)
}

fn readings(outcome: &ParseOutcome) -> Vec<String> {
    let mut readings: Vec<String> = outcome.analyses.iter().map(|a| format!("{a:?}")).collect();
    readings.sort();
    readings.dedup();
    readings
}

#[test]
fn every_reader_of_a_set_keeps_the_readings() {
    for (name, xml, word) in CASES {
        let (on, off) = (morpher(xml, true), morpher(xml, false));
        assert!(
            on.deletion_tail_report().acts(),
            "{name}: the filter is off"
        );
        let want = readings(&off.parse_word(word));
        assert!(!want.is_empty(), "{name}: {word} has no reading");
        let got = readings(&on.parse_word(word));
        for reading in &want {
            assert!(got.contains(reading), "{name}: {word} lost {reading}");
        }
    }
}

struct Listener;

impl Recorder for Listener {
    fn record(&self, _decision: Decision<'_>) {}
}

#[test]
fn an_observed_parse_with_sets_spends_the_steps_of_an_ordinary_one() {
    let options = ParseOptions::default();
    for (name, xml, word) in CASES {
        let parser = morpher(xml, true);
        let plain = parser.parse_word_opts(word, &options);
        let run = ParseRun::default().observer(&Listener);
        let observed = parser.parse_word_run(word, &options, &run).0;
        let sink = TreeTraceSink::new();
        let run = ParseRun::default().trace(&sink);
        let traced = parser.parse_word_run(word, &options, &run).0;
        let expected = readings(&plain);
        assert_eq!(expected, readings(&observed), "{name} (observed)");
        assert_eq!(plain.work_steps, observed.work_steps, "{name} (observed)");
        // `TreeTraceSink` bypasses `dispatch_shape` (#1891), so only an observed parse matches `plain`'s step count.
        assert_eq!(expected, readings(&traced), "{name} (traced)");
    }
}
