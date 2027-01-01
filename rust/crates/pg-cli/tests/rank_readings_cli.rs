//! `--rank-readings` and `--training-counts` on `parse` and `batch --analyses` through the real CLI (#2139).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const WORDS: &str = "mara\nzuru\nxyz\n";
const TEXT: &str = "mara mara zuru\n";
const SNAPSHOT: &str =
    include_str!("../../../../docs/divergences/evidence/278-generate-batch/snapshot.json");
const NOUN: &str = "00000000-0000-0000-0000-00000000000b";
/// The MSAs of the two homophonous stems `mara`, which name their roots in the counts.
const MARA_A: &str = "00000000-0000-0000-0000-000000000202";
const MARA_B: &str = "00000000-0000-0000-0000-000000000212";

fn g(n: u32) -> String {
    format!("00000000-0000-0000-0000-{n:012x}")
}

/// A noun stem: entry `n`, allomorph `n+1`, MSA `n+2`, sense `n+3` glossed `gloss`.
fn stem(n: u32, form: &str, gloss: &str) -> Value {
    serde_json::json!({
        "guid": g(n),
        "citationForm": [{"ws": "fx", "form": form}],
        "lexemeMorphType": "stem",
        "allomorphs": [{
            "guid": g(n + 1),
            "morphType": "stem",
            "isAbstract": false,
            "forms": [{"ws": "fx", "form": form}],
        }],
        "msas": [{"kind": "stem", "guid": g(n + 2), "features": {"values": []}, "part_of_speech": NOUN}],
        "senses": [{"guid": g(n + 3), "gloss": [{"ws": "en", "form": gloss}], "msa": g(n + 2)}],
    })
}

/// The kat snapshot with two homophonous stems `mara` and one `zuru`.
fn snapshot() -> String {
    let mut doc: Value = serde_json::from_str(SNAPSHOT).unwrap();
    let entries = doc["lexicon"]["entries"].as_array_mut().unwrap();
    entries.push(stem(0x200, "mara", "mara-a"));
    entries.push(stem(0x210, "mara", "mara-b"));
    entries.push(stem(0x220, "zuru", "zuru"));
    doc.to_string()
}

struct Scratch {
    dir: PathBuf,
    grammar: PathBuf,
    words: PathBuf,
}

fn scratch(name: &str) -> Scratch {
    let dir = crate::scratch_support::dir(name);
    let grammar = dir.join("grammar.json");
    std::fs::write(&grammar, snapshot()).unwrap();
    let words = dir.join("words.txt");
    std::fs::write(&words, WORDS).unwrap();
    Scratch {
        dir,
        grammar,
        words,
    }
}

