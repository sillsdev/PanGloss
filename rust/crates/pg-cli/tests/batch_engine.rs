//! Engine selection through the shipped batch command, including its feature-off contract.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../conformance-staging/edge-cases/loader-isactive/grammar.xml")
}

fn batch(dir: &Path, extra: &[&str]) -> Output {
    Command::new(BIN)
        .arg("batch")
        .arg(fixture())
        .arg(dir.join("words.txt"))
        .arg("--out")
        .arg(dir.join("out.tsv"))
        .args(extra)
        .output()
        .expect("run shipped batch command")
}

fn rows(dir: &Path) -> Vec<Vec<String>> {
    fs::read_to_string(dir.join("out.tsv"))
        .unwrap()
        .lines()
        .map(|line| line.split('\t').map(str::to_string).collect::<Vec<_>>())
        .filter(|fields| fields.len() > 3)
        .collect()
}

#[test]
fn explicit_hc_adds_only_completion_metadata_in_both_writer_modes() {
    for threads in ["1", "2"] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("words.txt"), "kat\nsod\ntat\n").unwrap();
        let plain = batch(dir.path(), &["--threads", threads]);
        assert!(
            plain.status.success(),
            "{}",
            String::from_utf8_lossy(&plain.stderr)
        );
        let default = rows(dir.path());
        assert!(default.iter().all(|row| row.len() == 5));
        for syntax in [vec!["--engine=hc"], vec!["--engine", "hc"]] {
            let mut args = vec!["--threads", threads];
            args.extend(syntax);
            let explicit = batch(dir.path(), &args);
            assert!(
                explicit.status.success(),
                "{}",
                String::from_utf8_lossy(&explicit.stderr)
            );
            let selected = rows(dir.path());
            assert_eq!(selected.len(), default.len());
            for (plain, explicit) in default.iter().zip(selected) {
                assert_eq!(explicit.len(), 6);
                for index in [0, 1, 3, 4] {
                    assert_eq!(plain[index], explicit[index]);
                }
                let completion: Value = serde_json::from_str(&explicit[5]).unwrap();
                assert_eq!(completion["engine"], "hc");
                assert_eq!(completion["capped"], false);
                assert_eq!(completion["timedOut"], false);
            }
        }
    }
}

#[test]
fn engine_values_other_than_hc_are_explicit_errors() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("out.tsv"), "preserve me").unwrap();
    for value in ["foma", "typo", ""] {
        let output = batch(dir.path(), &[&format!("--engine={value}")]);
        assert_eq!(output.status.code(), Some(2), "{value:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("--engine"));
    }
    let output = batch(dir.path(), &["--engine=fst"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--engine"));
    assert_eq!(
        fs::read_to_string(dir.path().join("out.tsv")).unwrap(),
        "preserve me"
    );
}

#[test]
fn hc_completion_flags_follow_actual_stops_and_keep_cost_columns_last() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("words.txt"), "kat\n").unwrap();
    for (control, value, status, flag) in [
        ("--work-cap", "1", "CAP", "capped"),
        ("--word-timeout-ms", "0", "TIMEOUT", "timedOut"),
    ] {
        let output = batch(
            dir.path(),
            &[
                "--engine=hc",
                "--threads=1",
                control,
                value,
                "--guess",
                "--partials=1",
                "--cost-column",
            ],
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let rows = rows(dir.path());
        assert_eq!(rows[0].len(), 10);
        assert_eq!(rows[0][3], status);
        assert_eq!(rows[0][5], "false");
        let completion: Value = serde_json::from_str(&rows[0][7]).unwrap();
        assert_eq!(completion[flag], true);
        assert!(rows[0][8].parse::<usize>().is_ok());
        assert!(rows[0][9].parse::<u64>().is_ok());
    }
}

fn parse_stdout(args: &[&str]) -> Output {
    Command::new(BIN).arg("parse").args(args).output().unwrap()
}

/// The readings `parse` printed for the word, from its `word\tsignature` line.
fn parsed_readings(output: &Output) -> std::collections::BTreeSet<String> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().next().expect("a signature line");
    let signature = line.split('\t').nth(1).unwrap_or("");
    signature
        .split(';')
        .filter(|s| !s.is_empty() && *s != "-")
        .map(str::to_string)
        .collect()
}

