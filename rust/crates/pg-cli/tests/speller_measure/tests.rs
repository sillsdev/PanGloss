use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::config::{
    build_counts_doc, choose_mixed_edits, counts_weight_variants, edit_tiers, read_types,
    split_types, validate_counts_weights, validate_mixed_e1_pct, Config, CountsCfg, DocJsonl, Part,
    Rng, Split, DEFAULT_MIXED_E1_PCT, DEFAULT_MIXED_MAX_CANDIDATES, DEFAULT_WEIGHTS,
};
use super::doc::{
    close_document_stats, doc_close_request, doc_open_requests, doc_step_request,
    drive_document_stats, parse_doc_jsonl, split_doc_chunks, DOC_CHUNK_BYTES,
};
use super::report::{
    evaluate_mixed_verdict, paired_counts, render, screen_works, verdict, weights_verdicts,
    MixedVerdictInput,
};
use super::typos::{
    adjacency, adjacent_pool, default_layout, is_word_text, one_edit, osa, own_swaps,
    parse_real_typos, pick, qwerty_pool, se_pool, segment_typo, uniform_pool, units, Stream,
    OVERLAPS_OWN_SOURCES, SOUND_NEIGHBOURS,
};
use super::{
    build_suggest_request, keyboard_table, measure, Arm, Case, GrammarRow, MixedTiers, Tier,
};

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
        mixed: false,
        mixed_e1_pct: DEFAULT_MIXED_E1_PCT,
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
        mixed: false,
        mixed_e1_pct: DEFAULT_MIXED_E1_PCT,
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
        mixed: false,
        mixed_e1_pct: DEFAULT_MIXED_E1_PCT,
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
            mixed: false,
            mixed_e1_pct: DEFAULT_MIXED_E1_PCT,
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
        mixed: false,
        mixed_e1_pct: DEFAULT_MIXED_E1_PCT,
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
        mixed: None,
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

#[test]
fn mixed_partition_is_deterministic_and_hits_expected_ratio() {
    let draw = |seed: u64, n: usize, pct: f64| -> Vec<u64> {
        let mut rng = Rng(seed);
        (0..n).map(|_| choose_mixed_edits(&mut rng, pct)).collect()
    };
    let a = draw(1059, 1000, DEFAULT_MIXED_E1_PCT);
    let b = draw(1059, 1000, DEFAULT_MIXED_E1_PCT);
    assert_eq!(a, b, "same seed produces identical E1/E2 sequence");
    assert_ne!(
        a,
        draw(1060, 1000, DEFAULT_MIXED_E1_PCT),
        "different seed changes E1/E2 sequence"
    );

    let big = draw(42, 10_000, DEFAULT_MIXED_E1_PCT);
    let e1_count = big.iter().filter(|&&e| e == 1).count();
    let share = 100.0 * e1_count as f64 / big.len() as f64;
    assert!(
        (share - DEFAULT_MIXED_E1_PCT).abs() < 1.5,
        "observed E1 share {share:.2}% outside tolerance of {DEFAULT_MIXED_E1_PCT}%"
    );

    let seventy = draw(77, 10_000, 70.0);
    let share70 = 100.0 * seventy.iter().filter(|&&e| e == 1).count() as f64 / seventy.len() as f64;
    assert!(
        (share70 - 70.0).abs() < 1.5,
        "observed 70/30 share {share70:.2}% outside tolerance"
    );
}

