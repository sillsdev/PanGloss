//! Cost bounds (docs/adr/0028-build-and-test-cost-is-bounded.md). Counts what makes a build dear and compares it with
//! [`TABLE`]. A count over its bound warns and never fails; only a test file that no program includes fails.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// Only what is above the rule, as `what | where bound, ...`. A bound only goes down; delete one that reaches the rule.
const TABLE: &str = "
    programs | pg-rules 5, pg-parse 4, pg-fst 3, pg-cli 2
    untested program | parity 1, pg-comment-hygiene 1, pg-conformance-adapter 1
    untested program | containment_test_child 1
    upward test use | pg-grammar -> pg-conformance-fixtures 1, pg-parse -> pg-conformance-fixtures 1
    upward test use | pg-parse -> pg-xample-oracle 1, pg-rules -> pg-conformance-fixtures 1
    tests in two places | pg-cli 1, pg-service 1
    build profiles | rust/Cargo.toml 5
    product feature | foma-tools 1, screen 1, screen-runtime 1
    CI jobs | .github/workflows 45
    script kLOC | rust/tools 33
";

/// The large crates that keep their tests in one place, `src` or one program: both compiles the crate twice.
const ONE_PLACE: &[&str] = &["pg-cli", "pg-service"];

/// Features that leave the released native program as it is. Any other feature name is counted.
const NOT_THE_PRODUCT: &str =
    "default alloc-trace cost-calibration examples fieldworks foma-gzip-check \
    keyboard oracle pack-gzip schema test-hooks test-panic-hook test-support";

type Counts = BTreeMap<(&'static str, String), u64>;

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every file under `dir` with one of the space-separated `extensions`.
fn files(dir: &Path, extensions: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("-");
        if path.is_dir() {
            out.extend(files(&path, extensions));
        } else if extensions.split(' ').any(|e| e == extension) {
            out.push(path);
        }
    }
    out
}

fn has_tests(path: &Path) -> bool {
    read(path)
        .lines()
        .any(|l| l.trim_start().starts_with("#[test]"))
}

