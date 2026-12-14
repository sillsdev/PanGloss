//! `export-spelling-marks` and `serve --spelling-marks`: one document type, the same bytes for the same project, the same identity whichever way the marks arrive.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn data(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(rel)
}

fn project() -> PathBuf {
    data("pg-service/tests/data/check-spelling.fwdata")
}

fn pangloss(args: &[&std::ffi::OsStr]) -> std::process::Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("pangloss runs")
}

fn export(project: &Path, out: &Path) -> std::process::Output {
    pangloss(&[
        "export-spelling-marks".as_ref(),
        project.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
    ])
}

/// Starts `serve` and returns its first stdout line (`ready` or `fatal`) with the exit code when it ended.
fn serve(project: &Path, marks: &[String]) -> (Value, Option<i32>) {
    let mut command = Command::new(BIN);
    command.args(["serve", "--project"]).arg(project);
    for flag in marks {
        command.arg("--spelling-marks").arg(flag);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("pangloss serve starts");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let value: Value = serde_json::from_str(line.trim()).expect("one JSON line");
    if value["type"] == "ready" {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, r#"{{"id":"b","op":"shutdown"}}"#).unwrap();
    }
    let code = child.wait().unwrap().code();
    (value, code)
}

#[test]
fn the_export_of_a_project_is_the_checked_in_document_byte_for_byte() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("fx.pgmarks.json");
    let result = export(&project(), &out);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        std::fs::read_to_string(data("pg-service/tests/data/check-spelling.pgmarks.json")).unwrap()
    );
    // An existing file is never replaced.
    let again = export(&project(), &out);
    assert_eq!(again.status.code(), Some(1), "{again:?}");
    assert!(String::from_utf8_lossy(&again.stderr).contains("output_unwritable"));
}

#[test]
fn a_project_that_is_not_fieldworks_has_no_marks_to_export() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("x.json");
    let result = export(&data("pg-parse/tests/data/trace-family.xml"), &out);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(!out.exists());
}

#[test]
fn an_exported_document_gives_a_snapshot_the_identity_the_project_derives() {
    let dir = tempfile::tempdir().unwrap();
    let marks = dir.path().join("fx.pgmarks.json");
    assert!(export(&project(), &marks).status.success());
    let snapshot = dir.path().join("snapshot.json");
    let imported = pangloss(&[
        "import".as_ref(),
        project().as_os_str(),
        "--out".as_ref(),
        snapshot.as_os_str(),
    ]);
    assert!(imported.status.success(), "{imported:?}");

    let (derived, _) = serve(&project(), &[]);
    let (given, _) = serve(&snapshot, &[format!("fx={}", marks.display())]);
    assert_eq!(derived["type"], "ready", "{derived}");
    assert_eq!(given["type"], "ready", "{given}");
    assert_eq!(derived["spellingMarks"], given["spellingMarks"]);
    assert_eq!(derived["spellingMarks"][0]["language"], "fx");
    assert_eq!(derived["spellingMarks"][0]["correct"], 1);
    assert_eq!(derived["spellingMarks"][0]["incorrect"], 3);
    assert_eq!(derived["grammarId"], given["grammarId"]);
    assert_eq!(derived["configHash"], given["configHash"]);
    assert!(given["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("spellingMarks")));
}

#[test]
fn a_snapshot_without_marks_has_the_same_grammar_identity_and_no_marks() {
    let dir = tempfile::tempdir().unwrap();
    let snapshot = dir.path().join("snapshot.json");
    assert!(pangloss(&[
        "import".as_ref(),
        project().as_os_str(),
        "--out".as_ref(),
        snapshot.as_os_str(),
    ])
    .status
    .success());
    let (plain, _) = serve(&snapshot, &[]);
    let (derived, _) = serve(&project(), &[]);
    assert!(plain.get("spellingMarks").is_none(), "{plain}");
    assert_eq!(plain["grammarId"], derived["grammarId"]);
    assert_eq!(plain["configHash"], derived["configHash"]);
}

#[test]
fn marks_the_start_cannot_hold_refuse_it_naming_the_language() {
    let dir = tempfile::tempdir().unwrap();
    let marks = dir.path().join("fx.pgmarks.json");
    assert!(export(&project(), &marks).status.success());
    // The project already brings its own marks for fx: a second document for the language is refused.
    let (twice, code) = serve(&project(), &[format!("fx={}", marks.display())]);
    assert_eq!(twice["type"], "fatal", "{twice}");
    assert_eq!(twice["code"], "bad_request");
    assert_eq!(twice["language"], "fx");
    assert_eq!(code, Some(1));
    // A flag whose language is not the document's.
    let (wrong, _) = serve(
        &data("pg-parse/tests/data/trace-family.xml"),
        &[format!("tam={}", marks.display())],
    );
    assert_eq!(wrong["code"], "bad_request", "{wrong}");
    assert!(wrong["message"].as_str().unwrap().contains("not \"tam\""));
    // A language no source holds: this grammar checks fx.
    let doc = dir.path().join("tam.json");
    std::fs::write(
        &doc,
        r#"{"format":"pangloss-spelling-marks/v1","language":"tam","correct":[],"incorrect":[]}"#,
    )
    .unwrap();
    let snapshot = dir.path().join("snapshot.json");
    assert!(pangloss(&[
        "import".as_ref(),
        project().as_os_str(),
        "--out".as_ref(),
        snapshot.as_os_str(),
    ])
    .status
    .success());
    let (none, _) = serve(&snapshot, &[format!("tam={}", doc.display())]);
    assert_eq!(none["code"], "bad_request", "{none}");
    assert_eq!(none["language"], "tam");
    // A file that is not a v1 document.
    let bad = dir.path().join("bad.json");
    std::fs::write(&bad, r#"{"format":"other","language":"fx"}"#).unwrap();
    let (unreadable, _) = serve(&snapshot, &[format!("fx={}", bad.display())]);
    assert_eq!(unreadable["code"], "bad_request", "{unreadable}");
}