fn pangloss(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .args(args)
        .output()
        .expect("pangloss must start")
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn must_succeed(output: Output) -> Output {
    assert!(output.status.success(), "{}", stderr(&output));
    output
}

/// The counts of `TEXT`, with the readings of `favour` (a root key) counted four times as often when it is given.
fn counts(s: &Scratch, file: &str, favour: Option<&str>) -> PathBuf {
    let text_path = s.dir.join("counts.txt");
    std::fs::write(&text_path, TEXT).unwrap();
    let out = must_succeed(pangloss(&[
        "morpheme-stats".as_ref(),
        s.grammar.as_os_str(),
        text_path.as_os_str(),
    ]));
    let mut doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    if let Some(key) = favour {
        let at = doc["roots"]
            .as_array()
            .unwrap()
            .iter()
            .position(|k| k == key)
            .expect("the favoured root is counted") as u64;
        for table in ["rootTotals", "rootRows"] {
            for row in doc[table].as_array_mut().unwrap() {
                if row[0] != at {
                    continue;
                }
                match row[1].as_array_mut() {
                    Some(pairs) => pairs
                        .iter_mut()
                        .for_each(|p| p[1] = (p[1].as_u64().unwrap() * 4).into()),
                    None => row[1] = (row[1].as_u64().unwrap() * 4).into(),
                }
            }
        }
    }
    let path = s.dir.join(file);
    std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    path
}

fn batch(s: &Scratch, analyses: &Path, extra: &[&str]) -> Output {
    batch_of(s, &s.grammar, analyses, extra)
}

fn batch_of(s: &Scratch, grammar: &Path, analyses: &Path, extra: &[&str]) -> Output {
    let mut args: Vec<&std::ffi::OsStr> = vec![
        "batch".as_ref(),
        grammar.as_os_str(),
        s.words.as_os_str(),
        "--analyses".as_ref(),
        analyses.as_os_str(),
    ];
    args.extend(extra.iter().map(std::ffi::OsStr::new));
    pangloss(&args)
}

fn rows(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn readings(row: &Value) -> Vec<Value> {
    row["analyses"].as_array().unwrap().clone()
}

fn unscored(reading: &Value) -> String {
    let mut reading = reading.clone();
    reading.as_object_mut().unwrap().remove("shapeScore");
    reading.to_string()
}

fn multiset(row: &Value) -> Vec<String> {
    let mut all: Vec<String> = readings(row).iter().map(unscored).collect();
    all.sort();
    all
}

fn scores(row: &Value) -> Vec<Option<f64>> {
    readings(row)
        .iter()
        .map(|r| r.get("shapeScore").map(|s| s.as_f64().unwrap()))
        .collect()
}

#[test]
fn ranking_keeps_the_readings_and_lists_them_best_first_with_their_scores() {
    let s = scratch("rank-readings-batch");
    let plain = s.dir.join("plain.jsonl");
    must_succeed(batch(&s, &plain, &[]));
    let plain_rows = rows(&plain);
    assert!(
        !std::fs::read_to_string(&plain)
            .unwrap()
            .contains("shapeScore"),
        "an unranked run writes no score"
    );

    let mut tops = Vec::new();
    for root in [MARA_A, MARA_B] {
        let counts = counts(&s, &format!("{root}.json"), Some(root));
        let ranked_path = s.dir.join(format!("{root}.jsonl"));
        must_succeed(batch(
            &s,
            &ranked_path,
            &["--training-counts", counts.to_str().unwrap()],
        ));
        let ranked = rows(&ranked_path);
        assert_eq!(ranked.len(), plain_rows.len());
        let mut ambiguous_scored = 0;
        for (before, after) in plain_rows.iter().zip(&ranked) {
            assert_eq!(multiset(before), multiset(after), "{}", before["word"]);
            let scored: Vec<f64> = scores(after).into_iter().flatten().collect();
            assert!(
                scored.windows(2).all(|w| w[0] >= w[1]),
                "{}: scores must not rise: {scored:?}",
                after["word"]
            );
            assert!(scored.iter().all(|p| *p > 0.0 && *p <= 1.0));
            if readings(after).len() > 1 && scored.len() == readings(after).len() {
                ambiguous_scored += 1;
            }
        }
        assert!(ambiguous_scored >= 1, "no ambiguous word was scored");
        let mara = ranked.iter().find(|row| row["word"] == "mara").unwrap();
        let mara_scores = scores(mara);
        assert_eq!(mara_scores.len(), 2);
        assert!(
            mara_scores[0] > mara_scores[1],
            "{root} is favoured: {mara_scores:?}"
        );
        tops.push(unscored(&readings(mara)[0]));
    }
    assert_ne!(tops[0], tops[1], "the favoured root leads its word");
}

#[test]
fn equal_scores_keep_the_unranked_order() {
    let s = scratch("rank-readings-ties");
    let counts = counts(&s, "even.json", None);
    let plain = s.dir.join("plain.jsonl");
    let ranked = s.dir.join("ranked.jsonl");
    must_succeed(batch(&s, &plain, &[]));
    must_succeed(batch(
        &s,
        &ranked,
        &["--training-counts", counts.to_str().unwrap()],
    ));
    for (before, after) in rows(&plain).iter().zip(rows(&ranked)) {
        if scores(&after).windows(2).all(|w| w[0] == w[1]) {
            let before: Vec<String> = readings(before).iter().map(unscored).collect();
            let after: Vec<String> = readings(&after).iter().map(unscored).collect();
            assert_eq!(before, after);
        }
    }
}

#[test]
fn the_tsv_does_not_change_with_ranking() {
    let s = scratch("rank-readings-tsv");
    let counts = counts(&s, "even.json", None);
    let (plain_tsv, ranked_tsv) = (s.dir.join("plain.tsv"), s.dir.join("ranked.tsv"));
    let (plain, ranked) = (s.dir.join("plain.jsonl"), s.dir.join("ranked.jsonl"));
    must_succeed(batch(&s, &plain, &["--out", plain_tsv.to_str().unwrap()]));
    must_succeed(batch(
        &s,
        &ranked,
        &[
            "--out",
            ranked_tsv.to_str().unwrap(),
            "--rank-readings",
            "--training-counts",
            counts.to_str().unwrap(),
        ],
    ));
    let without_time = |path: &Path| -> Vec<String> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| {
                let cells: Vec<&str> = line.split('\t').collect();
                [cells[..2].to_vec(), cells[3..].to_vec()]
                    .concat()
                    .join("\t")
            })
            .collect()
    };
    assert_eq!(without_time(&plain_tsv), without_time(&ranked_tsv));
}

