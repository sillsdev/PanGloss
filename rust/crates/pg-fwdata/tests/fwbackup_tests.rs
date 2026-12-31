//! Verifies `.fwbackup` imports preserve embedded project data and vernacular exemplars.

use std::io::Write;

fn fixture_fwdata() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fixture.fwdata")
}

fn write_backup(dir: &std::path::Path) -> std::path::PathBuf {
    let fwdata = std::fs::read(fixture_fwdata()).unwrap();
    write_backup_with_fwdata(dir, &fwdata)
}

fn write_backup_with_fwdata(dir: &std::path::Path, fwdata: &[u8]) -> std::path::PathBuf {
    let out = dir.join("Proj 1.fwbackup");
    let file = std::fs::File::create(&out).unwrap();
    let mut z = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    z.start_file("Proj 1.fwdata", opts).unwrap();
    z.write_all(fwdata).unwrap();
    z.start_file("WritingSystemStore/fx.ldml", opts).unwrap();
    z.write_all(br#"<ldml><identity><language type="fx"/></identity><characters><exemplarCharacters>[a-c{ch}]</exemplarCharacters></characters></ldml>"#).unwrap();
    z.start_file("BackupSettings/BackupSettings.xml", opts)
        .unwrap();
    z.write_all(b"<BackupSettings/>").unwrap();
    z.finish().unwrap();
    out
}

#[test]
fn fwbackup_imports_the_embedded_fwdata_and_exemplars() {
    let dir = tempfile::tempdir().unwrap();
    let backup = write_backup(dir.path());
    let (snapshot, _report) = pg_fwdata::import_file(&backup).unwrap();
    assert_eq!(snapshot.project.name, "Proj 1");
    // Same lexicon as importing the .fwdata directly.
    let (direct, _) = pg_fwdata::import_file(&fixture_fwdata()).unwrap();
    assert_eq!(snapshot.lexicon, direct.lexicon);
    // The fixture's default vernacular writing system is "fx", matching the LDML entry.
    assert_eq!(
        direct
            .project
            .vernacular_writing_systems
            .first()
            .map(String::as_str),
        Some("fx")
    );
    assert_eq!(
        snapshot.project.exemplar_characters,
        vec!["a", "b", "c", "ch"]
    );
}

#[test]
fn fwbackup_without_fwdata_entry_is_a_hard_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("empty.fwbackup");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&out).unwrap());
    z.start_file(
        "BackupSettings/BackupSettings.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    z.write_all(b"<BackupSettings/>").unwrap();
    z.finish().unwrap();
    let err = pg_fwdata::import_file(&out).unwrap_err();
    assert!(matches!(err, pg_fwdata::ImportError::Backup(_)));
}

#[test]
fn malformed_xample_cap_reaches_fwbackup_import_report() {
    let dir = tempfile::tempdir().unwrap();
    let source = std::fs::read_to_string(fixture_fwdata()).unwrap();
    let needle = "&lt;MaxPrefixes&gt;2&lt;/MaxPrefixes&gt;";
    assert!(
        source.contains(needle),
        "fixture text to replace must be present"
    );
    let variant = source.replacen(needle, "&lt;MaxPrefixes&gt;many&lt;/MaxPrefixes&gt;", 1);
    let backup = write_backup_with_fwdata(dir.path(), variant.as_bytes());
    let (snapshot, report) = pg_fwdata::import_file(&backup).unwrap();
    assert_eq!(
        snapshot.morphology.parser_parameters.xample.max_prefixes,
        None
    );
    let warning = report
        .warnings
        .iter()
        .find(|warning| warning.code == "fwdata.invalid-parser-parameter")
        .expect("invalid cap must be reported from a backup import");
    assert!(warning.message.contains("MaxPrefixes"));
    assert_eq!(
        report
            .warnings
            .iter()
            .filter(|warning| warning.code == "fwdata.invalid-parser-parameter")
            .count(),
        1
    );
}

