//! The engine build id follows the engine's sources, not HEAD, in a linked worktree whose target came from another worktree's build, as a copied target does (#1185, #1230).

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

#[allow(dead_code)]
#[path = "../engine_inputs.rs"]
mod engine_inputs;

const BUILD_SCRIPT: &str = include_str!("../build.rs");
const ENGINE_INPUTS: &str = include_str!("../engine_inputs.rs");
const TEST_FILE_RULES: &str = include_str!("../engine-test-files.txt");
const TOOLCHAIN: &str = include_str!("../../../rust-toolchain.toml");
const MANIFEST: &str =
    "[package]\nname = \"fake\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[workspace]\n";
const MAIN: &str = "fn main() { println!(\"{}\", env!(\"PANGLOSS_BUILD_INFO\")); }\n";

fn run(dir: &Path, program: &str, args: &[&str]) -> Output {
    let mut command = Command::new(program);
    command.current_dir(dir).args(args);
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy().into_owned();
        let cargo_state = name.starts_with("CARGO_") && name != "CARGO_HOME";
        if cargo_state || name.starts_with("GIT_") {
            command.env_remove(&name);
        }
    }
    command
        .env("RUSTC_WRAPPER", "")
        .env("RUSTC_WORKSPACE_WRAPPER", "")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    let out = command.output().expect("the program starts");
    assert!(
        out.status.success(),
        "{program} {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut full = vec![
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "-c",
        "commit.gpgsign=false",
    ];
    full.extend_from_slice(args);
    String::from_utf8(run(dir, "git", &full).stdout)
        .unwrap()
        .trim()
        .to_string()
}

fn cargo(dir: &Path, args: &[&str]) -> Output {
    let program = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    run(dir, &program, args)
}

fn build_id(crate_dir: &Path) -> String {
    let out = cargo(crate_dir, &["run", "-q", "--offline", "--release"]);
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// Every file of the checkout except `.git` and the target gets an old mtime, as a copy of a tree can stamp tracked files.
fn stamp_old(dir: &Path, old: SystemTime) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name == ".git" || name == "target" {
            continue;
        }
        if path.is_dir() {
            stamp_old(&path, old);
        } else {
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
    }
}

fn assert_digest_id(id: &str) {
    let digest = id
        .strip_prefix("pangloss/0.0.0+")
        .unwrap_or_else(|| panic!("{id}"));
    assert!(
        digest.len() == 40 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "{id}"
    );
}

#[test]
fn the_build_id_follows_sources_not_commits_after_a_seeded_target_moves_into_a_new_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let crate_rel = Path::new("rust/crates/fake");
    let crate_in_repo = repo.join(crate_rel);
    std::fs::create_dir_all(crate_in_repo.join("src")).unwrap();
    std::fs::write(repo.join("rust/rust-toolchain.toml"), TOOLCHAIN).unwrap();
    std::fs::write(repo.join(".gitignore"), "target/\n").unwrap();
    std::fs::write(crate_in_repo.join("Cargo.toml"), MANIFEST).unwrap();
    std::fs::write(crate_in_repo.join("build.rs"), BUILD_SCRIPT).unwrap();
    std::fs::write(crate_in_repo.join("engine_inputs.rs"), ENGINE_INPUTS).unwrap();
    std::fs::write(crate_in_repo.join("engine-test-files.txt"), TEST_FILE_RULES).unwrap();
    std::fs::write(crate_in_repo.join("src/main.rs"), MAIN).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "base"]);

    // The first worktree builds once; its target is then taken out and its worktree moved aside.
    let work: PathBuf = tmp.path().join("wt/work");
    std::fs::create_dir_all(work.parent().unwrap()).unwrap();
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "seed",
            work.to_str().unwrap(),
        ],
    );
    let seed_id = build_id(&work.join(crate_rel));
    assert_digest_id(&seed_id);
    // The release id is the digest of the engine files and nothing else.
    let files = engine_inputs::engine_files(&work).expect("list engine files");
    let digest = engine_inputs::digest(&work, &files).expect("digest them");
    assert_eq!(seed_id, format!("pangloss/0.0.0+{digest}"));
    let dev = cargo(&work.join(crate_rel), &["run", "-q", "--offline"]);
    assert_eq!(
        String::from_utf8(dev.stdout).unwrap().trim(),
        "pangloss/0.0.0+unknown"
    );
    let stash = tmp.path().join("stash");
    std::fs::rename(work.join(crate_rel).join("target"), &stash).unwrap();
    let old = tmp.path().join("wt/seed-old");
    git(
        &repo,
        &[
            "worktree",
            "move",
            work.to_str().unwrap(),
            old.to_str().unwrap(),
        ],
    );

    // A new worktree at the same path, with a different gitdir, gets the first one's target and old source mtimes.
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            work.to_str().unwrap(),
        ],
    );
    let package = work.join(crate_rel);
    std::fs::rename(&stash, package.join("target")).unwrap();
    stamp_old(
        &work,
        SystemTime::now() - Duration::from_secs(10 * 24 * 3600),
    );

    git(&work, &["commit", "-q", "--allow-empty", "-m", "one"]);
    assert_eq!(build_id(&package), seed_id, "a commit alone leaves the id");

    let noop = cargo(&package, &["build", "--offline", "--release", "-v"]);
    let log = String::from_utf8_lossy(&noop.stderr);
    assert!(
        log.contains("Fresh fake"),
        "a no-op rebuild is fresh: {log}"
    );
    assert!(
        !log.contains("Compiling"),
        "a no-op rebuild compiles nothing: {log}"
    );

    // A commit that touches no rust source recompiles nothing and keeps the id.
    std::fs::write(work.join("notes.md"), "docs\n").unwrap();
    git(&work, &["add", "notes.md"]);
    git(&work, &["commit", "-q", "-m", "docs"]);
    let docs = cargo(&package, &["build", "--offline", "--release", "-v"]);
    let log = String::from_utf8_lossy(&docs.stderr);
    assert!(
        !log.contains("Compiling"),
        "a docs commit compiles nothing: {log}"
    );
    assert_eq!(build_id(&package), seed_id);

    // A test file in the crate is not an engine input.
    std::fs::create_dir_all(package.join("tests")).unwrap();
    std::fs::write(package.join("tests/t.rs"), "// a test\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "test"]);
    let tests = cargo(&package, &["build", "--offline", "--release", "-v"]);
    let log = String::from_utf8_lossy(&tests.stderr);
    assert!(
        !log.contains("Compiling"),
        "a test edit compiles nothing: {log}"
    );
    assert_eq!(build_id(&package), seed_id);

    // An uncommitted source edit changes the id, and so does committing no further change to it.
    std::fs::write(package.join("src/main.rs"), format!("{MAIN}// edited\n")).unwrap();
    let edited = build_id(&package);
    assert_digest_id(&edited);
    assert_ne!(edited, seed_id);
    git(&work, &["commit", "-qam", "edit"]);
    assert_eq!(build_id(&package), edited);
}