#[test]
fn mixed_ratio_validation_and_env_defaults_behave_loudly_and_safely() {
    for bad in [0.0, -0.1, 100.0, 100.1, f64::NAN, f64::INFINITY] {
        assert!(
            std::panic::catch_unwind(|| validate_mixed_e1_pct(bad)).is_err(),
            "ratio {bad:?} must be rejected"
        );
    }
    validate_mixed_e1_pct(DEFAULT_MIXED_E1_PCT);

    let cfg_from = |pairs: &[(&str, &str)]| {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        Config::from_lookup(|k| map.get(k).map(|v| (*v).to_string()))
    };

    let off = cfg_from(&[]);
    assert!(!off.mixed, "mixed mode is opt-in (default off)");
    assert_eq!(off.max_candidates, 0);
    assert!((off.mixed_e1_pct - DEFAULT_MIXED_E1_PCT).abs() < 1e-9);

    let on_default = cfg_from(&[("SPELLER_MEASURE_MIXED", "1")]);
    assert!(on_default.mixed);
    assert!((on_default.mixed_e1_pct - DEFAULT_MIXED_E1_PCT).abs() < 1e-9);
    assert_eq!(on_default.max_candidates, DEFAULT_MIXED_MAX_CANDIDATES);

    let on_override = cfg_from(&[
        ("SPELLER_MEASURE_MIXED", "1"),
        ("SPELLER_MEASURE_MIXED_E1_PCT", "70.0"),
        ("SPELLER_MEASURE_MAX_CANDIDATES", "5000"),
    ]);
    assert!(on_override.mixed);
    assert!((on_override.mixed_e1_pct - 70.0).abs() < 1e-9);
    assert_eq!(on_override.max_candidates, 5000);

    for bad_pct in ["abc", "0", "100", "-5", "105"] {
        assert!(
            std::panic::catch_unwind(|| {
                cfg_from(&[
                    ("SPELLER_MEASURE_MIXED", "1"),
                    ("SPELLER_MEASURE_MIXED_E1_PCT", bad_pct),
                ]);
            })
            .is_err(),
            "invalid SPELLER_MEASURE_MIXED_E1_PCT={bad_pct:?} must fail loudly"
        );
    }
}

