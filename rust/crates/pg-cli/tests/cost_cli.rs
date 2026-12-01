//! `batch --cost-column`, `batch --no-flush`, `cost-compare` and `cost-calibrate` through the real binary.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");
const WORDS: &str = "milu\nmilusi\nzzz\n";

fn grammar() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/fixtures/supplied-lexicon-host-smoke.xml")
}

fn scratch(tag: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "pangloss-cost-cli-{tag}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn pangloss(args: &[&str]) -> Output {
    Command::new(BIN).args(args).output().unwrap()
}

/// Runs `batch` over `WORDS` and returns the TSV rows as fields, sorted by word index.
fn batch(tag: &str, extra: &[&str]) -> (PathBuf, Vec<Vec<String>>) {
    let dir = scratch(tag);
    let words = dir.join("words.txt");
    let out = dir.join("out.tsv");
    std::fs::write(&words, WORDS).unwrap();
    let grammar = grammar();
    let mut args = vec![
        "batch",
        grammar.to_str().unwrap(),
        words.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ];
    if !extra.contains(&"--threads") {
        args.extend_from_slice(&["--threads", "1"]);
    }
    args.extend_from_slice(extra);
    let output = pangloss(&args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (out.clone(), read_rows(&out))
}

fn read_rows(path: &Path) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| line.split('\t').map(str::to_string).collect::<Vec<_>>())
        .filter(|fields| fields[2] != "STARTED")
        .collect();
    rows.sort_by_key(|fields| fields[0].parse::<usize>().unwrap());
    rows
}

fn cost_of(row: &[String]) -> u64 {
    row.last()
        .unwrap()
        .parse()
        .expect("the last field is a number")
}

/// Every line of a batch TSV, STARTED sentinels included, without the elapsed-time field.
fn lines_without_elapsed(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| {
            let mut fields: Vec<&str> = line.split('\t').collect();
            if fields.len() > 3 {
                fields.remove(2);
            }
            fields.join("\t")
        })
        .collect()
}

#[test]
fn no_flush_writes_the_same_file_as_flushing_every_word() {
    let (flushed, _) = batch("flushed", &[]);
    let (buffered, _) = batch("buffered", &["--no-flush"]);
    let expected = lines_without_elapsed(&flushed);
    assert!(
        expected.iter().any(|line| line.ends_with("STARTED")),
        "the --threads 1 writer emits STARTED sentinels"
    );
    assert_eq!(lines_without_elapsed(&buffered), expected);
}

