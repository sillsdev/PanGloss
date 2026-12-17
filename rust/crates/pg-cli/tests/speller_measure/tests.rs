use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::config::{
    counts_weight_variants, edit_tiers, read_types, split_types, validate_counts_weights, Config,
    CountsCfg, Part, Rng, Split, DEFAULT_WEIGHTS,
};
use super::report::{paired_counts, render, screen_works, verdict, weights_verdicts};
use super::typos::{
    adjacency, adjacent_pool, default_layout, is_word_text, one_edit, osa, own_swaps,
    parse_real_typos, pick, qwerty_pool, se_pool, segment_typo, uniform_pool, units, Stream,
    OVERLAPS_OWN_SOURCES, SOUND_NEIGHBOURS,
};
use super::{keyboard_table, measure, Case, GrammarRow, Tier};

#[test]
fn speller_measure_harness_runs_on_the_fixture_grammar() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grammar = data.join("tests/data/speller_measure_fixture.xml");
    let words = data.join("tests/data/speller_measure_fixture_words.txt");
    let cfg = Config {
        accepted_words: 6,
        min_len: 3,
        max_len: 14,
        timeout_ms: 5000,
        seed: 7,
        baseline: true,
        keyboard: Some("qwerty".to_string()),
        table: true,
        unit_table: false,
        edit_one: true,
        edit_two: true,
        max_candidates: 0,
        counts: CountsCfg::default(),
    };
    let real = parse_real_typos(
        "# comment\nkt\tkat\t#_del1\nkaat\tkat\t#_add1\ntkaa\ttaka\t#_trans\nnone\ttaka\n",
    );
    assert_eq!(real.len(), 3, "rows without a tag are dropped");
    let rows = measure(
        "fixture",
        &grammar,
        Some(&words),
        &cfg,
        uniform_pool,
        &[
            Stream::Uniform,
            Stream::OwnPairs,
            Stream::Phonetic,
            Stream::Mixed,
            Stream::Real,
            Stream::Keyboard,
        ],
        Some(&real),
        "sme",
    );
    let by = |s: Stream| rows.iter().find(|r| r.stream == s).unwrap();
    let row = by(Stream::Uniform);
    assert_eq!(row.accepted_corpus, 6, "every fixture word is accepted");
    assert!(row.e1.n > 0 && row.e2.n > 0);
    assert!(
        screen_works(row, true, true),
        "the screen backs every E1 answer"
    );
    assert!(by(Stream::Real).e1.n > 0, "recorded typos are replayed");
    assert!(by(Stream::Real).e1.by_tag.contains_key("_del1"));
    // The fixture alphabet is a, t, k: only the independent table swaps (t/d, k/g, aa/a make words outside it, so are not rejected by the grammar).
    assert!(by(Stream::Phonetic).e1.n + by(Stream::Phonetic).e2.n > 0);
    assert!(by(Stream::Keyboard).e1.n > 0, "keyboard slips make typos");
    assert!(render(&rows, &cfg).contains("| fixture | uniform | 1 |"));
    // The table arm asks the same typos as the main arm, so both count the same requests.
    let with = rows
        .iter()
        .find(|r| r.stream == Stream::Keyboard && r.table.is_some())
        .expect("a table arm runs");
    assert_eq!(with.table.as_deref(), Some("cldr:en-t-k0-windows"));
    assert_eq!(with.e1.n, by(Stream::Keyboard).e1.n);
    assert!(render(&rows, &cfg).contains("## Keyboard cost table against none"));
}

