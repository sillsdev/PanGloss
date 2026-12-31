//! Every serve op `pg-service` declares is named in the serve protocol.

use std::path::{Path, PathBuf};

fn op_names(dir: &Path, names: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("pg-service sources are readable") {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            op_names(&path, names);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).expect("source file is readable");
            names.extend(text.lines().filter_map(|line| {
                let rest = line.trim().strip_prefix("const NAME: &'static str = \"")?;
                rest.strip_suffix("\";").map(str::to_owned)
            }));
        }
    }
}

#[test]
fn every_serve_op_is_named_in_the_serve_protocol() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut names = Vec::new();
    op_names(&root.join("rust/crates/pg-service/src"), &mut names);
    assert!(!names.is_empty(), "found no `const NAME` op declarations");
    let protocol = std::fs::read_to_string(root.join("docs/formats/serve-protocol.md"))
        .expect("docs/formats/serve-protocol.md is readable");
    let missing: Vec<_> = names
        .iter()
        .filter(|n| {
            !protocol.contains(&format!("`{n}`")) && !protocol.contains(&format!("\"{n}\""))
        })
        .collect();
    assert!(
        missing.is_empty(),
        "serve ops absent from docs/formats/serve-protocol.md: {missing:?}"
    );
}