#[test]
fn phase_marks_leave_the_rows_alone_and_need_one_thread() {
    let (plain, _) = batch("unmarked", &["--no-flush"]);
    let (marked, _) = batch("marked", &["--no-flush", "--phase-marks"]);
    assert_eq!(
        lines_without_elapsed(&marked),
        lines_without_elapsed(&plain)
    );
    let dir = scratch("marks-threads");
    let words = dir.join("words.txt");
    std::fs::write(&words, WORDS).unwrap();
    let grammar = grammar();
    let output = pangloss(&[
        "batch",
        grammar.to_str().unwrap(),
        words.to_str().unwrap(),
        "--out",
        dir.join("out.tsv").to_str().unwrap(),
        "--threads",
        "2",
        "--phase-marks",
    ]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--phase-marks needs --threads 1"));
}

#[test]
fn the_cost_column_follows_work_steps_and_leaves_the_rest_of_the_row_alone() {
    let (_, plain) = batch("plain", &[]);
    let (_, costed) = batch("costed", &["--cost-column"]);
    assert_eq!(plain.len(), 3);
    for (plain, costed) in plain.iter().zip(&costed) {
        assert_eq!(plain.len(), 5, "{plain:?}");
        assert_eq!(costed.len(), 7, "{costed:?}");
        assert_eq!(costed[..2], plain[..2]);
        assert_eq!(costed[3..5], plain[3..5]);
        assert!(
            costed[5].parse::<u64>().unwrap() > 0,
            "work_steps {costed:?}"
        );
        assert!(cost_of(costed) > 0, "{costed:?}");
    }
}

#[test]
fn work_columns_stay_right_before_the_cost() {
    let (_, work) = batch("work", &["--work-columns"]);
    let (_, both) = batch("work-cost", &["--work-columns", "--cost-column"]);
    for (work, both) in work.iter().zip(&both) {
        assert_eq!(both.len(), work.len() + 1, "{both:?}");
        assert_eq!(both[3..work.len()], work[3..], "work_steps unchanged");
        assert_eq!(both[both.len() - 2..both.len() - 1], work[work.len() - 1..]);
        assert!(cost_of(both) > 0);
    }
}

#[test]
fn a_word_that_does_more_work_costs_more() {
    let (_, rows) = batch("grow", &["--cost-column", "--work-columns"]);
    let (root, suffixed) = (&rows[0], &rows[1]);
    assert_eq!((root[1].as_str(), suffixed[1].as_str()), ("milu", "milusi"));
    assert!(
        cost_of(suffixed) > cost_of(root),
        "{root:?} vs {suffixed:?}"
    );
}

#[test]
fn the_cost_of_a_word_barely_depends_on_the_thread_count() {
    let (_, one) = batch("cost-one", &["--cost-column"]);
    let (_, two) = batch("cost-two", &["--cost-column", "--threads", "2"]);
    let costs = |rows: &[Vec<String>]| rows.iter().map(|row| cost_of(row)).collect::<Vec<_>>();
    for (one, two) in costs(&one).into_iter().zip(costs(&two)) {
        let gap = one.abs_diff(two) as f64 / one as f64;
        assert!(gap < 0.005, "{one} vs {two}");
    }
}

#[test]
fn cost_column_with_stats_is_refused() {
    let dir = scratch("stats");
    let words = dir.join("words.txt");
    std::fs::write(&words, WORDS).unwrap();
    let grammar = grammar();
    let output = pangloss(&[
        "batch",
        grammar.to_str().unwrap(),
        words.to_str().unwrap(),
        "--out",
        dir.join("out.tsv").to_str().unwrap(),
        "--cost-column",
        "--stats",
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--cost-column") && stderr.contains("--stats"),
        "{stderr}"
    );
}

/// A copy of `source` with every row's cost scaled by `num / den`.
fn scaled(source: &Path, tag: &str, num: u64, den: u64) -> PathBuf {
    let path = scratch(tag).join("scaled.tsv");
    let text: String = std::fs::read_to_string(source)
        .unwrap()
        .lines()
        .map(|line| {
            let mut fields: Vec<String> = line.split('\t').map(str::to_string).collect();
            if fields.len() > 5 {
                let cost: u64 = fields.pop().unwrap().parse().unwrap();
                fields.push((cost * num / den).to_string());
            }
            fields.join("\t") + "\n"
        })
        .collect();
    std::fs::write(&path, text).unwrap();
    path
}

fn verdict(before: &Path, after: &Path) -> Value {
    let output = pangloss(&[
        "cost-compare",
        before.to_str().unwrap(),
        after.to_str().unwrap(),
        "--json",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn cost_compare_reads_two_cost_runs_into_a_verdict() {
    let (run, _) = batch("compare", &["--cost-column"]);
    let same = verdict(&run, &run);
    assert_eq!(same["verdict"], "no clear change");
    assert_eq!(same["words"], 3);
    assert_eq!(same["parseChanges"], 0);
    assert_eq!(
        same["excludedWords"], 1,
        "the skipped word is left out of the totals"
    );
    assert_eq!(same["statusChanges"], 0);

    let doubled = scaled(&run, "doubled", 2, 1);
    assert_eq!(verdict(&run, &doubled)["verdict"], "worse");
    let halved = scaled(&run, "halved", 1, 2);
    assert_eq!(verdict(&run, &halved)["verdict"], "better");
}

#[test]
fn cost_compare_gives_no_percent_when_no_word_is_comparable() {
    let (run, _) = batch("nothing-comparable", &["--cost-column"]);
    let capped = run.with_file_name("all-capped.tsv");
    let rows: String = std::fs::read_to_string(&run)
        .unwrap()
        .lines()
        .map(|line| {
            let mut fields: Vec<&str> = line.split('\t').collect();
            if fields.len() >= 5 {
                fields[3] = "CAP";
            }
            fields.join("\t") + "\n"
        })
        .collect();
    std::fs::write(&capped, rows).unwrap();

    let result = verdict(&run, &capped);
    assert_eq!(result["verdict"], "inconclusive");
    assert_eq!(result["percent"], Value::Null);
    assert_eq!(result["excludedWords"], 3);
}

#[test]
fn cost_compare_refuses_a_run_without_the_cost_column() {
    let (plain, _) = batch("no-cost", &[]);
    let (work, _) = batch("no-cost-work", &["--work-columns"]);
    for run in [plain, work] {
        let output = pangloss(&["cost-compare", run.to_str().unwrap(), run.to_str().unwrap()]);
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--cost-column"), "{stderr}");
    }
}

#[cfg(not(feature = "cost-calibration"))]
#[test]
fn a_default_build_has_no_cost_calibrate_and_describes_cost_compare() {
    let output = pangloss(&["cost-calibrate", "a", "b"]);
    assert_eq!(
        output.status.code(),
        Some(2),
        "an unknown command prints usage and exits 2"
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("  cost-calibrate  "));

    let doc: Value = serde_json::from_slice(&pangloss(&["--describe"]).stdout).unwrap();
    assert_eq!(doc["interfaces"]["batchTsv"]["schemaVersion"], 5);
    let names: Vec<&str> = doc["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"cost-compare"));
    assert!(!names.contains(&"cost-calibrate"));
}

#[cfg(feature = "cost-calibration")]
mod calibrate {
    use super::*;

    #[test]
    fn a_missing_grammar_is_refused() {
        let words = scratch("calibrate-missing").join("words.txt");
        std::fs::write(&words, WORDS).unwrap();
        let output = pangloss(&[
            "cost-calibrate",
            "no-such-grammar.xml",
            words.to_str().unwrap(),
        ]);
        assert!(!output.status.success());
        assert!(!output.stderr.is_empty());
    }

    #[test]
    fn a_missing_word_list_is_refused() {
        let grammar = grammar();
        let output = pangloss(&[
            "cost-calibrate",
            grammar.to_str().unwrap(),
            "no-such-words.txt",
        ]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("no-such-words.txt"));
    }

    #[test]
    fn too_few_words_are_refused_rather_than_fitted() {
        let words = scratch("calibrate-few").join("words.txt");
        std::fs::write(&words, WORDS).unwrap();
        let grammar = grammar();
        let output = pangloss(&[
            "cost-calibrate",
            grammar.to_str().unwrap(),
            words.to_str().unwrap(),
        ]);
        assert!(!output.status.success());
        assert!(!output.stderr.is_empty());
    }

    #[test]
    fn counts_out_keeps_one_row_per_parsed_word_even_when_the_fit_refuses() {
        let dir = scratch("calibrate-counts");
        let (words, targets, counts) = (
            dir.join("words.txt"),
            dir.join("targets.tsv"),
            dir.join("counts.tsv"),
        );
        std::fs::write(&words, WORDS).unwrap();
        std::fs::write(&targets, "0\t1000000\n1\t2000000\n").unwrap();
        let grammar = grammar();
        let output = pangloss(&[
            "cost-calibrate",
            grammar.to_str().unwrap(),
            words.to_str().unwrap(),
            "--targets",
            targets.to_str().unwrap(),
            "--counts-out",
            counts.to_str().unwrap(),
        ]);
        assert!(!output.status.success(), "two words cannot be fitted");
        let rows: Vec<Vec<String>> = std::fs::read_to_string(&counts)
            .unwrap()
            .lines()
            .map(|line| line.split('\t').map(str::to_string).collect())
            .collect();
        assert_eq!(rows.len(), 2, "only words with a target and no cap");
        assert_eq!((rows[0][0].as_str(), rows[1][0].as_str()), ("0", "1"));
        assert!(rows.iter().all(|row| row.len() == 6));
        assert!(rows[0][1].parse::<u64>().unwrap() > 0, "work counted");
        assert!(
            rows[0][4].parse::<u64>().unwrap() > 0,
            "allocations counted"
        );
        assert_eq!(rows[1][5], "2000000");
    }

    #[test]
    fn fit_counts_prints_the_exact_fit_and_what_leaving_each_term_out_costs() {
        let counts = scratch("calibrate-fit-counts").join("counts.tsv");
        let rows: String = (1..=12u64)
            .map(|i| {
                let (work, bytes, registers, allocations) = (
                    2000 + i * 700,
                    90_000 + (i * i * 913) % 400_000,
                    500 + (i * 311) % 3000,
                    800 + (i * i * 37) % 2900,
                );
                let instructions = work * 200 + bytes * 2 + registers * 100 + allocations * 150;
                format!("{i}\t{work}\t{bytes}\t{registers}\t{allocations}\t{instructions}\n")
            })
            .collect();
        std::fs::write(&counts, rows).unwrap();
        let output = pangloss(&["cost-calibrate", "--fit-counts", counts.to_str().unwrap()]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let fit: Value = serde_json::from_slice(&output.stdout).unwrap();
        let number = |value: &Value| value.as_f64().unwrap();
        assert_eq!(fit["words"], 12);
        assert!((number(&fit["free"]["work"]) - 200.0).abs() < 1e-3, "{fit}");
        assert!((number(&fit["free"]["byte"]) - 2.0).abs() < 1e-6, "{fit}");
        assert!(
            (number(&fit["free"]["register"]) - 100.0).abs() < 1e-3,
            "{fit}"
        );
        assert!(number(&fit["free"]["error"]) < 1e-6, "{fit}");
        assert!(
            (number(&fit["free"]["allocation"]) - 150.0).abs() < 1e-3,
            "{fit}"
        );
        for term in ["work", "byte", "register", "allocation"] {
            assert!(number(&fit["errorWithout"][term]) > 0.005, "{term}: {fit}");
        }
        assert!(fit.get("tied").is_none(), "{fit}");
        assert_eq!(number(&fit["current"]["allocation"]), 150.0, "{fit}");
    }
    #[test]
    fn parse_only_prints_one_status_row_per_word_and_counts_nothing() {
        let words = scratch("calibrate-parse-only").join("words.txt");
        std::fs::write(&words, WORDS).unwrap();
        let grammar = grammar();
        let output = pangloss(&[
            "cost-calibrate",
            grammar.to_str().unwrap(),
            words.to_str().unwrap(),
            "--parse-only",
        ]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let rows: Vec<Vec<&str>> = stdout.lines().map(|l| l.split('\t').collect()).collect();
        assert_eq!(rows.len(), 3, "{stdout}");
        assert_eq!(rows[0], ["0", "ok"]);
        assert_eq!(rows[1], ["1", "ok"]);
        assert_eq!(rows[2][0], "2");
        assert!(!stdout.contains("milu"), "no word text is printed");
    }

    #[test]
    fn parse_only_accepts_an_empty_list_as_a_start_up_measurement() {
        let words = scratch("calibrate-parse-only-empty").join("words.txt");
        std::fs::write(&words, "").unwrap();
        let grammar = grammar();
        let output = pangloss(&[
            "cost-calibrate",
            grammar.to_str().unwrap(),
            words.to_str().unwrap(),
            "--parse-only",
        ]);
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
    }

    fn counts_rows(extra: &[&str]) -> (Output, Vec<Vec<String>>) {
        let dir = scratch("calibrate-cap");
        let (words, targets, counts) = (
            dir.join("words.txt"),
            dir.join("targets.tsv"),
            dir.join("counts.tsv"),
        );
        std::fs::write(&words, WORDS).unwrap();
        std::fs::write(&targets, "0\t1\n1\t1\n2\t1\n").unwrap();
        let grammar = grammar();
        let mut args = vec![
            "cost-calibrate",
            grammar.to_str().unwrap(),
            words.to_str().unwrap(),
            "--targets",
            targets.to_str().unwrap(),
            "--counts-out",
            counts.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let output = pangloss(&args);
        let rows = std::fs::read_to_string(&counts)
            .unwrap_or_default()
            .lines()
            .map(|line| line.split('\t').map(str::to_string).collect())
            .collect();
        (output, rows)
    }

    #[test]
    fn a_work_cap_drops_capped_words_unless_they_are_kept() {
        let (_, plain) = counts_rows(&[]);
        let (_, dropped) = counts_rows(&["--work-cap", "1"]);
        let (_, kept) = counts_rows(&["--work-cap", "1", "--keep-capped"]);
        assert!(!plain.is_empty());
        assert!(dropped.len() < plain.len(), "{dropped:?} against {plain:?}");
        assert!(kept.len() >= plain.len(), "{kept:?}");
        assert!(kept.len() > dropped.len(), "{kept:?} against {dropped:?}");
    }

    #[test]
    fn prefilter_auto_is_refused_because_one_words_cost_would_depend_on_the_list() {
        let (output, rows) = counts_rows(&["--prefilter", "auto"]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("--prefilter auto"));
        assert!(rows.is_empty());
    }

    #[cfg(not(feature = "foma-tools"))]
    #[test]
    fn prefilter_on_needs_the_foma_tools_build() {
        let (output, rows) = counts_rows(&["--prefilter", "on"]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("foma-tools"));
        assert!(rows.is_empty());
    }
}

// `readings-histogram` (#396).

fn readings_tsv(tag: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("pangloss-rh-{tag}-{}.tsv", std::process::id()));
    std::fs::write(
        &path,
        "0\ta\t1\tok\t-\n1\tb\t1\tok\tm|x\n2\tc\t1\tok\tm|x;n|y\n3\td\t1\tok\tm|x\n4\te\t1\tCAP\tm|x\n",
    )
    .unwrap();
    path
}

#[test]
fn text_lists_each_reading_count_then_the_other_statuses() {
    let path = readings_tsv("text");
    let out = Command::new(BIN)
        .args(["readings-histogram", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "readings\twords\n0\t1\n1\t2\n2\t1\nCAP\t1\n"
    );
}

#[test]
fn json_carries_the_same_counts() {
    let path = readings_tsv("json");
    let out = Command::new(BIN)
        .args(["readings-histogram", path.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["words"], 5);
    assert_eq!(
        v["readings"][1],
        serde_json::json!({"readings": 1, "words": 2})
    );
    assert_eq!(v["notOk"]["CAP"], 1);
}

#[test]
fn an_unknown_flag_is_refused() {
    let out = Command::new(BIN)
        .args(["readings-histogram", "x.tsv", "--nope"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn grammar_reports_kinds_and_how_extra_readings_differ() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let grammar =
        root.join("conformance-staging/edge-cases/unordered-independent-affix-sites/grammar.xml");
    let tsv = std::env::temp_dir().join(format!("pangloss-rh-obj-{}.tsv", std::process::id()));
    std::fs::write(
        &tsv,
        "0\tw\t1\tok\troot+m0|a;root+m0|a\n1\tqa\t1\tok\troot+m0|qa;root+m1|qa\n2\tx\t1\tok\troot|r\n3\ty\t1\tok\tzzzz|zzzz\n",
    )
    .unwrap();
    let out = Command::new(BIN)
        .args([
            "readings-histogram",
            tsv.to_str().unwrap(),
            "--json",
            "--grammar",
        ])
        .arg(&grammar)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["multiReadingWords"], 2);
    assert_eq!(v["truncated"], false);
    let aku = &v["extraReadings"][1];
    assert_eq!(aku["word"], "qa");
    assert_eq!(aku["readings"][0]["shape"], "lex_entry+morph_rule");
    assert_eq!(aku["readings"][0]["morphs"][0]["kind"], "lex_entry");
    assert!(aku["readings"][0]["morphs"][0]["object"].is_string());
    assert_eq!(aku["readings"][1]["added"], serde_json::json!(["m1"]));
    assert_eq!(aku["readings"][1]["missing"], serde_json::json!(["m0"]));
    assert_eq!(aku["readings"][1]["sameAsFirst"], false);
    let shapes = v["shapes"].as_array().unwrap();
    let count = |s: &str| {
        shapes
            .iter()
            .find(|r| r["shape"] == s)
            .map(|r| r["readings"].clone())
    };
    assert_eq!(count("lex_entry+morph_rule"), Some(serde_json::json!(4)));
    assert_eq!(count("lex_entry"), Some(serde_json::json!(1)));
    assert!(count("unresolved").is_some());

    let limited = Command::new(BIN)
        .args([
            "readings-histogram",
            tsv.to_str().unwrap(),
            "--json",
            "--limit",
            "1",
            "--grammar",
        ])
        .arg(&grammar)
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&limited.stdout).unwrap();
    assert_eq!(v["truncated"], true);
    assert_eq!(v["extraReadings"].as_array().unwrap().len(), 1);

    let refused = Command::new(BIN)
        .args(["readings-histogram", tsv.to_str().unwrap(), "--limit", "1"])
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(2), "a usage error exits 2");
}

#[test]
fn guessed_rows_name_a_guessed_root_and_the_baseline_is_the_sorted_first() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let grammar =
        root.join("conformance-staging/edge-cases/unordered-independent-affix-sites/grammar.xml");
    let tsv = std::env::temp_dir().join(format!("pangloss-rh-guess-{}.tsv", std::process::id()));
    std::fs::write(
        &tsv,
        "0\tg\t1\tok\tgtext+m0|g;gtext+m1|g\ttrue\n1\th\t1\tok\thtext|h\tfalse\n2\tw\t1\tok\troot+m0|a;root+m0|a\tfalse\n",
    )
    .unwrap();
    let run = |extra: &[&str]| {
        Command::new(BIN)
            .args(["readings-histogram", tsv.to_str().unwrap(), "--grammar"])
            .arg(&grammar)
            .args(extra)
            .output()
            .unwrap()
    };
    let out = run(&["--json"]);
    assert!(out.status.success(), "{out:?}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let g = &v["extraReadings"][0];
    assert_eq!(g["readings"][0]["shape"], "guessed_root+morph_rule");
    assert_eq!(g["readings"][0]["morphs"][0]["kind"], "guessed_root");
    let count = |s: &str| {
        v["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["shape"] == s)
            .map(|r| r["readings"].clone())
    };
    assert_eq!(
        count("unresolved"),
        Some(serde_json::json!(1)),
        "an unguessed row keeps unresolved"
    );
    let repeat = &v["extraReadings"][1];
    assert_eq!(repeat["readings"][1]["sameAsFirst"], true);

    let text = run(&["--limit", "1"]);
    assert!(text.status.success(), "{text:?}");
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("shape\treadings"), "{text}");
    assert!(
        text.contains("word\treading\tshape\tadded\tmissing"),
        "{text}"
    );
    assert!(
        text.contains("listed 1 of 2 words with several Readings"),
        "{text}"
    );

    let bad = Command::new(BIN)
        .args([
            "readings-histogram",
            tsv.to_str().unwrap(),
            "--grammar",
            "/no/such/grammar.xml",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
}
