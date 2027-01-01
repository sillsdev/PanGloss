//! The exit-code table and the `pangloss.error` document: per code, exit status, stdout document and stderr text through the shipped binary, and every observed code is one the command declares in `--describe`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("pangloss starts")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn grammar() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../conformance-staging/edge-cases/loader-isactive/grammar.xml")
}

fn describe() -> Value {
    serde_json::from_slice(&run(&["--describe"]).stdout).expect("--describe is JSON")
}

/// The one error document on stdout, checked against the schema.
fn error_document(out: &Output, command: &str) -> Value {
    let text = stdout(out);
    assert_eq!(text.trim().lines().count(), 1, "one document: {text}");
    let doc: Value = serde_json::from_str(text.trim()).expect("stdout is one JSON document");
    assert_eq!(doc["type"], "error");
    assert_eq!(doc["schema"], "pangloss.error");
    assert_eq!(doc["schemaVersion"], 1);
    assert_eq!(doc["command"], command);
    assert!(doc["code"].as_str().is_some_and(|c| !c.is_empty()));
    assert!(doc["message"].as_str().is_some_and(|m| !m.is_empty()));
    doc
}

#[test]
fn allocation_failure_exits_75_with_an_out_of_memory_record_on_stderr() {
    let out = Command::new(BIN)
        .args(["parse", "g.xml", "walked"])
        .env("PANGLOSS_TEST_FORCE_ALLOC_FAILURE", "1")
        .output()
        .expect("pangloss starts");
    assert_eq!(out.status.code(), Some(75));
    assert_eq!(stdout(&out), "");
    let text = stderr(&out);
    let record: Value = serde_json::from_str(text.trim()).expect("stderr is one JSON record");
    assert_eq!(record["type"], "error");
    assert_eq!(record["schema"], "pangloss.error");
    assert_eq!(record["schemaVersion"], 1);
    assert_eq!(record["command"], "parse");
    assert_eq!(record["code"], "run.out-of-memory");
    assert_eq!(record["detail"]["requestedBytes"], isize::MAX as u64);
    let described = describe();
    assert_eq!(described["interfaces"]["error"]["outOfMemoryExit"], 75);
    assert_eq!(
        described["interfaces"]["error"]["outOfMemoryCode"],
        "run.out-of-memory"
    );
}

#[test]
fn usage_error_exits_2_with_a_usage_document_and_the_stderr_text() {
    let out = run(&["why-not", "g.xml", "walked", "--bogus", "--json"]);
    assert_eq!(out.status.code(), Some(2));
    let doc = error_document(&out, "why-not");
    assert_eq!(doc["code"], "usage");
    assert_eq!(doc["message"], "unknown flag --bogus");
    assert_eq!(doc["hint"], "run `pangloss why-not --help` for usage");
    assert_eq!(
        stderr(&out).trim(),
        "pangloss why-not: unknown flag --bogus (run `pangloss why-not --help` for usage)"
    );
}