#[test]
fn mixed_verdict_aggregation_checks_e2_gain_e1_regression_and_deadline_guard() {
    // Unit-level mixed decision rule tests.
    assert_eq!(
        evaluate_mixed_verdict(
            Part::Report,
            MixedVerdictInput {
                e1_top1_mean: -0.5,
                e1_top1_mdd: 1.5,
                e2_top1_mean: 12.0,
                e2_top1_ci_lo: 3.0,
                e2_top1_mdd: 10.0,
                overall_top5_mean: 1.0,
                overall_top5_mdd: 1.5,
                judged: true,
            },
        )
        .1,
        "VERDICT SHIP"
    );
    assert_eq!(
        evaluate_mixed_verdict(
            Part::Report,
            MixedVerdictInput {
                e1_top1_mean: -2.0,
                e1_top1_mdd: 1.5,
                e2_top1_mean: 12.0,
                e2_top1_ci_lo: 3.0,
                e2_top1_mdd: 10.0,
                overall_top5_mean: 1.0,
                overall_top5_mdd: 1.5,
                judged: true,
            },
        )
        .1,
        "VERDICT HOLD (E1-at-max2 regression >= MDD)"
    );
    assert_eq!(
        evaluate_mixed_verdict(
            Part::Report,
            MixedVerdictInput {
                e1_top1_mean: 0.0,
                e1_top1_mdd: 0.0,
                e2_top1_mean: 12.0,
                e2_top1_ci_lo: 3.0,
                e2_top1_mdd: 10.0,
                overall_top5_mean: 0.0,
                overall_top5_mdd: 0.0,
                judged: true,
            },
        )
        .1,
        "VERDICT SHIP",
        "zero E1 discordance (mean=0, mdd=0) must not trigger false regression"
    );
    assert_eq!(
        evaluate_mixed_verdict(
            Part::Tune,
            MixedVerdictInput {
                e1_top1_mean: -0.5,
                e1_top1_mdd: 1.5,
                e2_top1_mean: 12.0,
                e2_top1_ci_lo: 3.0,
                e2_top1_mdd: 10.0,
                overall_top5_mean: 0.5,
                overall_top5_mdd: 1.0,
                judged: true,
            },
        ),
        ("tune", "candidate (decide on report)")
    );
    assert_eq!(
        evaluate_mixed_verdict(
            Part::Report,
            MixedVerdictInput {
                e1_top1_mean: 0.0,
                e1_top1_mdd: 1.0,
                e2_top1_mean: 12.0,
                e2_top1_ci_lo: 3.0,
                e2_top1_mdd: 10.0,
                overall_top5_mean: -2.0,
                overall_top5_mdd: 1.5,
                judged: true,
            },
        )
        .1,
        "VERDICT HOLD (overall top-5 loss > MDD)"
    );

    // End-to-end table aggregation via weights_verdicts().
    let make_row = |counts: &str,
                    e1_hits: &[bool],
                    e2_hits: &[bool],
                    e1_dl: usize,
                    e2_cap: usize|
     -> GrammarRow {
        let build_tier = |start: usize, hits: &[bool], dl: usize, cap: usize| Tier {
            n: hits.len(),
            top1: hits.iter().filter(|&&h| h).count(),
            top5: hits.iter().filter(|&&h| h).count(),
            per_typo: hits
                .iter()
                .enumerate()
                .map(|(i, &h)| (start + i, h, h, 1.0))
                .collect(),
            deadline: dl,
            work_cap: cap,
            ..Default::default()
        };
        let e1_tier = build_tier(1, e1_hits, e1_dl, 0);
        let e2_tier = build_tier(1 + e1_hits.len(), e2_hits, 0, e2_cap);
        let mut all_hits = Vec::with_capacity(e1_hits.len() + e2_hits.len());
        all_hits.extend_from_slice(e1_hits);
        all_hits.extend_from_slice(e2_hits);
        let overall = build_tier(1, &all_hits, e1_dl, e2_cap);
        GrammarRow {
            name: "sme".into(),
            stream: Stream::Keyboard,
            baseline: false,
            table: Some("cldr:se-t-k0-windows".into()),
            counts: Some(counts.into()),
            population: "unseen".into(),
            accepted_corpus: 100,
            accepted_stem: 0,
            e1: Default::default(),
            e2: Default::default(),
            mixed: Some(MixedTiers {
                e1_pct: DEFAULT_MIXED_E1_PCT,
                overall,
                e1_at_max2: e1_tier,
                e2_at_max2: e2_tier,
            }),
            load_start: "0".into(),
            load_end: "0".into(),
        }
    };

    // 80 E1 targets + 20 E2 targets.
    let base_e1 = vec![true; 80];
    let base_e2 = vec![false; 20];
    let good_e2 = vec![true; 20]; // +100 pts on E2

    // Accept: E1 loses 1/80 (-1.25 pts < MDD 3.1 pts), E2 gains 20/20.
    let mut slight_e1_loss = vec![true; 80];
    slight_e1_loss[0] = false;
    let accept_out = weights_verdicts(
        &[
            make_row(DEFAULT_WEIGHTS, &base_e1, &base_e2, 0, 0),
            make_row("weights O1.5.toml", &slight_e1_loss, &good_e2, 0, 0),
        ],
        Part::Report,
    );
    assert!(accept_out.contains("| mixed (85.2/14.8) |"), "{accept_out}");
    assert!(accept_out.contains("| E1-at-max2 |"), "{accept_out}");
    assert!(accept_out.contains("| E2-at-max2 |"), "{accept_out}");
    assert!(
        accept_out.contains("### Mixed-tier edit2_offset verdicts (#1384)"),
        "{accept_out}"
    );
    assert!(
        accept_out.contains("| weights O1.5.toml | 80 / 20 |")
            && accept_out.contains("| VERDICT SHIP |"),
        "{accept_out}"
    );

    // Reject on E1-at-max2 regression >= MDD: E1 loses 20/80 (-25.0 pts, MDD 14.0 pts).
    let mut big_e1_loss = vec![true; 80];
    big_e1_loss[..20].fill(false);
    let regress_out = weights_verdicts(
        &[
            make_row(DEFAULT_WEIGHTS, &base_e1, &base_e2, 0, 0),
            make_row("weights O0.6.toml", &big_e1_loss, &good_e2, 0, 0),
        ],
        Part::Report,
    );
    assert!(
        regress_out.contains("VERDICT HOLD (E1-at-max2 regression >= MDD)"),
        "{regress_out}"
    );

    // Deadline/work-cap guard on E2-at-max2 even when overall stop rate < 2% (1/100 = 1% overall, 1/20 = 5% on E2).
    let capped_out = weights_verdicts(
        &[
            make_row(DEFAULT_WEIGHTS, &base_e1, &base_e2, 0, 0),
            make_row("weights O1.toml", &base_e1, &good_e2, 0, 1),
        ],
        Part::Report,
    );
    assert!(
        capped_out.contains("INCONCLUSIVE (deadline/work cap >= 2%)"),
        "{capped_out}"
    );
    assert!(!capped_out.contains("| VERDICT SHIP |"), "{capped_out}");
}

