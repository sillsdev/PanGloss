//! Regression lock, not a style check: fails if a future `AGENTS.md` edit (or `CLAUDE.md` delegation) drops the bare-Cargo prohibition or the pointer to `rust/tools/pg.ps1`, rather than letting the guidance silently revert. Reads only tracked markdown files, so it needs no private corpus.

use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn read_claude_effective(root: &Path) -> String {
    let claude_path = root.join("CLAUDE.md");
    let raw = std::fs::read_to_string(&claude_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", claude_path.display()));
    let trimmed = raw.trim();
    if let Some(target) = trimmed.strip_prefix('@') {
        let target_path = root.join(target);
        return std::fs::read_to_string(&target_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", target_path.display()));
    }
    raw
}

#[test]
fn agents_md_and_claude_md_mandate_the_managed_build_entry_point() {
    let root = repo_root();
    let agents_path = root.join("AGENTS.md");
    let agents_text = std::fs::read_to_string(&agents_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", agents_path.display()));
    let claude_text = read_claude_effective(&root);

    for (label, text) in [("AGENTS.md", &agents_text), ("CLAUDE.md", &claude_text)] {
        assert!(
            text.contains("rust/tools/pg.ps1"),
            "{label} must point agent workflows at rust/tools/pg.ps1, the managed build entry point"
        );

        // Checked individually, not just "cargo build" alone, so a rewrite keeping some but dropping others is still caught.
        for banned in ["cargo build", "cargo test", "cargo check", "cargo run"] {
            assert!(
                text.contains(banned),
                "{label} must still name `{banned}` among the prohibited bare Cargo invocations"
            );
        }

        let lower = text.to_ascii_lowercase();
        assert!(
            lower.contains("prohibit"),
            "{label} must state the bare-Cargo prohibition outright, not just mention pg.ps1 in passing"
        );
    }
}

/// The managed scripts must declare `PositionalBinding = $false`: PowerShell otherwise binds a stray cargo flag to whichever positional parameter is free instead of passing it through, silently discarding an argument that changes what runs. Text pin only — no real cargo invocation is run here.
#[test]
fn managed_build_scripts_refuse_positional_binding() {
    for script in ["pg.ps1", "build.ps1", "test.ps1"] {
        let path = repo_root().join("rust/tools").join(script);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let normalized = text.replace(' ', "");
        assert!(
            normalized.contains("[CmdletBinding(PositionalBinding=$false)]"),
            "{script} must declare [CmdletBinding(PositionalBinding = $false)] so an unrecognized \
             flag reaches cargo or fails loudly, instead of being absorbed as some other \
             parameter's value"
        );
    }
}