#[test]
fn ranking_without_counts_is_refused_and_writes_nothing() {
    let s = scratch("rank-readings-refused");
    let analyses = s.dir.join("a.jsonl");
    let run = batch(&s, &analyses, &["--rank-readings"]);
    assert_eq!(run.status.code(), Some(1), "{}", stderr(&run));
    let message = stderr(&run);
    assert!(
        message.contains("--rank-readings needs training counts")
            && message.contains("--training-counts"),
        "{message}"
    );
    assert!(!analyses.exists(), "a refused run opens no output");

    let parse = pangloss(&[
        "parse".as_ref(),
        s.grammar.as_os_str(),
        "mara".as_ref(),
        "--rank-readings".as_ref(),
    ]);
    assert_eq!(parse.status.code(), Some(1), "{}", stderr(&parse));
    assert!(stderr(&parse).contains("--rank-readings needs training counts"));
    assert!(
        text(&parse).is_empty(),
        "no unranked answer: {}",
        text(&parse)
    );
}

#[test]
fn counts_of_another_grammar_and_conflicting_flags_are_refused() {
    let s = scratch("rank-readings-stale");
    let good = counts(&s, "good.json", None);
    let mut doc: Value = serde_json::from_slice(&std::fs::read(&good).unwrap()).unwrap();
    doc["inventoryDigest"] = "sha256:00".into();
    let stale = s.dir.join("stale.json");
    std::fs::write(&stale, serde_json::to_vec(&doc).unwrap()).unwrap();
    let analyses = s.dir.join("a.jsonl");
    let run = batch(
        &s,
        &analyses,
        &["--training-counts", stale.to_str().unwrap()],
    );
    assert_eq!(run.status.code(), Some(1), "{}", stderr(&run));
    assert!(
        stderr(&run).contains("does not fit the grammar"),
        "{}",
        stderr(&run)
    );

    let no_analyses = pangloss(&[
        "batch".as_ref(),
        s.grammar.as_os_str(),
        s.words.as_os_str(),
        "--training-counts".as_ref(),
        good.as_os_str(),
    ]);
    assert_eq!(
        no_analyses.status.code(),
        Some(2),
        "{}",
        stderr(&no_analyses)
    );
    assert!(stderr(&no_analyses).contains("require --analyses"));

    let overwrites = batch(&s, &good, &["--training-counts", good.to_str().unwrap()]);
    assert_eq!(overwrites.status.code(), Some(2), "{}", stderr(&overwrites));

    let trace = pangloss(&[
        "parse".as_ref(),
        s.grammar.as_os_str(),
        "mara".as_ref(),
        "--training-counts".as_ref(),
        good.as_os_str(),
        "--trace".as_ref(),
    ]);
    assert_eq!(trace.status.code(), Some(2), "{}", stderr(&trace));
}

