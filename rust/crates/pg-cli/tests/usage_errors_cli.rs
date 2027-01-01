//! Every subcommand reads its argv through the one shared parser: usage errors exit 2, and `--` ends flags.

use serde_json::Value;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("pangloss starts")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn assert_usage_error(args: &[&str], needle: &str) {
    let out = run(args);
    assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
    assert!(stderr(&out).contains(needle), "{args:?}: {}", stderr(&out));
    // `serve` reports its fatal error as a protocol line on stdout as well.
    assert!(
        args[0] == "serve" || out.stdout.is_empty(),
        "{args:?} wrote stdout"
    );
    assert!(!stderr(&out).contains("PANGLOSS_USAGE_ERROR"), "{args:?}");
}

#[test]
fn unknown_flags_exit_2_on_every_kind_of_command() {
    for args in [
        &["parse", "g.xml", "w", "--bogus"][..],
        &["batch", "g.xml", "w.txt", "--out", "o.tsv", "--bogus=1"],
        &["why-not", "g.xml", "w", "--bogus"],
        &["stats", "g.xml", "--bogus"],
        &["generate", "g.xml", "--bogus"],
        &["serve", "--bogus"],
    ] {
        assert_usage_error(args, "unknown flag --bogus");
    }
}

#[test]
fn missing_values_exit_2() {
    for args in [
        &["parse", "g.xml", "w", "--work-cap"][..],
        &["batch", "g.xml", "w.txt", "--out", "o.tsv", "--threads"],
        &[
            "batch",
            "g.xml",
            "w.txt",
            "--out",
            "o.tsv",
            "--threads",
            "--work-cap",
            "5",
        ],
        &["stats", "g.xml", "--group"],
    ] {
        assert_usage_error(args, "requires a value");
    }
}

#[test]
fn bad_value_types_exit_2() {
    for (args, flag) in [
        (
            &[
                "batch",
                "g.xml",
                "w.txt",
                "--out",
                "o.tsv",
                "--threads",
                "many",
            ][..],
            "--threads",
        ),
        (
            &["batch", "g.xml", "w.txt", "--out", "o.tsv", "--guess=maybe"][..],
            "--guess",
        ),
        (
            &["parse", "g.xml", "w", "--work-cap", "xml"][..],
            "--work-cap",
        ),
        (&["stats", "g.xml", "--top", "-3"][..], "--top"),
        (
            &["batch", "g.xml", "w.txt", "--out", "o.tsv", "--threads="][..],
            "--threads",
        ),
    ] {
        assert_usage_error(args, flag);
    }
}

#[test]
fn duplicate_flags_exit_2() {
    for args in [
        &[
            "batch",
            "g.xml",
            "w.txt",
            "--out",
            "o.tsv",
            "--threads",
            "1",
            "--threads=2",
        ][..],
        &["parse", "g.xml", "w", "--gloss", "--gloss"],
        &["stats", "g.xml", "--top", "1", "--top", "2"],
    ] {
        assert_usage_error(args, "given more than once");
    }
}

#[test]
fn serve_accepts_repeatable_grammar_flag() {
    let out = run(&[
        "serve",
        "--grammar",
        "g1=missing-one.xml",
        "--grammar",
        "g2=missing-two.xml",
    ]);
    assert_ne!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        !stderr(&out).contains("given more than once"),
        "{}",
        stderr(&out)
    );
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let fatal: Value = serde_json::from_slice(&out.stdout).expect("serve emits fatal JSON");
    assert_eq!(fatal["code"], "grammar_load_failed", "{fatal}");
}

#[test]
fn wrong_positional_counts_exit_2() {
    assert_usage_error(&["parse", "g.xml"], "missing argument");
    assert_usage_error(&["batch", "g.xml"], "missing argument");
    assert_usage_error(
        &["parse", "g.xml", "w", "extra"],
        "unexpected argument `extra`",
    );
}

#[test]
fn an_unknown_command_exits_2_and_a_bare_invocation_prints_help_to_stderr() {
    let out = run(&["nonesuch"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("nonesuch"));
    assert_eq!(run(&[]).status.code(), Some(2));
}

#[test]
fn double_dash_makes_help_words_positional() {
    for after in ["--help", "-h"] {
        let out = run(&["parse", "missing-grammar.xml", "--", after]);
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), stderr(&out));
        assert!(!text.contains("usage: pangloss parse"), "{after}: {text}");
        assert!(!text.contains("Flags:"), "{after}: {text}");
        assert_ne!(out.status.code(), Some(0), "{after}: {text}");
    }
    // The word after `--` is the word, not a flag: this reaches grammar loading instead of a usage error.
    let out = run(&["parse", "missing-grammar.xml", "--", "--bogus"]);
    assert_ne!(out.status.code(), Some(2), "{}", stderr(&out));
    // Help before `--` still prints help.
    let out = run(&["parse", "--help", "--", "x"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(!out.stdout.is_empty());
}

#[test]
fn no_declared_subcommand_bypasses_the_shared_parser() {
    let doc: Value = serde_json::from_slice(&run(&["--describe"]).stdout).unwrap();
    let names: Vec<&str> = doc["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(names.len() > 10, "{names:?}");
    for name in names {
        let out = run(&[name, "--no-such-flag-anywhere"]);
        assert_eq!(out.status.code(), Some(2), "{name}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("unknown flag --no-such-flag-anywhere"),
            "{name}: {}",
            stderr(&out)
        );
    }
}

#[test]
fn an_output_that_was_positional_is_refused_naming_out() {
    for args in [
        &["batch", "g.xml", "w.txt", "o.tsv"][..],
        &["import", "p.fwdata", "o.json"],
        &["grammar-health", "g.xml", "o.json"],
        &["phonology-examples", "g.xml", "request.json", "o.json"],
    ] {
        assert_usage_error(args, "pass --out <path>");
    }
}

#[test]
fn why_not_refuses_conflicting_output_arguments() {
    assert_usage_error(
        &[
            "why-not",
            "g.xml",
            "queries.jsonl",
            "o.jsonl",
            "--out",
            "o2.jsonl",
        ],
        "not both",
    );
    assert_usage_error(
        &[
            "why-not",
            "g.xml",
            "queries.jsonl",
            "o.jsonl",
            "--expect",
            "m1",
        ],
        "suite form",
    );
}

#[test]
fn removed_format_flags_are_refused_naming_their_replacement() {
    assert_usage_error(
        &["stats", "g.xml", "--format", "jsonl"],
        "--json prints JSON Lines rows",
    );
    assert_usage_error(
        &["parse", "g.xml", "w", "--trace", "--trace-format", "json"],
        "--json writes the trace as JSON",
    );
}

#[test]
fn the_describe_subcommand_is_refused_and_the_flag_still_works() {
    assert_usage_error(&["describe"], "pangloss --describe");
    assert_eq!(run(&["--describe"]).status.code(), Some(0));
}
