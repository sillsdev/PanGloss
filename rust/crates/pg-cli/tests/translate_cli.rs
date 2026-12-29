//! `pangloss parse --translate`, from the invented FieldWorks project to the printed meaning.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn parse(word: &str, flags: &[&str]) -> Output {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .arg("parse")
        .arg(project)
        .arg(word)
        .args(flags)
        .output()
        .expect("the command runs")
}

fn stdout(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone()).expect("UTF-8")
}

#[test]
fn translate_prints_each_reading_after_the_parse_output() {
    let plain = stdout(&parse("klybeq", &[]));
    let translated = stdout(&parse("klybeq", &["--translate"]));
    assert_eq!(
        translated,
        format!("{plain}translation:\tplank\tentry\ntranslation:\tbench\tentry\n")
    );
    assert!(stdout(&parse("zevropabem", &["--translate"]))
        .ends_with("translation:\twe fought\tcomposed\n"));
}

#[test]
fn translate_says_when_a_limit_stopped_the_parse() {
    let output = parse("klybeq", &["--translate", "--work-cap", "1"]);
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(printed.contains("translation:\tpartial"), "{printed}");
}

#[test]
fn translate_does_not_go_with_a_trace() {
    let output = parse("klybeq", &["--translate", "--trace"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--translate"));
}

/// The compiled pack holds the word forms, so the phrase needs nothing but the pack.
#[test]
fn a_packed_project_says_the_irregular_past() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let dir = tempfile::tempdir().expect("a scratch folder");
    let pack = dir.path().join("example.pgpack");
    let packed = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .arg("pack")
        .arg(project)
        .arg("--out")
        .arg(&pack)
        .output()
        .expect("the command runs");
    stdout(&packed);
    let mut serve = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .args(["serve", "--grammar"])
        .arg(&pack)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("serve starts");
    let request = concat!(
        r#"{"id":"1","op":"parse","word":"zedwezim","#,
        r#""analyses":true,"translation":true}"#,
        "\n"
    );
    let mut stdin = serve.stdin.take().expect("a pipe");
    stdin
        .write_all(request.as_bytes())
        .expect("the request is sent");
    drop(stdin);
    let printed = stdout(&serve.wait_with_output().expect("serve ends"));
    assert!(
        printed.contains(r#""text":"I sang","source":"composed""#),
        "{printed}"
    );
}

#[test]
fn translate_explain_and_ir_cli_modes() {
    let explained = stdout(&parse("zedwezimix", &["--translate=explain"]));
    assert!(explained.contains("error=unmapped-tag"), "{explained}");

    let ir = stdout(&parse("zedwezim", &["--translate=ir"]));
    assert!(ir.contains("\"irSchemaVersion\":1"), "{ir}");
    assert!(ir.contains("\"translationRevision\":"), "{ir}");
    assert!(ir.contains("\"irReadings\":"), "{ir}");
    assert!(ir.contains("\"readingId\":\"r0\""), "{ir}");
    assert!(ir.contains("\"meaningNode\":"), "{ir}");
    assert!(ir.contains("\"realizationTier\":"), "{ir}");
}

#[test]
fn translate_name_flag_marks_unparsed_word_as_name() {
    let out = stdout(&parse("Kelnor", &["--translate", "--name"]));
    assert!(
        out.ends_with("translation:\tKelnor\tname\n"),
        "unexpected output: {out}"
    );
    let bad = parse("Kelnor", &["--name"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("--name"));
}
