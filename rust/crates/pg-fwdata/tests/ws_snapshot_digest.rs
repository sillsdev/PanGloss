//! The default vernacular writing system's sibling LDML exemplar set reaches the snapshot bytes, so a Motif parse cache keyed on the snapshot digest sees it.

fn fixture_fwdata() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fixture.fwdata")
}

fn ldml(exemplars: &str) -> String {
    format!(
        r#"<ldml><identity><language type="fx"/></identity><characters><exemplarCharacters>{exemplars}</exemplarCharacters></characters></ldml>"#
    )
}

/// Imports a fresh copy of the fixture project whose sibling store holds `files` and returns the snapshot bytes.
fn import_bytes(files: &[(&str, String)]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("Proj.fwdata");
    std::fs::copy(fixture_fwdata(), &project).unwrap();
    if !files.is_empty() {
        let store = dir.path().join("WritingSystemStore");
        std::fs::create_dir_all(&store).unwrap();
        for (name, text) in files {
            std::fs::write(store.join(name), text).unwrap();
        }
    }
    let (snapshot, _report) = pg_fwdata::import_file(&project).unwrap();
    snapshot.to_json()
}

#[test]
fn unchanged_reimport_is_byte_identical() {
    let files = [("fx.ldml", ldml("[a-c{ch}]"))];
    assert_eq!(import_bytes(&files), import_bytes(&files));
}

#[test]
fn each_exemplar_change_to_the_default_writing_system_changes_the_snapshot_bytes() {
    let base = import_bytes(&[("fx.ldml", ldml("[a-c{ch}]"))]);
    let variants = [
        ("a character added", ldml("[a-d{ch}]")),
        ("a character removed", ldml("[a-b{ch}]")),
        ("a cluster dropped", ldml("[a-c]")),
        ("a cluster added", ldml("[a-c{ch}{sh}]")),
        ("a decomposed character", ldml("[a-c{ch}{a\\u0303}]")),
    ];
    for (what, text) in variants {
        assert_ne!(base, import_bytes(&[("fx.ldml", text)]), "{what}");
    }
    assert_ne!(base, import_bytes(&[]), "the store removed");
}

#[test]
fn a_change_outside_the_exemplar_set_does_not_reach_the_snapshot() {
    let base = import_bytes(&[("fx.ldml", ldml("[a-c{ch}]"))]);
    let other_settings = ldml("[a-c{ch}]").replace(
        "</characters>",
        "</characters><collations><collation type=\"standard\"/></collations>",
    );
    assert_eq!(base, import_bytes(&[("fx.ldml", other_settings)]));
}
