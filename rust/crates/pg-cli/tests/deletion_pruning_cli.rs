//! `--remove-redundant-deletion-unapplications` on the shipped `batch`, `parse` and `serve` commands.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn grammar() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-parse/tests/data/deletion-unapplication/ti-with-unrelated-rule.xml")
}

fn batch_tsv(extra: &[&str]) -> (Output, String) {
    let dir = tempfile::tempdir().unwrap();
    let words = dir.path().join("words.txt");
    std::fs::write(&words, "ti\n").unwrap();
    let out = dir.path().join("out.tsv");
    let output = Command::new(BIN)
        .arg("batch")
        .arg(grammar())
        .arg(&words)
        .arg("--out")
        .arg(&out)
        .args(extra)
        .output()
        .unwrap();
    let tsv = std::fs::read_to_string(&out).unwrap_or_default();
    (output, tsv)
}

#[test]
fn batch_prunes_by_default_and_the_flag_restores_the_unpruned_search() {
    let (_, default) = batch_tsv(&[]);
    assert!(
        default.contains("RTI") && !default.contains("RTAAI"),
        "{default}"
    );
    let (_, on) = batch_tsv(&["--remove-redundant-deletion-unapplications"]);
    let analyses = |tsv: &str| -> Vec<String> {
        tsv.lines()
            .map(|l| {
                l.split('\t')
                    .filter(|f| !f.is_empty())
                    .skip(3)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect()
    };
    assert_eq!(analyses(&on), analyses(&default));
    let (_, off) = batch_tsv(&["--remove-redundant-deletion-unapplications=false"]);
    assert!(off.contains("RTAAI"), "{off}");
}

#[test]
fn turning_it_off_is_refused_with_stats() {
    let (output, _) = batch_tsv(&[
        "--remove-redundant-deletion-unapplications=false",
        "--stats",
    ]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--stats"));
}

#[test]
fn parse_honours_the_flag() {
    let run = |extra: &[&str]| {
        let output = Command::new(BIN)
            .arg("parse")
            .arg(grammar())
            .arg("ti")
            .args(extra)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    let (default, off) = (
        run(&[]),
        run(&["--remove-redundant-deletion-unapplications=false"]),
    );
    assert!(
        default.contains("RTI") && !default.contains("RTAAI"),
        "{default}"
    );
    assert!(off.contains("RTAAI"), "{off}");
}

#[test]
fn serve_honours_the_flag() {
    let run = |extra: &[&str]| {
        let mut child = Command::new(BIN)
            .arg("serve")
            .arg("--project")
            .arg(grammar())
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        writeln!(stdin, r#"{{"op":"parse","id":"w","word":"ti"}}"#).unwrap();
        stdin.flush().unwrap();
        line.clear();
        stdout.read_line(&mut line).unwrap();
        writeln!(stdin, r#"{{"op":"shutdown","id":"s"}}"#).unwrap();
        drop(stdin);
        let _ = child.wait();
        line
    };
    let (default, off) = (
        run(&[]),
        run(&["--remove-redundant-deletion-unapplications=false"]),
    );
    assert!(
        default.contains("RTI") && !default.contains("RTAAI"),
        "{default}"
    );
    assert!(off.contains("RTAAI"), "{off}");
}