/// Adds `file` and every file it pulls in with `mod x;`, `#[path]` or `include!` to `seen`.
fn walk(file: &Path, seen: &mut BTreeSet<PathBuf>) {
    let Ok(file) = file.canonicalize() else {
        return;
    };
    if !seen.insert(file.clone()) {
        return;
    }
    let dir = file.parent().expect("a file has a folder");
    let own = dir.join(file.file_stem().expect("a source file has a name"));
    let quoted = |text: &str| text.split('"').nth(1).map(str::to_owned);
    let mut at_path = None;
    for line in read(&file).lines() {
        let mut line = line.trim();
        if line.starts_with("//") {
            continue;
        }
        if line.contains("include!(\"") {
            walk(&dir.join(quoted(line).unwrap_or_default()), seen);
        }
        while line.starts_with("#[") {
            if line.starts_with("#[path") {
                at_path = quoted(line);
            }
            line = line
                .split_once(']')
                .map_or("", |(_, rest)| rest.trim_start());
        }
        let line = line
            .trim_start_matches("pub(crate) ")
            .trim_start_matches("pub ");
        let Some(name) = line.strip_prefix("mod ").and_then(|m| m.strip_suffix(';')) else {
            continue;
        };
        if let Some(path) = at_path.take() {
            walk(&dir.join(path), seen);
            continue;
        }
        // A root or mod.rs looks beside itself, any other file in its own folder; a missing one is skipped.
        for base in [dir, own.as_path()] {
            walk(&base.join(format!("{name}.rs")), seen);
            walk(&base.join(name).join("mod.rs"), seen);
        }
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// The names of `package`'s dependencies: the dev ones, or the normal and build ones.
fn dependencies(package: &Value, dev: bool) -> impl Iterator<Item = &str> {
    let all = list(&package["dependencies"]).iter();
    all.filter(move |d| (d["kind"] == "dev") == dev)
        .map(|d| text(&d["name"]))
}

/// Whether `package` is built on `below`, through normal and build dependencies.
fn built_on(package: &str, below: &str, packages: &[Value]) -> bool {
    let mut seen = BTreeSet::new();
    let mut next = vec![package];
    while let Some(name) = next.pop() {
        for p in packages.iter().filter(|p| p["name"] == name) {
            next.extend(dependencies(p, false).filter(|d| seen.insert(*d)));
        }
    }
    seen.contains(below)
}

/// The keys under `jobs:` in one workflow.
fn jobs(workflow: &str) -> usize {
    let lines = workflow
        .lines()
        .skip_while(|l| l.trim_end() != "jobs:")
        .skip(1);
    let block = lines.take_while(|l| l.is_empty() || l.starts_with([' ', '#']));
    let keys = block.filter_map(|l| l.strip_prefix("  ")?.split('#').next());
    keys.filter(|k| !k.starts_with(' ') && k.trim_end().ends_with(':'))
        .count()
}

/// The counts, and every `.rs` file under a crate's `tests/` that no program includes.
fn count(repo: &Path) -> (Counts, Vec<PathBuf>) {
    let rust = repo.join("rust");
    let args = ["metadata", "--no-deps", "--format-version", "1"];
    let output = Command::new(env!("CARGO"))
        .args(args)
        .current_dir(&rust)
        .output();
    let stdout = output.expect("cargo metadata").stdout;
    let metadata: Value = serde_json::from_slice(&stdout).expect("cargo metadata JSON");
    let packages = list(&metadata["packages"]);
    let mut counts = Counts::new();
    let mut add = |what, at: &str, n: usize| counts.insert((what, at.to_owned()), n as u64);
    let (mut included, mut test_files) = (BTreeSet::new(), Vec::new());
    for package in packages {
        let name = text(&package["name"]);
        let folder = Path::new(text(&package["manifest_path"])).with_file_name("");
        let folder = folder.canonicalize().expect("crate folder");
        let tests = folder.join("tests");
        let mut programs = 0;
        for target in list(&package["targets"]) {
            let mut modules = BTreeSet::new();
            walk(Path::new(text(&target["src_path"])), &mut modules);
            let kind = text(&target["kind"][0]);
            if kind == "test" && modules.iter().any(|m| m.starts_with(&tests)) {
                programs += 1;
            }
            if kind == "bin" && target["test"] == true && !modules.iter().any(|m| has_tests(m)) {
                add("untested program", text(&target["name"]), 1);
            }
            included.extend(modules);
        }
        add("programs", name, programs);
        let in_src = files(&folder.join("src"), "rs")
            .iter()
            .any(|f| has_tests(f));
        if ONE_PLACE.contains(&name) && programs > 0 && in_src {
            add("tests in two places", name, 1);
        }
        for dev in dependencies(package, true) {
            if dev != name && built_on(dev, name, packages) {
                add("upward test use", &format!("{name} -> {dev}"), 1);
            }
        }
        for feature in package["features"].as_object().expect("features").keys() {
            if !NOT_THE_PRODUCT.split_whitespace().any(|f| f == feature) {
                add("product feature", feature, 1);
            }
        }
        test_files.extend(files(&tests, "rs"));
    }

    let manifest = read(&rust.join("Cargo.toml"));
    let tables = manifest.lines().filter_map(|l| l.strip_prefix("[profile."));
    let profiles: BTreeSet<_> = tables.filter_map(|t| t.split(['.', ']']).next()).collect();
    add("build profiles", "rust/Cargo.toml", profiles.len());
    let workflows = files(&repo.join(".github/workflows"), "yml yaml");
    let total: usize = workflows.iter().map(|f| jobs(&read(f))).sum();
    add("CI jobs", ".github/workflows", total);
    let scripts = files(&rust.join("tools"), "ps1 py sh js mjs");
    let lines: usize = scripts.iter().map(|f| read(f).lines().count()).sum();
    add("script kLOC", "rust/tools", lines.div_ceil(1000));

    test_files.retain(|f| !included.contains(&f.canonicalize().expect("test file")));
    (counts, test_files)
}

/// One line per count over its bound (`true`), and one per bound that can be lowered (`false`).
fn compare(counts: &Counts) -> Vec<(bool, String)> {
    let mut bounds = Counts::new();
    for (what, places) in TABLE.lines().filter_map(|l| l.trim().split_once(" | ")) {
        for (at, bound) in places.split(", ").filter_map(|p| p.rsplit_once(' ')) {
            bounds.insert((what, at.into()), bound.parse().expect("a bound in TABLE"));
        }
    }
    let rule = |what| u64::from(what == "programs");
    let mut keys: BTreeSet<_> = bounds.keys().collect();
    keys.extend(counts.keys());
    let lines = keys.into_iter().filter_map(|key| {
        let count = counts.get(key).copied().unwrap_or(0);
        let bound = bounds.get(key).copied();
        let over = count > bound.unwrap_or(rule(key.0));
        let lower = bound.is_some_and(|b| count < b);
        let bound = bound.unwrap_or(rule(key.0));
        let line = format!("{}, {}: {count}, bound {bound}", key.0, key.1);
        (over || lower).then_some((over, line))
    });
    lines.collect()
}

#[test]
fn cost_stays_within_its_bounds_and_every_test_file_runs() {
    let (counts, orphans) = count(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    let ci = std::env::var_os("GITHUB_ACTIONS").is_some();
    let warning = if ci { "::warning::" } else { "warning: " };
    for (over, line) in compare(&counts) {
        let kind = if over { "exceeded" } else { "can be lowered" };
        let mark = if over { warning } else { "" };
        println!("{mark}cost bound {kind}: {line}");
    }
    let fix = "add `#[path] mod` lines to a harness";
    assert!(
        orphans.is_empty(),
        "test files that no program includes; {fix}: {orphans:#?}"
    );
}
