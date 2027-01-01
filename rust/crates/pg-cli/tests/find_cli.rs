//! End-to-end CLI tests for `pangloss find` (`pangloss.find-row` v1 JSONL output).

use std::fs;
use std::process::Command;

use serde_json::Value;

fn pangloss_bin() -> &'static str {
    env!("CARGO_BIN_EXE_pangloss")
}

#[test]
fn find_cli_emits_jsonl_find_rows_with_context_and_fallback() {
    let dir = tempfile::tempdir().expect("tempdir");
    let grammar_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-parse/tests/data/trace-family.xml");
    let text_path = dir.path().join("sample.txt");
    fs::write(&text_path, "kib kibon. fomon baz.").expect("write text");

    let output = Command::new(pangloss_bin())
        .args([
            "find",
            grammar_path.to_str().unwrap(),
            "--file",
            text_path.to_str().unwrap(),
            "--query",
            "pl=affix:mrPl",
            "--context-unit",
            "words",
            "--before",
            "1",
            "--after",
            "1",
            "--json",
        ])
        .output()
        .expect("run pangloss find");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let rows: Vec<Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).expect("valid jsonl row"))
        .collect();
    assert_eq!(rows.len(), 3, "stdout: {stdout}");
    assert_eq!(rows[0]["type"], "find-row");
    assert_eq!(rows[0]["query"], "pl");
    assert_eq!(rows[0]["wordform"], "kibon");
    assert_eq!(rows[0]["sentence"], 0);
    assert_eq!(rows[0]["left"], serde_json::json!(["kib"]));
    assert_eq!(rows[0]["right"], serde_json::json!(["fomon"]));
    assert_eq!(rows[0]["outcome"], "confirmed");
    assert!(rows[0]["signature"].as_str().unwrap().contains("PL"));
    assert_eq!(rows[1]["wordform"], "fomon");
    assert_eq!(rows[1]["sentence"], 1);
    assert_eq!(rows[2]["type"], "find-summary");
    assert_eq!(rows[2]["truncated"], false);
    assert_eq!(rows[2]["screenStatus"], "refused");
    assert_eq!(rows[2]["counts"]["confirmed"], 2);

    let wf_output = Command::new(pangloss_bin())
        .args([
            "find",
            grammar_path.to_str().unwrap(),
            "--text",
            "kib zod. Kibon vem.",
            "--wordform",
            "target=kibon",
            "--context-unit",
            "sentence",
            "--no-screen",
            "--json",
        ])
        .output()
        .expect("run pangloss find --wordform");
    assert!(
        wf_output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&wf_output.stderr)
    );
    let wf_stdout = String::from_utf8(wf_output.stdout).expect("utf8 stdout");
    let wf_rows: Vec<Value> = wf_stdout
        .lines()
        .map(|l| serde_json::from_str(l).expect("valid jsonl row"))
        .collect();
    assert_eq!(wf_rows.len(), 2, "stdout: {wf_stdout}");
    assert_eq!(wf_rows[0]["query"], "target");
    assert_eq!(wf_rows[0]["wordform"], "Kibon");
    assert_eq!(wf_rows[0]["left"], serde_json::json!([]));
    assert_eq!(wf_rows[0]["right"], serde_json::json!(["vem"]));
    assert_eq!(wf_rows[1]["type"], "find-summary");
    assert_eq!(wf_rows[1]["screenStatus"], "not_needed");

    let text_output = Command::new(pangloss_bin())
        .args([
            "find",
            grammar_path.to_str().unwrap(),
            "--text",
            "kibon fomon",
            "--query",
            "pl=affix:mrPl",
            "--limit",
            "1",
            "--no-screen",
        ])
        .output()
        .expect("run pangloss find text mode");
    assert!(text_output.status.success());
    let text_stderr = String::from_utf8(text_output.stderr).expect("utf8 stderr");
    assert!(
        text_stderr.contains("truncated=true"),
        "stderr: {text_stderr}"
    );
    assert!(
        text_stderr.contains("screenStatus=disabled"),
        "stderr: {text_stderr}"
    );
}
