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

#[test]
fn top_level_fwdata_matches_case_insensitively_and_rejects_backslash_nested() {
    assert!(is_top_level_fwdata("demo.fwdata"));
    assert!(is_top_level_fwdata("DEMO.FWDATA"));
    assert!(!is_top_level_fwdata("sub/demo.fwdata"));
    assert!(!is_top_level_fwdata("sub\\demo.FWDATA"));
}

#[test]
fn import_file_lean_observing_streams_skipped_pruned_and_raw_whitespace_with_identical_snapshot() {
    use std::io::Write;

    #[derive(Default)]
    struct Recorder {
        records: Vec<(String, Option<String>, Option<String>)>,
        events: Vec<String>,
    }

    impl crate::FwdataRtObserver for Recorder {
        fn begin_rt(&mut self, class: &str, guid: Option<&str>, owner_guid: Option<&str>) -> bool {
            self.records.push((
                class.to_string(),
                guid.map(str::to_string),
                owner_guid.map(str::to_string),
            ));
            matches!(class, "LexEntry" | "StTxtPara")
        }

        fn start_elem(&mut self, tag: &str, _attrs: &[(&str, &str)]) {
            self.events.push(format!("<{tag}>"));
        }

        fn empty_elem(&mut self, tag: &str, _attrs: &[(&str, &str)]) {
            self.events.push(format!("<{tag}/>"));
        }

        fn text(&mut self, text: &str) {
            self.events.push(format!("TEXT:{text:?}"));
        }

        fn end_elem(&mut self) {
            self.events.push("</elem>".to_string());
        }

        fn end_rt(&mut self) {
            self.events.push("</rt>".to_string());
        }
    }

    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-0000-0000-000000000001">
    <CitationForm><AUni ws="qaa">kato</AUni></CitationForm>
    <Comment><AStr ws="en"><Run ws="en">note</Run></AStr></Comment>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001" ownerguid="80000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa">  kato  </Run></Str></Contents>
  </rt>
</languageproject>
"#;
    let dir = tempfile::tempdir().unwrap();
    let fwdata_path = dir.path().join("demo.fwdata");
    std::fs::write(&fwdata_path, xml).unwrap();

    let (base_snap, base_report) = crate::import_file_lean(&fwdata_path).unwrap();
    let mut recorder = Recorder::default();
    let (obs_snap, obs_report) =
        crate::import_file_lean_observing(&fwdata_path, &mut recorder).unwrap();

    assert_eq!(base_snap.grammar_hash(), obs_snap.grammar_hash());
    assert_eq!(base_report.warnings, obs_report.warnings);
    assert!(recorder.records.iter().any(|(c, _, o)| {
        c == "StTxtPara" && o.as_deref() == Some("80000000-0000-0000-0000-000000000001")
    }));
    assert!(recorder.events.iter().any(|e| e == "<Comment>"));
    assert!(recorder.events.iter().any(|e| e == "TEXT:\"note\""));
    assert!(recorder.events.iter().any(|e| e == "TEXT:\"  kato  \""));

    let zip_path = dir.path().join("demo.fwbackup");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        zip.start_file("DEMO.FWDATA", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    let (zip_base_snap, _) = crate::import_file_lean(&zip_path).unwrap();
    let mut zip_recorder = Recorder::default();
    let (zip_snap, _) = crate::import_file_lean_observing(&zip_path, &mut zip_recorder).unwrap();
    assert_eq!(zip_snap.project.name, "DEMO");
    assert_eq!(zip_snap.grammar_hash(), zip_base_snap.grammar_hash());
    assert!(zip_recorder.events.iter().any(|e| e == "TEXT:\"  kato  \""));
}
