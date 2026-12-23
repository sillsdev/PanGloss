//! `compile` (snapshot) and `load` (HC XML) build the same `Grammar`, checked on every project both can read.
#![allow(clippy::print_stderr)]

use pg_grammar::compile::test_support::compile_grammar;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pg_conformance_fixtures::{discover_scoped, ConformanceScope, FixtureRef};
use pg_featstruct::{FeatureStruct, FeatureValue};
use pg_grammar_model::model::{
    AllomorphOwner, Grammar, MorphRuleDef, OutputAction, PhonRuleDef, SynFeatureKind,
};
use pg_grammar_model::nfd::nfd;
use pg_parse::{Morpher, ParseOptions, WordAnalysis};

/// The hand-written grammar.xml inserts an affix without the `+` that `compile`, like `HCLoader`, puts beside it.
const BOUNDARY: &str = "grammar.xml omits the affix boundary `+`";

/// `(project, kind)` to the cause of a disagreement still open. A `boundaries` or `gloss-case` row hides no other difference: a word differing in more counts as `readings`.
const KNOWN_DISAGREEMENTS: &[(&str, &str, &str)] = &[
    (
        "machine:edge-cases/adhoc-prohibition-affix-environment-copies/fieldworks",
        "boundaries:6-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/adhoc-prohibition-variant-enclitic-first/fieldworks",
        "boundaries:6-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/adhoc-prohibition-variant-msa-copies/fieldworks",
        "boundaries:4-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/adhoc-prohibition-whynot/fieldworks",
        "boundaries:1-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/allomorph-prohibition-merged-alternatives/fieldworks",
        "boundaries:2-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/deep-optional-affix-nesting/fieldworks",
        "boundaries:2-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/diacritic-segments/fieldworks",
        "boundaries:6-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/merge-subrules-pos-template/fieldworks",
        "boundaries:3-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/pattern-root-required-environment/fieldworks",
        "boundaries:2-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/standalone-combining-mark/fieldworks",
        "boundaries:2-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/template-category-sharing/fieldworks",
        "boundaries:2-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/underspecified-phoneme-cells-bundles/fieldworks",
        "boundaries:1-words",
        BOUNDARY,
    ),
    (
        "machine:languages/suffixing-evidential-adjacency-chain/fieldworks",
        "boundaries:25-words",
        BOUNDARY,
    ),
    (
        "staging:edge-cases/do-not-use-for-parsing-flag-ignored/fieldworks",
        "boundaries:1-words",
        BOUNDARY,
    ),
    (
        "machine:edge-cases/fw-metathesis-switch-indices/fieldworks",
        "gloss-case:6-words",
        "the fixture's grammar.xml writes every gloss in lower case (`r0`, `r1`, `r2`, `a`), its project.fwdata in upper",
    ),
];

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

/// One reading in what both builders name. Left out, as each mints its own: ordinals, `xml_key`, rule and entry names, and how a rule splits its input. Notation read as equal: a missing `<Gloss>` is named by `<MorphemeId>`, text is NFD, and the alternatives of a surface `[..]` are a set.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Reading {
    /// Per morpheme in surface order: its gloss (see above) and the form of the allomorph used.
    morphs: Vec<(String, String)>,
    /// For each morph occurrence in surface order, its index in `morphs`.
    occurrences: Vec<usize>,
    root: i32,
    features: String,
    mpr: Vec<String>,
    surface: String,
}

/// What one word gives: whether it segments, whether a search limit cut it, and the multiset of readings.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Parsed {
    invalid_shape: bool,
    capped: [bool; 3],
    readings: Vec<Reading>,
}

