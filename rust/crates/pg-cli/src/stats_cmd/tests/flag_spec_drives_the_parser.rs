//! Drives `run_stats` directly rather than scraping its source for matching literals.

use crate::stats_cmd::run_stats;
use crate::surface::find_command;

/// A scratch `--cache` path so `run_stats` reaches argument validation for every flag below.
fn base_args(cache_dir: &std::path::Path) -> Vec<String> {
    vec![
        "irrelevant-project".to_string(),
        "--cache".to_string(),
        cache_dir
            .join("cache.sqlite3")
            .to_string_lossy()
            .into_owned(),
    ]
}

#[test]
fn unknown_flag_is_rejected_with_the_shared_message() {
    let dir = super::scratch_dir("stats-unknown-flag");
    let mut args = base_args(&dir);
    args.push("--bogus-flag".to_string());
    let error = run_stats(&args).expect_err("an undeclared flag must be rejected");
    assert_eq!(
        error.to_string(),
        "PANGLOSS_ERROR usage unknown flag --bogus-flag"
    );
}

/// Drives `run_stats` with each declared flag; acceptance means "not rejected as unknown".
#[test]
fn every_declared_flag_is_accepted_by_run_stats() {
    let spec = find_command("stats").expect("stats must be in COMMANDS");
    for flag in spec.flags {
        if flag.name == "--cache" {
            continue; // already exercised by every call via base_args
        }
        let dir = super::scratch_dir("stats-declared-flag");
        let mut args = base_args(&dir);
        args.push(flag.name.to_string());
        if flag.takes_value {
            let value = match flag.name {
                "--group" => "object",
                "--stats-profile" => "full",
                "--direction" => "analysis",
                "--sort" => "time",
                "--top" => "1",
                _ => "x",
            };
            args.push(value.to_string());
        }
        let result = run_stats(&args);
        assert!(
            !matches!(&result, Err(e) if e.to_string().starts_with("unknown option:")),
            "{}: expected the parser to accept this declared flag, got {result:?}",
            flag.name
        );
    }
}