#[test]
fn mixed_mode_runs_on_fixture_grammar_asking_max_edits_2() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grammar = data.join("tests/data/speller_measure_fixture.xml");
    let dir = std::env::temp_dir().join(format!("speller-measure-mixed-{}", std::process::id()));
    let cfg = Config {
        accepted_words: 6,
        min_len: 3,
        max_len: 14,
        timeout_ms: 5000,
        seed: 7,
        baseline: false,
        keyboard: Some("qwerty".to_string()),
        table: false,
        unit_table: false,
        edit_one: false,
        edit_two: false,
        mixed: true,
        mixed_e1_pct: 50.0,
        max_candidates: 20_000,
        counts: CountsCfg {
            split: Some(data.join("tests/data/speller_measure_fixture_types.txt")),
            held_out_pct: 50,
            tune_pct: 0,
            dir: Some(dir.clone()),
            weights: vec![weights_file(&dir, "w-o1.toml", 0.1)],
            counts_table: true,
            ..CountsCfg::default()
        },
    };
    let real = parse_real_typos("kt\tkat\t#_del1\ntxkx\ttaka\t#_sub2\n");
    let rows = measure(
        "fixture",
        &grammar,
        None,
        &cfg,
        uniform_pool,
        &[Stream::Uniform, Stream::Real],
        Some(&real),
        "sme",
    );
    let mut uniform_e1_total = 0usize;
    let mut uniform_e2_total = 0usize;
    let mut real_e1_total = 0usize;
    let mut real_e2_total = 0usize;
    for r in &rows {
        let m = r
            .mixed
            .as_ref()
            .expect("mixed mode populates MixedTiers on every row");
        assert_eq!(m.overall.n, m.e1_at_max2.n + m.e2_at_max2.n);
        assert_eq!(m.overall.top1, m.e1_at_max2.top1 + m.e2_at_max2.top1);
        assert_eq!(m.overall.top5, m.e1_at_max2.top5 + m.e2_at_max2.top5);
        if m.overall.n > 0 {
            // Every mixed request (even E1 targets) must have sent maxEdits=2.
            assert_eq!(m.overall.edits_applied_min, 2);
            if m.e1_at_max2.n > 0 {
                assert_eq!(m.e1_at_max2.edits_applied_min, 2);
            }
            if m.e2_at_max2.n > 0 {
                assert_eq!(m.e2_at_max2.edits_applied_min, 2);
            }
            assert!(screen_works(r, cfg.edit_one, cfg.edit_two));
        }
        if r.stream == Stream::Uniform {
            uniform_e1_total += m.e1_at_max2.n;
            uniform_e2_total += m.e2_at_max2.n;
        } else if r.stream == Stream::Real {
            real_e1_total += m.e1_at_max2.n;
            real_e2_total += m.e2_at_max2.n;
        }
    }
    assert!(
        uniform_e1_total > 0 && uniform_e2_total > 0,
        "uniform mixed tier answered both E1 ({uniform_e1_total}) and E2 ({uniform_e2_total}) at maxEdits=2"
    );
    assert!(
        real_e1_total > 0 && real_e2_total > 0,
        "real mixed tier answered both E1 ({real_e1_total}) and E2 ({real_e2_total}) at maxEdits=2"
    );
    let md = render(&rows, &cfg);
    assert!(md.contains("mixed (50.0/50.0)"), "{md}");
    assert!(md.contains("| E1-at-max2 |"), "{md}");
    assert!(md.contains("| E2-at-max2 |"), "{md}");
    assert!(md.contains("## Mixed-tier breakdown (#1384)"), "{md}");
    assert!(md.contains("## Weights verdicts (#1384)"), "{md}");
    assert!(
        md.contains("### Mixed-tier edit2_offset verdicts (#1384)"),
        "{md}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn doc_jsonl_parsing_handles_valid_malformed_and_empty_targets() {
    let valid = concat!(
        "\n",
        r#"{"docId":"d1","text":"kat tak","targets":["e\u0301k","kak"],"slice":" short "}"#,
        "\n",
        r#"{"docId":"d2","text":"tata","targets":[]}"#,
        "\n",
        r#"{"docId":"d3","text":"katat","targets":["","taka"],"slice":"  "}"#,
        "\n",
    );
    let entries = parse_doc_jsonl(valid).expect("valid JSONL parses");
    assert_eq!(entries.len(), 2, "empty-targets entry d2 is skipped");
    assert_eq!(entries[0].doc_id, "d1");
    assert_eq!(entries[0].text, "kat tak");
    assert_eq!(entries[0].targets, vec!["\u{00E9}k", "kak"]);
    assert_eq!(entries[0].slice.as_deref(), Some("short"));
    assert_eq!(entries[1].doc_id, "d3");
    assert_eq!(entries[1].targets, vec!["taka"]);
    assert_eq!(entries[1].slice, None);

    for bad in [
        r#"{"docId":"d1","text":"kat"}"#,
        r#"not json"#,
        r#"{"docId":"","text":"kat","targets":["tak"]}"#,
        &format!(
            r#"{{"docId":"{}","text":"kat","targets":["tak"]}}"#,
            "x".repeat(257)
        ),
    ] {
        assert!(
            parse_doc_jsonl(bad).is_err(),
            "malformed line {bad:?} must fail"
        );
    }
}

