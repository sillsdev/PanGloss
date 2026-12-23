//! `import --digest` and `batch --analyses` report the grammar digest of the snapshot `import` would write (#1617).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use pg_snapshot::Snapshot;
use serde_json::Value;

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The synthetic project without its one dangling environment reference, under `name`.
fn project(dir: &Path, name: &str) -> String {
    let source = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../pg-fwdata/tests/data/fixture.fwdata"),
    )
    .unwrap();
    let dangling = "<objsur guid=\"00000000-0000-0000-0000-0000000000ff\" t=\"r\" />";
    assert_eq!(source.matches(dangling).count(), 1);
    std::fs::write(dir.join(name), source.replace(dangling, "")).unwrap();
    name.to_string()
}

fn digest_of(dir: &Path, input: &str) -> Value {
    let output = run(dir, &["import", input, "--digest"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    serde_json::from_str(&stdout).unwrap()
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    found.sort();
    found
}

fn written_snapshot(dir: &Path, project: &str) -> Snapshot {
    let output = run(dir, &["import", project, "--out", "snapshot.json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    Snapshot::from_json(&std::fs::read_to_string(dir.join("snapshot.json")).unwrap()).unwrap()
}

#[test]
fn the_digest_is_the_written_snapshots_and_no_file_is_written() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");

    let before = files(dir);
    let direct = digest_of(dir, &project);
    assert_eq!(files(dir), before);

    let snapshot = written_snapshot(dir, &project);
    assert_eq!(
        direct,
        serde_json::json!({
            "grammarDigest": snapshot.grammar_digest(),
            "grammarDigestSemantics": pg_snapshot::GRAMMAR_DIGEST_SEMANTICS,
            "complete": true,
        })
    );
    assert_eq!(digest_of(dir, "snapshot.json"), direct);
}

#[test]
fn a_renamed_copy_shares_the_digest_and_a_changed_grammar_does_not() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let first = project(dir, "project.fwdata");
    let renamed = project(dir, "copy.fwdata");
    assert_eq!(digest_of(dir, &first), digest_of(dir, &renamed));

    let mut snapshot = written_snapshot(dir, &first);
    let unchanged = snapshot.grammar_digest();
    let hash = snapshot.grammar_hash();
    snapshot.project.name.push('x');
    assert_eq!(snapshot.grammar_digest(), unchanged);
    assert_ne!(
        snapshot.grammar_hash(),
        hash,
        "grammar_hash still covers the name"
    );
    assert!(snapshot.lexicon.entries.pop().is_some());
    std::fs::write(dir.join("changed.json"), snapshot.to_json()).unwrap();
    assert_ne!(
        digest_of(dir, "changed.json")["grammarDigest"],
        unchanged.as_str()
    );
}

#[test]
fn unreadable_writing_systems_make_the_digest_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");
    std::fs::write(dir.join("WritingSystemStore"), b"not a folder").unwrap();
    assert_eq!(digest_of(dir, &project)["complete"], false);
}

#[test]
fn a_fatal_source_refuses_as_import_does() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    std::fs::write(
        dir.join("fatal.fwdata"),
        r#"<?xml version="1.0"?><languageproject>
<rt class="LangProject" guid="00000000-0000-0000-0000-000000000001"/>
<rt class="LexDb"/>
</languageproject>"#,
    )
    .unwrap();
    let plain = run(dir, &["import", "fatal.fwdata"]);
    let digest = run(dir, &["import", "fatal.fwdata", "--digest"]);
    assert_eq!(digest.status.code(), plain.status.code());
    assert_eq!(digest.status.code(), Some(1));
    assert!(digest.stdout.is_empty());
    assert_eq!(stderr(&digest), stderr(&plain));
}

#[test]
fn digest_with_out_is_a_usage_error() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");
    let output = run(dir, &["import", &project, "--digest", "--out", "s.json"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(output.stdout.is_empty());
    assert!(!dir.join("s.json").exists());
}

#[test]
fn batch_analyses_reports_the_digest_of_the_grammar_it_loaded() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");
    std::fs::write(dir.join("words.txt"), "a\n").unwrap();
    let batch = |extra: &[&str]| {
        let mut args = vec!["batch", &project, "words.txt", "--out", "out.tsv"];
        args.extend_from_slice(extra);
        let output = run(dir, &args);
        assert!(output.status.success(), "{}", stderr(&output));
        stderr(&output)
            .lines()
            .filter_map(|line| line.strip_prefix("GRAMMARDIGEST\t"))
            .map(|json| serde_json::from_str::<Value>(json).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        batch(&["--analyses", "analyses.jsonl"]),
        vec![digest_of(dir, &project)]
    );
    assert_eq!(batch(&[]), Vec::<Value>::new());
}