#[test]
fn parse_without_a_root_loses_a_reading_plain_parse_has() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-parse/tests/data/adhoc-prohibition-stem-msa-copies");
    let project = data.join("project.fwdata");
    let project = project.to_str().unwrap();
    let words: Vec<String> = fs::read_to_string(data.join("words.txt"))
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let entries: Vec<String> = pg_fwdata::import_file_lean(Path::new(project))
        .unwrap()
        .0
        .lexicon
        .entries
        .iter()
        .map(|e| e.guid.clone())
        .collect();
    let mut lost = 0;
    for word in &words {
        let plain = parsed_readings(&parse_stdout(&[project, word]));
        for entry in &entries {
            let without = parsed_readings(&parse_stdout(&[project, word, "--without", entry]));
            assert!(
                without.is_subset(&plain) || plain.is_empty(),
                "{word} without {entry}: {without:?} vs {plain:?}"
            );
            lost += usize::from(plain.difference(&without).next().is_some());
        }
    }
    assert!(lost > 0, "leaving out some root must lose some reading");
}

#[test]
fn parse_without_refuses_unknown_and_unsupported_guids() {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "adhoc-prohibition-variant-msa-copies",
    );
    let project = fixture.dir.join("fieldworks").join("project.fwdata");
    let project = project.to_str().unwrap();
    let unknown = parse_stdout(&[project, "da", "--without", "no-such-guid"]);
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("no-such-guid is neither"));
    let snapshot = pg_fwdata::import_file_lean(Path::new(project)).unwrap().0;
    let msa = snapshot
        .lexicon
        .entries
        .iter()
        .find_map(|entry| entry.msas.first())
        .expect("an entry with an MSA")
        .guid()
        .to_string();
    let unsupported = parse_stdout(&[project, "da", "--without", &msa]);
    assert!(!unsupported.status.success());
    let stderr = String::from_utf8_lossy(&unsupported.stderr);
    assert!(
        stderr.contains(&msa) && stderr.contains("morphosyntactic analysis"),
        "{stderr}"
    );
    let entry = snapshot.lexicon.entries[0].guid.clone();
    let traced = parse_stdout(&[
        project,
        "da",
        "--without",
        &entry,
        "--trace-details",
        "--trace",
    ]);
    assert!(!traced.status.success());
    assert!(String::from_utf8_lossy(&traced.stderr).contains("--without cannot be combined"));
}

#[test]
fn describe_lists_without_on_parse_and_batch() {
    let output = Command::new(BIN).arg("--describe").output().unwrap();
    let described: Value = serde_json::from_slice(&output.stdout).unwrap();
    for name in ["parse", "batch"] {
        let command = described["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("{name} is described"));
        assert!(
            command["flags"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["name"] == "--without"),
            "{name} lists --without: {command}"
        );
    }
}

/// The `work:` line of a text trace as `(work steps, cap text)`.
fn trace_work(output: &Output) -> (u64, String) {
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("work:\t"))
        .unwrap_or_else(|| panic!("a work: line in {text}"));
    let (work, cap) = line.split_once(" of ").expect("`W of N`");
    (work.parse().unwrap(), cap.to_string())
}