#[test]
fn tamil99_has_no_table_arm_and_has_sign_keys() {
    let cfg = Config {
        accepted_words: 6,
        min_len: 3,
        max_len: 14,
        timeout_ms: 5000,
        seed: 7,
        baseline: false,
        keyboard: None,
        table: true,
        unit_table: false,
        edit_one: true,
        edit_two: true,
        max_candidates: 0,
        counts: CountsCfg::default(),
    };
    assert!(keyboard_table(&cfg, "tam").is_none());
    assert!(keyboard_table(&cfg, "swh").is_some());
    // Vowel signs and the parts of two-part vowels slip to the sign of the key beside their vowel's.
    for sign in [
        '\u{0BBE}', '\u{0BBF}', '\u{0BC0}', '\u{0BC1}', '\u{0BC2}', '\u{0BC6}', '\u{0BC7}',
        '\u{0BC8}', '\u{0BD7}',
    ] {
        let slips = adjacent_pool("tamil99", Some(&sign.to_string()));
        assert!(!slips.is_empty(), "{sign:?} has no neighbour");
    }
    assert!(near("tamil99", '\u{0BC6}').contains(&'\u{0BC7}'));
}

#[test]
fn segment_typo_swaps_a_multigraph_as_one_segment() {
    let swaps = vec![("ch".to_string(), "k".to_string())];
    let mut rng = Rng(1);
    let t = segment_typo(&mut rng, "mache", &swaps).unwrap();
    assert_eq!(t, "make");
    assert_eq!(osa(&units("mache"), &units(&t)), 2);
    assert!(segment_typo(&mut rng, "mate", &swaps).is_none());
}

#[test]
fn own_swaps_come_from_the_grammar_pairs() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    // The fixture grammar has no phonological rules or multigraphs, so it states no pairs.
    assert!(own_swaps(&data.join("tests/data/speller_measure_fixture.xml")).is_empty());
}

#[test]
fn overlap_rows_are_in_the_table() {
    for o in OVERLAPS_OWN_SOURCES {
        assert!(SOUND_NEIGHBOURS.iter().any(|(a, _)| a == o), "{o}");
    }
}

#[test]
fn real_stream_runs_only_on_the_sme_tag() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grammar = data.join("tests/data/speller_measure_fixture.xml");
    let words = data.join("tests/data/speller_measure_fixture_words.txt");
    let cfg = Config {
        accepted_words: 6,
        min_len: 3,
        max_len: 14,
        timeout_ms: 5000,
        seed: 7,
        baseline: false,
        keyboard: None,
        table: false,
        unit_table: false,
        edit_one: true,
        edit_two: true,
        max_candidates: 0,
        counts: CountsCfg::default(),
    };
    let real = parse_real_typos("kt\tkat\t#_del1\n");
    let rows = measure(
        "other",
        &grammar,
        Some(&words),
        &cfg,
        uniform_pool,
        &[Stream::Uniform, Stream::Real],
        Some(&real),
        "swh",
    );
    assert_eq!(rows.len(), 1, "no real row for another language");
}

/// The adjacency fixture, read as a typist sees it.
fn near(layout: &str, key: char) -> Vec<char> {
    adjacency()[layout][&key].clone()
}

#[test]
fn units_keep_a_tamil_consonant_with_its_pulli() {
    // கப்பல் is four units: க, ப், ப, ல்.
    let word = "\u{0B95}\u{0BAA}\u{0BCD}\u{0BAA}\u{0BB2}\u{0BCD}";
    assert!(is_word_text(word), "a word with a pulli is kept");
    assert_eq!(units(word).len(), 4);
    // Losing a consonant with its pulli is one edit, not two (#1351).
    let typo = "\u{0B95}\u{0BAA}\u{0BB2}\u{0BCD}";
    assert_eq!(osa(&units(word), &units(typo)), 1);
    // A precomposed letter and its decomposition are the same unit.
    assert_eq!(units("\u{00E9}"), units("e\u{0301}"));
}

