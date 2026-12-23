//! Cost bounds (docs/adr/0028-build-and-test-cost-is-bounded.md). Counts what makes a build dear and compares it with
//! [`TABLE`]. A count never fails or panics, it warns; only a test file that no program includes fails.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// Only what is above the rule, one `what | where bound` per line, sorted. A bound only goes down.
const TABLE: &str = "
    CI jobs | .github/workflows 42
    build profiles | rust/Cargo.toml 5
    product feature | foma-tools 1
    product feature | screen 3
    product feature | screen-runtime 1
    programs | pg-cli 2
    script kLOC | rust/tools 30
    tests in two places | pg-cli 1
    untested program | containment_test_child 1
    untested program | parity 1
    untested program | pg-comment-hygiene 1
    untested program | pg-conformance-adapter 1
    upward test use | pg-grammar -> pg-conformance-fixtures 1
    upward test use | pg-parse -> pg-conformance-fixtures 1
    upward test use | pg-rules -> pg-conformance-fixtures 1
    upward test use | pg-rules -> pg-parse 1
";

/// The large crates that keep their tests in one place, `src` or one program: both compiles the crate twice.
const ONE_PLACE: &[&str] = &["pg-cli", "pg-service"];

/// Features that leave the released native program as it is. Any other feature name is counted, once per crate.
const NOT_THE_PRODUCT: &str =
    "default alloc-trace cost-calibration examples fieldworks foma-gzip-check \
    keyboard oracle pack-gzip schema test-hooks test-panic-hook test-support";

type Counts = BTreeMap<(&'static str, String), u64>;

fn warn(line: &str) {
    let ci = std::env::var_os("GITHUB_ACTIONS").is_some();
    println!("{}{line}", if ci { "::warning::" } else { "warning: " });
}

/// The text of `path`, whatever its encoding; empty, with a warning, when it cannot be read.
fn read(path: &Path) -> String {
    let bytes = fs::read(path).map_err(|e| warn(&format!("{}: {e}", path.display())));
    String::from_utf8_lossy(&bytes.unwrap_or_default()).into_owned()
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

fn has_tests(text: &str) -> bool {
    text.lines().any(|l| l.trim_start().starts_with("#[test]"))
}

/// `path` with its `..` and `.` steps taken out, so that one file has one spelling.
fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => drop(out.pop()),
            Component::CurDir => {}
            _ => out.push(part),
        }
    }
    out
}

/// The module that a `mod name;` line declares.
fn declared(line: &str) -> Option<&str> {
    let (before, rest) = line.split_once("mod ")?;
    let plain = before.is_empty() || before.starts_with("pub");
    rest.split_once(';').filter(|_| plain).map(|(name, _)| name)
}

