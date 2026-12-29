//! `pangloss parse --translate`, from the invented FieldWorks project to the printed meaning.

use std::path::Path;
use std::process::{Command, Output};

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
    let run = |args: &[&std::ffi::OsStr]| {
        let command = Command::new(env!("CARGO_BIN_EXE_pangloss"))
            .args(args)
            .output();
        stdout(&command.expect("the command runs"))
    };
    let (pack_path, flag) = (pack.as_os_str(), "--translate".as_ref());
    run(&[
        "pack".as_ref(),
        project.as_os_str(),
        "--out".as_ref(),
        pack_path,
    ]);
    let printed = run(&["parse".as_ref(), pack_path, "zedwezim".as_ref(), flag]);
    assert!(
        printed.ends_with("translation:\tI sang\tcomposed\n"),
        "{printed}"
    );
}
