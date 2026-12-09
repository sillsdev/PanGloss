//! A bad `pangloss serve --dictionary` start ends with one fatal line and exit 1, with no `ready` before it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn data(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(rel)
}

fn start(project: &Path, flags: &[String]) -> (String, Option<i32>) {
    let mut command = Command::new(BIN);
    command.args(["serve", "--project"]).arg(project);
    for flag in flags {
        command.arg("--dictionary").arg(flag);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("pangloss serve must start");
    drop(child.stdin.take().map(|mut stdin| stdin.flush()));
    let output = child.wait_with_output().unwrap();
    (
        String::from_utf8(output.stdout).unwrap(),
        output.status.code(),
    )
}

fn fatal(out: &str) -> Value {
    let mut lines = out.lines();
    let line = lines.next().expect("one fatal line");
    assert!(lines.next().is_none(), "no ready after a refusal: {out}");
    let value: Value = serde_json::from_str(line).unwrap();
    assert_eq!(value["type"], "fatal", "{out}");
    value
}

fn pack(language: &str) -> String {
    let prefix = data("pg-service/tests/data/dict/xx");
    format!("{language}={}", prefix.display())
}

#[test]
fn two_packs_for_one_language_refuse_the_start_naming_it() {
    let project = data("pg-parse/tests/data/trace-family.xml");
    let (out, code) = start(&project, &[pack("xx"), pack("XX")]);
    let value = fatal(&out);
    assert_eq!(value["code"], "bad_request");
    assert_eq!(value["language"], "XX");
    assert_eq!(code, Some(1));
}

#[test]
fn a_pack_that_does_not_load_refuses_the_start() {
    let project = data("pg-parse/tests/data/trace-family.xml");
    let missing = data("pg-service/tests/data/dict/absent");
    let (out, code) = start(&project, &[format!("xx={}", missing.display())]);
    assert_eq!(fatal(&out)["code"], "bad_request");
    assert_eq!(code, Some(1));
}

#[test]
fn a_pack_for_the_grammars_own_language_refuses_the_start() {
    let project = data("pg-parse/tests/data/vernacular-default-ws-only/project.fwdata");
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(&project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    drop(child.stdin.take());
    let ready: Value = serde_json::from_str(
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let tag = ready["writingSystems"]["vernacular"][0]["tag"]
        .as_str()
        .or_else(|| ready["writingSystems"]["vernacular"][0].as_str())
        .expect("the fixture has a vernacular writing system")
        .to_string();
    let (out, code) = start(&project, &[pack(&tag)]);
    let value = fatal(&out);
    assert_eq!(value["code"], "bad_request");
    assert_eq!(value["language"], tag.as_str());
    assert_eq!(code, Some(1));
}

#[test]
fn editing_only_the_manifests_edit_distance_changes_the_config_hash() {
    let project = data("pg-parse/tests/data/trace-family.xml");
    let dir = tempfile::tempdir().unwrap();
    let hash = |manifest: &str| {
        for ext in ["aff", "dic"] {
            std::fs::copy(
                data(&format!("pg-service/tests/data/dict/xx.{ext}")),
                dir.path().join(format!("p.{ext}")),
            )
            .unwrap();
        }
        std::fs::write(dir.path().join("p.pgdict.json"), manifest).unwrap();
        let flag = format!("xx={}", dir.path().join("p").display());
        let (out, _) = start(&project, &[flag]);
        let ready: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
        ready["configHash"].as_str().unwrap().to_string()
    };
    let base = r#"{"version":"t","licence":"CC0-1.0"}"#;
    let wider = r#"{"version":"t","licence":"CC0-1.0","max_edit_distance":1}"#;
    assert_eq!(hash(base), hash(base));
    assert_ne!(hash(base), hash(wider));
}
