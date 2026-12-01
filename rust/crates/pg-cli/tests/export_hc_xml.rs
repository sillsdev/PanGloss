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

type Parse = (Vec<String>, String);

/// Per word, the parses as (morpheme ids in order, surface): from the snapshot via `--analyses`, from XML via the TSV signature.
fn parses(dir: &Path, grammar: &Path, from_snapshot: bool) -> Vec<(String, Vec<Parse>)> {
    let words = dir.join("words.txt");
    std::fs::write(
        &words,
        WORDS.split(' ').collect::<Vec<_>>().join("\n") + "\n",
    )
    .unwrap();
    let name = grammar.file_name().unwrap().to_string_lossy().to_string();
    let tsv = dir.join(format!("{name}.tsv"));
    let jsonl = dir.join(format!("{name}.jsonl"));
    let out = pangloss(&[
        "batch".as_ref(),
        grammar.as_os_str(),
        words.as_os_str(),
        "--out".as_ref(),
        tsv.as_os_str(),
        "--analyses".as_ref(),
        jsonl.as_os_str(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let analyses: Vec<Value> = std::fs::read_to_string(&jsonl)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    std::fs::read_to_string(&tsv)
        .unwrap()
        .lines()
        .enumerate()
        .map(|(i, line)| {
            let f: Vec<&str> = line.split('\t').collect();
            let sigs: Vec<&str> = if f[4] == "-" {
                Vec::new()
            } else {
                f[4].split(';').collect()
            };
            let mut parses: Vec<Parse> = sigs
                .iter()
                .enumerate()
                .map(|(k, sig)| {
                    let (ids, surface) = sig.split_once('|').unwrap();
                    let ids = if from_snapshot {
                        analyses[i]["analyses"][k]["morphs"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|m| m["msa"].as_str().unwrap().to_string())
                            .collect()
                    } else {
                        ids.split('+').map(str::to_string).collect()
                    };
                    (ids, surface.to_string())
                })
                .collect();
            parses.sort();
            (f[1].to_string(), parses)
        })
        .collect()
}

#[test]
fn export_equals_the_committed_grammar_for_each_snapshot() {
    for (snapshot, golden) in [
        ("071/kat-snapshot.json", "071/kat-grammar.xml"),
        (
            "278-generate-batch/snapshot.json",
            "278-generate-batch/grammar.xml",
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
fn rust_parses_the_export_with_the_snapshots_morphemes_and_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    for (snapshot, golden) in [
        ("071/kat-snapshot.json", "071/kat-grammar.xml"),
        (
            "278-generate-batch/snapshot.json",
            "278-generate-batch/grammar.xml",
        ),
    ] {
        let from_snapshot = parses(dir.path(), &evidence(snapshot), true);
        let from_export = parses(dir.path(), &evidence(golden), false);
        assert_eq!(from_snapshot, from_export, "{snapshot}");
        assert!(
            from_snapshot
                .iter()
                .any(|(w, p)| w == "rannas" && !p.is_empty()),
            "{snapshot}"
        );
    }
}

/// The 071 snapshot without the phonemes `r`, `n`, `s`: forms spelled with them become provisional segments in PanGloss.
fn underdefined(dir: &Path) -> PathBuf {
    let mut doc: Value =
        serde_json::from_str(&std::fs::read_to_string(evidence("071/kat-snapshot.json")).unwrap())
            .unwrap();
    doc["phonology"]["phonemes"]
        .as_array_mut()
        .unwrap()
        .retain(|p| !["r", "n", "s"].contains(&p["name"].as_str().unwrap()));
    let path = dir.join("underdefined.json");
    std::fs::write(&path, doc.to_string()).unwrap();
    path
}

#[test]
fn refuses_an_underdefined_snapshot_naming_the_missing_graphemes() {
    let dir = tempfile::tempdir().unwrap();
    let out = export(&underdefined(dir.path()), &[]);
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
    let mut doc: Value =
        serde_json::from_str(&std::fs::read_to_string(evidence("071/kat-snapshot.json")).unwrap())
            .unwrap();
    doc["morphology"]["parserParameters"]["acceptUnspecifiedGraphemes"] = Value::Bool(true);
    let path = dir.path().join("accept.json");
    std::fs::write(&path, doc.to_string()).unwrap();
    let out = export(&path, &[]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("refused: parser_parameter_unsupported"));
}

#[test]
fn refuses_each_host_setting_the_xml_cannot_carry() {
    let dir = tempfile::tempdir().unwrap();
    for setting in ["mergeAnalyses", "guessRoots"] {
        let mut doc: Value = serde_json::from_str(
            &std::fs::read_to_string(evidence("071/kat-snapshot.json")).unwrap(),
        )
        .unwrap();
        doc["morphology"]["parserParameters"][setting] = Value::Bool(false);
        let path = dir.path().join(format!("{setting}.json"));
        std::fs::write(&path, doc.to_string()).unwrap();
        let out = export(&path, &[]);
        assert!(!out.status.success(), "{setting}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("parser_parameter_unsupported") && err.contains(setting),
            "{err}"
        );
    }
}

#[test]
fn json_reports_the_refusal_as_data() {
    let dir = tempfile::tempdir().unwrap();
    let xml = dir.path().join("out.xml");
    let out = export(
        &underdefined(dir.path()),
        &["--out", xml.to_str().unwrap(), "--json"],
    );
    assert!(!out.status.success());
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["schema"], "pangloss.error");
    assert_eq!(doc["schemaVersion"], 1);
    assert_eq!(doc["code"], "bad_request");
    assert_eq!(
        doc["detail"]["refusalCount"],
        doc["detail"]["refusals"].as_array().unwrap().len()
    );
    let refusals = doc["detail"]["refusals"].as_array().unwrap();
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
    let snapshot = evidence("071/kat-snapshot.json");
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
    let out = export(&evidence("071/kat-snapshot.json"), &["--json"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--json needs --out"));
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
    let bad = export(&evidence("071/kat-snapshot.json"), &["--no-such-flag"]);
    assert!(!bad.status.success());
}