#[test]
fn fwbackup_snapshot_provenance_matches_the_direct_fwdata_import() {
    let dir = tempfile::tempdir().unwrap();
    let backup = write_backup(dir.path());
    let (snapshot, _report) = pg_fwdata::import_file(&backup).unwrap();

    let (direct, _direct_report) = pg_fwdata::import_file(&fixture_fwdata()).unwrap();
    assert_eq!(snapshot.conversion_provenance, direct.conversion_provenance);
}

/// A `.fwdata` reads its writing systems' direction, font and name from the sibling `WritingSystemStore`; a tag with no LDML stays tag-only.
#[test]
fn fwdata_reads_writing_system_display_settings_from_the_sibling_store() {
    let dir = tempfile::tempdir().unwrap();
    let fwdata = std::fs::read_to_string(fixture_fwdata()).unwrap();
    let two_analysis = fwdata.replace(
        "<CurAnalysisWss>\n<Uni>en</Uni>",
        "<CurAnalysisWss>\n<Uni>en fr</Uni>",
    );
    assert_ne!(
        two_analysis, fwdata,
        "fixture no longer has CurAnalysisWss en"
    );
    let path = dir.path().join("Proj.fwdata");
    std::fs::write(&path, two_analysis).unwrap();
    let store = dir.path().join("WritingSystemStore");
    std::fs::create_dir(&store).unwrap();
    std::fs::write(
        store.join("fx.ldml"),
        r#"<ldml xmlns:sil="urn://www.sil.org/ldml/0.1"><identity><language type="fx"/></identity>
<layout><orientation><characterOrder>right-to-left</characterOrder></orientation></layout>
<special><sil:external-resources><sil:font name="Scheherazade New" types="default"/></sil:external-resources></special></ldml>"#,
    )
    .unwrap();
    std::fs::write(
        store.join("en.ldml"),
        r#"<ldml><layout><orientation><characterOrder>left-to-right</characterOrder></orientation></layout></ldml>"#,
    )
    .unwrap();
    let (snapshot, _) = pg_fwdata::import_file(&path).unwrap();
    assert_eq!(snapshot.project.analysis_writing_systems, ["en", "fr"]);
    let by_tag = |tag: &str| {
        snapshot
            .project
            .writing_systems
            .iter()
            .find(|ws| ws.tag == tag)
    };
    let fx = by_tag("fx").expect("fx has an LDML");
    assert_eq!(fx.direction, Some(pg_snapshot::Direction::Rtl));
    assert_eq!(fx.default_font.as_deref(), Some("Scheherazade New"));
    let en = by_tag("en").expect("en has an LDML");
    assert_eq!(en.direction, Some(pg_snapshot::Direction::Ltr));
    assert_eq!(en.default_font, None);
    assert!(
        by_tag("fr").is_none(),
        "fr has no LDML: no entry, nothing guessed"
    );
}

