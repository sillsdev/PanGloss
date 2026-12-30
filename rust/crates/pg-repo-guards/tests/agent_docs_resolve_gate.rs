//! Every path an agent-facing document names must exist; AGENTS.md (formerly CLAUDE.md) accumulated four dead ones.
//! Rationale and the false-positive classes: docs/design/agent-doc-gates.md

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn agent_docs() -> Vec<PathBuf> {
    let mut out = vec![repo_root().join("AGENTS.md"), repo_root().join("CLAUDE.md")];
    let skills = repo_root().join(".claude/skills");
    for entry in fs::read_dir(&skills).expect("skills directory").flatten() {
        let candidate = entry.path().join("SKILL.md");
        if candidate.is_file() {
            out.push(candidate);
        }
    }
    out
}

/// Backticked tokens that look like filesystem paths; bare symbol names are deliberately excluded.
/// Why those exclusions and not others: docs/design/agent-doc-gates.md
fn path_claims(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else { break };
        let token = &after[..end];
        rest = &after[end + 1..];
        let looks_like_path = (token.contains('/') || token.contains('\\'))
            && !token.contains(' ')
            && !token.starts_with("http")
            && !token.starts_with('-')
            && token.len() > 3;
        // `a/b::c` is a Rust item path, not a filesystem one.
        if looks_like_path && !token.contains("::") {
            out.push(token.trim_end_matches(&['/', '\\'][..]).to_string());
        }
    }
    out
}

/// Only a token rooted here is unambiguously a repo path; without the allowlist, 20 false
/// positives against 4 real findings. The four shapes: docs/design/agent-doc-gates.md
const REPO_ROOTS: &[&str] = &[
    "rust/",
    "docs/",
    ".claude/",
    "conformance-staging/",
    "conformance/",
    "machine/",
    "samples/",
    "openspec/",
];

/// Absent by design in a fresh worktree: `pg.ps1` fetches `conformance/` but does not init `machine/` (the oracle's source), and `samples/` is gitignored corpus data (docs/design/conformance-suite.md).
const ABSENT_BY_DESIGN: &[&str] = &["machine/", "samples/"];

fn checkable(token: &str) -> bool {
    REPO_ROOTS.iter().any(|r| token.starts_with(r))
        && !ABSENT_BY_DESIGN.iter().any(|r| token.starts_with(r))
        && !token.contains(':')
        && !token.contains('*')
        && !token.contains('<')
        // An ellipsis, not a path: Win32 strips trailing dots, so checking one passes here and fails on Linux.
        && !token.contains("..")
}

fn dir_is_non_empty(path: &Path) -> bool {
    path.is_dir()
        && fs::read_dir(path)
            .ok()
            .and_then(|mut entries| entries.next())
            .is_some()
}

/// Resolves a path claim, or returns `None` to skip uninitialized `conformance/` outside CI.
fn resolve_path_claim(
    root: &Path,
    token: &str,
    conformance_override: Option<&Path>,
    in_ci: bool,
) -> Option<PathBuf> {
    let Some(rest) = token.strip_prefix("conformance/") else {
        return Some(root.join(token));
    };
    let local_suite = root.join("conformance");
    if dir_is_non_empty(&local_suite) {
        return Some(local_suite.join(rest));
    }
    if let Some(dir) = conformance_override.filter(|d| !d.as_os_str().is_empty() && d.is_dir()) {
        return Some(dir.join(rest));
    }
    in_ci.then(|| local_suite.join(rest))
}

