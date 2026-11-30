//! `pangloss --describe` and `docs/formats/INTERFACES.md` must agree: every command, flag, serve op and output schema id is in both, and every flag, command and env var declares what a host needs to gate on it.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");
const LEVELS: &[&str] = &["experimental", "stable", "frozen"];
const VALUE_FORMS: &[&str] = &["required", "optional", "none"];

/// Positionals that name an output. #540 turns each into an `--out`-style flag; delete the entry in the same change. Any other positional named `out*` fails the gate.
const OUTPUT_POSITIONALS_UNTIL_540: &[(&str, &str)] = &[
    ("batch", "out.tsv"),
    ("fst-health", "out.json?"),
    ("grammar-health", "out.json?"),
    ("coverage", "out.json?"),
    ("plan-diagram", "out?"),
    ("make-report", "out.md"),
    ("import", "out.json"),
    ("phonology-examples", "out.json?"),
    ("recipe-optimize", "out-dir"),
    ("__recipe-optimize-child", "out-dir"),
    ("why-not", "output.jsonl?"),
];

fn describe() -> Value {
    let out = Command::new(BIN)
        .arg("--describe")
        .output()
        .expect("run pangloss --describe");
    assert!(out.status.success(), "--describe failed");
    serde_json::from_slice(&out.stdout).expect("--describe is JSON")
}

fn read(path: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

fn commands(doc: &Value) -> &Vec<Value> {
    doc["commands"].as_array().expect("commands array")
}

#[test]
fn every_command_and_flag_declares_a_level() {
    let doc = describe();
    let mut missing = Vec::new();
    for c in commands(&doc) {
        let name = c["name"].as_str().unwrap();
        if !c["level"].as_str().is_some_and(|l| LEVELS.contains(&l)) {
            missing.push(format!("command {name}"));
        }
        for f in c["flags"].as_array().unwrap() {
            let flag = f["name"].as_str().unwrap();
            if !f["level"].as_str().is_some_and(|l| LEVELS.contains(&l)) {
                missing.push(format!("{name} {flag}: level"));
            }
            if !f["valueForm"]
                .as_str()
                .is_some_and(|v| VALUE_FORMS.contains(&v))
            {
                missing.push(format!("{name} {flag}: valueForm"));
            }
            let takes = f["takes_value"].as_bool().unwrap();
            if takes && f["valueType"].as_str().is_none() {
                missing.push(format!("{name} {flag}: valueType"));
            }
            if !takes && f["valueForm"] != "none" {
                missing.push(format!("{name} {flag}: bare flag with a value form"));
            }
            if f["valueType"] == "enum" && f["enum"].as_array().is_none_or(|v| v.is_empty()) {
                missing.push(format!("{name} {flag}: enum without values"));
            }
            if f["valueType"] != "enum" && f.get("enum").is_some() {
                missing.push(format!("{name} {flag}: enum values on a non-enum"));
            }
        }
        if c["exitCodes"].as_array().is_none_or(|v| v.is_empty()) {
            missing.push(format!("command {name}: exitCodes"));
        }
    }
    assert!(
        missing.is_empty(),
        "undeclared --describe detail:\n{}",
        missing.join("\n")
    );
}

#[test]
fn every_env_var_is_declared_with_a_level_and_a_summary() {
    let doc = describe();
    let env = doc["environment"].as_array().expect("environment list");
    assert!(!env.is_empty());
    let mut seen = BTreeSet::new();
    for v in env {
        let name = v["name"].as_str().unwrap();
        assert!(seen.insert(name), "{name} declared twice");
        assert!(
            LEVELS.contains(&v["level"].as_str().unwrap()),
            "{name}: level"
        );
        assert!(
            !v["summary"].as_str().unwrap().is_empty(),
            "{name}: summary"
        );
    }
}

#[test]
fn inventory_names_every_command_flag_serve_op_and_schema_id() {
    let doc = describe();
    let inventory = read("docs/formats/INTERFACES.md");
    let mut missing = BTreeSet::new();
    for c in commands(&doc) {
        let name = c["name"].as_str().unwrap();
        if !inventory.contains(name) {
            missing.insert(format!("command {name}"));
        }
        for f in c["flags"].as_array().unwrap() {
            let flag = f["name"].as_str().unwrap();
            if !inventory.contains(flag) {
                missing.insert(format!("flag {flag} (of {name})"));
            }
        }
        for id in c["outputSchema"].as_array().unwrap() {
            let id = id.as_str().unwrap();
            if !inventory.contains(id) {
                missing.insert(format!("schema id {id} (of {name})"));
            }
        }
    }
    for op in doc["interfaces"]["serveOps"].as_object().unwrap().keys() {
        if !inventory.contains(&format!("`{op}`")) {
            missing.insert(format!("serve op {op}"));
        }
    }
    for id in [
        doc["interfaces"]["whyNot"]["schema"].as_str().unwrap(),
        "pangloss.diagnostic.v1",
    ] {
        if !inventory.contains(id) {
            missing.insert(format!("schema id {id}"));
        }
    }
    assert!(
        missing.is_empty(),
        "docs/formats/INTERFACES.md is missing:\n{}",
        missing.into_iter().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn output_schema_ids_are_documented_under_docs_formats() {
    let doc = describe();
    let mut corpus = String::new();
    for entry in
        std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/formats"))
            .unwrap()
    {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|x| x == "md") {
            corpus.push_str(&std::fs::read_to_string(path).unwrap());
        }
    }
    for c in commands(&doc) {
        for id in c["outputSchema"].as_array().unwrap() {
            let id = id.as_str().unwrap();
            assert!(
                corpus.contains(id),
                "{id} (output of {}) is in no docs/formats file",
                c["name"]
            );
        }
    }
}

#[test]
fn a_positional_named_as_an_output_is_a_listed_debt() {
    let doc = describe();
    let mut found = BTreeSet::new();
    for c in commands(&doc) {
        let name = c["name"].as_str().unwrap();
        for p in c["positionals"].as_array().unwrap() {
            let p = p.as_str().unwrap();
            if p.starts_with("out") {
                found.insert((name.to_string(), p.to_string()));
            }
        }
    }
    let listed: BTreeSet<(String, String)> = OUTPUT_POSITIONALS_UNTIL_540
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    let new: Vec<_> = found.difference(&listed).collect();
    assert!(
        new.is_empty(),
        "new output positional (use an `--out`-style flag, #540): {new:?}"
    );
    let present: BTreeSet<&str> = commands(&doc)
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    let stale: Vec<_> = listed
        .difference(&found)
        .filter(|(command, _)| present.contains(command.as_str()))
        .collect();
    assert!(
        stale.is_empty(),
        "OUTPUT_POSITIONALS_UNTIL_540 lists a positional that is gone: {stale:?}"
    );
}