#[test]
fn adjacency_fixture_is_symmetric_and_has_the_three_layouts() {
    for layout in ["qwerty", "azerty", "tamil99", "se"] {
        let table = &adjacency()[layout];
        assert!(table.len() >= 26 || layout == "tamil99", "{layout}");
        for (key, near) in table {
            assert!(
                !near.contains(key),
                "{layout} {key} is not its own neighbour"
            );
            for n in near {
                assert!(
                    table[n].contains(key),
                    "{layout}: {key} and {n} touch one way only"
                );
            }
        }
    }
    // Written down from the physical boards: the keys that differ between QWERTY and AZERTY.
    assert!(near("qwerty", 'a').contains(&'q') && !near("qwerty", 'a').contains(&'e'));
    assert!(near("azerty", 'a').contains(&'z') && near("azerty", 'a').contains(&'q'));
    assert!(near("tamil99", '\u{0B95}').contains(&'\u{0BAA}'));
}

#[test]
fn keyboard_pool_slips_to_a_touching_key_and_keeps_marks() {
    assert_eq!(adjacent_pool("qwerty", Some("g")).len(), 6);
    let grounded: HashSet<String> = near("qwerty", 'g').iter().map(char::to_string).collect();
    for (u, _) in adjacent_pool("qwerty", Some("g")) {
        assert!(grounded.contains(&u));
    }
    // A Tamil consonant with its pulli slips to a neighbour consonant with the same pulli.
    let ka = units("\u{0B95}\u{0BCD}").remove(0);
    let slips = adjacent_pool("tamil99", Some(&ka));
    assert!(!slips.is_empty());
    assert!(slips.iter().all(|(u, _)| u.ends_with('\u{0BCD}')));
    // A key the layout does not have falls back to uniform in `pick`.
    let alphabet = vec!["x".to_string(), "y".to_string()];
    let mut rng = Rng(3);
    assert!(pick(
        &mut rng,
        qwerty_pool(Some("\u{0B95}"), &alphabet),
        &alphabet,
        None
    )
    .is_some());
}

#[test]
fn keyboard_edits_are_one_unit_apart_and_a_substitution_touches() {
    let word = units("katat");
    let alphabet = units("katg");
    let mut seen_sub = false;
    for seed in 0..200u64 {
        let mut rng = Rng(seed);
        let t = one_edit(&mut rng, &word, &alphabet, qwerty_pool);
        if t.len() == word.len() && osa(&word, &t) == 1 {
            // A substitution: the unit that changed is a neighbour of the unit it replaced.
            if let Some(i) = (0..t.len()).find(|i| t[*i] != word[*i]) {
                let from = word[i].chars().next().unwrap();
                if !near("qwerty", from).contains(&t[i].chars().next().unwrap()) {
                    // Only a transposition changes two places; a single changed place must touch.
                    assert!((i + 1 < t.len()) && t[i] == word[i + 1], "seed {seed}");
                } else {
                    seen_sub = true;
                }
            }
        }
    }
    assert!(seen_sub);
}

#[test]
fn keyboard_stream_repeats_its_numbers_for_a_seed() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grammar = data.join("tests/data/speller_measure_fixture.xml");
    let words = data.join("tests/data/speller_measure_fixture_words.txt");
    let run = |seed: u64, keyboard: Option<&str>| {
        let cfg = Config {
            accepted_words: 6,
            min_len: 3,
            max_len: 14,
            timeout_ms: 5000,
            seed,
            baseline: false,
            keyboard: keyboard.map(str::to_string),
            table: false,
            unit_table: false,
            edit_one: true,
            edit_two: true,
            max_candidates: 0,
            counts: CountsCfg::default(),
        };
        measure(
            "fixture",
            &grammar,
            Some(&words),
            &cfg,
            uniform_pool,
            &[Stream::Uniform, Stream::Keyboard],
            None,
            "swh",
        )
        .iter()
        .flat_map(|r| {
            [&r.e1, &r.e2].map(|t| (t.n, t.top1, t.top5, t.rank_sum, t.ranked, t.no_swap))
        })
        .collect::<Vec<_>>()
    };
    let first = run(11, None);
    assert_eq!(first, run(11, None), "the same seed gives the same numbers");
    assert!(first.iter().any(|t| t.0 > 0));
    // Another layout is still a valid run.
    assert!(run(11, Some("azerty")).iter().any(|t| t.0 > 0));
}

