//! `pangloss serve --document-stats-max-bytes` and `--document-stats-max-docs` (#1339).

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn kat_snapshot() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/divergences/evidence/071/kat-snapshot.json")
}

#[test]
fn serve_document_stats_limit_flags_configure_limits_and_disable_at_zero() {
    let kat = kat_snapshot();
    let mut child = Command::new(BIN)
        .args([
            "serve",
            "--project",
            kat.to_str().unwrap(),
            "--document-stats-max-bytes",
            "0",
            "--document-stats-max-docs",
            "0",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn pangloss serve");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let ready: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(ready["type"], "ready");
    assert!(
        ready["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "documentStats"),
        "{ready}"
    );

    writeln!(
        stdin,
        "{}",
        json!({"id":"1","op":"documentStats","documentId":"d1","replace":"kad"})
    )
    .unwrap();
    writeln!(stdin, "{}", json!({"id":"2","op":"shutdown"})).unwrap();
    stdin.flush().unwrap();

    line.clear();
    stdout.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["type"], "error");
    assert_eq!(reply["code"], "bad_request");
    assert_eq!(reply["reason"], "documents_full");
    assert_eq!(reply["maxBytes"], 0);
    assert_eq!(reply["maxDocs"], 0);

    let status = child.wait().unwrap();
    assert!(status.success());
}

fn serve_ready_and_doc_stats(args: &[&str]) -> (Value, Value) {
    let kat = kat_snapshot();
    let mut cmd_args = vec!["serve", "--project", kat.to_str().unwrap()];
    cmd_args.extend_from_slice(args);
    let mut child = Command::new(BIN)
        .args(&cmd_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn pangloss serve");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let ready: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(ready["type"], "ready");

    writeln!(
        stdin,
        "{}",
        json!({"id":"1","op":"documentStats","documentId":"d1","replace":"kad"})
    )
    .unwrap();
    writeln!(stdin, "{}", json!({"id":"2","op":"shutdown"})).unwrap();
    stdin.flush().unwrap();

    line.clear();
    stdout.read_line(&mut line).unwrap();
    let doc_reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(doc_reply["type"], "result");

    let status = child.wait().unwrap();
    assert!(status.success());
    (ready, doc_reply)
}

#[test]
fn serve_resource_profile_applies_and_explicit_overrides_win() {
    let (ready_low, doc_low) = serve_ready_and_doc_stats(&["--resource-profile", "low-memory"]);
    assert_eq!(ready_low["limits"]["memMib"], 32);
    assert_eq!(doc_low["limits"]["maxBytes"], 2 * 1024 * 1024);
    assert_eq!(doc_low["limits"]["maxDocs"], 4);

    // Explicit overrides win whether passed before or after --resource-profile.
    for args in [
        [
            "--document-stats-max-bytes",
            "123456",
            "--word-mem-cap-mib",
            "64",
            "--resource-profile",
            "low-memory",
        ],
        [
            "--resource-profile",
            "low-memory",
            "--document-stats-max-bytes",
            "123456",
            "--word-mem-cap-mib",
            "64",
        ],
    ] {
        let (ready, doc) = serve_ready_and_doc_stats(&args);
        assert_eq!(ready["limits"]["memMib"], 64, "{args:?}");
        assert_eq!(doc["limits"]["maxBytes"], 123456, "{args:?}");
        assert_eq!(doc["limits"]["maxDocs"], 4, "{args:?}");
    }
}

#[test]
fn serve_resource_profile_balanced_matches_absent_flag() {
    let (ready_default, doc_default) = serve_ready_and_doc_stats(&[]);
    let (ready_balanced, doc_balanced) =
        serve_ready_and_doc_stats(&["--resource-profile", "balanced"]);
    assert_eq!(ready_balanced["limits"], ready_default["limits"]);
    assert_eq!(ready_balanced["configHash"], ready_default["configHash"]);
    assert_eq!(doc_balanced["limits"], doc_default["limits"]);
}

#[test]
fn serve_resource_profile_invalid_exits_2() {
    let kat = kat_snapshot();
    let out = Command::new(BIN)
        .args([
            "serve",
            "--project",
            kat.to_str().unwrap(),
            "--resource-profile",
            "invalid",
        ])
        .output()
        .expect("run pangloss serve");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--resource-profile"), "{stderr}");
    assert!(
        stderr.contains("low-memory|balanced|throughput"),
        "{stderr}"
    );
}
