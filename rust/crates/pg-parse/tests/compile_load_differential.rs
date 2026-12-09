//! `compile` (snapshot) and `load` (HC XML) build the same `Grammar`, checked on every project both can read.
#![allow(clippy::print_stderr)]

use pg_grammar::compile::test_support::compile_grammar;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pg_conformance_fixtures::{discover_scoped, ConformanceScope, FixtureRef};
use pg_grammar_model::model::{Grammar, PhonRuleDef};
use pg_parse::{Morpher, ParseOptions};

/// `(project, kind)` to the cause of a disagreement still open. Empty means the two builders agree everywhere.
const KNOWN_DISAGREEMENTS: &[(&str, &str, &str)] = &[
    (
        "machine:edge-cases/adhoc-prohibition-affix-environment-copies/fieldworks",
        "compile-cannot-segment:21-words",
        STALE_WITNESS,
    ),
    (
        "machine:edge-cases/adhoc-prohibition-variant-enclitic-first/fieldworks",
        "compile-cannot-segment:8-words",
        STALE_WITNESS,
    ),
    (
        "machine:edge-cases/adhoc-prohibition-variant-msa-copies/fieldworks",
        "compile-cannot-segment:10-words",
        STALE_WITNESS,
    ),
];

/// The checked-in `project.fwdata` lacks segments its `grammar.xml` has; the suite lists it stale (fpc issue 2, PanGloss #720), so the data is wrong, not either builder.
const STALE_WITNESS: &str = "stale fieldworks witness (fpc#2, PanGloss#720)";

/// Where the two builders are compared: an HCLoader `grammar.xml` beside the `fwdata` it came from.
struct Pair {
    label: String,
    fwdata: PathBuf,
    fixture: FixtureRef,
}

fn rewrite_flags(grammar: &Grammar) -> Vec<Vec<bool>> {
    grammar
        .prules
        .iter()
        .filter_map(|rule| match rule {
            PhonRuleDef::Rewrite(r) => Some(r.subrules.iter().map(|s| s.self_opaquing).collect()),
            PhonRuleDef::Metathesis(_) => None,
        })
        .collect()
}

/// Per word, the analysis count, or `None` when the word does not segment against the grammar.
fn counts(grammar: &Arc<Grammar>, words: &[String]) -> Vec<Option<usize>> {
    let morpher = Morpher::new(Arc::clone(grammar), usize::MAX);
    words
        .iter()
        .map(|word| {
            let out = morpher.parse_word_opts(word, &ParseOptions::default());
            (!out.invalid_shape).then_some(out.structured.len())
        })
        .collect()
}

fn pairs() -> Vec<Pair> {
    let mut out = Vec::new();
    for fixture in discover_scoped(ConformanceScope::All) {
        let Ok(dirs) = std::fs::read_dir(&fixture.dir) else {
            continue;
        };
        for dir in dirs.flatten() {
            let fwdata = dir.path().join("project.fwdata");
            if fwdata.is_file() {
                out.push(Pair {
                    label: format!("{}/{}", fixture.label(), dir.file_name().to_string_lossy()),
                    fwdata,
                    fixture: fixture.clone(),
                });
            }
        }
    }
    out
}

/// Every kind in which the two grammars of `pair` differ.
fn disagreements(pair: &Pair) -> Vec<String> {
    let (snapshot, _) = pg_fwdata::import_file(&pair.fwdata)
        .unwrap_or_else(|e| panic!("{}: import: {e}", pair.label));
    let (mut compiled, _) =
        compile_grammar(&snapshot).unwrap_or_else(|e| panic!("{}: compile: {e}", pair.label));
    let words = pair.fixture.load_words_yaml();
    words.morpher.apply_to(&mut compiled);
    let loaded = pair.fixture.load_grammar();
    let mut found = Vec::new();
    let flags = (rewrite_flags(&compiled), rewrite_flags(&loaded));
    if flags.0 != flags.1 {
        found.push("self_opaquing".to_string());
        eprintln!("  {}: compile {:?} load {:?}", pair.label, flags.0, flags.1);
    }
    let list: Vec<String> = words.words.iter().map(|w| w.word.clone()).collect();
    let (a, b) = (
        counts(&Arc::new(compiled), &list),
        counts(&Arc::new(loaded), &list),
    );
    let mut unsegmented = 0;
    let mut recounted = 0;
    for ((x, y), word) in a.iter().zip(&b).zip(&list) {
        if x != y {
            eprintln!("  {}: {word}: compile {x:?} load {y:?}", pair.label);
            if x.is_none() {
                unsegmented += 1;
            } else {
                recounted += 1;
            }
        }
    }
    if unsegmented > 0 {
        found.push(format!("compile-cannot-segment:{unsegmented}-words"));
    }
    if recounted > 0 {
        found.push(format!("parse-count:{recounted}-words"));
    }
    found
}

