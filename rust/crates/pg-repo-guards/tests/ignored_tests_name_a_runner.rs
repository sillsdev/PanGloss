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

/// One attribute found by `attributes`: its tokens' identifiers and the string literals in it.
struct Attr {
    line: usize,
    idents: Vec<String>,
    strings: Vec<String>,
}

/// Every `#[...]` / `#![...]` attribute of `text`, skipping comments (so doc-comment mentions never count) and reading strings whole (so a `]` in a reason does not end the attribute). Handles `# [` with spaces.
fn attributes(text: &str) -> Vec<Attr> {
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let (mut i, mut line) = (0, 1);
    while i < c.len() {
        match c[i] {
            '\n' => {
                line += 1;
                i += 1;
            }
            '/' if c.get(i + 1) == Some(&'/') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if c.get(i + 1) == Some(&'*') => {
                let mut depth = 0;
                while i < c.len() {
                    if c[i] == '/' && c.get(i + 1) == Some(&'*') {
                        depth += 1;
                        i += 2;
                    } else if c[i] == '*' && c.get(i + 1) == Some(&'/') {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        if c[i] == '\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                }
            }
            '"' | 'r' if is_string_start(&c, i) => {
                let (_, next, nl) = read_string(&c, i);
                line += nl;
                i = next;
            }
            '#' => {
                let mut j = i + 1;
                while c.get(j).is_some_and(|x| x.is_whitespace()) {
                    j += 1;
                }
                if c.get(j) == Some(&'!') {
                    j += 1;
                    while c.get(j).is_some_and(|x| x.is_whitespace()) {
                        j += 1;
                    }
                }
                if c.get(j) != Some(&'[') {
                    i += 1;
                    continue;
                }
                let start_line = line;
                let mut attr = Attr {
                    line: start_line,
                    idents: Vec::new(),
                    strings: Vec::new(),
                };
                let mut depth = 0;
                while j < c.len() {
                    if is_string_start(&c, j) {
                        let (body, next, nl) = read_string(&c, j);
                        attr.strings.push(body);
                        line += nl;
                        j = next;
                        continue;
                    }
                    match c[j] {
                        '[' => depth += 1,
                        ']' => {
                            depth -= 1;
                            if depth == 0 {
                                j += 1;
                                break;
                            }
                        }
                        '\n' => line += 1,
                        x if x.is_alphabetic() || x == '_' => {
                            let st = j;
                            while c.get(j).is_some_and(|y| y.is_alphanumeric() || *y == '_') {
                                j += 1;
                            }
                            attr.idents.push(c[st..j].iter().collect());
                            continue;
                        }
                        _ => {}
                    }
                    j += 1;
                }
                out.push(attr);
                i = j;
            }
            _ => i += 1,
        }
    }
    out
}

fn is_string_start(c: &[char], i: usize) -> bool {
    if c[i] == '"' {
        return true;
    }
    if c[i] != 'r' || (i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_')) {
        return false;
    }
    let mut j = i + 1;
    while c.get(j) == Some(&'#') {
        j += 1;
    }
    c.get(j) == Some(&'"')
}

/// Reads the (raw or ordinary) string starting at `i`; returns its text with `\`-newline continuations joined, the index after it, and the newlines crossed.
fn read_string(c: &[char], i: usize) -> (String, usize, usize) {
    let mut j = i;
    let mut hashes = None;
    if c[j] == 'r' {
        j += 1;
        let mut n = 0;
        while c[j] == '#' {
            n += 1;
            j += 1;
        }
        hashes = Some(n);
    }
    j += 1;
    let (mut body, mut nl) = (String::new(), 0);
    while j < c.len() {
        match (c[j], hashes) {
            ('"', None) => return (body, j + 1, nl),
            ('"', Some(n)) if (1..=n).all(|k| c.get(j + k) == Some(&'#')) => {
                return (body, j + 1 + n, nl)
            }
            ('\\', None) if c.get(j + 1) == Some(&'\n') => {
                nl += 1;
                j += 2;
                while c.get(j).is_some_and(|x| x.is_whitespace()) {
                    if c[j] == '\n' {
                        nl += 1;
                    }
                    j += 1;
                }
            }
            ('\\', None) => {
                body.push(c.get(j + 1).copied().unwrap_or(' '));
                j += 2;
            }
            (x, _) => {
                if x == '\n' {
                    nl += 1;
                }
                body.push(x);
                j += 1;
            }
        }
    }
    (body, j, nl)
}

/// `#[ignore ...]`, or any `#[cfg_attr(..., ignore ...)]` naming `ignore`.
fn is_ignore(a: &Attr) -> bool {
    match a.idents.first().map(String::as_str) {
        Some("ignore") => true,
        Some("cfg_attr") => a.idents.iter().any(|x| x == "ignore"),
        _ => false,
    }
}

/// The `pg.ps1` modes (`ValidateSet`), so a runner naming `-Mode x` names a real one.
fn pg_modes() -> Vec<String> {
    let text = fs::read_to_string(repo_root().join("rust/tools/pg.ps1")).expect("pg.ps1");
    let set = text
        .lines()
        .find(|l| l.contains("ValidateSet('lock-refresh'"))
        .expect("pg.ps1 -Mode ValidateSet");
    set.split('\'')
        .skip(1)
        .step_by(2)
        .map(String::from)
        .collect()
}

/// Accepted: the reason says `runner: <command>` (a `pg.ps1 -Mode m` must name a real mode), or cites a tracker (`sillsdev/PanGloss#N`) for a test broken until that issue is fixed.
fn names_a_runner(reason: &str, modes: &[String]) -> bool {
    if let Some(rest) = reason.split("runner:").nth(1) {
        let rest = rest.trim();
        if !rest.is_empty() {
            return match rest.split("-Mode ").nth(1) {
                Some(m) if rest.contains("pg.ps1") => {
                    let m = m.split_whitespace().next().unwrap_or("");
                    modes.iter().any(|x| x == m)
                }
                _ => true,
            };
        }
    }
    reason.contains("sillsdev/PanGloss#")
}

/// The ignore attributes of `text` that name no runner, as (line, reason).
fn unrunnable_ignores(text: &str, modes: &[String]) -> Vec<(usize, String)> {
    attributes(text)
        .into_iter()
        .filter(is_ignore)
        .filter_map(|a| {
            let reason = a.strings.join(" ");
            (!names_a_runner(&reason, modes)).then_some((a.line, reason))
        })
        .collect()
}

#[test]
fn every_ignored_test_names_its_runner() {
    let modes = pg_modes();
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
            for (line, attr) in unrunnable_ignores(&text, &modes) {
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
    let m = pg_modes();
    let bad = |src: &str| !unrunnable_ignores(src, &m).is_empty();
    assert!(bad("#[ignore]\nfn a() {}"));
    assert!(bad("#[ignore = \"slow\"]\nfn a() {}"));
    assert!(bad("#[ignore = \"slow; runner:\"]\nfn a() {}"));
    assert!(!bad(
        "#[ignore = \"slow; runner: cargo test -- --ignored\"]"
    ));
    assert!(!bad("#[ignore = \"broken: sillsdev/PanGloss#608\"]"));
    // Other spellings of the attribute are still seen.
    assert!(bad("#[ ignore ]\nfn a() {}"));
    assert!(bad("# [ignore = \"slow\"]\nfn a() {}"));
    assert!(bad("#[cfg_attr(windows, ignore)]\nfn a() {}"));
    assert!(bad("#[cfg_attr(windows, ignore = \"slow\")]\nfn a() {}"));
    assert!(!bad("#[cfg_attr(windows, ignore = \"slow; runner: x\")]"));
    assert!(!bad("#[cfg_attr(windows, allow(dead_code))]\nfn a() {}"));
    // A `]` inside the reason does not end the attribute early.
    assert!(!bad("#[ignore = \"a [b] c; runner: cargo test\"]"));
    assert!(bad("#[ignore = \"a [b] c\"]"));
    assert!(!bad(
        "#[ignore = \"split \\\n   line; runner: cargo test\"]"
    ));
    assert!(!bad("#[ignore = r#\"raw \"q\" ]; runner: cargo test\"#]"));
    // Comments and doc mentions are not attributes.
    assert!(!bad("/// `#[ignore]`d\n// #[ignore]\nfn a() {}"));
    // A pg.ps1 runner must name a real mode.
    assert!(!bad(
        "#[ignore = \"x; runner: rust/tools/pg.ps1 -Mode corpus-test -Package p\"]"
    ));
    assert!(bad(
        "#[ignore = \"x; runner: rust/tools/pg.ps1 -Mode no-such-mode\"]"
    ));
}