#[test]
fn without_json_a_failure_prints_only_stderr() {
    let out = run(&["why-not", "g.xml", "walked", "--bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stdout(&out).is_empty());
    assert!(stderr(&out).contains("unknown flag --bogus"));
}

#[test]
fn an_unreadable_grammar_is_grammar_load_failed_and_exits_1() {
    let out = run(&[
        "why-not",
        "no-such-grammar.xml",
        "walked",
        "--expect",
        "w1",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let doc = error_document(&out, "why-not");
    assert_eq!(doc["code"], "grammar_load_failed");
    assert!(stderr(&out).contains("no-such-grammar.xml"));
}

#[test]
fn a_grammar_that_does_not_compile_nests_the_compile_report() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.xml");
    fs::write(&bad, "<not-a-grammar>").unwrap();
    let out = run(&[
        "why-not",
        bad.to_str().unwrap(),
        "walked",
        "--expect",
        "w1",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let doc = error_document(&out, "why-not");
    assert_eq!(doc["code"], "grammar_load_failed");
    assert_eq!(doc["detail"]["status"], "compile_error");
    assert_eq!(doc["detail"]["schemaVersion"], 2);
    let line = stderr(&out);
    let report: Value = serde_json::from_str(line.lines().last().unwrap()).unwrap();
    assert_eq!(report, doc["detail"], "stderr keeps the compile report");
}

#[test]
fn a_missing_prerequisite_exits_3() {
    let dir = tempfile::tempdir().unwrap();
    let rows = dir.path().join("rows.tsv");
    fs::write(&rows, "0\tkat\tx\tok\tkat\n").unwrap();
    let rows = rows.to_str().unwrap();
    let out = run(&["cost-compare", rows, rows, "--json"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    let doc = error_document(&out, "cost-compare");
    assert_eq!(doc["code"], "missing_prerequisite");
    assert_eq!(doc["hint"], "rerun `batch` with --cost-column");
    assert!(stderr(&out).contains("--cost-column"));
}

#[test]
fn an_unreadable_snapshot_export_keeps_its_typed_code_and_exits_1() {
    let dir = tempfile::tempdir().unwrap();
    let snapshot = dir.path().join("missing.json");
    let out_path = dir.path().join("g.xml");
    let out = run(&[
        "export-hc-xml",
        snapshot.to_str().unwrap(),
        "--out",
        out_path.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let doc = error_document(&out, "export-hc-xml");
    assert_eq!(doc["code"], "snapshot_unreadable");
    assert!(stderr(&out).contains("snapshot_unreadable"));
}

#[test]
fn a_timed_out_parse_is_an_honest_non_answer_and_exits_0() {
    let out = run(&[
        "parse",
        grammar().to_str().unwrap(),
        "kat",
        "--word-timeout-ms",
        "0",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stderr(&out).contains("parse incomplete: timed_out"));
}

#[test]
fn an_invalid_shape_word_is_an_honest_non_answer_and_exits_0() {
    let out = run(&["parse", grammar().to_str().unwrap(), "k at"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stderr(&out).contains("parse incomplete: invalid_shape"));
}

#[test]
fn why_not_with_an_unknown_morpheme_is_bad_request_and_exits_1() {
    let out = run(&[
        "why-not",
        grammar().to_str().unwrap(),
        "kat",
        "--expect",
        "no-such-morpheme",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(error_document(&out, "why-not")["code"], "bad_request");
}

#[test]
fn batch_flag_conflicts_and_a_start_past_the_words_exit_2() {
    let dir = tempfile::tempdir().unwrap();
    let words = dir.path().join("w.txt");
    fs::write(&words, "kat\n").unwrap();
    let out_path = dir.path().join("out.tsv");
    let (grammar, words, out_path) = (
        grammar().to_str().unwrap().to_string(),
        words.to_str().unwrap().to_string(),
        out_path.to_str().unwrap().to_string(),
    );
    let conflicts: &[&[&str]] = &[
        &["--stats", "--stats-profile", "word-only", "--stats-compact"],
        &["--stats", "--stats-profile", "word-only", "--cache-pack"],
        &["--stats-compact"],
        &["--cache-pack"],
        &["--retire", "r"],
        &["--stats", "--stats-manifest", "m.json"],
        &["--engine", "fst", "--stats"],
        &["--engine", "bogus"],
        &["--start", "99"],
    ];
    for flags in conflicts {
        let mut argv = vec!["batch", &grammar, &words, "--out", &out_path];
        argv.extend_from_slice(flags);
        let out = run(&argv);
        assert_eq!(out.status.code(), Some(2), "{flags:?}: {}", stderr(&out));
        assert!(stdout(&out).is_empty(), "{flags:?}");
    }
}

#[test]
fn every_command_exits_2_on_an_unknown_flag_and_declares_it() {
    let described = describe();
    for c in described["commands"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let out = run(&[name, "--no-such-flag-zz"]);
        assert_eq!(out.status.code(), Some(2), "{name}: {}", stderr(&out));
        let exits: BTreeSet<i64> = c["exitCodes"]
            .as_array()
            .unwrap_or_else(|| panic!("{name} declares no exitCodes"))
            .iter()
            .map(|e| e["code"].as_i64().unwrap())
            .collect();
        assert!(
            exits.contains(&0) && exits.contains(&2),
            "{name}: {exits:?}"
        );
    }
}

#[test]
fn an_unclassified_failure_is_internal_and_exits_1() {
    let out = run(&["readings-histogram", "no-such-file.tsv", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        error_document(&out, "readings-histogram")["code"],
        "internal"
    );
}

#[test]
fn a_capped_parse_is_an_honest_non_answer_and_exits_0() {
    let out = run(&[
        "parse",
        grammar().to_str().unwrap(),
        "kat",
        "--work-cap",
        "1",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stdout(&out).starts_with("kat\t"), "{}", stdout(&out));
    assert!(stderr(&out).contains("parse incomplete: capped"));
}

#[test]
fn serve_reports_a_fatal_with_the_shared_codes() {
    let out = run(&["serve", "--project", "no-such-project.fwdata"]);
    assert_eq!(out.status.code(), Some(1));
    let fatal: Value = serde_json::from_str(stdout(&out).trim()).unwrap();
    assert_eq!(fatal["type"], "fatal");
    assert_eq!(fatal["code"], "grammar_load_failed");
    let out = run(&["serve"]);
    assert_eq!(out.status.code(), Some(2));
    let fatal: Value = serde_json::from_str(stdout(&out).trim()).unwrap();
    assert_eq!(fatal["code"], "usage");
}

/// Every command, with a failure case per class it can produce: `(args, exit, code or "" when no document)`.
fn observed_failures() -> Vec<(&'static str, Vec<String>, i32, &'static str)> {
    let dir = crate::scratch_support::dir("error-documents-observed");
    let rows = dir.join("rows.tsv");
    fs::write(&rows, "0\tkat\tx\tok\tkat\n").unwrap();
    let rows = rows.to_str().unwrap().to_string();
    let s = |v: &[&str]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    vec![
        (
            "why-not",
            s(&["g.xml", "w", "--bogus", "--json"]),
            2,
            "usage",
        ),
        (
            "why-not",
            s(&["no-such.xml", "w", "--expect", "w1", "--json"]),
            1,
            "grammar_load_failed",
        ),
        ("export-hc-xml", s(&["--bogus", "--json"]), 2, "usage"),
        (
            "export-hc-xml",
            s(&["missing.json", "--json", "--out", "x.xml"]),
            1,
            "snapshot_unreadable",
        ),
        ("facts", s(&["--bogus", "--json"]), 2, "usage"),
        (
            "facts",
            s(&["missing.sql", "--out", "o", "--context", "c", "--json"]),
            1,
            "unsupported_facts_source",
        ),
        ("readings-histogram", s(&["--bogus", "--json"]), 2, "usage"),
        (
            "readings-histogram",
            s(&["no-such.tsv", "--json"]),
            1,
            "internal",
        ),
        ("cost-compare", s(&["--bogus", "--json"]), 2, "usage"),
        (
            "cost-compare",
            vec![rows.clone(), rows, "--json".into()],
            3,
            "missing_prerequisite",
        ),
        ("batch", s(&["--bogus"]), 2, ""),
        ("parse", s(&["g.xml", "w", "--bogus"]), 2, ""),
        ("parse", s(&["no-such.xml", "w"]), 1, ""),
        ("stats", s(&["--bogus"]), 2, ""),
    ]
}

#[test]
fn every_observed_exit_and_error_code_is_declared() {
    let described = describe();
    let commands = described["commands"].as_array().unwrap();
    let declared = |name: &str| -> (BTreeSet<i64>, BTreeSet<String>) {
        let c = commands
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("{name} is not in --describe"));
        let exits = c["exitCodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["code"].as_i64().unwrap())
            .collect();
        let codes = c["errorCodes"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
            .unwrap_or_default();
        (exits, codes)
    };
    for (command, args, exit, code) in observed_failures() {
        let mut argv = vec![command.to_string()];
        argv.extend(args);
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        let out = run(&argv);
        assert_eq!(out.status.code(), Some(exit), "{argv:?}: {}", stderr(&out));
        let (exits, codes) = declared(command);
        assert!(
            exits.contains(&i64::from(exit)),
            "{command} exit {exit} is undeclared"
        );
        if code.is_empty() {
            assert!(stdout(&out).is_empty() || command == "parse", "{argv:?}");
            continue;
        }
        let doc = error_document(&out, command);
        assert_eq!(doc["code"], code, "{argv:?}");
        assert!(
            codes.contains(code),
            "{command} returns `{code}` but declares {codes:?}"
        );
    }
}

#[test]
fn json_commands_declare_the_error_vocabulary() {
    let described = describe();
    let shared: BTreeSet<&str> = described["interfaces"]["error"]["sharedCodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        shared,
        BTreeSet::from([
            "usage",
            "missing_prerequisite",
            "grammar_load_failed",
            "bad_request",
            "internal"
        ])
    );
    for c in described["commands"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let bare_json = c["flags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "--json" && f["takes_value"] == false);
        let codes = c["errorCodes"].as_array();
        if bare_json {
            assert!(
                codes.is_some_and(|c| c.iter().any(|v| v == "usage")),
                "{name} has --json, so it declares errorCodes including usage"
            );
        }
    }
}

#[test]
fn generate_with_a_bad_flag_or_no_request_exits_2() {
    for args in [
        &["generate", "--no-such-flag-zz"][..],
        &["generate", "g.xml"][..],
    ] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
    }
}

#[test]
fn readings_histogram_usage_errors_are_error_documents() {
    let out = run(&[
        "readings-histogram",
        "rows.tsv",
        "--limit",
        "x",
        "--grammar",
        "g.xml",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert_eq!(error_document(&out, "readings-histogram")["code"], "usage");
}

/// The commands whose failures have another structured channel: `serve` reports a `fatal` line.
const OWN_FAILURE_CHANNEL: &[&str] = &["serve"];

#[test]
fn every_command_declares_a_bare_json_flag_for_its_failures() {
    let described = describe();
    for c in described["commands"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        if c["hidden"] == true || OWN_FAILURE_CHANNEL.contains(&name) {
            continue;
        }
        let bare_json = c["flags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "--json" && f["takes_value"] == false);
        assert!(bare_json, "{name} declares no bare --json");
    }
}

/// #678: a usage error found before any output path is known is a `pangloss.error` document on stdout under `--json`, for every command, and the command never sees the flag.
#[test]
fn a_usage_error_before_any_output_path_is_a_document_for_every_command() {
    let described = describe();
    for c in described["commands"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        if c["hidden"] == true || OWN_FAILURE_CHANNEL.contains(&name) {
            continue;
        }
        let out = run(&[name, "--no-such-flag-zz", "--json"]);
        assert_eq!(out.status.code(), Some(2), "{name}: {}", stderr(&out));
        let doc = error_document(&out, name);
        assert_eq!(doc["code"], "usage", "{name}");
        assert_eq!(doc["message"], "unknown flag --no-such-flag-zz", "{name}");
    }
}

#[test]
fn batch_prints_its_failure_document_under_json_and_stays_silent_without_it() {
    let missing = ["batch", "no-such-grammar.xml", "no-such-words.txt"];
    let with = run(&[&missing[..], &["--json"]].concat());
    assert_eq!(with.status.code(), Some(1), "{}", stderr(&with));
    assert_eq!(
        error_document(&with, "batch")["code"],
        "grammar_load_failed"
    );
    let without = run(&missing);
    assert_eq!(without.status.code(), Some(1));
    assert!(stdout(&without).is_empty());
}

#[test]
fn unknown_command_prints_a_usage_document_under_json() {
    let out = run(&["no-such-cmd", "--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    let doc = error_document(&out, "no-such-cmd");
    assert_eq!(doc["code"], "usage");
    assert_eq!(doc["message"], "unknown command `no-such-cmd`");
    assert_eq!(doc["hint"], "run `pangloss --help` for usage");
    assert!(stderr(&out).contains("unknown command `no-such-cmd`"));

    let plain = run(&["no-such-cmd"]);
    assert_eq!(plain.status.code(), Some(2));
    assert!(stdout(&plain).is_empty());
    assert!(stderr(&plain).contains("unknown command `no-such-cmd`"));

    let after_sep = run(&["no-such-cmd", "--", "--json"]);
    assert_eq!(after_sep.status.code(), Some(2));
    assert!(stdout(&after_sep).is_empty());

    let removed = run(&["describe", "--json"]);
    assert_eq!(removed.status.code(), Some(2));
    let doc = error_document(&removed, "describe");
    assert_eq!(doc["code"], "usage");
    assert_eq!(doc["hint"], "run `pangloss --help` for usage");

    let removed_after_sep = run(&["describe", "--", "--json"]);
    assert_eq!(removed_after_sep.status.code(), Some(2));
    assert!(stdout(&removed_after_sep).is_empty());

    let describe_extra = run(&["--describe", "extra", "--json"]);
    assert_eq!(describe_extra.status.code(), Some(2));
    let doc = error_document(&describe_extra, "--describe");
    assert_eq!(doc["code"], "usage");
    assert_eq!(doc["message"], "--describe takes no arguments, got `extra`");
    assert_eq!(doc["hint"], "run `pangloss --help` for usage");

    let describe_json = run(&["--describe", "--json"]);
    assert_eq!(describe_json.status.code(), Some(2));
    let doc = error_document(&describe_json, "--describe");
    assert_eq!(doc["code"], "usage");
    assert_eq!(
        doc["message"],
        "--describe takes no arguments, got `--json`"
    );
    assert_eq!(doc["hint"], "run `pangloss --help` for usage");

    let describe_after_sep = run(&["--describe", "--", "--json"]);
    assert_eq!(describe_after_sep.status.code(), Some(2));
    assert!(stdout(&describe_after_sep).is_empty());
}

#[test]
fn failure_json_commands_emit_error_documents_on_runtime_failure() {
    let cases: &[(&str, &[&str], &str)] = &[
        (
            "generate",
            &["generate", "no-such-grammar.xml", "ROOT"],
            "grammar_load_failed",
        ),
        (
            "grammar-health",
            &["grammar-health", "no-such-grammar.xml"],
            "grammar_load_failed",
        ),
        ("import", &["import", "no-such-project.fwdata"], "internal"),
        (
            "analyze-text",
            &["analyze-text", "--profile", "no-such.json", "no-such.txt"],
            "internal",
        ),
        (
            "phonology-examples",
            &["phonology-examples", "no-such.xml", "no-such.json"],
            "internal",
        ),
        (
            "stats-cache",
            &["stats-cache", "unpack", "--cache", "no-such.db"],
            "internal",
        ),
    ];
    for (command, argv, expected_code) in cases {
        let with = run(&[*argv, &["--json"]].concat());
        assert_eq!(with.status.code(), Some(1), "{command}: {}", stderr(&with));
        let doc = error_document(&with, command);
        assert_eq!(doc["code"], *expected_code, "{command}: {doc}");
        let without = run(argv);
        assert_eq!(without.status.code(), Some(1), "{command}");
        assert!(stdout(&without).is_empty(), "{command}");
    }
}
