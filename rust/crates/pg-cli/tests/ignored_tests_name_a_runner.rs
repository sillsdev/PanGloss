//! An `#[ignore]` needs a reason string that names what runs it, so no test is ignored with no runner (#717).

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Excluded from its own scan: this file quotes the attribute in its diagnostics.
const SELF: &str = "ignored_tests_name_a_runner.rs";

fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if !dir.is_dir() {
        return;
    }
    for entry in fs::read_dir(dir).expect("source or tests dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs")
            && !path.file_name().is_some_and(|n| n == SELF)
        {
            out.push(path);
        }
    }
}

/// Reasons an `#[ignore]` attribute is accepted: it says `runner:` and a command, or cites a tracker (`sillsdev/PanGloss#N`) for a test that is broken until that issue is fixed.
fn names_a_runner(reason: &str) -> bool {
    let after = reason
        .split("runner:")
        .nth(1)
        .map(|r| r.trim().trim_end_matches([']', '"', ' ']));
    after.is_some_and(|rest| !rest.is_empty()) || reason.contains("sillsdev/PanGloss#")
}

/// The `#[ignore ...]` attributes of `text` that name no runner, as (line, attribute text).
fn unrunnable_ignores(text: &str) -> Vec<(usize, String)> {
    let mut bad = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_start();
        if t.starts_with("#[ignore") {
            let start = i;
            let mut attr = String::from(t);
            while !attr.contains(']') && i + 1 < lines.len() {
                i += 1;
                attr.push(' ');
                attr.push_str(lines[i].trim());
            }
            let reason = attr.split_once('=').map(|(_, r)| r).unwrap_or("");
            if !names_a_runner(reason) {
                bad.push((start + 1, attr));
            }
        }
        i += 1;
    }
    bad
}

#[test]
fn every_ignored_test_names_its_runner() {
    let mut offenders = Vec::new();
    let crates = repo_root().join("rust/crates");
    for krate in fs::read_dir(&crates).expect("rust/crates") {
        let krate = krate.expect("crate entry").path();
        let mut files = Vec::new();
        for tree in ["src", "tests"] {
            collect_rust_files(&krate.join(tree), &mut files);
        }
        for file in files {
            let text = fs::read_to_string(&file).expect("read source");
            for (line, attr) in unrunnable_ignores(&text) {
                offenders.push(format!("{}:{line}: {attr}", file.display()));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "an #[ignore] must say `runner: <command>` (for example `runner: rust/tools/pg.ps1 -Mode corpus-test -Package <crate>`) or cite a broken-test issue `sillsdev/PanGloss#N`; otherwise delete the test (docs/ignored-tests.md):\n{}",
        offenders.join("\n")
    );
}

#[test]
fn the_predicate_accepts_runners_and_trackers_only() {
    assert!(!unrunnable_ignores("#[ignore]\nfn a() {}").is_empty());
    assert!(!unrunnable_ignores("#[ignore = \"slow\"]\nfn a() {}").is_empty());
    assert!(!unrunnable_ignores("#[ignore = \"slow; runner:\"]\nfn a() {}").is_empty());
    assert!(unrunnable_ignores("#[ignore = \"slow; runner: cargo test -- --ignored\"]").is_empty());
    assert!(unrunnable_ignores("#[ignore = \"broken: sillsdev/PanGloss#608\"]").is_empty());
}
