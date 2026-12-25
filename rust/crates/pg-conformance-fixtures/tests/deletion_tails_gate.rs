//! Every conformance fixture parsed with and without the restriction on where an undone deletion puts its segment back: the readings must be the same, as often.
#![allow(clippy::print_stderr)]

use pg_conformance_fixtures::discover;
use pg_parse::engine_config::{EngineConfig, EngineSwitches};
use pg_rules::cache::TailOff;

#[test]
fn undoing_deletions_in_fewer_places_keeps_every_fixture_reading() {
    let fixtures = discover();
    assert!(!fixtures.is_empty(), "no conformance fixtures discovered");
    let (mut parsed, mut limited) = (0usize, Vec::new());
    let (mut total, mut full_total) = (0, 0);
    // Grammars written for the restriction: where two deleted segments can meet it is off, and where only one can stand it acts.
    let (mut off_where_they_meet, mut acts_where_one_stands) = (false, false);
    for f in &fixtures {
        let words_yaml = f.load_words_yaml();
        if words_yaml.skip_in_generic_replay().is_some() {
            continue;
        }
        let variants = words_yaml
            .variants
            .iter()
            .map(|v| words_yaml.for_variant(v))
            .collect::<Vec<_>>();
        for words in std::iter::once(&words_yaml).chain(variants.iter()) {
            let grammar = std::sync::Arc::new(f.load_grammar_with_settings(&words.morpher));
            let morpher = |deletion_tails| {
                EngineConfig::cli()
                    .with_work_cap(usize::MAX)
                    .with_switches(EngineSwitches {
                        deletion_tails,
                        ..Default::default()
                    })
                    .build(grammar.clone())
            };
            let (on, off) = (morpher(true), morpher(false));
            let report = on.deletion_tail_report();
            if f.label().contains("deletion-cells-template-triggers") {
                assert!(
                    matches!(report.off, Some((_, TailOff::CanMeet))),
                    "{report:?}"
                );
                off_where_they_meet = true;
            }
            if f.label().contains("deletion-cells-template-single-trigger") {
                assert!(report.acts(), "{report:?}");
                acts_where_one_stands = true;
            }
            let options = pg_parse::ParseOptions::default()
                .with_guess_root(words.morpher.guess_roots.unwrap_or(false));
            let (mut work, mut full_work) = (0, 0);
            for w in &words.words {
                let (a, b) = (
                    on.parse_word_opts(&w.word, &options),
                    off.parse_word_opts(&w.word, &options),
                );
                let (got, base) = (
                    pg_parse::result_multiset(&a.analyses),
                    pg_parse::result_multiset(&b.analyses),
                );
                // sillsdev/machine#739: removing the impossible star between ss lets the filter read kss (`TWO|kss`), which off misses.
                if f.label().contains("iterative-epenthesis-cascade") && w.word == "kss" {
                    assert_eq!(got, vec!["TWO|kss".to_string()]);
                    assert!(base.is_empty(), "{base:?}");
                } else {
                    assert_eq!(got, base, "{}: {}", f.label(), w.word);
                }
                work += a.work_steps;
                full_work += b.work_steps;
                parsed += 1;
            }
            // Limiting can cost steps: +6.8% in rewrite-default-narrow, +1.7% in partial-rule-deleted-material.
            assert!(
                work * 10 <= full_work * 11,
                "{}: over 10% dearer, {full_work} -> {work}",
                f.label()
            );
            total += work;
            full_total += full_work;
            if f.label().contains("deletion-cells-template-single-trigger") {
                assert!(work < full_work, "{}: {full_work} -> {work}", f.label());
            }
            if work != full_work {
                limited.push(format!("{} {full_work} -> {work}", f.label()));
            }
        }
    }
    assert!(off_where_they_meet && acts_where_one_stands);
    assert!(parsed > 1000, "parsed only {parsed} words");
    assert!(!limited.is_empty(), "no fixture's deletions were limited");
    assert!(total < full_total, "in total: {full_total} -> {total}");
    eprintln!("{parsed} words, limited in {}: {limited:#?}", limited.len());
}