#[test]
fn text_trace_reports_work_for_finished_and_capped_words() {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "adhoc-prohibition-variant-msa-copies",
    );
    let project = fixture.dir.join("fieldworks").join("project.fwdata");
    let project = project.to_str().unwrap();

    let done = parse_stdout(&[project, "da", "--trace", "--work-cap", "1000000"]);
    assert!(done.status.success());
    let (work, cap) = trace_work(&done);
    assert!(work > 0 && work <= 1_000_000, "{work}");
    assert_eq!(cap, "1000000");

    let unbounded = parse_stdout(&[project, "da", "--trace", "--work-cap", "unbounded"]);
    assert_eq!(trace_work(&unbounded), (work, "unbounded".to_string()));

    let capped = parse_stdout(&[project, "da", "--trace", "--work-cap", "1"]);
    assert!(
        capped.status.success(),
        "a capped word is an honest non-answer"
    );
    let (stopped, cap) = trace_work(&capped);
    assert!(stopped >= 1, "{stopped}");
    assert_eq!(cap, "1");

    let json = parse_stdout(&[project, "da", "--trace", "--json"]);
    assert!(!String::from_utf8_lossy(&json.stdout).contains("\nwork:\t"));
}

// `--threads N` writes each finished row to `--out` as it goes, in input order (#1263).

fn stream_command(dir: &Path, threads: &str) -> Command {
    let mut command = Command::new(BIN);
    command
        .arg("batch")
        .arg(fixture())
        .arg(dir.join("words.txt"))
        .arg("--out")
        .arg(dir.join("out.tsv"))
        .args(["--threads", threads])
        .stderr(Stdio::null());
    command
}

fn stream_words(count: usize) -> String {
    const POOL: [&str; 6] = ["kat", "sod", "tat", "katatatat", "s", "sodsodsodsod"];
    (0..count)
        .map(|n| POOL[n % POOL.len()])
        .collect::<Vec<_>>()
        .join("\n")
}

fn tsv_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.ends_with("\tSTARTED"))
        .map(str::to_string)
        .collect()
}

/// The row without its elapsed-ms column, which differs between runs.
fn without_elapsed_ms(line: &str) -> String {
    let mut fields: Vec<&str> = line.split('\t').collect();
    fields.remove(2);
    fields.join("\t")
}

#[test]
fn rows_are_in_input_order_whatever_the_thread_count() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("words.txt"), stream_words(600)).unwrap();
    assert!(stream_command(dir.path(), "1").status().unwrap().success());
    let serial: Vec<String> = tsv_lines(&dir.path().join("out.tsv"))
        .iter()
        .map(|line| without_elapsed_ms(line))
        .collect();
    assert_eq!(serial.len(), 600);
    assert!(stream_command(dir.path(), "4").status().unwrap().success());
    let parallel: Vec<String> = tsv_lines(&dir.path().join("out.tsv"))
        .iter()
        .map(|line| without_elapsed_ms(line))
        .collect();
    for (n, line) in parallel.iter().enumerate() {
        assert!(
            line.starts_with(&format!("{n}\t")),
            "row {n} out of order: {line}"
        );
    }
    assert_eq!(parallel, serial);
}

#[test]
fn a_killed_multi_thread_run_leaves_its_finished_rows_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let total = 3_000_000;
    fs::write(dir.path().join("words.txt"), stream_words(total)).unwrap();
    let out = dir.path().join("out.tsv");
    let mut child = stream_command(dir.path(), "4").spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while tsv_lines(&out).len() < 50 {
        assert!(
            child.try_wait().unwrap().is_none(),
            "the run ended before the test could kill it; raise the word count"
        );
        assert!(Instant::now() < deadline, "no rows reached --out in 120 s");
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let rows = tsv_lines(&out);
    assert!(
        rows.len() >= 50 && rows.len() < total,
        "{} rows",
        rows.len()
    );
    // A prefix in input order; only the last line can be cut short by the kill.
    let complete = &rows[..rows.len() - 1];
    for (n, line) in complete.iter().enumerate() {
        assert!(line.starts_with(&format!("{n}\t")), "row {n}: {line}");
        assert_eq!(line.split('\t').count(), 5, "row {n}: {line}");
    }
}
