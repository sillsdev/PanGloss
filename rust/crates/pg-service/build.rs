use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::process::Stdio;

fn git(root: &Path, args: &[&str]) -> Option<String> {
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

fn repository_root(manifest: &Path) -> Option<PathBuf> {
    let candidate = manifest.ancestors().nth(3)?.canonicalize().ok()?;
    if !candidate.join(".git").exists() {
        println!(
            "cargo:rerun-if-changed={}",
            candidate.join(".git").display()
        );
        return None;
    }
    let root = PathBuf::from(git(&candidate, &["rev-parse", "--show-toplevel"])?)
        .canonicalize()
        .ok()?;
    (root == candidate).then_some(root)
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

/// A digest of the path and bytes of every tracked or new rust source, so the id changes exactly when the engine's inputs do and never because of a commit, a branch switch or a worktree move.
fn source_digest(root: &Path) -> Option<String> {
    let listing = git(
        root,
        &["ls-files", "-z", "-co", "--exclude-standard", "--", "rust"],
    )?;
    let mut files: Vec<&str> = listing
        .split('\0')
        .filter(|p| !p.is_empty() && root.join(p).is_file())
        .collect();
    files.sort_unstable();
    for relative in &files {
        println!("cargo:rerun-if-changed={}", root.join(relative).display());
    }
    // A new source is reached only through an edit to a watched file (a `mod` line, a manifest), so no directory watch is needed; one would also see build output written beside the sources.
    let paths: String = files.iter().map(|p| format!("{p}\n")).collect();
    let blobs = hash_object(root, &["--no-filters", "--stdin-paths"], &paths)?;
    let manifest: String = files
        .iter()
        .zip(blobs.lines())
        .map(|(path, blob)| format!("{path}\0{blob}\n"))
        .collect();
    hash_object(root, &["--stdin"], &manifest)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let manifest = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR"),
    );
    let build_revision = repository_root(&manifest)
        .and_then(|root| source_digest(&root))
        .unwrap_or_else(|| "unknown".to_string());

    let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo sets CARGO_PKG_VERSION");
    let build_info = format!("pangloss/{version}+{build_revision}");
    println!("cargo:rustc-env=PANGLOSS_BUILD_REVISION={build_revision}");
    println!("cargo:rustc-env=PANGLOSS_BUILD_INFO={build_info}");
}
