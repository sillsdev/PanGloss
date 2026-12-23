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

/// `complete` as the project, the snapshot written from it and a batch over that snapshot each report it.
fn assert_complete_everywhere(dir: &Path, project: &str, expected: bool) {
    let direct = digest_of(dir, project);
    assert_eq!(direct["complete"], expected, "direct read");
    written_snapshot(dir, project);
    assert_eq!(digest_of(dir, "snapshot.json"), direct, "written snapshot");
    assert_eq!(batch_digests(dir, "snapshot.json"), vec![direct], "batch");
}

fn batch_digests(dir: &Path, grammar: &str) -> Vec<Value> {
    std::fs::write(dir.join("words.txt"), "a\n").unwrap();
    let output = run(
        dir,
        &[
            "batch",
            grammar,
            "words.txt",
            "--out",
            "out.tsv",
            "--analyses",
            "analyses.jsonl",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    digest_lines(&output)
}

fn digest_lines(output: &Output) -> Vec<Value> {
    stderr(output)
        .lines()
        .filter_map(|line| line.strip_prefix("GRAMMARDIGEST\t"))
        .map(|json| serde_json::from_str(json).unwrap())
        .collect()
}

/// A project beside a writing system store holding `<vernacular tag>.ldml` with `content`.
fn project_with_ldml(dir: &Path, content: &[u8]) -> String {
    let project = project(dir, "project.fwdata");
    let tag = digest_of_tag(dir, &project);
    std::fs::create_dir(dir.join("WritingSystemStore")).unwrap();
    std::fs::write(dir.join(format!("WritingSystemStore/{tag}.ldml")), content).unwrap();
    project
}

fn digest_of_tag(dir: &Path, project: &str) -> String {
    written_snapshot(dir, project)
        .project
        .vernacular_writing_systems[0]
        .clone()
}

const LDML: &str = "<?xml version=\"1.0\"?><ldml><characters><exemplarCharacters>[a b]</exemplarCharacters></characters></ldml>";

#[test]
fn a_readable_writing_system_store_is_complete() {
    let temp = tempfile::tempdir().unwrap();
    let project = project_with_ldml(temp.path(), LDML.as_bytes());
    assert_complete_everywhere(temp.path(), &project, true);
}

#[test]
fn a_store_that_is_a_file_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let project = project(temp.path(), "project.fwdata");
    std::fs::write(temp.path().join("WritingSystemStore"), b"not a folder").unwrap();
    assert_complete_everywhere(temp.path(), &project, false);
}

#[test]
fn an_unreadable_ldml_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let utf16: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain(LDML.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let project = project_with_ldml(temp.path(), &utf16);
    assert_complete_everywhere(temp.path(), &project, false);
}

#[test]
fn a_truncated_ldml_is_incomplete_and_warns() {
    for cut in ["</exemplarCharacters>", "</ldml>", "ml version"] {
        let temp = tempfile::tempdir().unwrap();
        let cut_at = LDML.find(cut).unwrap();
        let project = project_with_ldml(temp.path(), &LDML.as_bytes()[..cut_at]);
        let output = run(temp.path(), &["import", &project, "--digest"]);
        assert!(
            stderr(&output).contains("Writing-system data for FieldWorks project"),
            "{cut}: {}",
            stderr(&output)
        );
        assert_complete_everywhere(temp.path(), &project, false);
    }
}

#[test]
fn a_snapshot_without_the_record_reports_unknown() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let project = project(dir, "project.fwdata");
    written_snapshot(dir, &project);
    let mut old: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("snapshot.json")).unwrap()).unwrap();
    assert!(old["conversionProvenance"]
        .as_object_mut()
        .unwrap()
        .remove("writingSystemsRead")
        .is_some());
    std::fs::write(dir.join("old.json"), old.to_string()).unwrap();
    let report = digest_of(dir, "old.json");
    assert_eq!(report["complete"], Value::Null);
    assert!(report.as_object().unwrap().contains_key("complete"));
    assert_eq!(batch_digests(dir, "old.json"), vec![report]);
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
    assert_eq!(batch_digests(dir, &project), vec![digest_of(dir, &project)]);
    let plain = run(dir, &["batch", &project, "words.txt", "--out", "out.tsv"]);
    assert!(plain.status.success(), "{}", stderr(&plain));
    assert_eq!(digest_lines(&plain), Vec::<Value>::new());

    std::fs::write(dir.join("two.txt"), "a\nb\n").unwrap();
    let limited = run(
        dir,
        &[
            "batch",
            &project,
            "two.txt",
            "--out",
            "limited.tsv",
            "--analyses",
            "limited.jsonl",
            "--max-words",
            "1",
        ],
    );
    assert!(limited.status.success(), "{}", stderr(&limited));
    let tsv = std::fs::read_to_string(dir.join("limited.tsv")).unwrap();
    assert!(tsv.contains("NOTPARSED"), "{tsv}");
    assert_eq!(digest_lines(&limited), vec![digest_of(dir, &project)]);
}
