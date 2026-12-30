//! End-to-end CLI tests for `pangloss speller-bench` (`pangloss.spellerBench/1`).

use std::path::Path;
use std::process::Command;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn strip_wall_clock_fields(value: &mut Value) {
    if let Some(obj) = value.as_object_mut() {
        for key in ["timestamp", "latencyP50Ms", "latencyP95Ms", "maxMs"] {
            obj.remove(key);
        }
        for v in obj.values_mut() {
            strip_wall_clock_fields(v);
        }
    }
}

fn fixture_paths() -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    (
        dir.join("tests/data/speller_measure_fixture.xml"),
        dir.join("tests/data/speller_measure_fixture_types.txt"),
    )
}

#[test]
fn speller_bench_cli_is_deterministic_and_compares_hunspell_incumbent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (grammar, corpus) = fixture_paths();
    let never = dir.path().join("never.txt");
    std::fs::write(&never, "zzz\nqqq\nkat\n").expect("write never forms");

    let dict_aff = dir.path().join("syn_XX.aff");
    let dict_dic = dir.path().join("syn_XX.dic");
    std::fs::write(&dict_aff, "SET UTF-8\nTRY atk\n").expect("write aff");
    std::fs::write(&dict_dic, "2\nkat\ntak\n").expect("write dic");

    let out_file = dir.path().join("report.json");
    let run_stdout = Command::new(BIN)
        .args([
            "speller-bench",
            "--grammar",
            &grammar.display().to_string(),
            "--corpus",
            &corpus.display().to_string(),
            "--never-forms",
            &never.display().to_string(),
            "--dictionary",
            &dict_aff.display().to_string(),
            "--lang",
            "und",
            "--seed",
            "42",
            "--max-candidates",
            "20000",
            "--sample-size",
            "10",
            "--corpus-licence",
            "CC0-1.0",
            "--corpus-relation",
            "independent",
        ])
        .output()
        .expect("run speller-bench stdout");
    assert!(
        run_stdout.status.success(),
        "speller-bench stdout failed: {}",
        String::from_utf8_lossy(&run_stdout.stderr)
    );

    let run_file = Command::new(BIN)
        .args([
            "speller-bench",
            "--grammar",
            &grammar.display().to_string(),
            "--corpus",
            &corpus.display().to_string(),
            "--never-forms",
            &never.display().to_string(),
            "--dictionary",
            &dict_dic.display().to_string(),
            "--lang",
            "und",
            "--seed",
            "42",
            "--max-candidates",
            "20000",
            "--sample-size",
            "10",
            "--corpus-licence",
            "CC0-1.0",
            "--corpus-relation",
            "independent",
            "--output",
            &out_file.display().to_string(),
        ])
        .output()
        .expect("run speller-bench output");
    assert!(
        run_file.status.success(),
        "speller-bench file failed: {}",
        String::from_utf8_lossy(&run_file.stderr)
    );

    let raw_stdout = String::from_utf8(run_stdout.stdout).expect("utf8 stdout");
    let raw_file = std::fs::read_to_string(&out_file).expect("read output file");
    let mut doc1: Value = serde_json::from_str(&raw_stdout).expect("stdout JSON");
    let mut doc2: Value = serde_json::from_str(&raw_file).expect("file JSON");

    // Verify required top-level camelCase schema and provenance fields.
    assert_eq!(doc1["schema"], "pangloss.spellerBench");
    assert_eq!(doc1["schemaVersion"], 1);
    assert_eq!(doc1["suggestBudgetMs"], 0);
    assert_eq!(doc1["grammar"]["fuzz"]["timeouts"], 0);
    for key in [
        "lang",
        "seed",
        "maxCandidates",
        "maxEdits",
        "topK",
        "suggestBudgetMs",
        "sampleSize",
        "timestamp",
        "panglossVersion",
        "grammarSha",
        "grammarId",
        "configHash",
        "inputsStamp",
        "costTableId",
        "warmupScreen",
        "screenStates",
        "corpus",
        "incumbent",
        "grammar",
        "incumbentResults",
    ] {
        assert!(doc1.get(key).is_some(), "missing top-level key `{key}`");
    }

    // Verify all 5 stable suggest tier keys exist for both grammar and incumbent.
    for section in ["grammar", "incumbentResults"] {
        for tier in ["tier0", "d1_kbd", "d1_rand", "d2", "rare_inflected_d1"] {
            assert!(
                doc1[section]["suggest"].get(tier).is_some(),
                "missing {section}.suggest.{tier}"
            );
        }
        assert!(doc1[section]["fuzz"]["cases"].as_u64().unwrap() > 0);
        assert_eq!(doc1[section]["fuzz"]["crashes"], 0);
    }

    // Verify incumbent accepts only 2 of 6 corpus types while grammar accepts all 6.
    assert_eq!(doc1["grammar"]["coverage"]["typesAccepted"], 6);
    assert_eq!(doc1["incumbentResults"]["coverage"]["typesAccepted"], 2);
    assert_eq!(doc1["grammar"]["far"]["accepted"], 1);
    assert_eq!(doc1["incumbentResults"]["far"]["accepted"], 1);

    // Ensure no local directory paths leak into public metadata or corpus fields.
    assert!(!doc1["incumbent"]["name"].as_str().unwrap().contains('/'));
    assert!(!doc1["corpus"]["id"].as_str().unwrap().contains('/'));
    assert!(!doc1["corpus"]["name"].as_str().unwrap().contains('/'));
    assert!(!raw_stdout.contains(&dir.path().display().to_string()));
    assert_eq!(doc1["corpus"]["relation"], "independent");

    strip_wall_clock_fields(&mut doc1);
    strip_wall_clock_fields(&mut doc2);
    assert_eq!(doc1, doc2);
}

#[test]
fn speller_bench_requires_grammar_and_corpus() {
    let out = Command::new(BIN)
        .args(["speller-bench"])
        .output()
        .expect("run speller-bench without args");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn speller_bench_help_lists_flags() {
    let out = Command::new(BIN)
        .args(["speller-bench", "--help"])
        .output()
        .expect("run speller-bench --help");
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--grammar",
        "--corpus",
        "--never-forms",
        "--dictionary",
        "--lang",
        "--seed",
        "--max-candidates",
        "--sample-size",
        "--suggest-budget-ms",
        "--output",
    ] {
        assert!(text.contains(flag), "help missing {flag}: {text}");
    }
}