#[test]
fn doc_jsonl_env_var_parses_single_and_per_lang_and_validates() {
    let dir = std::env::temp_dir().join(format!("speller-measure-doccfg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let doc_a = dir.join("a.jsonl");
    let doc_b = dir.join("b.jsonl");
    std::fs::write(&doc_a, "").unwrap();
    std::fs::write(&doc_b, "").unwrap();
    let w = weights_file(&dir, "dw.toml", 0.2);

    let cfg_from = |pairs: &[(&str, &str)]| {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        Config::from_lookup(|k| map.get(k).map(|v| (*v).to_string()))
    };

    let off = cfg_from(&[]);
    assert_eq!(off.counts.doc_jsonl, DocJsonl::None);
    assert_eq!(off.counts.doc_jsonl.path_for("tam", "tam"), None);

    let single = cfg_from(&[("SPELLER_MEASURE_DOC_JSONL", doc_a.to_str().unwrap())]);
    assert_eq!(
        single.counts.doc_jsonl.path_for("tam", "tam"),
        Some(doc_a.as_path())
    );
    assert_eq!(
        single.counts.doc_jsonl.path_for("swh", "swh"),
        Some(doc_a.as_path())
    );

    let by_lang_val = format!("tam={},swh={}", doc_a.display(), doc_b.display());
    let by_lang = cfg_from(&[
        ("SPELLER_MEASURE_DOC_JSONL", &by_lang_val),
        ("SPELLER_MEASURE_WEIGHTS", w.to_str().unwrap()),
    ]);
    assert_eq!(
        by_lang.counts.doc_jsonl.path_for("tam", "tam"),
        Some(doc_a.as_path())
    );
    assert_eq!(
        by_lang.counts.doc_jsonl.path_for("swh-clean", "swh"),
        Some(doc_b.as_path())
    );
    assert_eq!(by_lang.counts.doc_jsonl.path_for("sme", "sme"), None);
    validate_counts_weights(&by_lang.counts);

    let missing = cfg_from(&[("SPELLER_MEASURE_DOC_JSONL", "/no/such/file.jsonl")]);
    assert!(std::panic::catch_unwind(|| validate_counts_weights(&missing.counts)).is_err());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn document_stats_open_step_close_framing_handles_steps_chunking_cap_and_close() {
    let single = doc_open_requests("d1", "kat tak");
    assert_eq!(single.len(), 1);
    assert_eq!(single[0]["op"], "documentStats");
    assert_eq!(single[0]["documentId"], "d1");
    assert_eq!(single[0]["replace"], "kat tak");

    let big_word = "kat ".repeat((DOC_CHUNK_BYTES / 4) + 50);
    let chunks = split_doc_chunks(&big_word, DOC_CHUNK_BYTES);
    assert!(chunks.len() >= 2);
    assert_eq!(chunks.concat(), big_word);
    assert!(chunks[0].ends_with(' '));
    let multi = doc_open_requests("d1", &big_word);
    assert_eq!(multi.len(), chunks.len());
    assert_eq!(multi[0]["replace"], chunks[0]);
    assert_eq!(multi[0]["maxChecks"], 0);
    assert_eq!(multi[1]["edits"][0]["removed"], "");
    assert_eq!(multi[1]["edits"][0]["added"], chunks[1]);
    assert!(multi.last().unwrap().get("maxChecks").is_none());

    assert_eq!(
        doc_step_request("d1"),
        serde_json::json!({"op":"documentStats","documentId":"d1","edits":[]})
    );
    assert_eq!(
        doc_close_request("d1"),
        serde_json::json!({"op":"documentStats","documentId":"d1","close":true})
    );

    // Multi-step pending -> complete.
    let mut sent = Vec::new();
    let mut call = 0usize;
    drive_document_stats("d1", "kat tak", |req| {
        sent.push(req);
        call += 1;
        match call {
            1 => serde_json::json!({
                "type": "result",
                "open": true,
                "coverage": {"state":"partial","reason":"pending","pendingTypes":2,"uncountedTypes":0,"checkedTypes":0}
            }),
            2 => serde_json::json!({
                "type": "result",
                "open": true,
                "coverage": {"state":"partial","reason":"pending","pendingTypes":1,"uncountedTypes":0,"checkedTypes":1}
            }),
            _ => serde_json::json!({
                "type": "result",
                "open": true,
                "coverage": {"state":"complete","reason":null,"pendingTypes":0,"uncountedTypes":0,"checkedTypes":2}
            }),
        }
    })
    .expect("multi-step completes");
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0]["replace"], "kat tak");
    assert_eq!(sent[1]["edits"], serde_json::json!([]));
    assert_eq!(sent[2]["edits"], serde_json::json!([]));

    // Cap refusal must fail loudly.
    let cap_err = drive_document_stats("d1", "kat", |_| {
        serde_json::json!({
            "type": "result",
            "open": true,
            "usedBytes": 8388608,
            "limits": {"maxBytes": 8388608},
            "coverage": {"state":"partial","reason":"cap","pendingTypes":0,"uncountedTypes":1,"checkedTypes":0}
        })
    });
    assert!(cap_err.unwrap_err().contains("cap"));

    // Stall without progress must fail loudly.
    let mut step_n = 0;
    let stall_err = drive_document_stats("d1", "kat", |_| {
        step_n += 1;
        serde_json::json!({
            "type": "result",
            "open": true,
            "coverage": {"state":"partial","reason":"pending","pendingTypes":1,"uncountedTypes":0,"checkedTypes":0}
        })
    });
    assert!(stall_err.unwrap_err().contains("no progress"));
    assert_eq!(step_n, 2);

    // Close verifies open == false.
    let mut closed = Vec::new();
    close_document_stats("d1", |req| {
        closed.push(req);
        serde_json::json!({"type": "result", "open": false})
    })
    .expect("close succeeds");
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0]["close"], true);

    let bad_close = close_document_stats(
        "d1",
        |_| serde_json::json!({"type": "error", "code": "bad_request", "message": "boom"}),
    );
    assert!(bad_close.unwrap_err().contains("boom"));
}