fn inserted_form(rhs: &[OutputAction]) -> String {
    rhs.iter()
        .filter_map(|action| match action {
            OutputAction::InsertSegments { shape, .. } => Some(shape.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn allomorph_form(grammar: &Grammar, allomorph: u32) -> String {
    match grammar.allomorph_owners[allomorph as usize] {
        AllomorphOwner::Root(entry, i) => grammar.entries[entry.0 as usize].allomorphs[i as usize]
            .shape
            .text
            .clone(),
        AllomorphOwner::Affix(rule, i) => match &grammar.mrules[rule.0 as usize] {
            MorphRuleDef::AffixProcess(r) => inserted_form(&r.allomorphs[i as usize].rhs),
            MorphRuleDef::Realizational(r) => inserted_form(&r.allomorphs[i as usize].rhs),
            MorphRuleDef::Compounding(_) => unreachable!("a compounding rule owns no allomorph"),
        },
    }
}

/// `structure` with every feature and symbol written by name, sorted by name.
fn named_features(grammar: &Grammar, structure: &FeatureStruct) -> String {
    let mut out: Vec<String> = structure
        .entries()
        .iter()
        .map(|(feature, value)| {
            let feature = &grammar.syn_features.features[feature.0 as usize];
            let value = match value {
                FeatureValue::Complex(inner) => named_features(grammar, inner),
                FeatureValue::Symbolic(bits) => {
                    let SynFeatureKind::Symbolic { symbols, .. } = &feature.kind else {
                        panic!("symbolic value of the complex feature {}", feature.name);
                    };
                    let mut names: Vec<&str> = symbols
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| bits.0 & (1 << i) != 0)
                        .map(|(_, (_, name))| name.as_str())
                        .collect();
                    names.sort_unstable();
                    names.join("|")
                }
            };
            format!("{}={value}", feature.name)
        })
        .collect();
    out.sort();
    format!("[{}]", out.join(","))
}

fn reading(grammar: &Grammar, analysis: &WordAnalysis, surface: &str) -> Reading {
    let mut used: Vec<u32> = Vec::new();
    let mut occurrences = Vec::new();
    for occurrence in &analysis.morph_occurrences {
        let index = used.iter().position(|&a| a == occurrence.allomorph_id);
        occurrences.push(index.unwrap_or(used.len()));
        if index.is_none() {
            used.push(occurrence.allomorph_id);
        }
    }
    let morphs = used
        .iter()
        .map(|&allomorph| {
            let morpheme = analysis
                .morph_occurrences
                .iter()
                .find(|o| o.allomorph_id == allomorph)
                .map(|o| o.morpheme_id as usize)
                .unwrap();
            let info = &grammar.morphemes[morpheme];
            (
                nfd(info
                    .gloss
                    .as_ref()
                    .or(info.morph_id.as_ref())
                    .map_or("", String::as_str)),
                nfd(&allomorph_form(grammar, allomorph)),
            )
        })
        .collect();
    let mut mpr: Vec<String> = analysis
        .mpr
        .iter()
        .map(|id| grammar.mpr_names[id.0 as usize].clone())
        .collect();
    mpr.sort();
    Reading {
        morphs,
        occurrences,
        root: analysis.root_morpheme_index,
        features: named_features(grammar, &analysis.syn_fs),
        mpr,
        surface: nfd(&sorted_classes(surface)),
    }
}

/// `surface` with the alternatives of every `[..]` sorted: a single character, or `(..)` for a longer one.
fn sorted_classes(surface: &str) -> String {
    let mut out = String::new();
    let mut rest = surface;
    while let Some((before, after)) = rest.split_once('[') {
        let Some((class, tail)) = after.split_once(']') else {
            break;
        };
        let mut alternatives = Vec::new();
        let mut chars = class.chars();
        while let Some(c) = chars.next() {
            alternatives.push(if c == '(' {
                format!(
                    "({})",
                    chars.by_ref().take_while(|&c| c != ')').collect::<String>()
                )
            } else {
                c.to_string()
            });
        }
        alternatives.sort();
        out.push_str(before);
        out.push('[');
        out.extend(alternatives);
        out.push(']');
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// `parsed` without the morpheme boundary `+` in its forms and surfaces.
fn without_boundaries(parsed: &Parsed) -> Parsed {
    let mut out = parsed.clone();
    for reading in &mut out.readings {
        for (_, form) in &mut reading.morphs {
            form.retain(|c| c != '+');
        }
        reading.surface = reading.surface.replace("+?", "").replace('+', "");
    }
    out.readings.sort();
    out
}

/// `parsed` with every gloss in lower case.
fn without_gloss_case(parsed: &Parsed) -> Parsed {
    let mut out = parsed.clone();
    for reading in &mut out.readings {
        for (gloss, _) in &mut reading.morphs {
            *gloss = gloss.to_lowercase();
        }
    }
    out.readings.sort();
    out
}

fn parses(grammar: &Arc<Grammar>, words: &[String]) -> Vec<Parsed> {
    let morpher = Morpher::new(Arc::clone(grammar), usize::MAX);
    words
        .iter()
        .map(|word| {
            let out = morpher.parse_word_opts(word, &ParseOptions::default());
            let mut readings: Vec<Reading> = out
                .structured
                .iter()
                .zip(&out.analyses)
                .map(|(analysis, (_, surface))| reading(grammar, analysis, surface))
                .collect();
            readings.sort();
            Parsed {
                invalid_shape: out.invalid_shape,
                capped: [out.capped, out.capture_capped, out.word_mem_capped],
                readings,
            }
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
        parses(&Arc::new(compiled), &list),
        parses(&Arc::new(loaded), &list),
    );
    for ((x, y), word) in a.iter().zip(&b).zip(&list) {
        if x != y {
            eprintln!("  {}: {word}: compile {x:?} load {y:?}", pair.label);
        }
    }
    found.extend(word_disagreements(&a, &b));
    found
}

/// The kinds in which two builders' answers for one word list differ, each with its number of words.
fn word_disagreements(compiled: &[Parsed], loaded: &[Parsed]) -> Vec<String> {
    let mut words = [0usize; 6];
    for (x, y) in compiled.iter().zip(loaded).filter(|(x, y)| x != y) {
        let kind = if x.invalid_shape && !y.invalid_shape {
            0
        } else if x.invalid_shape != y.invalid_shape || x.readings.len() != y.readings.len() {
            1
        } else if x.capped != y.capped {
            2
        } else if without_boundaries(x) == without_boundaries(y) {
            3
        } else if without_gloss_case(x) == without_gloss_case(y) {
            4
        } else {
            5
        };
        words[kind] += 1;
    }
    [
        "compile-cannot-segment",
        "parse-count",
        "capped",
        "boundaries",
        "gloss-case",
        "readings",
    ]
    .iter()
    .zip(words)
    .filter(|(_, n)| *n > 0)
    .map(|(kind, n)| format!("{kind}:{n}-words"))
    .collect()
}

/// A wrong reading with the right count, a cut search and a word that stops segmenting must each be reported.
#[test]
fn a_changed_reading_is_reported_though_the_count_is_the_same() {
    let reading = Reading {
        morphs: vec![("dog".into(), "pa".into()), ("PL".into(), "ta".into())],
        occurrences: vec![0, 1],
        root: 0,
        features: "[pos=n]".into(),
        mpr: Vec::new(),
        surface: "pata".into(),
    };
    let base = Parsed {
        invalid_shape: false,
        capped: [false; 3],
        readings: vec![reading.clone()],
    };
    let report = |changed: Parsed| word_disagreements(std::slice::from_ref(&base), &[changed]);
    assert!(report(base.clone()).is_empty());
    let changes: [fn(&mut Reading); 6] = [
        |r| r.morphs[1].0 = "PST".into(),
        |r| r.morphs[1].1 = "da".into(),
        |r| r.occurrences = vec![1, 0],
        |r| r.root = 1,
        |r| r.features = "[pos=v]".into(),
        |r| r.surface = "pada".into(),
    ];
    for change in changes {
        let mut changed = base.clone();
        change(&mut changed.readings[0]);
        assert_eq!(report(changed), ["readings:1-words"]);
    }
    let mut bounded = base.clone();
    bounded.readings[0].morphs[1].1 = "+ta".into();
    bounded.readings[0].surface = "pa+?ta".into();
    assert_eq!(report(bounded.clone()), ["boundaries:1-words"]);
    bounded.readings[0].morphs[1].0 = "PST".into();
    assert_eq!(report(bounded), ["readings:1-words"]);
    let mut recased = base.clone();
    recased.readings[0].morphs[0].0 = "DOG".into();
    assert_eq!(report(recased.clone()), ["gloss-case:1-words"]);
    recased.readings[0].morphs[1].1 = "da".into();
    assert_eq!(report(recased), ["readings:1-words"]);
    assert_eq!(sorted_classes("a[u(ch)b]?[nk]"), "a[(ch)bu]?[kn]");
    let mut cut = base.clone();
    cut.capped[0] = true;
    assert_eq!(report(cut), ["capped:1-words"]);
    let unsegmented = Parsed {
        invalid_shape: true,
        capped: [false; 3],
        readings: Vec::new(),
    };
    assert_eq!(report(unsegmented), ["parse-count:1-words"]);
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
