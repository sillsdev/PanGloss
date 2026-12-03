//! The lazy yes/no screen equals the edit-0 probe on the cascade fuzz gate's generated grammars (#651).

mod cascade_fuzz;

use std::collections::BTreeSet;

use cascade_fuzz::alphabet::Alphabet;
use cascade_fuzz::gen::{generate, AlphabetKind, Generated, Plan};
use cascade_fuzz::hc;
use pg_foma::cascade_intersect::{build_cascade, check_all};
use pg_foma_runtime::cascade::analyzer::CascadeAnalyzer;
use pg_foma_runtime::cascade::product::Outcome;
use pg_foma_runtime::cascade::screen::{Screen, ScreenCaps, Screened};
use pg_foma_runtime::cascade::BuildMeter;
use pg_foma_runtime::cascade::ReduceCaps;

fn forms(generated: &Generated) -> Vec<String> {
    let alpha = match generated.plan.alphabet {
        AlphabetKind::Small => Alphabet::small(),
        AlphabetKind::Large => Alphabet::large(),
        AlphabetKind::SpellerKinds => Alphabet::speller_kinds(),
    };
    alpha.segs.iter().flat_map(|s| s.reps.clone()).collect()
}

#[derive(Default, Debug)]
struct Tally {
    grammars: u64,
    words: u64,
    yes: u64,
    no: u64,
    undecided: u64,
    /// Words where the screen over reduced layers and over raw layers gave different answers.
    reduced_vs_raw: Vec<String>,
    mismatches: Vec<String>,
}

#[test]
fn screen_equals_probe_on_the_fuzz_gate_grammars() {
    let seeds: u64 = std::env::var("CASCADE_FUZZ_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60);
    let mut t = Tally::default();
    for seed in 0..seeds {
        let generated = generate(&Plan::for_seed(seed));
        let Ok(grammar) = hc::load(&generated) else {
            continue;
        };
        let grammar: &'static pg_grammar::model::Grammar = Box::leak(Box::new(grammar));
        if !check_all(grammar, generated.supplied_roots).is_empty() {
            continue;
        }
        let mut meter = BuildMeter::default_limits();
        let Ok((layers, _)) = build_cascade(grammar, generated.supplied_roots, &mut meter) else {
            continue;
        };
        let analyzer = CascadeAnalyzer::new(layers);
        let refs = analyzer.layers().layer_refs();
        let reduced = analyzer.layers().screen_layers(ReduceCaps::default());
        let reduced_refs = reduced.refs();
        let mut screen = Screen::new(&reduced_refs, ScreenCaps::default());
        let mut raw_screen = Screen::new(&refs, ScreenCaps::default());
        let morpher = hc::morpher(grammar, &generated.morpher);
        let generated_set = hc::generated_words(&morpher, grammar, &generated, 120);
        let randoms = hc::random_strings(&generated, &forms(&generated), &generated_set, 60);
        let words: BTreeSet<&String> = generated_set.iter().chain(randoms.iter()).collect();
        t.grammars += 1;
        for word in words {
            let surface = grammar.strata.last().unwrap();
            let table = &grammar.char_tables[surface.table.0 as usize];
            if pg_grammar::segment::segment(table, word).is_err() {
                continue;
            }
            let ids = &analyzer.layers().char_ids;
            let tokens: Option<Vec<u32>> = pg_grammar::nfd::nfd(word)
                .chars()
                .map(|c| ids.get(&c).copied())
                .collect();
            let Some(tokens) = tokens else { continue };
            let probe = match analyzer.propose(&tokens) {
                Outcome::Complete { graph, .. } => graph.start.is_some(),
                Outcome::Incomplete { .. } => continue,
            };
            // twice: cold and warm must agree
            for _ in 0..2 {
                t.words += 1;
                let answer = screen.screen(&tokens);
                if answer != raw_screen.screen(&tokens) {
                    t.reduced_vs_raw.push(format!(
                        "seed {seed} {word:?}: reduced and raw screens differ"
                    ));
                }
                match answer {
                    Screened::Yes => {
                        t.yes += 1;
                        if !probe {
                            t.mismatches
                                .push(format!("seed {seed} {word:?}: screen yes, probe no"));
                        }
                    }
                    Screened::No => {
                        t.no += 1;
                        if probe {
                            t.mismatches
                                .push(format!("seed {seed} {word:?}: screen no, probe yes"));
                        }
                    }
                    Screened::Undecided(_) => t.undecided += 1,
                }
            }
        }
    }
    println!("{t:?}");
    assert!(t.mismatches.is_empty(), "{:?}", t.mismatches);
    assert!(t.reduced_vs_raw.is_empty(), "{:?}", t.reduced_vs_raw);
    assert_eq!(
        t.undecided, 0,
        "default caps must decide every fuzz word: {t:?}"
    );
    assert!(
        t.grammars > 5 && t.yes > 50 && t.no > 50,
        "too little coverage: {t:?}"
    );
}

/// With guessing off, a screen `no` is a word HC parses to nothing with guessing off (#734).
#[test]
fn a_screen_no_agrees_with_hc_run_with_guessing_off() {
    let (mut nos, mut grammars) = (0u64, 0u64);
    let mut wrong = Vec::new();
    for seed in 0..40u64 {
        let generated = generate(&Plan::for_seed(seed));
        let Ok(grammar) = hc::load(&generated) else {
            continue;
        };
        let grammar: &'static pg_grammar::model::Grammar = Box::leak(Box::new(grammar));
        if !check_all(grammar, generated.supplied_roots).is_empty() {
            continue;
        }
        let mut meter = BuildMeter::default_limits();
        let Ok((layers, _)) = build_cascade(grammar, generated.supplied_roots, &mut meter) else {
            continue;
        };
        let analyzer = CascadeAnalyzer::new(layers);
        let reduced = analyzer.layers().screen_layers(ReduceCaps::default());
        let reduced_refs = reduced.refs();
        let mut screen = Screen::new(&reduced_refs, ScreenCaps::default());
        let morpher = hc::morpher(grammar, &generated.morpher).with_guess_roots(false);
        let generated_set = hc::generated_words(&morpher, grammar, &generated, 120);
        let randoms = hc::random_strings(&generated, &forms(&generated), &generated_set, 60);
        grammars += 1;
        for word in generated_set.iter().chain(randoms.iter()) {
            let ids = &analyzer.layers().char_ids;
            let tokens: Option<Vec<u32>> = pg_grammar::nfd::nfd(word)
                .chars()
                .map(|c| ids.get(&c).copied())
                .collect();
            let Some(tokens) = tokens else { continue };
            if screen.screen(&tokens) == Screened::No {
                nos += 1;
                let parsed = hc::parse(&morpher, grammar, word);
                if parsed.analysis_count() != 0 {
                    wrong.push(format!("seed {seed} {word:?}: screen no, HC parses"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    assert!(
        grammars > 5 && nos > 50,
        "too little coverage: {grammars} {nos}"
    );
}
