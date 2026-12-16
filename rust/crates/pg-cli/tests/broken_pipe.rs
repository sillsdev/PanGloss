//! A closed stdout pipe ends the CLI quietly (#1358): no panic text, and not the panic exit code 101.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn batch_into_a_reader_that_closes_after_one_line_exits_quietly() {
    let dir = tempfile::tempdir().unwrap();
    let words = dir.path().join("words.txt");
    std::fs::write(&words, "kat\n".repeat(200_000)).unwrap();
    let grammar = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../conformance-staging/edge-cases/loader-isactive/grammar.xml");
    let mut child = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .arg("batch")
        .arg(grammar)
        .arg(&words)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = String::new();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    stdout.read_line(&mut first).unwrap();
    assert!(!first.is_empty(), "the CLI wrote no line to stdout");
    drop(stdout);
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("panicked"),
        "panic text on stderr: {stderr}"
    );
    assert!(
        !stderr.contains("Broken pipe"),
        "error text on stderr: {stderr}"
    );
    assert_ne!(output.status.code(), Some(101), "stderr: {stderr}");
}

/// The release smoke step runs `pangloss --version | head -n 1` under `set -o pipefail`.
#[test]
fn version_piped_into_head_passes_under_pipefail() {
    let output = Command::new("bash")
        .arg("-c")
        .arg(r#"set -euo pipefail; out="$("$0" --version | head -n 1)"; [[ "$out" == pangloss\ * ]]"#)
        .arg(env!("CARGO_BIN_EXE_pangloss"))
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let status = output.status;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        status.success(),
        "exit status {status:?} (141 = the CLI died of SIGPIPE), stderr: {stderr}"
    );
}

/// A full device is a real write failure: it must be reported and exit non-zero, not pass silently.
#[cfg(target_os = "linux")]
#[test]
fn version_to_a_full_device_reports_the_error_and_fails() {
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .arg("--version")
        .stdout(full)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("could not write the version"),
        "stderr: {stderr}"
    );
}