#[test]
fn ask_arm_includes_document_id_only_when_arm_uses_document() {
    let cfg = Config::from_lookup(|_| None);
    let bare = Arm {
        baseline: false,
        table: None,
        counts: None,
        weights: None,
        use_document: false,
    };
    let doc_arm = Arm {
        baseline: false,
        table: None,
        counts: None,
        weights: Some(PathBuf::from("dw.toml")),
        use_document: true,
    };

    let bare_req = build_suggest_request(&bare, "kxt", 1, &cfg, Some("d1"));
    assert!(
        bare_req.get("documentId").is_none(),
        "bare arm must omit documentId: {bare_req}"
    );

    let doc_req = build_suggest_request(&doc_arm, "kxt", 1, &cfg, Some("d1"));
    assert_eq!(doc_req["documentId"], "d1");

    let doc_none = build_suggest_request(&doc_arm, "kxt", 1, &cfg, None);
    assert!(doc_none.get("documentId").is_none());
}

fn dw_weights_file(dir: &Path, name: &str, units_per_nat: f64, doc_weight: f64) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!("format = \"pangloss-suggest-weights/v1\"\nlanguage = \"default\"\n[edit]\nsub = 1.0\nins = 1.0\ndel = 1.0\ntrans = 1.0\n[variant]\ncase = 0.0\ndiacritic = 0.0\nscript = 0.0\n[tier]\nedit1_offset = 0.0\nedit2_offset = 101.0\n[wordlist]\nvouched_cost_scale = 0.0\n[frequency]\nunits_per_nat = {units_per_nat}\ndocument_weight = {doc_weight}\n[keyboard]\nscale = 1.0\n"),
    )
    .unwrap();
    path
}