#[test]
fn every_path_named_in_an_agent_doc_exists() {
    let root = repo_root();
    let conformance_override = std::env::var_os("HC_CONFORMANCE_SUITE").map(PathBuf::from);
    let in_ci = std::env::var_os("CI").is_some();
    let mut dead = Vec::new();
    for doc in agent_docs() {
        let text = fs::read_to_string(&doc).expect("read agent doc");
        for token in path_claims(&text) {
            if !checkable(&token) {
                continue;
            }
            let Some(resolved) =
                resolve_path_claim(&root, &token, conformance_override.as_deref(), in_ci)
            else {
                continue;
            };
            if !resolved.exists() {
                dead.push(format!("{}: `{token}`", doc.display()));
            }
        }
    }
    dead.sort();
    dead.dedup();
    assert!(
        dead.is_empty(),
        "agent-facing doc(s) name {} path(s) that do not exist. A reader told to open one of these \
         finds nothing, and a recipe built from one fails. Fix the path or delete the claim:\n  {}",
        dead.len(),
        dead.join("\n  ")
    );
}

#[test]
fn the_gate_can_actually_see_a_dead_path() {
    assert_eq!(
        path_claims("see `rust/tools/pg.ps1` and `docs/design/x.md`").len(),
        2
    );
    assert!(path_claims("the `Morpher` type").is_empty());
    assert!(path_claims("`pg_rules::morph::analyze`").is_empty());
    assert!(!checkable("C:\\Users\\x\\y.exe"));
    assert!(!checkable("conformance-staging/**"));
    assert!(checkable("rust/tools/pg.ps1"));
    assert!(
        checkable("conformance/PROTOCOL.md"),
        "the suite clone is a repo path"
    );
    assert!(
        !checkable("machine/src/SIL.Machine"),
        "the oracle's source is not checked out by pg.ps1"
    );
    // The four shapes that made the first version of this gate useless.
    assert!(
        !checkable("sillsdev/machine"),
        "a GitHub slug is not a path"
    );
    assert!(
        !checkable("perf/pr494-priority-union"),
        "a git branch is not a path"
    );
    assert!(!checkable("languages/bantu-verbal"), "suite-relative");
    assert!(!checkable("recipes/schema.json"), "skill-relative");
}

#[test]
fn conformance_paths_handle_uninitialized_submodule_override_and_ci() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("repo");
    let local_suite = root.join("conformance");
    let override_suite = tmp.path().join("override-suite");
    fs::create_dir_all(&local_suite).expect("create empty conformance dir");
    fs::create_dir_all(&override_suite).expect("create override suite dir");
    let override_protocol = override_suite.join("PROTOCOL.md");
    fs::write(&override_protocol, "protocol").expect("write override protocol");

    // Empty local `conformance/`, no override: skip locally, enforce on CI.
    assert_eq!(
        resolve_path_claim(&root, "conformance/PROTOCOL.md", None, false),
        None
    );
    assert_eq!(
        resolve_path_claim(&root, "conformance/PROTOCOL.md", None, true),
        Some(local_suite.join("PROTOCOL.md"))
    );

    // Valid HC_CONFORMANCE_SUITE override resolves when local `conformance/` is empty.
    assert_eq!(
        resolve_path_claim(
            &root,
            "conformance/PROTOCOL.md",
            Some(&override_suite),
            false
        ),
        Some(override_protocol.clone())
    );
    assert!(override_protocol.exists());

    // Invalid override falls back to local skip outside CI and strict enforcement on CI.
    let missing_override = tmp.path().join("does-not-exist");
    assert_eq!(
        resolve_path_claim(
            &root,
            "conformance/PROTOCOL.md",
            Some(&missing_override),
            false
        ),
        None
    );
    assert_eq!(
        resolve_path_claim(
            &root,
            "conformance/PROTOCOL.md",
            Some(&missing_override),
            true
        ),
        Some(local_suite.join("PROTOCOL.md"))
    );

    // Non-empty local `conformance/` is checked directly.
    fs::write(local_suite.join("README.md"), "readme").expect("populate local suite");
    assert_eq!(
        resolve_path_claim(
            &root,
            "conformance/PROTOCOL.md",
            Some(&override_suite),
            false
        ),
        Some(local_suite.join("PROTOCOL.md"))
    );

    // Non-conformance paths are always resolved against the repo root.
    assert_eq!(
        resolve_path_claim(&root, "rust/tools/pg.ps1", None, false),
        Some(root.join("rust/tools/pg.ps1"))
    );
}