#[test]
fn parse_lists_readings_best_first_and_leaves_the_default_output_alone() {
    let s = scratch("rank-readings-parse");
    let plain = must_succeed(pangloss(&[
        "parse".as_ref(),
        s.grammar.as_os_str(),
        "mara".as_ref(),
        "--gloss".as_ref(),
    ]));
    assert!(!text(&plain).contains("reading:"));
    let mut firsts = Vec::new();
    for root in [MARA_A, MARA_B] {
        let counts = counts(&s, &format!("{root}.json"), Some(root));
        let ranked = must_succeed(pangloss(&[
            "parse".as_ref(),
            s.grammar.as_os_str(),
            "mara".as_ref(),
            "--gloss".as_ref(),
            "--training-counts".as_ref(),
            counts.as_os_str(),
        ]));
        let out = text(&ranked);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], text(&plain).lines().next().unwrap());
        let starting = |prefix: &str| -> Vec<&str> {
            lines
                .iter()
                .copied()
                .filter(|l| l.starts_with(prefix))
                .collect()
        };
        let (reading_lines, gloss_lines) = (starting("reading:"), starting("gloss:"));
        assert_eq!(reading_lines.len(), 2, "{out}");
        let fields = |line: &str| -> (f64, String) {
            let mut parts = line.splitn(3, '\t');
            parts.next();
            let score = parts.next().unwrap().parse().unwrap();
            (score, parts.next().unwrap().to_string())
        };
        let (first, second) = (fields(reading_lines[0]), fields(reading_lines[1]));
        assert!(first.0 > second.0, "{out}");
        let gloss = |line: &str| line.trim_start_matches("gloss:\t").to_string();
        assert_eq!(gloss(gloss_lines[0]), first.1);
        assert_eq!(gloss(gloss_lines[1]), second.1);
        firsts.push(first.1);
    }
    assert_ne!(firsts[0], firsts[1]);
}

fn build_pack(s: &Scratch, name: &str, with_counts: Option<&Path>) -> PathBuf {
    let pack = s.dir.join(name);
    let mut args: Vec<&std::ffi::OsStr> = vec![
        "pack".as_ref(),
        s.grammar.as_os_str(),
        "--out".as_ref(),
        pack.as_os_str(),
        "--no-screen".as_ref(),
    ];
    if let Some(counts) = with_counts {
        args.push("--training-counts".as_ref());
        args.push(counts.as_os_str());
    }
    must_succeed(pangloss(&args));
    pack
}

#[test]
fn a_pack_ranks_by_its_own_counts_and_one_without_counts_is_refused() {
    let s = scratch("rank-readings-pack");
    let counts = counts(&s, "a.json", Some(MARA_A));
    let pack = build_pack(&s, "counts.pgpack", Some(&counts));
    let bare = build_pack(&s, "bare.pgpack", None);

    let (from_pack, from_file) = (s.dir.join("pack.jsonl"), s.dir.join("file.jsonl"));
    must_succeed(batch_of(&s, &pack, &from_pack, &["--rank-readings"]));
    must_succeed(batch(
        &s,
        &from_file,
        &["--training-counts", counts.to_str().unwrap()],
    ));
    let strip = |row: &Value| (row["word"].clone(), readings(row));
    let packed: Vec<_> = rows(&from_pack).iter().map(strip).collect();
    let filed: Vec<_> = rows(&from_file).iter().map(strip).collect();
    assert_eq!(
        packed, filed,
        "a pack's TRNG and the same counts as a file rank alike"
    );

    let unranked = s.dir.join("unranked.jsonl");
    must_succeed(batch_of(&s, &pack, &unranked, &[]));
    assert!(!std::fs::read_to_string(&unranked)
        .unwrap()
        .contains("shapeScore"));

    let refused = batch_of(
        &s,
        &bare,
        &s.dir.join("refused.jsonl"),
        &["--rank-readings"],
    );
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("no TRNG section"),
        "{}",
        stderr(&refused)
    );

    let parse = must_succeed(pangloss(&[
        "parse".as_ref(),
        pack.as_os_str(),
        "mara".as_ref(),
        "--rank-readings".as_ref(),
    ]));
    assert_eq!(
        text(&parse)
            .lines()
            .filter(|l| l.starts_with("reading:"))
            .count(),
        2
    );

    let stats = batch_of(&s, &pack, &s.dir.join("stats.jsonl"), &["--stats"]);
    assert_eq!(stats.status.code(), Some(2), "{}", stderr(&stats));
    assert!(stderr(&stats).contains("a .pgpack grammar cannot be combined with --stats"));
}