#[test]
fn doc_jsonl_end_to_end_runs_on_fixture_with_weights_verdicts() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grammar = data.join("tests/data/speller_measure_fixture.xml");
    let dir = std::env::temp_dir().join(format!("speller-measure-doc-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let jsonl = dir.join("docs.jsonl");
    std::fs::write(
        &jsonl,
        concat!(
            r#"{"docId":"d1","text":"kat kat tata","targets":["tak","kak"],"slice":"short"}"#,
            "\n",
            r#"{"docId":"d2","text":"taka taka katat","targets":["kat","tata"],"slice":"long"}"#,
            "\n",
            r#"{"docId":"d-empty","text":"kat","targets":[]}"#,
            "\n",
        ),
    )
    .unwrap();

    let counts_doc = build_counts_doc(
        &grammar,
        &read_types(&data.join("tests/data/speller_measure_fixture_types.txt")),
        &dir,
        "fixture",
    );
    let cfg = Config {
        accepted_words: 4,
        min_len: 3,
        max_len: 14,
        timeout_ms: 5000,
        seed: 7,
        baseline: false,
        keyboard: None,
        table: false,
        unit_table: false,
        edit_one: true,
        edit_two: false,
        mixed: true,
        mixed_e1_pct: DEFAULT_MIXED_E1_PCT,
        max_candidates: 20_000,
        counts: CountsCfg {
            counts_from: Some(counts_doc),
            dir: Some(dir.clone()),
            weights: vec![
                dw_weights_file(&dir, "dw-0.toml", 0.2, 0.0),
                dw_weights_file(&dir, "dw-0.5.toml", 0.2, 0.5),
            ],
            counts_table: true,
            doc_jsonl: DocJsonl::Single(jsonl),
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
    // Two slices (long, short), each with bare + 3 counts/doc arms (default, dw-0, dw-0.5).
    for pop in ["long", "short"] {
        let bare = rows
            .iter()
            .find(|r| r.population == pop && r.counts.is_none())
            .unwrap_or_else(|| panic!("bare row missing for {pop}"));
        let doc_arms: Vec<_> = rows
            .iter()
            .filter(|r| r.population == pop && r.counts.is_some())
            .collect();
        assert_eq!(doc_arms.len(), 3, "default + two dw weights ({pop})");
        assert!(doc_arms.iter().all(|r| r.e1.n == bare.e1.n && r.e1.n > 0));
        assert!(doc_arms.iter().all(|r| {
            r.mixed.as_ref().unwrap().overall.n == bare.mixed.as_ref().unwrap().overall.n
        }));
    }
    for r in &rows {
        assert!(screen_works(r, cfg.edit_one, cfg.edit_two));
    }
    let md = render(&rows, &cfg);
    assert!(md.contains("## Counts against none (#1389)"), "{md}");
    assert!(md.contains("## Weights verdicts (#1384)"), "{md}");
    assert!(md.contains("weights dw-0.5.toml"), "{md}");
    assert!(md.contains("(short words)"), "{md}");
    assert!(md.contains("(long words)"), "{md}");

    // Deterministic across runs with the same seed.
    let rows2 = measure(
        "fixture",
        &grammar,
        None,
        &cfg,
        uniform_pool,
        &[Stream::Uniform],
        None,
        "swh",
    );
    let sig = |rs: &[GrammarRow]| -> Vec<_> {
        rs.iter()
            .map(|r| (r.population.clone(), r.counts.clone(), r.e1.n, r.e1.top1))
            .collect()
    };
    assert_eq!(sig(&rows), sig(&rows2));

    std::fs::remove_dir_all(&dir).ok();
}
