//! The files that build the engine and their digest, shared by `build.rs` and its source guard.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const TEST_FILE_RULES: &str = include_str!("engine-test-files.txt");

pub fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// `git hash-object` of `input`, with `args` choosing how it reads it.
fn hash_object(root: &Path, args: &[&str], input: &str) -> Option<String> {
    let mut child = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .arg("-C")
        .arg(root)
        .arg("hash-object")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let input = input.to_string();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output().ok()?;
    writer.join().ok()?.ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Whether a repository-relative path is test code by the rules in `engine-test-files.txt`.
pub fn is_test_file(path: &str) -> bool {
    let Some((_, inside)) = path
        .strip_prefix("rust/crates/")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    let mut parts: Vec<&str> = inside.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    let in_src = parts.first() == Some(&"src") && name.ends_with(".rs");
    TEST_FILE_RULES
        .lines()
        .filter_map(|line| line.split_once(' '))
        .any(|(kind, value)| match kind {
            "crate-dir" => parts.first() == Some(&value),
            "src-dir" => in_src && parts[1..].contains(&value),
            "src-name" => in_src && name == value,
            "src-suffix" => in_src && name.ends_with(value),
            _ => false,
        })
}

/// Whether a path can change the built engine; test code cannot, so editing a test never recompiles it.
pub fn builds_the_engine(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("rust/") else {
        return false;
    };
    match rest.split_once('/') {
        None => matches!(rest, "Cargo.toml" | "Cargo.lock" | "rust-toolchain.toml"),
        Some(("crates", inside)) => inside.contains('/') && !is_test_file(path),
        Some(_) => false,
    }
}

/// A file's `rerun-if-changed` path, relative to `pg-service` so two paths to one checkout print the same lines.
pub fn watch_path(path: &str) -> String {
    match path.strip_prefix("rust/crates/") {
        Some(inside) => format!("../{inside}"),
        None => format!("../../{}", path.trim_start_matches("rust/")),
    }
}

/// The tracked or new files that build the engine, sorted.
pub fn engine_files(root: &Path) -> Option<Vec<String>> {
    let listing = git(
        root,
        &["ls-files", "-z", "-co", "--exclude-standard", "--", "rust"],
    )?;
    let mut files: Vec<String> = listing
        .split('\0')
        .filter(|p| builds_the_engine(p) && root.join(p).is_file())
        .map(str::to_string)
        .collect();
    files.sort_unstable();
    Some(files)
}

/// A digest of each file's path and bytes, unmoved by a commit, a branch switch or a worktree move.
pub fn digest(root: &Path, files: &[String]) -> Option<String> {
    let paths: String = files.iter().map(|p| format!("{p}\n")).collect();
    let blobs = hash_object(root, &["--no-filters", "--stdin-paths"], &paths)?;
    let manifest: String = files
        .iter()
        .zip(blobs.lines())
        .map(|(path, blob)| format!("{path}\0{blob}\n"))
        .collect();
    hash_object(root, &["--stdin"], &manifest)
}
