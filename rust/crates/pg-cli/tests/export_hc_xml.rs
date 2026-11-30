//! `export-hc-xml`: the export loads, parses like the snapshot, matches the committed goldens, and refuses what XML cannot say.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");
const EVIDENCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../docs/divergences/evidence"
);
const WORDS: &str =
    "kat kad kats kak rannas ranna rannak katas dat tat kta ka rannask rannaks rannakk kadk";

fn evidence(rel: &str) -> PathBuf {
    Path::new(EVIDENCE).join(rel)
}

fn pangloss(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(BIN).args(args).output().unwrap()
}

fn export(snapshot: &Path, extra: &[&str]) -> Output {
    let mut args: Vec<&std::ffi::OsStr> = vec!["export-hc-xml".as_ref(), snapshot.as_os_str()];
    args.extend(extra.iter().map(|a| std::ffi::OsStr::new(*a)));
    pangloss(&args)
}

/// Word and parse count per row of `batch`, plus the surface part of each signature.
fn parses(dir: &Path, grammar: &Path) -> Vec<(String, usize, Vec<String>)> {
    let words = dir.join("words.txt");
    std::fs::write(
        &words,
        WORDS.split(' ').collect::<Vec<_>>().join("\n") + "\n",
    )
    .unwrap();
    let tsv = dir.join(format!(
        "{}.tsv",
        grammar.file_name().unwrap().to_string_lossy()
    ));
    let out = pangloss(&[
        "batch".as_ref(),
        grammar.as_os_str(),
        words.as_os_str(),
        tsv.as_os_str(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read_to_string(&tsv)
        .unwrap()
        .lines()
        .map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            let sigs: Vec<String> = if f[4] == "-" {
                Vec::new()
            } else {
                f[4].split(';')
                    .map(|s| s.rsplit('|').next().unwrap().to_string())
                    .collect()
            };
            (f[1].to_string(), sigs.len(), sigs)
        })
        .collect()
}

#[test]
fn export_equals_the_committed_golden_for_each_defined_variant() {
    for (snapshot, golden) in [
        (
            "565-export-hc-xml/kat.json",
            "565-export-hc-xml/fixtures/edge-cases/export-hc-xml-kat/grammar.xml",
        ),
        (
            "565-export-hc-xml/kat-278.json",
            "565-export-hc-xml/fixtures/edge-cases/export-hc-xml-kat-278/grammar.xml",
        ),
    ] {
        let out = export(&evidence(snapshot), &[]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            std::fs::read_to_string(evidence(golden)).unwrap(),
            "{snapshot}"
        );
    }
}

#[test]
fn rust_parses_the_export_like_the_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    for snapshot in ["kat.json", "kat-278.json"] {
        let snapshot = evidence(&format!("565-export-hc-xml/{snapshot}"));
        let xml = dir
            .path()
            .join(snapshot.file_name().unwrap())
            .with_extension("xml");
        let out = export(&snapshot, &["--out", xml.to_str().unwrap()]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let from_snapshot = parses(dir.path(), &snapshot);
        let from_export = parses(dir.path(), &xml);
        assert_eq!(from_snapshot.len(), 16);
        for (a, b) in from_snapshot.iter().zip(&from_export) {
            assert_eq!(
                (&a.0, a.1),
                (&b.0, b.1),
                "parse count of {} in {snapshot:?}",
                a.0
            );
        }
        assert!(from_snapshot.iter().any(|r| r.0 == "rannas" && r.1 >= 1));
    }
}

#[test]
fn refuses_an_underdefined_snapshot_naming_the_missing_graphemes() {
    let out = export(&evidence("071/kat-snapshot.json"), &[]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "no lossy XML on stdout");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("refused: form_not_segmentable"), "{err}");
    for letter in ["\"r\"", "\"n\"", "\"s\""] {
        assert!(err.contains(letter), "{letter} is named: {err}");
    }
}

#[test]
fn refuses_a_parser_setting_the_xml_cannot_carry() {
    let dir = tempfile::tempdir().unwrap();
    let mut doc: Value = serde_json::from_str(
        &std::fs::read_to_string(evidence("565-export-hc-xml/kat.json")).unwrap(),
    )
    .unwrap();
    doc["morphology"]["parserParameters"]["acceptUnspecifiedGraphemes"] = Value::Bool(true);
    let path = dir.path().join("accept.json");
    std::fs::write(&path, doc.to_string()).unwrap();
    let out = export(&path, &[]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("refused: parser_parameter_unsupported"));
}

#[test]
fn json_reports_the_refusal_as_data() {
    let dir = tempfile::tempdir().unwrap();
    let xml = dir.path().join("out.xml");
    let out = export(
        &evidence("071/kat-snapshot.json"),
        &["--out", xml.to_str().unwrap(), "--json"],
    );
    assert!(!out.status.success());
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["schema"], "pangloss-export-hc-xml");
    assert_eq!(doc["schemaVersion"], 1);
    assert_eq!(doc["status"], "refused");
    let refusals = doc["refusals"].as_array().unwrap();
    assert!(!refusals.is_empty());
    assert!(refusals
        .iter()
        .all(|r| r["code"].is_string() && r["message"].is_string()));
    assert!(!xml.exists(), "a refused export writes nothing");
}

#[test]
fn json_reports_the_written_file_and_never_replaces_one() {
    let dir = tempfile::tempdir().unwrap();
    let xml = dir.path().join("kat.xml");
    let snapshot = evidence("565-export-hc-xml/kat.json");
    let out = export(&snapshot, &["--out", xml.to_str().unwrap(), "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["status"], "ok");
    assert_eq!(
        doc["bytes"].as_u64().unwrap(),
        std::fs::metadata(&xml).unwrap().len()
    );
    assert_eq!(doc["sha256"].as_str().unwrap().len(), 64);
    let again = export(&snapshot, &["--out", xml.to_str().unwrap()]);
    assert!(
        !again.status.success(),
        "an existing output file is not replaced"
    );
}

#[test]
fn json_without_out_is_a_usage_error() {
    let out = export(&evidence("565-export-hc-xml/kat.json"), &["--json"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("usage_error"));
}

#[test]
fn describe_declares_exactly_the_flags_the_command_accepts() {
    let out = pangloss(&["--describe".as_ref()]);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    let cmd = doc["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "export-hc-xml")
        .expect("export-hc-xml is described");
    let mut flags: Vec<&str> = cmd["flags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    flags.sort_unstable();
    assert_eq!(flags, ["--json", "--out"]);
    let usage = cmd["positionals"].to_string();
    assert!(usage.contains("snapshot.json"), "{usage}");
    let bad = export(&evidence("565-export-hc-xml/kat.json"), &["--no-such-flag"]);
    assert!(!bad.status.success());
}
