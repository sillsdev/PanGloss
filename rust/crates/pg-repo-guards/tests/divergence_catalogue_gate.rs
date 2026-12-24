//! Divergence catalogue gate: self-describing entries under `docs/divergences/` need no shared index table.
//! See docs/design/agent-doc-gates.md.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn divergences_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/divergences")
}

/// Legacy `NNN-slug.md` or new `gh-<digits>-slug.md` entries only; README and `evidence/` carry no id.
fn entry_id(name: &str) -> Option<String> {
    if let Some((id, _)) = name.split_once('-') {
        if id.len() == 3 && id.chars().all(|c| c.is_ascii_digit()) {
            return Some(id.to_string());
        }
    }
    if let Some(rest) = name.strip_prefix("gh-") {
        if let Some((digits, _)) = rest.split_once('-') {
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                return Some(format!("gh-{digits}"));
            }
        }
    }
    None
}

fn entries() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(divergences_dir())
        .expect("docs/divergences exists")
        .flatten()
    {
        let path = entry.path();
        if !path.is_file() || path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if let Some(id) = entry_id(&name) {
            out.push((id, name));
        }
    }
    out.sort();
    out
}

#[test]
fn every_entry_id_is_unique() {
    let mut by_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, name) in entries() {
        by_id.entry(id).or_default().push(name);
    }
    let dupes: Vec<String> = by_id
        .iter()
        .filter(|(_, files)| files.len() > 1)
        .map(|(id, files)| format!("{id}: {}", files.join(", ")))
        .collect();
    assert!(
        dupes.is_empty(),
        "divergence entry ids must be unique. Rename, or move supporting material under \
         evidence/:\n  {}",
        dupes.join("\n  ")
    );
}

#[test]
fn every_entry_is_non_empty_and_starts_with_a_title() {
    let dir = divergences_dir();
    let mut bad = Vec::new();
    for (_, name) in entries() {
        let content = fs::read_to_string(dir.join(&name)).expect("entry is UTF-8 markdown");
        let first_line = content.lines().next().unwrap_or("");
        if content.trim().is_empty() || !first_line.starts_with("# ") {
            bad.push(format!("{name}: first line {first_line:?}"));
        }
    }
    assert!(
        bad.is_empty(),
        "every divergence entry file must be non-empty and start with a `# ` title heading:\n  {}",
        bad.join("\n  ")
    );
}

#[test]
fn the_gate_can_actually_see_entries() {
    let found = entries();
    assert!(
        found.len() >= 10,
        "read only {} entries out of docs/divergences — the naming convention changed and both \
         checks above would now pass vacuously",
        found.len()
    );
}
