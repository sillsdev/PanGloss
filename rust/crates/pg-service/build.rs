use std::path::{Path, PathBuf};

#[path = "engine_inputs.rs"]
mod engine_inputs;

fn repository_root(manifest: &Path) -> Option<PathBuf> {
    let candidate = manifest.ancestors().nth(3)?.canonicalize().ok()?;
    if !candidate.join(".git").exists() {
        println!(
            "cargo:rerun-if-changed={}",
            candidate.join(".git").display()
        );
        return None;
    }
    let root = PathBuf::from(engine_inputs::git(
        &candidate,
        &["rev-parse", "--show-toplevel"],
    )?)
    .canonicalize()
    .ok()?;
    (root == candidate).then_some(root)
}

fn source_digest(root: &Path) -> Option<String> {
    let files = engine_inputs::engine_files(root)?;
    // A new source is reached only through an edit to a watched file (a `mod` line, a manifest), so no directory watch is needed; one would also see build output written beside the sources.
    for relative in &files {
        println!(
            "cargo:rerun-if-changed={}",
            engine_inputs::watch_path(relative)
        );
    }
    engine_inputs::digest(root, &files)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let manifest = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR"),
    );
    // Cargo says "release" for the release profile and "debug" for every other. Only a release hashes the sources: the fixed "unknown" of any other build spares the rebuild that a new digest would force on every crate above this one.
    let build_revision = std::env::var("PROFILE")
        .is_ok_and(|profile| profile == "release")
        .then(|| repository_root(&manifest).and_then(|root| source_digest(&root)))
        .flatten()
        .unwrap_or_else(|| "unknown".to_string());

    let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo sets CARGO_PKG_VERSION");
    let build_info = format!("pangloss/{version}+{build_revision}");
    println!("cargo:rustc-env=PANGLOSS_BUILD_REVISION={build_revision}");
    println!("cargo:rustc-env=PANGLOSS_BUILD_INFO={build_info}");
}