/// 2,000 invented word types with counts 1 to 40.
fn invented_types() -> Vec<(String, u64)> {
    (0..2000u64)
        .map(|i| (format!("w{i:04}x"), 1 + (i * 7919) % 40))
        .collect()
}

#[test]
fn split_repeats_and_deals_every_token_once() {
    let types = invented_types();
    let cfg = CountsCfg::default();
    let a = split_types(&types, &cfg);
    let b = split_types(&types, &cfg);
    assert_eq!(
        (&a.train, &a.unseen, &a.seen),
        (&b.train, &b.unseen, &b.seen),
        "the same seed gives the same split"
    );
    let total: u64 = types.iter().map(|(_, c)| c).sum();
    let train: u64 = a.train.iter().map(|(_, c)| c).sum();
    assert_eq!(train + a.held_tokens, total, "every token is dealt once");
    let share = 100.0 * a.held_tokens as f64 / total as f64;
    assert!((share - 20.0).abs() < 2.0, "held-out share {share}");
    let other = split_types(
        &types,
        &CountsCfg {
            split_seed: 7,
            ..cfg.clone()
        },
    );
    assert_ne!(a.train, other.train, "another seed gives another split");
    // File order does not matter.
    let mut reversed = types.clone();
    reversed.reverse();
    assert_eq!(a.train.len(), split_types(&reversed, &cfg).train.len());
}

#[test]
fn tune_and_report_targets_share_no_word_and_seen_has_a_training_token() {
    let types = invented_types();
    let tune = split_types(
        &types,
        &CountsCfg {
            part: Part::Tune,
            ..CountsCfg::default()
        },
    );
    let report = split_types(&types, &CountsCfg::default());
    let targets =
        |s: &Split| -> HashSet<String> { s.unseen.iter().chain(&s.seen).cloned().collect() };
    let (t, r) = (targets(&tune), targets(&report));
    assert!(!t.is_empty() && !r.is_empty());
    assert!(
        t.is_disjoint(&r),
        "a word is a tuning or a report target, never both"
    );
    assert_eq!(tune.tune_types + tune.report_types, tune.held_types);
    assert_eq!(t.len(), tune.tune_types);
    assert_eq!(r.len(), report.report_types);
    let train: HashMap<&str, u64> = report.train.iter().map(|(w, c)| (w.as_str(), *c)).collect();
    assert!(report
        .unseen
        .iter()
        .all(|w| !train.contains_key(w.as_str())));
    assert!(report.seen.iter().all(|w| train.contains_key(w.as_str())));
    assert!(!report.unseen.is_empty() && !report.seen.is_empty());
    // A target is a held-out word: it has at least one token in the list.
    let listed: HashSet<&str> = types.iter().map(|(w, _)| w.as_str()).collect();
    assert!(r.iter().all(|w| listed.contains(w.as_str())));
}