#[test]
fn compile_and_load_agree_on_every_fixture_project() {
    let mut open: BTreeMap<(String, String), String> = KNOWN_DISAGREEMENTS
        .iter()
        .map(|(p, k, c)| ((p.to_string(), k.to_string()), c.to_string()))
        .collect();
    let all = pairs();
    eprintln!("{} fixture projects", all.len());
    let mut unexpected = Vec::new();
    for pair in &all {
        for kind in disagreements(pair) {
            if open.remove(&(pair.label.clone(), kind.clone())).is_none() {
                unexpected.push(format!("{} {kind}", pair.label));
            }
        }
    }
    assert!(
        unexpected.is_empty(),
        "new disagreements:\n{}",
        unexpected.join("\n")
    );
    assert!(
        open.is_empty(),
        "stale KNOWN_DISAGREEMENTS (now agree): {:?}",
        open.keys().collect::<Vec<_>>()
    );
}

/// The lane projects of `grammars-rig/tools/coverage-lanes.json`, read in place from `PANGLOSS_DIFF_LANES`.
fn lane_fwdata() -> Vec<(String, PathBuf)> {
    let path = std::env::var_os("PANGLOSS_DIFF_LANES").expect(
        "PANGLOSS_DIFF_LANES must name grammars-rig/tools/coverage-lanes.json: this local measurement has nothing to check without it",
    );
    let doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read coverage-lanes.json")).unwrap();
    let wanted = ["tam", "swh", "sme"];
    doc["lanes"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(name, _)| wanted.contains(&name.as_str()))
        .map(|(name, lane)| {
            (
                name.clone(),
                Path::new(lane["fwdata"].as_str().unwrap()).to_path_buf(),
            )
        })
        .collect()
}

/// How many corpus words of a lane to parse: `PANGLOSS_DIFF_TOP` (a number, or `all`), 500 when unset.
fn lane_word_limit() -> usize {
    match std::env::var("PANGLOSS_DIFF_TOP").as_deref() {
        Ok("all") => usize::MAX,
        Ok(n) => n.parse().expect("PANGLOSS_DIFF_TOP is a number or `all`"),
        Err(_) => 500,
    }
}

/// The corpus words of a lane, most frequent first, at most `lane_word_limit()`.
fn lane_words(doc: &serde_json::Value, lane: &str) -> Vec<String> {
    let mut weighted: Vec<(String, f64)> = Vec::new();
    for path in doc["lanes"][lane]["corpus"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let path = path.as_str().unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        if path.ends_with(".json") {
            let map: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(&text).unwrap();
            weighted.extend(map.into_iter().map(|(w, n)| (w, n.as_f64().unwrap_or(0.0))));
        } else {
            for line in text.lines() {
                let mut cols = line.split('\t');
                if let (Some(w), Some(n)) = (cols.next(), cols.next()) {
                    weighted.push((w.to_string(), n.parse().unwrap_or(0.0)));
                }
            }
        }
    }
    weighted.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    weighted.dedup_by(|a, b| a.0 == b.0);
    weighted
        .into_iter()
        .take(lane_word_limit())
        .map(|(w, _)| w)
        .collect()
}

/// Each word's sorted analyses and whether its search was capped, over worker threads (a `Morpher` is not `Sync`, so each builds its own).
fn analyses(grammar: &Arc<Grammar>, words: &[String]) -> Vec<(Vec<(String, String)>, bool)> {
    let work_cap = std::env::var("PANGLOSS_DIFF_WORK_CAP")
        .map(|n| n.parse().expect("PANGLOSS_DIFF_WORK_CAP is a number"))
        .unwrap_or(5_000_000);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let chunk = words.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = words
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    let morpher = Morpher::new(Arc::clone(grammar), work_cap);
                    part.iter()
                        .map(|w| {
                            let out = morpher.parse_word_opts(w, &ParseOptions::default());
                            let mut a = out.analyses;
                            a.sort();
                            (a, out.capped)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    })
}