#[test]
fn the_result_cache_never_mixes_ranked_and_unranked_rows() {
    let s = scratch("rank-readings-cache");
    let cache = s.dir.join("cache");
    let counts_a = counts(&s, "a.json", Some(MARA_A));
    let counts_b = counts(&s, "b.json", Some(MARA_B));
    let cache_flag = format!("--result-cache={}", cache.display());
    let run = |name: &str, extra: &[&str]| -> (Vec<Value>, String) {
        let analyses = s.dir.join(format!("{name}.jsonl"));
        let mut flags = vec![cache_flag.as_str()];
        flags.extend(extra);
        let out = must_succeed(batch(&s, &analyses, &flags));
        (rows(&analyses), stderr(&out))
    };
    let top =
        |rows: &[Value]| unscored(&readings(rows.iter().find(|r| r["word"] == "mara").unwrap())[0]);
    let a = counts_a.to_str().unwrap();
    let b = counts_b.to_str().unwrap();

    let (plain, _) = run("plain-1", &[]);
    let (ranked_a, _) = run("ranked-a", &["--training-counts", a]);
    let (ranked_b, _) = run("ranked-b", &["--training-counts", b]);
    let (plain_again, _) = run("plain-2", &[]);
    let (ranked_a_again, replay) = run("ranked-a-2", &["--training-counts", a]);

    let has_score = |rows: &[Value]| rows.iter().any(|r| scores(r).iter().any(Option::is_some));
    assert!(!has_score(&plain) && !has_score(&plain_again));
    assert!(has_score(&ranked_a) && has_score(&ranked_b));
    assert_ne!(
        top(&ranked_a),
        top(&ranked_b),
        "different counts, different rows"
    );
    let readings_of = |rows: &[Value]| rows.iter().map(readings).collect::<Vec<_>>();
    assert_eq!(readings_of(&plain), readings_of(&plain_again));
    assert_eq!(readings_of(&ranked_a), readings_of(&ranked_a_again));
    assert!(replay.contains("parsed_rows=0"), "{replay}");
}

#[test]
fn the_result_cache_refuses_counts_that_a_run_would_overwrite() {
    let s = scratch("rank-readings-cache-overwrite");
    let counts = counts(&s, "counts.json", None);
    let before = std::fs::read(&counts).unwrap();
    let cache = format!("--result-cache={}", s.dir.join("cache").display());
    let path = counts.to_str().unwrap();
    let hard_link = s.dir.join("counts-link.json");
    std::fs::hard_link(&counts, &hard_link).unwrap();
    for (analyses, out) in [
        (counts.clone(), None),
        (hard_link.clone(), None),
        (s.dir.join("a.jsonl"), Some(counts.clone())),
        (s.dir.join("b.jsonl"), Some(hard_link.clone())),
    ] {
        let mut extra = vec![cache.as_str(), "--training-counts", path];
        if let Some(out) = out.as_ref() {
            extra.push("--out");
            extra.push(out.to_str().unwrap());
        }
        let run = batch(&s, &analyses, &extra);
        assert_eq!(run.status.code(), Some(2), "{}", stderr(&run));
        assert!(
            stderr(&run).contains("would overwrite its counts"),
            "{}",
            stderr(&run)
        );
        assert_eq!(std::fs::read(&counts).unwrap(), before, "counts untouched");
    }
}
