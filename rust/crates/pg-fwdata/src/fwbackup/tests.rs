use super::*;

const LDML: &str = r#"<?xml version="1.0"?><ldml><identity><language type="mgz"/></identity>
<characters><exemplarCharacters>[ABD-PR-WYabd-pr-wy\u0190\u0254{CH}{a\u0303}{ch}]</exemplarCharacters></characters></ldml>"#;

#[test]
fn exemplars_expand_ranges_escapes_and_braced_clusters() {
    let ex = exemplar_characters_from_ldml(LDML);
    assert!(ex.contains(&"a".to_string()));
    assert!(ex.contains(&"d".to_string()));
    assert!(ex.contains(&"e".to_string()), "range d-p includes e");
    assert!(ex.contains(&"p".to_string()));
    assert!(!ex.contains(&"q".to_string()), "q is outside every range");
    assert!(ex.contains(&"\u{0190}".to_string()));
    assert!(ex.contains(&"CH".to_string()));
    assert!(ex.contains(&"a\u{0303}".to_string()));
    assert!(!ex
        .iter()
        .any(|s| s.contains('{') || s.contains('}') || s.contains('[')));
}

#[test]
fn missing_characters_element_yields_empty() {
    assert!(exemplar_characters_from_ldml("<ldml/>").is_empty());
}

#[test]
fn nfd_is_applied() {
    let ex = exemplar_characters_from_ldml(
        "<ldml><characters><exemplarCharacters>[\u{00E9}]</exemplarCharacters></characters></ldml>",
    );
    assert_eq!(ex, vec!["e\u{0301}".to_string()]);
}

#[test]
fn limited_readers_accept_exact_cap_and_reject_oversized_entries() {
    use std::io::Cursor;

    let xml = br#"<languageproject><rt class="LangProject" guid="00000000-0000-0000-0000-000000000001" /></languageproject>"#;
    assert!(parse_limited_fwdata(
        Cursor::new(xml.as_slice()),
        "exact.fwdata",
        xml.len() as u64
    )
    .is_ok());
    let fw_err = parse_limited_fwdata(
        Cursor::new(xml.as_slice()),
        "bomb.fwdata",
        (xml.len() - 1) as u64,
    )
    .expect_err("oversized fwdata must fail");
    assert!(matches!(fw_err, ImportError::Backup(_)), "{fw_err}");
    assert!(fw_err.to_string().contains("bomb.fwdata"), "{fw_err}");

    let ldml = b"<ldml/>";
    assert_eq!(
        read_limited_string(
            Cursor::new(ldml.as_slice()),
            "exact.ldml",
            ldml.len() as u64
        )
        .unwrap(),
        "<ldml/>"
    );
    let ldml_err = read_limited_string(
        Cursor::new(ldml.as_slice()),
        "bomb.ldml",
        (ldml.len() - 1) as u64,
    )
    .expect_err("oversized ldml must fail");
    assert!(matches!(ldml_err, ImportError::Backup(_)), "{ldml_err}");
    assert!(ldml_err.to_string().contains("bomb.ldml"), "{ldml_err}");
}

#[test]
fn read_backup_rejects_oversized_fwdata_and_ldml_zip_entries() {
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let opts = zip::write::SimpleFileOptions::default();

    let fw_zip = dir.path().join("big-fwdata.fwbackup");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&fw_zip).unwrap());
        zip.start_file("demo.fwdata", opts).unwrap();
        zip.write_all(
            br#"<languageproject><rt class="LangProject" guid="00000000-0000-0000-0000-000000000001" /></languageproject>"#,
        )
        .unwrap();
        zip.finish().unwrap();
    }
    let err = read_backup_with_limits(&fw_zip, 32, MAX_LDML_BYTES, MAX_LDML_TOTAL_BYTES)
        .expect_err("oversized embedded fwdata must fail");
    assert!(matches!(err, ImportError::Backup(_)), "{err}");
    assert!(err.to_string().contains("demo.fwdata"), "{err}");

    let ldml_zip = dir.path().join("big-ldml.fwbackup");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&ldml_zip).unwrap());
        zip.start_file("WritingSystemStore/en.ldml", opts).unwrap();
        zip.write_all(LDML.as_bytes()).unwrap();
        zip.start_file("demo.fwdata", opts).unwrap();
        zip.write_all(
            br#"<languageproject><rt class="LangProject" guid="00000000-0000-0000-0000-000000000001" /></languageproject>"#,
        )
        .unwrap();
        zip.finish().unwrap();
    }
    let err = read_backup_with_limits(&ldml_zip, MAX_FWDATA_BYTES, 32, MAX_LDML_TOTAL_BYTES)
        .expect_err("oversized embedded ldml must fail");
    assert!(matches!(err, ImportError::Backup(_)), "{err}");
    assert!(err.to_string().contains("en.ldml"), "{err}");

    let total_ldml_zip = dir.path().join("many-ldml.fwbackup");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&total_ldml_zip).unwrap());
        zip.start_file("WritingSystemStore/en.ldml", opts).unwrap();
        zip.write_all(b"<ldml/>").unwrap();
        zip.start_file("WritingSystemStore/fr.ldml", opts).unwrap();
        zip.write_all(b"<ldml/>").unwrap();
        zip.start_file("demo.fwdata", opts).unwrap();
        zip.write_all(
            br#"<languageproject><rt class="LangProject" guid="00000000-0000-0000-0000-000000000001" /></languageproject>"#,
        )
        .unwrap();
        zip.finish().unwrap();
    }
    assert!(read_backup_with_limits(&total_ldml_zip, MAX_FWDATA_BYTES, 7, 14).is_ok());
    let err = read_backup_with_limits(&total_ldml_zip, MAX_FWDATA_BYTES, 7, 13)
        .expect_err("cumulative oversized ldml entries must fail");
    assert!(matches!(err, ImportError::Backup(_)), "{err}");
    assert!(err.to_string().contains("fr.ldml"), "{err}");
    assert!(
        err.to_string().contains("total LDML uncompressed size"),
        "{err}"
    );
}