#[test]
fn types_are_read_from_tsv_and_json() {
    let dir = std::env::temp_dir().join(format!("speller-measure-types-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tsv = dir.join("types.txt");
    std::fs::write(&tsv, "form\tcount\nbb\t3\naa\t2\nbb\t1\nnocount\n").unwrap();
    assert_eq!(
        read_types(&tsv),
        vec![("aa".to_string(), 2), ("bb".to_string(), 4)]
    );
    let json = dir.join("types.json");
    std::fs::write(&json, r#"{"cc": 2.4, "dd": 0.2}"#).unwrap();
    assert_eq!(
        read_types(&json),
        vec![("cc".to_string(), 2), ("dd".to_string(), 1)]
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn paired_counts_match_a_worked_example() {
    // 10 typos: 3 better, 1 worse, 6 the same.
    let a = [
        false, false, false, true, true, true, false, true, false, true,
    ];
    let b = [
        true, true, true, false, true, true, false, true, false, true,
    ];
    let (better, worse, mean, lo, hi, mdd) = paired_counts(&a, &b);
    assert_eq!((better, worse), (3, 1));
    assert!((mean - 20.0).abs() < 1e-9);
    assert!(lo < mean && mean < hi);
    // mdd = 2.8 * sqrt(0.4 / 10) in points
    assert!((mdd - 280.0 * (0.04f64).sqrt()).abs() < 1e-9);
    assert_eq!(paired_counts(&a, &a).0, 0);
}

#[test]
fn counts_arm_runs_on_held_out_words_of_the_fixture() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grammar = data.join("tests/data/speller_measure_fixture.xml");
    let dir = std::env::temp_dir().join(format!("speller-measure-counts-{}", std::process::id()));
    let cfg = Config {
        accepted_words: 6,
        min_len: 3,
        max_len: 14,
        timeout_ms: 5000,
        seed: 7,
        baseline: false,
        keyboard: None,
        table: false,
        unit_table: false,
        edit_one: true,
        edit_two: true,
        max_candidates: 0,
        counts: CountsCfg {
            split: Some(data.join("tests/data/speller_measure_fixture_types.txt")),
            held_out_pct: 50,
            tune_pct: 0,
            dir: Some(dir.clone()),
            weights: vec![
                weights_file(&dir, "w-0.toml", 0.0),
                weights_file(&dir, "w-big.toml", 0.4),
            ],
            counts_table: true,
            ..CountsCfg::default()
        },
    };
    let rows = measure(
        "fixture",
        &grammar,
        None,
        &cfg,
        uniform_pool,
        &[Stream::Uniform],
        None,
        "swh",
    );
    let with = |counts: bool, pop: &str| {
        rows.iter()
            .find(|r| r.counts.is_some() == counts && r.population == pop)
            .unwrap_or_else(|| panic!("row counts={counts} {pop}"))
    };
    // One run: the arm without counts, the counts arm with default weights and one per weights file, all with the table.
    for pop in ["unseen", "seen"] {
        let arms: Vec<_> = rows
            .iter()
            .filter(|r| r.population == pop && r.counts.is_some())
            .collect();
        assert_eq!(arms.len(), 3, "default plus two weights files ({pop})");
        assert!(
            arms.iter().all(|r| r.table.is_some()),
            "every counts arm sends the table"
        );
        assert!(
            arms.iter().all(|r| r.e1.n == arms[0].e1.n),
            "the same typos"
        );
    }
    for pop in ["unseen", "seen"] {
        assert_eq!(
            with(false, pop).e1.n,
            with(true, pop).e1.n,
            "both arms answer the same typos"
        );
    }
    assert!(
        with(true, "seen").e1.n + with(true, "unseen").e1.n > 0,
        "some held-out word made a typo"
    );
    let text = render(&rows, &cfg);
    assert!(text.contains("## Counts against none (#1389)"));
    assert!(text.contains("## Split behind the counts runs (#1389)"));
    assert!(text.contains("counts, default weights]"));
    assert!(text.contains("counts, weights w-big.toml]"));
    assert!(text.contains("## Weights verdicts (#1384)"));
    std::fs::remove_dir_all(&dir).ok();
}

/// A complete weights file with this `units_per_nat`.
fn weights_file(dir: &Path, name: &str, units_per_nat: f64) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!("format = \"pangloss-suggest-weights/v1\"\nlanguage = \"default\"\n[edit]\nsub = 1.0\nins = 1.0\ndel = 1.0\ntrans = 1.0\n[variant]\ncase = 0.0\ndiacritic = 0.0\nscript = 0.0\n[tier]\nedit1_offset = 0.0\nedit2_offset = 101.0\n[wordlist]\nvouched_cost_scale = 0.0\n[frequency]\nunits_per_nat = {units_per_nat}\n[keyboard]\nscale = 1.0\n"),
    )
    .unwrap();
    path
}

#[test]
fn every_weights_file_is_its_own_arm_after_the_default() {
    let v = counts_weight_variants(&[PathBuf::from("a.toml"), PathBuf::from("b.toml")]);
    assert_eq!(
        v,
        vec![
            None,
            Some(PathBuf::from("a.toml")),
            Some(PathBuf::from("b.toml"))
        ]
    );
    assert_eq!(counts_weight_variants(&[]), vec![None]);
}

#[test]
fn a_tuned_file_ships_only_with_a_report_gain_of_one_mdd() {
    // Gain 1.2 on MDD 1.1 with CI above 0 clears; 1.0 on MDD 1.1, CI touching 0, or no gain do not.
    assert_eq!(
        verdict(Part::Report, 1.2, 0.2, 1.1, 0.0, 0.5).1,
        "VERDICT SHIP"
    );
    assert_eq!(
        verdict(Part::Report, 1.2, 0.0, 1.1, 0.0, 0.5).1,
        "VERDICT HOLD"
    );
    assert_eq!(
        verdict(Part::Report, 1.0, 0.1, 1.1, 0.0, 0.5).1,
        "VERDICT HOLD"
    );
    assert_eq!(
        verdict(Part::Report, 0.0, 0.0, 0.0, 0.0, 0.5).1,
        "VERDICT HOLD"
    );
    // A top-5 loss of more than its MDD holds a top-1 gain back.
    assert_eq!(
        verdict(Part::Report, 3.0, 1.0, 1.1, -0.6, 0.5).1,
        "VERDICT HOLD"
    );
    // On the tune split a gain only names a candidate.
    assert_eq!(verdict(Part::Tune, 3.0, 1.0, 1.1, 0.0, 0.5).0, "tune");
    assert_ne!(
        verdict(Part::Tune, 3.0, 1.0, 1.1, 0.0, 0.5).1,
        "VERDICT SHIP"
    );
}

#[test]
fn sme_types_on_the_sami_layout_and_its_table_has_the_sami_letters() {
    assert_eq!(default_layout("sme"), "se");
    assert_eq!(default_layout("tam"), "tamil99");
    assert_eq!(default_layout("swh"), "qwerty");
    let mut cfg = Config::from_env();
    cfg.keyboard = None;
    let (table, source) = keyboard_table(&cfg, "sme").expect("sme has a table");
    assert_eq!(source, "cldr:se-t-k0-windows");
    // The base-layer letters touch their neighbours on the table and in the typist's adjacency, even as NFD units from `units()`.
    assert!(table["sub"]["š"].is_object());
    assert!(near("se", 'š').contains(&'á') && near("se", 'š').contains(&'a'));
    let nfd_sh = &units("š")[0];
    let nfd_a_acute = &units("á")[0];
    let pool: Vec<String> = se_pool(Some(nfd_sh), &[])
        .into_iter()
        .map(|(u, _)| u)
        .collect();
    assert!(pool.contains(nfd_a_acute), "NFD š slips to NFD á: {pool:?}");
    assert!(pool.iter().any(|u| u == "a"), "NFD š slips to a: {pool:?}");
    assert!(
        !pool.iter().any(|u| u.contains('\u{030C}')),
        "NFD š does not carry its caron onto neighbours: {pool:?}"
    );
    // Substituting on a Sami word with NFD accented units produces valid one-unit keyboard neighbours.
    let word = units("šáčž");
    let alphabet = units("aásešcčzž");
    for seed in 0..100u64 {
        let mut rng = Rng(seed);
        let t = one_edit(&mut rng, &word, &alphabet, se_pool);
        assert!(t.iter().all(|u| units(u).len() == 1), "seed {seed}: {t:?}");
    }
}

#[test]
fn weights_config_validation_and_malformed_toml_fail_fast() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("speller-measure-wval-{}", std::process::id()));
    let a = weights_file(&dir.join("a"), "w.toml", 0.1);
    let b = weights_file(&dir.join("b"), "w.toml", 0.2);
    let bad = dir.join("bad.toml");
    std::fs::write(&bad, "not = [valid toml").unwrap();
    let invalid = |split: Option<PathBuf>, weights: Vec<PathBuf>| {
        let c = CountsCfg {
            split,
            weights,
            ..Default::default()
        };
        std::panic::catch_unwind(|| validate_counts_weights(&c)).is_err()
    };
    assert!(invalid(None, vec![a.clone()]));
    assert!(invalid(Some(a.clone()), vec![dir.join("nope.toml")]));
    assert!(invalid(Some(a.clone()), vec![a.clone(), b]));
    validate_counts_weights(&CountsCfg {
        split: Some(a.clone()),
        weights: vec![a],
        ..Default::default()
    });
    let mut cfg = Config::from_env();
    cfg.keyboard = None;
    cfg.counts = CountsCfg {
        counts_from: Some(data.join("tests/data/speller_measure_fixture_types.txt")),
        weights: vec![bad],
        ..Default::default()
    };
    let res = std::panic::catch_unwind(|| {
        measure(
            "f",
            &data.join("tests/data/speller_measure_fixture.xml"),
            None,
            &cfg,
            uniform_pool,
            &[Stream::Uniform],
            None,
            "swh",
        )
    });
    std::fs::remove_dir_all(&dir).ok();
    let msg = res
        .err()
        .and_then(|e| e.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    assert!(msg.contains("weights probe failed"), "{msg}");
}

#[test]
fn weights_verdicts_refuses_ship_when_capped() {
    let row = |counts: &str, hit: bool, deadline: usize, work_cap: usize| GrammarRow {
        name: "g".into(),
        stream: Stream::Real,
        baseline: false,
        table: None,
        counts: Some(counts.into()),
        population: "seen".into(),
        accepted_corpus: 20,
        accepted_stem: 0,
        e2: Default::default(),
        load_start: "0".into(),
        load_end: "0".into(),
        e1: Tier {
            n: 20,
            per_typo: (1..=20).map(|i| (i, hit, hit, 1.0)).collect(),
            deadline,
            work_cap,
            ..Default::default()
        },
    };
    let ok = weights_verdicts(
        &[
            row(DEFAULT_WEIGHTS, false, 0, 0),
            row("weights w.toml", true, 0, 0),
        ],
        Part::Report,
    );
    assert!(ok.contains("| VERDICT SHIP |"), "{ok}");
    for (a_cap, b_dl) in [(0, 1), (1, 0)] {
        let out = weights_verdicts(
            &[
                row(DEFAULT_WEIGHTS, false, 0, a_cap),
                row("weights w.toml", true, b_dl, 0),
            ],
            Part::Report,
        );
        assert!(
            out.contains("| INCONCLUSIVE") && !out.contains("| VERDICT SHIP |"),
            "{out}"
        );
    }
}

#[test]
fn recorded_misspellings_are_counted_by_edit_tier() {
    let case = |o: &str, t: &str| Case {
        original: o.to_string(),
        recorded: Some((t.to_string(), "tag".to_string())),
    };
    let cases = [
        case("abcd", "abcd"),
        case("abcd", "abce"),
        case("abcd", "abdc"),
        case("abcd", "abxx"),
        case("abcd", "xyzw"),
    ];
    assert_eq!(edit_tiers(&cases), [2, 1, 1]);
}

#[test]
fn stream_names_parse() {
    assert_eq!(Stream::parse_list("all").len(), 6);
    assert_eq!(
        Stream::parse_list("uniform, real"),
        vec![Stream::Uniform, Stream::Real]
    );
}
