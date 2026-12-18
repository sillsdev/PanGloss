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