#[test]
fn missing_default_vernacular_ldml_warns_without_marking_store_unreadable() {
    let fwdata = std::fs::read(fixture_fwdata()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Proj.fwdata");
    std::fs::write(&path, &fwdata).unwrap();
    let expected_store = dir.path().join("WritingSystemStore").display().to_string();

    // Bare .fwdata: missing WritingSystemStore directory warns, preserves writing_systems_read = Some(true).
    let (bare_snap, bare_report) = pg_fwdata::import_file(&path).unwrap();
    assert_eq!(
        bare_snap.conversion_provenance.writing_systems_read,
        Some(true)
    );
    let bare_warns: Vec<_> = bare_report
        .warnings
        .iter()
        .filter(|w| w.code == "fwdata.missing-writing-system-ldml")
        .collect();
    assert_eq!(bare_warns.len(), 1, "{:?}", bare_report.warnings);
    assert!(
        bare_warns[0].message.contains("fx"),
        "{}",
        bare_warns[0].message
    );
    assert!(
        bare_warns[0].message.contains(&expected_store),
        "{}",
        bare_warns[0].message
    );
    assert!(
        bare_warns[0].message.contains("default word characters"),
        "{}",
        bare_warns[0].message
    );
    let subject = &bare_warns[0].subjects[0];
    assert_eq!(subject.class, pg_snapshot::FwClass::Project);
    assert_eq!(
        subject.status,
        pg_snapshot::FwSubjectStatus::ProjectSettings
    );
    assert_eq!(subject.field.as_deref(), Some("WritingSystemStore"));

    // Partial store (only analysis/case-different LDML present): still warns for exact tag `fx`.
    let store = dir.path().join("WritingSystemStore");
    std::fs::create_dir(&store).unwrap();
    std::fs::write(store.join("en.ldml"), "<ldml/>").unwrap();
    std::fs::write(store.join("FX.ldml"), "<ldml/>").unwrap();
    let (partial_snap, partial_report) = pg_fwdata::import_file(&path).unwrap();
    assert_eq!(
        partial_snap.conversion_provenance.writing_systems_read,
        Some(true)
    );
    assert_eq!(
        partial_report
            .warnings
            .iter()
            .filter(|w| w.code == "fwdata.missing-writing-system-ldml")
            .count(),
        1,
        "{:?}",
        partial_report.warnings
    );

    // Present exact `fx.ldml`: no missing-LDML warning.
    std::fs::write(
        store.join("fx.ldml"),
        "<ldml><characters><exemplarCharacters>[a-c]</exemplarCharacters></characters></ldml>",
    )
    .unwrap();
    let (present_snap, present_report) = pg_fwdata::import_file(&path).unwrap();
    assert_eq!(
        present_snap.conversion_provenance.writing_systems_read,
        Some(true)
    );
    assert!(
        !present_report
            .warnings
            .iter()
            .any(|w| w.code == "fwdata.missing-writing-system-ldml"),
        "{:?}",
        present_report.warnings
    );
}

#[test]
fn unreadable_store_does_not_double_warn_for_missing_ldml() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Proj.fwdata");
    std::fs::copy(fixture_fwdata(), &path).unwrap();
    // Place a regular file at WritingSystemStore so read_dir fails as unreadable.
    std::fs::write(dir.path().join("WritingSystemStore"), b"not a directory").unwrap();

    let (snapshot, report) = pg_fwdata::import_file(&path).unwrap();
    assert_eq!(
        snapshot.conversion_provenance.writing_systems_read,
        Some(false)
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == "fwdata.writing-system-store-unreadable"),
        "{:?}",
        report.warnings
    );
    assert!(
        !report
            .warnings
            .iter()
            .any(|w| w.code == "fwdata.missing-writing-system-ldml"),
        "unreadable store must not also emit missing-LDML warning: {:?}",
        report.warnings
    );
}

#[test]
fn fwbackup_without_default_vernacular_ldml_warns_naming_archive() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("no-ldml.fwbackup");
    let fwdata = std::fs::read(fixture_fwdata()).unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(&out).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    z.start_file("Proj 1.fwdata", opts).unwrap();
    z.write_all(&fwdata).unwrap();
    z.start_file("WritingSystemStore/en.ldml", opts).unwrap();
    z.write_all(b"<ldml/>").unwrap();
    z.finish().unwrap();

    let (snapshot, report) = pg_fwdata::import_file(&out).unwrap();
    assert_eq!(
        snapshot.conversion_provenance.writing_systems_read,
        Some(true)
    );
    let warns: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.code == "fwdata.missing-writing-system-ldml")
        .collect();
    assert_eq!(warns.len(), 1, "{:?}", report.warnings);
    assert!(warns[0].message.contains("fx"), "{}", warns[0].message);
    assert!(
        warns[0]
            .message
            .contains(&format!("{}:WritingSystemStore", out.display())),
        "{}",
        warns[0].message
    );
    assert!(
        warns[0].message.contains("default word characters"),
        "{}",
        warns[0].message
    );
}