/// The flags `compile` computed before it shared the builder: self-opaquing only for a simultaneous epenthesis.
fn old_compile_flags(grammar: &Grammar) -> Vec<Vec<bool>> {
    grammar
        .prules
        .iter()
        .filter_map(|rule| match rule {
            PhonRuleDef::Rewrite(r) => Some(
                r.subrules
                    .iter()
                    .map(|_| {
                        r.mode == pg_grammar_model::model::RewriteMode::Simultaneous
                            && r.lhs.nodes.is_empty()
                    })
                    .collect(),
            ),
            PhonRuleDef::Metathesis(_) => None,
        })
        .collect()
}

fn set_rewrite_flags(grammar: &mut Grammar, flags: &[Vec<bool>]) {
    let mut flags = flags.iter();
    for rule in &mut grammar.prules {
        if let PhonRuleDef::Rewrite(r) = rule {
            for (sub, flag) in r.subrules.iter_mut().zip(flags.next().unwrap()) {
                sub.self_opaquing = *flag;
            }
        }
    }
}

/// Local measurement, not a CI gate: parses each lane corpus (`PANGLOSS_DIFF_TOP`, default 500 words, or `all`) under the flags the old `compile` computed and under the shared ones, and prints the counts. The guard on the compiled flags is `pg-grammar/tests/compile_self_opaquing.rs`.
#[test]
#[ignore = "needs PANGLOSS_DIFF_LANES (grammars-rig coverage-lanes.json), a local measurement; runner: rust/tools/pg.ps1 -Mode test -NoNextest -Package pg-parse -TestTarget parse -Filter lane_parses_under_old_and_shared_compile_flags (with PANGLOSS_DIFF_LANES set)"]
fn lane_parses_under_old_and_shared_compile_flags() {
    let doc: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            std::env::var_os("PANGLOSS_DIFF_LANES")
                .expect("PANGLOSS_DIFF_LANES must name grammars-rig/tools/coverage-lanes.json"),
        )
        .expect("read coverage-lanes.json"),
    )
    .unwrap();
    for (lane, fwdata) in lane_fwdata() {
        let (snapshot, _) = pg_fwdata::import_file(&fwdata).unwrap();
        let (compiled, _) = compile_grammar(&snapshot).unwrap();
        let mut compiled = Arc::new(compiled);
        let exact = rewrite_flags(&compiled);
        let old = old_compile_flags(&compiled);
        let differing = (0..old.len()).filter(|&i| old[i] != exact[i]).count();
        for (i, r) in compiled
            .prules
            .iter()
            .filter_map(|r| match r {
                PhonRuleDef::Rewrite(r) => Some(r),
                _ => None,
            })
            .enumerate()
            .filter(|(i, _)| old[*i] != exact[*i])
        {
            let sub = &r.subrules[0];
            eprintln!(
                "lane {lane} rule {i}: {:?} lhs {} nodes, rhs {} nodes, left env {}, right env {}, {} subrules",
                r.mode, r.lhs.nodes.len(), sub.rhs.nodes.len(), sub.left_env.is_some(), sub.right_env.is_some(), r.subrules.len()
            );
        }
        let words = lane_words(&doc, &lane);
        set_rewrite_flags(Arc::get_mut(&mut compiled).unwrap(), &old);
        let before = if differing == 0 {
            None
        } else {
            Some(analyses(&compiled, &words))
        };
        set_rewrite_flags(Arc::get_mut(&mut compiled).unwrap(), &exact);
        let after = analyses(&compiled, &words);
        let before = before.unwrap_or_else(|| after.clone());
        let changed = before.iter().zip(&after).filter(|(b, a)| b != a).count();
        let capped = |rows: &[(Vec<(String, String)>, bool)]| rows.iter().filter(|r| r.1).count();
        let (lost, gained) = before
            .iter()
            .zip(&after)
            .fold((0, 0), |(l, g), ((b, _), (a, _))| {
                (
                    l + b.iter().filter(|x| !a.contains(x)).count(),
                    g + a.iter().filter(|x| !b.contains(x)).count(),
                )
            });
        eprintln!(
            "lane {lane}: {} rewrite rules, {differing} had a wrong flag under the old compile (indices {:?}); {changed} of {} words change ({lost} analyses lost, {gained} gained); capped before {} after {}",
            old.len(),
            (0..old.len()).filter(|&i| old[i] != exact[i]).collect::<Vec<_>>(),
            words.len(),
            capped(&before),
            capped(&after)
        );
    }
}