/// Adds `file` and every file it reaches through `mod` lines, with or without `#[path]`.
fn reach(file: &Path, seen: &mut BTreeSet<PathBuf>) {
    if !file.is_file() || !seen.insert(file.to_path_buf()) {
        return;
    }
    let dir = file.parent().unwrap_or(Path::new(""));
    let own = dir.join(file.file_stem().unwrap_or_default());
    let mut path = None;
    for line in read(file).lines().map(str::trim) {
        if let Some(quoted) = line.strip_prefix("#[path = \"") {
            path = quoted.split('"').next().map(|p| normal(&dir.join(p)));
        } else if let Some(name) = declared(line) {
            if let Some(path) = path.take() {
                reach(&path, seen);
                continue;
            }
            for at in [dir, &own] {
                reach(&at.join(format!("{name}.rs")), seen);
                reach(&at.join(name).join("mod.rs"), seen);
            }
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

/// The keys under `jobs:` in one workflow, at two spaces of indent.
fn jobs(workflow: &str) -> usize {
    let top = |l: &&str| l.split('#').next().unwrap_or_default().trim_end() != "jobs:";
    let lines = workflow.lines().skip_while(top).skip(1);
    let block = lines.take_while(|l| l.is_empty() || l.starts_with([' ', '#']));
    let keys = block.filter_map(|l| l.strip_prefix("  ")?.split('#').next());
    keys.filter(|k| !k.starts_with(' ') && k.trim_end().ends_with(':'))
        .count()
}

/// The value of `key` in `[profile.<name>]`, following `inherits` down to Cargo's own default for the built-in profiles.
fn profile_value(manifest: &str, name: &str, key: &str) -> String {
    let header = format!("[profile.{name}]");
    let lines = manifest.lines().map(str::trim).skip_while(|l| *l != header);
    let section: Vec<_> = lines.skip(1).take_while(|l| !l.starts_with('[')).collect();
    let get = |key: &str| {
        let pairs = section
            .iter()
            .filter_map(|l| l.split('#').next()?.split_once('='));
        let mut found = pairs.filter(|(k, _)| k.trim() == key);
        found
            .next()
            .map(|(_, v)| v.trim().trim_matches('"').to_string())
    };
    match (get(key), get("inherits"), name) {
        (Some(value), ..) => value,
        (None, Some(parent), _) => profile_value(manifest, &parent, key),
        (None, None, "dev" | "test") => "true".into(),
        _ => "false".into(),
    }
}

/// What grows a reused `rust/target`: debug info or incremental state in the local test profile, or incremental under sccache.
fn local_growth(manifest: &str, common: &str, pg: &str) -> Vec<String> {
    let chosen = common.lines().find(|l| l.contains("Local = $true;"));
    let Some(profile) = chosen.and_then(|l| l.split('\'').nth(1)) else {
        return vec!["no local test profile found in _common.ps1".into()];
    };
    let off = ["false", "0", "none"];
    let keys = ["debug", "incremental"].into_iter();
    let on = keys.filter(|k| !off.contains(&profile_value(manifest, profile, k).as_str()));
    let mut out: Vec<String> = on.map(|k| format!("profile {profile} has {k}")).collect();
    if !pg.contains("$env:CARGO_INCREMENTAL = '0'") || pg.contains("SCCACHE_ALLOW_INCREMENTAL") {
        out.push("pg.ps1 leaves incremental on under sccache".into());
    }
    out
}

/// The counts, and every `.rs` file under a crate's `tests/` that no program includes.
fn count(repo: &Path, packages: &[Value]) -> (Counts, Vec<PathBuf>) {
    let rust = repo.join("rust");
    let mut counts = Counts::new();
    let mut add =
        |what, at: &str, n: usize| *counts.entry((what, at.into())).or_default() += n as u64;
    let folder = |p: &Value| Path::new(text(&p["manifest_path"])).with_file_name("");
    let sources: Vec<(PathBuf, String)> = packages
        .iter()
        .flat_map(|p| files(&folder(p), "rs"))
        .map(|f| (f.clone(), read(&f)))
        .collect();
    let (mut reached, mut test_files) = (BTreeSet::new(), Vec::new());
    for package in packages {
        let name = text(&package["name"]);
        let folder = folder(package);
        for target in list(&package["targets"]) {
            let root = Path::new(text(&target["src_path"]));
            reach(root, &mut reached);
            match text(&target["kind"][0]) {
                "test" => add("programs", name, 1),
                // A program with modules is taken to have its tests in them.
                "bin" if target["test"] == true => {
                    let code = read(root);
                    let module = |l: &str| l.starts_with("mod ") && l.contains(';');
                    if !has_tests(&code) && !code.lines().any(module) {
                        add("untested program", text(&target["name"]), 1);
                    }
                }
                _ => {}
            }
        }
        let program = list(&package["targets"])
            .iter()
            .any(|t| t["kind"][0] == "test");
        let src = folder.join("src");
        let tested = |(f, s): &(PathBuf, String)| f.starts_with(&src) && has_tests(s);
        if ONE_PLACE.contains(&name) && program && sources.iter().any(tested) {
            add("tests in two places", name, 1);
        }
        for dev in dependencies(package, true) {
            if dev != name && built_on(dev, name, packages) {
                add("upward test use", &format!("{name} -> {dev}"), 1);
            }
        }
        for feature in package["features"].as_object().into_iter().flatten() {
            if !NOT_THE_PRODUCT.split_whitespace().any(|f| f == feature.0) {
                add("product feature", feature.0, 1);
            }
        }
        test_files.extend(files(&folder.join("tests"), "rs"));
    }
    // Another package's program may include the file by path.
    let orphans = test_files.into_iter();
    let orphans = orphans.filter(|f| !reached.contains(&normal(f))).collect();

    let manifest = read(&rust.join("Cargo.toml"));
    let tables = manifest
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("[profile."));
    let profiles: BTreeSet<_> = tables.filter_map(|t| t.split(['.', ']']).next()).collect();
    add("build profiles", "rust/Cargo.toml", profiles.len());
    let script = |name: &str| read(&rust.join("tools").join(name));
    for growth in local_growth(&manifest, &script("_common.ps1"), &script("pg.ps1")) {
        add("local target growth", &growth, 1);
    }
    for workflow in files(&repo.join(".github/workflows"), "yml yaml") {
        let found = jobs(&read(&workflow));
        if found == 0 {
            warn(&format!("no jobs counted in {}", workflow.display()));
        }
        add("CI jobs", ".github/workflows", found);
    }
    let scripts = files(&rust.join("tools"), "ps1 py sh js mjs");
    let lines: usize = scripts.iter().map(|f| read(f).lines().count()).sum();
    add("script kLOC", "rust/tools", lines.div_ceil(1000));
    (counts, orphans)
}

/// One line per count over its bound (`true`), and one per bound that can be lowered (`false`).
fn compare(counts: &Counts) -> Vec<(bool, String)> {
    let mut bounds = Counts::new();
    for row in TABLE.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (head, bound) = row.rsplit_once(' ').unwrap_or_default();
        match (head.split_once(" | "), bound.parse()) {
            (Some((what, at)), Ok(bound)) => drop(bounds.insert((what, at.into()), bound)),
            _ => warn(&format!("unreadable TABLE row: {row}")),
        }
    }
    let mut keys: BTreeSet<_> = bounds.keys().collect();
    keys.extend(counts.keys());
    let lines = keys.into_iter().filter_map(|key| {
        let count = counts.get(key).copied().unwrap_or(0);
        let row = bounds.get(key).copied();
        let bound = row.unwrap_or(u64::from(key.0 == "programs"));
        let over = count > bound;
        let line = format!("{}, {}: {count}, bound {bound}", key.0, key.1);
        (over || (row.is_some() && count < bound)).then_some((over, line))
    });
    lines.collect()
}

#[test]
fn cost_stays_within_its_bounds_and_every_test_file_runs() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let args = ["metadata", "--no-deps", "--format-version", "1"];
    let mut cargo = Command::new(env!("CARGO"));
    let output = cargo.args(args).current_dir(repo.join("rust")).output();
    let found = serde_json::from_slice::<Value>(&output.map(|o| o.stdout).unwrap_or_default());
    let packages = found.as_ref().map_or(&[][..], |m| list(&m["packages"]));
    if packages.is_empty() {
        return warn("cost bounds not counted: cargo metadata could not be read");
    }
    let (counts, orphans) = count(&repo, packages);
    for (over, line) in compare(&counts) {
        match over {
            true => warn(&format!("cost bound exceeded: {line}")),
            false => println!("cost bound can be lowered: {line}"),
        }
    }
    let fix = "add `#[path] mod` lines to a harness, or delete them";
    assert!(
        orphans.is_empty(),
        "test files that no program includes; {fix}: {orphans:#?}"
    );
}
