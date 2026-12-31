use std::process::Command;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn two_text_fwdata() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <Texts>
      <objsur guid="10000000-0000-0000-0000-000000000001" t="o" />
      <objsur guid="10000000-0000-0000-0000-000000000002" t="o" />
    </Texts>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">kato</AUni></Form>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">One</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa">kato</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000001">
    <Analyses><objsur guid="70000000-0000-0000-0000-000000000001" t="r" /></Analyses>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000002">
    <Name><AUni ws="en">Two</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000002" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000002">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000002" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000002">
    <Contents><Str><Run ws="qaa">kato</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000002" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000002">
    <Analyses><objsur guid="70000000-0000-0000-0000-000000000001" t="r" /></Analyses>
  </rt>
</languageproject>
"#
}

#[test]
fn export_fwmd_refuses_single_file_for_multiple_texts_and_writes_dir_or_single() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("demo.fwdata");
    std::fs::write(&project, two_text_fwdata()).unwrap();

    // Multiple texts to a single file must be refused.
    let single_file = dir.path().join("all.fw.md");
    let refused = Command::new(BIN)
        .args([
            "export-fwmd",
            project.to_str().unwrap(),
            "--out",
            single_file.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    let err_doc: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(err_doc["code"], "bad_request");
    assert!(err_doc["message"]
        .as_str()
        .unwrap()
        .contains("cannot write 2 texts"));

    // Multiple texts to a directory writes one <guid>.fw.md per text.
    let out_dir = dir.path().join("exported");
    let ok_dir = Command::new(BIN)
        .args([
            "export-fwmd",
            project.to_str().unwrap(),
            "--out",
            out_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(ok_dir.status.success(), "{:?}", ok_dir);
    let doc: Value = serde_json::from_slice(&ok_dir.stdout).unwrap();
    assert_eq!(doc["schema"], "pangloss.export-fwmd");
    assert_eq!(doc["schemaVersion"], 1);
    assert_eq!(doc["texts"].as_array().unwrap().len(), 2);
    assert!(out_dir
        .join("10000000-0000-0000-0000-000000000001.fw.md")
        .is_file());
    assert!(out_dir
        .join("10000000-0000-0000-0000-000000000002.fw.md")
        .is_file());

    // Single text filtered via --text writes cleanly to a single file.
    let one_file = dir.path().join("one.fw.md");
    let ok_one = Command::new(BIN)
        .args([
            "export-fwmd",
            project.to_str().unwrap(),
            "--text",
            "10000000-0000-0000-0000-000000000001",
            "--out",
            one_file.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(ok_one.status.success(), "{:?}", ok_one);
    let written = std::fs::read_to_string(&one_file).unwrap();
    assert!(written.contains("# One"));
    assert!(written.contains("\\tx-qaa  kato"));
    assert!(written.contains("\\ap  none"));

    // Unsafe path-traversal --text guid is refused as a usage error (exit 2).
    let bad_guid = Command::new(BIN)
        .args([
            "export-fwmd",
            project.to_str().unwrap(),
            "--text",
            "../../x",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_guid.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_guid.stderr).contains("invalid --text guid"));

    // Non-JSON mode warns on stderr for missing requested text GUIDs.
    let warn_missing = Command::new(BIN)
        .args([
            "export-fwmd",
            project.to_str().unwrap(),
            "--text",
            "99999999-0000-0000-0000-000000000009",
        ])
        .output()
        .unwrap();
    assert!(warn_missing.status.success());
    assert!(String::from_utf8_lossy(&warn_missing.stderr).contains("warning: missing text"));
}

#[test]
fn export_fwmd_parse_missing_single_pass_matches_fwdata_and_fwbackup() {
    use std::io::Write;

    let xml = include_str!("../../pg-fwdata/tests/data/word-translation.fwdata").replace(
        "</languageproject>",
        r#"
  <rt class="Text" guid="10000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">SinglePass</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa-x-demo">  klyb  </Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000001">
    <BeginOffset val="2" />
    <EndOffset val="6" />
  </rt>
</languageproject>"#,
    );
    let dir = tempfile::tempdir().unwrap();
    let fwdata = dir.path().join("demo.fwdata");
    std::fs::write(&fwdata, &xml).unwrap();
    let fwbackup = dir.path().join("demo.fwbackup");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&fwbackup).unwrap());
        zip.start_file("demo.fwdata", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    let run = |path: &std::path::Path| -> Value {
        let out = Command::new(BIN)
            .args([
                "export-fwmd",
                path.to_str().unwrap(),
                "--parse-missing",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };

    let from_fwdata = run(&fwdata);
    let from_fwbackup = run(&fwbackup);
    assert_eq!(from_fwdata, from_fwbackup);
    let md = from_fwdata["texts"][0]["markdown"].as_str().unwrap();
    assert!(md.contains("\\tx-qaa-x-demo  klyb"), "{md}");
    assert!(md.contains("\\ap  parser"), "{md}");
    assert!(
        md.contains("\\am  c28be5c4-114a-546c-96c7-12f25d01730e"),
        "{md}"
    );
    assert!(
        md.contains("database%3ddemo%26tool%3dinterlinearEdit"),
        "{md}"
    );
}

#[test]
fn observing_single_pass_matches_two_pass_and_preserves_escaped_and_nbsp_whitespace() {
    struct Sink(pg_fwmd::GraphBuilder);

    impl pg_fwdata::FwdataRtObserver for Sink {
        fn begin_rt(&mut self, class: &str, guid: Option<&str>, owner_guid: Option<&str>) -> bool {
            self.0.begin_rt(class, guid, owner_guid)
        }
        fn start_elem(&mut self, tag: &str, attrs: &[(&str, &str)]) {
            self.0.start_elem(tag, attrs);
        }
        fn empty_elem(&mut self, tag: &str, attrs: &[(&str, &str)]) {
            self.0.empty_elem(tag, attrs);
        }
        fn text(&mut self, text: &str) {
            self.0.text(text);
        }
        fn end_elem(&mut self) {
            self.0.end_elem();
        }
        fn end_rt(&mut self) {
            self.0.end_rt();
        }
    }

    let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
<languageproject version=\"7000072\">\n\
  <rt class=\"LangProject\" guid=\"00000000-0000-0000-0000-000000000001\">\n\
    <CurVernWss><Uni>qaa</Uni></CurVernWss>\n\
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>\n\
    <Texts><objsur guid=\"10000000-0000-0000-0000-000000000001\" t=\"o\" /></Texts>\n\
  </rt>\n\
  <rt class=\"LexEntry\" guid=\"21000000-0000-0000-0000-000000000001\">\n\
    <CitationForm><AUni ws=\"qaa\">  &#x20;esc&#x09;  </AUni></CitationForm>\n\
    <MorphoSyntaxAnalyses><objsur guid=\"40000000-0000-0000-0000-000000000001\" t=\"o\" /></MorphoSyntaxAnalyses>\n\
    <Senses><objsur guid=\"50000000-0000-0000-0000-000000000001\" t=\"o\" /></Senses>\n\
  </rt>\n\
  <rt class=\"LexEntry\" guid=\"21000000-0000-0000-0000-000000000002\">\n\
    <CitationForm><AUni ws=\"qaa\">\u{00A0}nbsp\u{00A0}</AUni></CitationForm>\n\
    <MorphoSyntaxAnalyses><objsur guid=\"40000000-0000-0000-0000-000000000002\" t=\"o\" /></MorphoSyntaxAnalyses>\n\
    <Senses><objsur guid=\"50000000-0000-0000-0000-000000000002\" t=\"o\" /></Senses>\n\
  </rt>\n\
  <rt class=\"MoStemMsa\" guid=\"40000000-0000-0000-0000-000000000001\" ownerguid=\"21000000-0000-0000-0000-000000000001\" />\n\
  <rt class=\"MoStemMsa\" guid=\"40000000-0000-0000-0000-000000000002\" ownerguid=\"21000000-0000-0000-0000-000000000002\" />\n\
  <rt class=\"LexSense\" guid=\"50000000-0000-0000-0000-000000000001\" ownerguid=\"21000000-0000-0000-0000-000000000001\">\n\
    <Gloss><AUni ws=\"en\">&#x20;one&#x20;</AUni></Gloss>\n\
  </rt>\n\
  <rt class=\"LexSense\" guid=\"50000000-0000-0000-0000-000000000002\" ownerguid=\"21000000-0000-0000-0000-000000000002\">\n\
    <Gloss><AUni ws=\"en\">\u{00A0}two\u{00A0}</AUni></Gloss>\n\
  </rt>\n\
  <rt class=\"Text\" guid=\"10000000-0000-0000-0000-000000000001\">\n\
    <Name><AUni ws=\"en\">WsParity</AUni></Name>\n\
    <Contents><objsur guid=\"80000000-0000-0000-0000-000000000001\" t=\"o\" /></Contents>\n\
  </rt>\n\
  <rt class=\"StText\" guid=\"80000000-0000-0000-0000-000000000001\">\n\
    <Paragraphs><objsur guid=\"81000000-0000-0000-0000-000000000001\" t=\"o\" /></Paragraphs>\n\
  </rt>\n\
  <rt class=\"StTxtPara\" guid=\"81000000-0000-0000-0000-000000000001\">\n\
    <Contents><Str><Run ws=\"qaa\">  kato  </Run></Str></Contents>\n\
    <Segments><objsur guid=\"82000000-0000-0000-0000-000000000001\" t=\"o\" /></Segments>\n\
  </rt>\n\
  <rt class=\"Segment\" guid=\"82000000-0000-0000-0000-000000000001\">\n\
    <BeginOffset val=\"2\" />\n\
    <EndOffset val=\"6\" />\n\
  </rt>\n\
</languageproject>\n";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("parity.fwdata");
    std::fs::write(&path, xml).unwrap();

    let (base_snap, base_report) = pg_fwdata::import_file_lean(&path).unwrap();
    let mut sink = Sink(pg_fwmd::GraphBuilder::new());
    let (obs_snap, obs_report) = pg_fwdata::import_file_lean_observing(&path, &mut sink).unwrap();

    assert_eq!(base_snap.grammar_hash(), obs_snap.grammar_hash());
    assert_eq!(base_report.warnings, obs_report.warnings);
    let sense_glosses = |snap: &pg_snapshot::Snapshot| -> Vec<String> {
        snap.lexicon
            .entries
            .iter()
            .flat_map(|e| e.senses.iter())
            .flat_map(|s| s.gloss.iter())
            .map(|f| f.form.clone())
            .collect()
    };
    assert_eq!(
        sense_glosses(&base_snap),
        vec![" one ", "\u{00A0}two\u{00A0}"]
    );
    assert_eq!(sense_glosses(&obs_snap), sense_glosses(&base_snap));

    let opts = pg_fwmd::ExportOptions::default();
    let two_pass = pg_fwmd::export_texts_from_path(&path, &opts, None).unwrap();
    let single_pass =
        pg_fwmd::export_texts_from_builder(sink.0, &opts, Some(obs_snap.project.name), None)
            .unwrap();
    assert_eq!(single_pass, two_pass);
}

#[test]
fn export_fwmd_parse_missing_preserves_compile_error_json() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loss.fwdata");
    std::fs::write(
        &path,
        include_str!("../../pg-fwdata/tests/data/fixture.fwdata"),
    )
    .unwrap();
    let out = Command::new(BIN)
        .args([
            "export-fwmd",
            path.to_str().unwrap(),
            "--parse-missing",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["schema"], "pangloss.error");
    assert_eq!(doc["code"], "grammar_load_failed");
    assert_eq!(doc["detail"]["schema"], "pangloss.compile-error");
    assert_eq!(doc["detail"]["status"], "compile_error");
}

fn guide_and_issues_fwdata() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-4000-8000-000000000050">
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
  </rt>
  <rt class="PartOfSpeech" guid="00000000-0000-4000-8000-000000000003">
    <Name><AUni ws="en">Verb</AUni></Name>
  </rt>
  <rt class="CmPossibilityList" guid="10000000-0000-4000-8000-000000000001">
    <Name><AUni ws="en">Grammar Guide</AUni></Name>
    <Possibilities>
      <objsur guid="10000000-0000-4000-8000-000000000010" t="o" />
    </Possibilities>
  </rt>
  <rt class="CmPossibility" guid="10000000-0000-4000-8000-000000000010">
    <Abbreviation><AUni ws="en">GDR-1</AUni></Abbreviation>
    <Name><AUni ws="en">1. Orthography</AUni></Name>
    <Description><AUni ws="en">Alphabet notes</AUni></Description>
    <Discussion><objsur guid="20000000-0000-4000-8000-000000000001" t="o" /></Discussion>
    <SubPossibilities>
      <objsur guid="10000000-0000-4000-8000-000000000011" t="o" />
      <objsur guid="10000000-0000-4000-8000-000000000099" t="o" />
    </SubPossibilities>
  </rt>
  <rt class="CmPossibility" guid="10000000-0000-4000-8000-000000000011">
    <Abbreviation><AUni ws="en">GDR-2</AUni></Abbreviation>
    <Name><AUni ws="en">Digraphs</AUni></Name>
  </rt>
  <rt class="StText" guid="20000000-0000-4000-8000-000000000001">
    <Paragraphs>
      <objsur guid="20000000-0000-4000-8000-000000000002" t="o" />
    </Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="20000000-0000-4000-8000-000000000002">
    <StyleRules><Prop namedStyle="Normal" /></StyleRules>
    <Contents>
      <Str>
        <Run ws="en">See </Run>
        <Run ws="en" externalLink="silfw://localhost/link?database%3ddemo%26tool%3dlexiconEdit%26guid%3d00000000-0000-4000-8000-000000000003%26tag%3d">Verb</Run>
        <Run ws="en"> and </Run>
        <Run ws="en" externalLink="silfw://localhost/link?database=demo&amp;tool=lexiconEdit&amp;guid=99999999-9999-4000-8000-999999999999">Missing</Run>
      </Str>
    </Contents>
  </rt>
  <rt class="RnResearchNbk" guid="30000000-0000-4000-8000-000000000001">
    <Records>
      <objsur guid="30000000-0000-4000-8000-000000000010" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000011" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000012" t="o" />
    </Records>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000010">
    <Title><Str><Run ws="en">Root epic</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">1</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">88888888-8888-4000-8000-888888888888</Run></Str></Custom>
    <Custom name="MotifIssuePos"><Str><Run ws="en">10</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000011">
    <Title><Str><Run ws="en">Closed task</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">2</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">done</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000012">
    <Title><Str><Run ws="en">Open child</Run></Str></Title>
    <Description><objsur guid="20000000-0000-4000-8000-000000000001" t="o" /></Description>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">3</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">{30000000-0000-4000-8000-000000000010}</Run></Str></Custom>
    <Custom name="MotifIssuePos"><Str><Run ws="en">20</Run></Str></Custom>
  </rt>
</languageproject>"#
}

#[test]
fn export_fwmd_project_guide_issues_links_deterministic_and_reports_dangling() {
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let fwdata = dir.path().join("demo.fwdata");
    std::fs::write(&fwdata, guide_and_issues_fwdata()).unwrap();

    let fwbackup = dir.path().join("demo.fwbackup");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&fwbackup).unwrap());
        zip.start_file("demo.fwdata", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(guide_and_issues_fwdata().as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    let out_a = dir.path().join("out-a");
    let out_b = dir.path().join("out-b");
    let run_project = |project: &std::path::Path, out: &std::path::Path| -> Value {
        let res = Command::new(BIN)
            .args([
                "export-fwmd",
                project.to_str().unwrap(),
                "--kind",
                "project",
                "--out",
                out.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert!(res.status.success(), "{res:?}");
        serde_json::from_slice(&res.stdout).unwrap()
    };

    let doc_a = run_project(&fwdata, &out_a);
    let doc_b = run_project(&fwbackup, &out_b);
    assert_eq!(doc_a["schema"], "pangloss.export-fwmd");
    assert_eq!(doc_a["schemaVersion"], 1);
    assert_eq!(doc_a["kind"], "project");
    assert_eq!(doc_a["guide"].as_array().unwrap().len(), 2);
    assert_eq!(doc_a["issues"].as_array().unwrap().len(), 2);
    assert_eq!(doc_a["links"], doc_b["links"]);
    assert_eq!(doc_a["danglingLinks"], doc_b["danglingLinks"]);

    // Every exported file across guide, issues, and links.json matches byte for byte.
    let expected_files = [
        "guide/10000000-0000-4000-8000-000000000010.fw.md",
        "guide/10000000-0000-4000-8000-000000000011.fw.md",
        "issues/30000000-0000-4000-8000-000000000010.fw.md",
        "issues/30000000-0000-4000-8000-000000000012.fw.md",
        "links.json",
    ];
    for rel in expected_files {
        let bytes_a = std::fs::read(out_a.join(rel)).unwrap();
        let bytes_b = std::fs::read(out_b.join(rel)).unwrap();
        assert_eq!(bytes_a, bytes_b, "{rel} differed between exports");
        if rel.ends_with(".fw.md") {
            let md = String::from_utf8(bytes_a).unwrap();
            let errs = pg_fwmd::export::validate_fwmd_document(&md);
            assert!(errs.is_empty(), "{rel} failed validation: {errs:?}");
        }
    }
    assert!(!out_a
        .join("issues/30000000-0000-4000-8000-000000000011.fw.md")
        .exists());

    // links.json includes both authored and derived links plus all dangling targets.
    let raw_links = std::fs::read_to_string(out_a.join("links.json")).unwrap();
    let links_doc: Value = serde_json::from_str(&raw_links).unwrap();
    assert_eq!(links_doc["schema"], "pangloss.export-fwmd");
    assert_eq!(links_doc["schemaVersion"], 1);
    assert_eq!(links_doc["kind"], "links");
    let typed_links: Vec<pg_fwmd::export::LinkEntry> =
        serde_json::from_value(links_doc["links"].clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&typed_links).unwrap(),
        links_doc["links"]
    );
    let links = links_doc["links"].as_array().unwrap();
    assert!(links.iter().any(|l| {
        l["kind"] == "silfw"
            && l["origin"] == "authored"
            && l["resolved"] == true
            && l["to"] == "00000000-0000-4000-8000-000000000003"
    }));
    let dangling = links_doc["danglingLinks"].as_array().unwrap();
    assert!(dangling.iter().any(|l| {
        l["kind"] == "silfw"
            && l["origin"] == "authored"
            && l["to"] == "99999999-9999-4000-8000-999999999999"
    }));
    assert!(dangling.iter().any(|l| {
        l["kind"] == "guide-child"
            && l["origin"] == "derived"
            && l["to"] == "10000000-0000-4000-8000-000000000099"
    }));
    assert!(dangling.iter().any(|l| {
        l["kind"] == "issue-parent"
            && l["origin"] == "derived"
            && l["to"] == "88888888-8888-4000-8000-888888888888"
    }));

    // --kind links to a file matches links.json byte for byte.
    let links_file = dir.path().join("only-links.json");
    let only_links = Command::new(BIN)
        .args([
            "export-fwmd",
            fwdata.to_str().unwrap(),
            "--kind",
            "links",
            "--out",
            links_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(only_links.status.success(), "{only_links:?}");
    assert_eq!(
        std::fs::read(&links_file).unwrap(),
        std::fs::read(out_a.join("links.json")).unwrap()
    );
    assert!(String::from_utf8_lossy(&only_links.stderr).contains("warning: dangling"));

    // --kind guide and --kind issues write matching markdown documents.
    let guide_stdout = Command::new(BIN)
        .args(["export-fwmd", fwdata.to_str().unwrap(), "--kind", "guide"])
        .output()
        .unwrap();
    assert!(guide_stdout.status.success());
    let guide_text = String::from_utf8(guide_stdout.stdout).unwrap();
    assert!(guide_text.contains("GDR-1"));
    assert!(guide_text.contains("GDR-2"));

    let issues_stdout = Command::new(BIN)
        .args(["export-fwmd", fwdata.to_str().unwrap(), "--kind", "issues"])
        .output()
        .unwrap();
    assert!(issues_stdout.status.success());
    let issues_text = String::from_utf8(issues_stdout.stdout).unwrap();
    assert!(issues_text.contains("BI-1"));
    assert!(issues_text.contains("BI-3"));
    assert!(!issues_text.contains("BI-2"));
}

#[test]
fn export_fwmd_refuses_incompatible_flags_and_single_file_for_project() {
    let dir = tempfile::tempdir().unwrap();
    let fwdata = dir.path().join("demo.fwdata");
    std::fs::write(&fwdata, guide_and_issues_fwdata()).unwrap();

    let text_with_guide = Command::new(BIN)
        .args([
            "export-fwmd",
            fwdata.to_str().unwrap(),
            "--kind",
            "guide",
            "--text",
            "10000000-0000-4000-8000-000000000010",
        ])
        .output()
        .unwrap();
    assert_eq!(text_with_guide.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&text_with_guide.stderr)
        .contains("--text applies only to --kind texts"));

    let parse_missing_with_issues = Command::new(BIN)
        .args([
            "export-fwmd",
            fwdata.to_str().unwrap(),
            "--kind",
            "issues",
            "--parse-missing",
        ])
        .output()
        .unwrap();
    assert_eq!(parse_missing_with_issues.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&parse_missing_with_issues.stderr)
        .contains("--parse-missing applies only to --kind texts"));

    let project_file = dir.path().join("bundle.fw.md");
    let refused_project_file = Command::new(BIN)
        .args([
            "export-fwmd",
            fwdata.to_str().unwrap(),
            "--kind",
            "project",
            "--out",
            project_file.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(refused_project_file.status.code(), Some(1));
    let err_doc: Value = serde_json::from_slice(&refused_project_file.stdout).unwrap();
    assert_eq!(err_doc["code"], "bad_request");

    let guide_file = dir.path().join("guide.fw.md");
    let refused_guide_file = Command::new(BIN)
        .args([
            "export-fwmd",
            fwdata.to_str().unwrap(),
            "--kind",
            "guide",
            "--out",
            guide_file.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(refused_guide_file.status.code(), Some(1));
    let guide_err: Value = serde_json::from_slice(&refused_guide_file.stdout).unwrap();
    assert_eq!(guide_err["code"], "bad_request");
    assert!(guide_err["message"]
        .as_str()
        .unwrap()
        .contains("cannot write 2 guide documents"));
}

fn full_project_with_texts_fwdata() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-4000-8000-000000000050">
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <Texts><objsur guid="10000000-0000-4000-8000-000000000030" t="o" /></Texts>
  </rt>
  <rt class="PartOfSpeech" guid="20000000-0000-4000-8000-000000000001">
    <Abbreviation><AUni ws="en">N</AUni></Abbreviation>
  </rt>
  <rt class="MoMorphType" guid="d7f713e8-e8cf-11d3-9764-00c04f186933">
    <Name><AUni ws="en">stem</AUni></Name>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-4000-8000-000000000001">
    <CitationForm><AUni ws="qaa">kato</AUni></CitationForm>
    <LexemeForm><objsur guid="30000000-0000-4000-8000-000000000001" t="o" /></LexemeForm>
    <MorphoSyntaxAnalyses><objsur guid="40000000-0000-4000-8000-000000000001" t="o" /></MorphoSyntaxAnalyses>
    <Senses><objsur guid="50000000-0000-4000-8000-000000000001" t="o" /></Senses>
  </rt>
  <rt class="MoStemAllomorph" guid="30000000-0000-4000-8000-000000000001" ownerguid="21000000-0000-4000-8000-000000000001">
    <Form><AUni ws="qaa">kato</AUni></Form>
    <MorphType><objsur guid="d7f713e8-e8cf-11d3-9764-00c04f186933" t="r" /></MorphType>
  </rt>
  <rt class="MoStemMsa" guid="40000000-0000-4000-8000-000000000001" ownerguid="21000000-0000-4000-8000-000000000001">
    <PartOfSpeech><objsur guid="20000000-0000-4000-8000-000000000001" t="r" /></PartOfSpeech>
  </rt>
  <rt class="LexSense" guid="50000000-0000-4000-8000-000000000001" ownerguid="21000000-0000-4000-8000-000000000001">
    <Gloss><AUni ws="en">cat</AUni></Gloss>
    <MorphoSyntaxAnalysis><objsur guid="40000000-0000-4000-8000-000000000001" t="r" /></MorphoSyntaxAnalysis>
  </rt>
  <rt class="CmPossibilityList" guid="10000000-0000-4000-8000-000000000001">
    <Name><AUni ws="en">Grammar Guide</AUni></Name>
    <Possibilities><objsur guid="10000000-0000-4000-8000-000000000010" t="o" /></Possibilities>
  </rt>
  <rt class="CmPossibility" guid="10000000-0000-4000-8000-000000000010">
    <Abbreviation><AUni ws="en">GDR-1</AUni></Abbreviation>
    <Name><AUni ws="en">Nouns</AUni></Name>
    <Discussion><objsur guid="20000000-0000-4000-8000-000000000002" t="o" /></Discussion>
  </rt>
  <rt class="StText" guid="20000000-0000-4000-8000-000000000002">
    <Paragraphs><objsur guid="20000000-0000-4000-8000-000000000003" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="20000000-0000-4000-8000-000000000003">
    <StyleRules><Prop namedStyle="Normal" /></StyleRules>
    <Contents>
      <Str>
        <Run ws="en">Example: </Run>
        <Run ws="en" externalLink="silfw://localhost/link?database%3ddemo%26tool%3dlexiconEdit%26guid%3d21000000-0000-4000-8000-000000000001%26tag%3d">kato</Run>
      </Str>
    </Contents>
  </rt>
  <rt class="RnResearchNbk" guid="30000000-0000-4000-8000-000000000001">
    <Records><objsur guid="30000000-0000-4000-8000-000000000010" t="o" /></Records>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000010">
    <Title><Str><Run ws="en">Check noun gloss</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">1</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
  </rt>
  <rt class="CmAgent" guid="60000000-0000-4000-8000-000000000001">
    <Human val="true" />
    <Approves><objsur guid="61000000-0000-4000-8000-000000000001" t="o" /></Approves>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-4000-8000-000000000001">
    <Form><AUni ws="qaa">kato</AUni></Form>
    <Analyses><objsur guid="71000000-0000-4000-8000-000000000001" t="o" /></Analyses>
  </rt>
  <rt class="WfiAnalysis" guid="71000000-0000-4000-8000-000000000001" ownerguid="70000000-0000-4000-8000-000000000001">
    <Category><objsur guid="20000000-0000-4000-8000-000000000001" t="r" /></Category>
    <Evaluations><objsur guid="61000000-0000-4000-8000-000000000001" t="r" /></Evaluations>
    <Meanings><objsur guid="72000000-0000-4000-8000-000000000001" t="o" /></Meanings>
    <MorphBundles>
      <objsur guid="73000000-0000-4000-8000-000000000001" t="o" />
      <objsur guid="73000000-0000-4000-8000-000000000002" t="o" />
    </MorphBundles>
  </rt>
  <rt class="WfiGloss" guid="72000000-0000-4000-8000-000000000001" ownerguid="71000000-0000-4000-8000-000000000001">
    <Form><AUni ws="en">cat</AUni></Form>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-4000-8000-000000000001" ownerguid="71000000-0000-4000-8000-000000000001">
    <Form><AUni ws="qaa">kato</AUni></Form>
    <Gloss><AUni ws="en">cat</AUni></Gloss>
    <Morph><objsur guid="30000000-0000-4000-8000-000000000001" t="r" /></Morph>
    <Msa><objsur guid="40000000-0000-4000-8000-000000000001" t="r" /></Msa>
    <Sense><objsur guid="50000000-0000-4000-8000-000000000001" t="r" /></Sense>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-4000-8000-000000000002" ownerguid="71000000-0000-4000-8000-000000000001">
    <Form><AUni ws="qaa">x</AUni></Form>
    <Morph><objsur guid="deadbeef-0000-4000-8000-000000000099" t="r" /></Morph>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-4000-8000-000000000002">
    <Form><AUni ws="qaa">pulo</AUni></Form>
  </rt>
  <rt class="PunctuationForm" guid="74000000-0000-4000-8000-000000000001">
    <Form><Str><Run ws="qaa">.</Run></Str></Form>
  </rt>
  <rt class="Text" guid="10000000-0000-4000-8000-000000000030">
    <Name><AUni ws="en">Cat Story</AUni></Name>
    <Contents><objsur guid="80000000-0000-4000-8000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-4000-8000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-4000-8000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-4000-8000-000000000001">
    <Contents><Str><Run ws="qaa">kato pulo.</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-4000-8000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-4000-8000-000000000001">
    <Analyses>
      <objsur guid="72000000-0000-4000-8000-000000000001" t="r" />
      <objsur guid="70000000-0000-4000-8000-000000000002" t="r" />
      <objsur guid="74000000-0000-4000-8000-000000000001" t="r" />
    </Analyses>
    <FreeTranslation><AStr ws="en"><Run ws="en">A cat.</Run></AStr></FreeTranslation>
    <LiteralTranslation><AStr ws="en"><Run ws="en">Cat pulo.</Run></AStr></LiteralTranslation>
    <Notes><objsur guid="83000000-0000-4000-8000-000000000001" t="o" /></Notes>
  </rt>
  <rt class="Note" guid="83000000-0000-4000-8000-000000000001">
    <Content>
      <AStr ws="en">
        <Run ws="en">Compare </Run>
        <Run ws="en" externalLink="silfw://localhost/link?database%3ddemo%26tool%3dlexiconEdit%26guid%3d21000000-0000-4000-8000-000000000001%26tag%3d">noun entry</Run>
      </AStr>
    </Content>
  </rt>
</languageproject>"#
}

#[test]
fn export_fwmd_project_includes_interlinear_texts_and_shared_morpheme_links() {
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let fwdata = dir.path().join("demo.fwdata");
    std::fs::write(&fwdata, full_project_with_texts_fwdata()).unwrap();
    let fwbackup = dir.path().join("demo.fwbackup");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&fwbackup).unwrap());
        zip.start_file("demo.fwdata", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(full_project_with_texts_fwdata().as_bytes())
            .unwrap();
        zip.finish().unwrap();
    }

    let out_a = dir.path().join("out-a");
    let out_b = dir.path().join("out-b");
    let run_project = |project: &std::path::Path, out: &std::path::Path| -> Value {
        let res = Command::new(BIN)
            .args([
                "export-fwmd",
                project.to_str().unwrap(),
                "--kind",
                "project",
                "--out",
                out.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert!(res.status.success(), "{res:?}");
        serde_json::from_slice(&res.stdout).unwrap()
    };

    let doc_a = run_project(&fwdata, &out_a);
    let doc_b = run_project(&fwbackup, &out_b);
    assert_eq!(doc_a["texts"].as_array().unwrap().len(), 1);
    assert_eq!(doc_a["guide"].as_array().unwrap().len(), 1);
    assert_eq!(doc_a["issues"].as_array().unwrap().len(), 1);
    assert_eq!(doc_a["missingTargets"], doc_b["missingTargets"]);
    assert_eq!(doc_a["links"], doc_b["links"]);
    assert_eq!(doc_a["danglingLinks"], doc_b["danglingLinks"]);

    for rel in [
        "guide/10000000-0000-4000-8000-000000000010.fw.md",
        "issues/30000000-0000-4000-8000-000000000010.fw.md",
        "texts/10000000-0000-4000-8000-000000000030.fw.md",
        "links.json",
    ] {
        assert_eq!(
            std::fs::read(out_a.join(rel)).unwrap(),
            std::fs::read(out_b.join(rel)).unwrap(),
            "{rel} differed between .fwdata and .fwbackup"
        );
    }

    let text_md =
        std::fs::read_to_string(out_a.join("texts/10000000-0000-4000-8000-000000000030.fw.md"))
            .unwrap();
    let markers: Vec<&str> = text_md
        .lines()
        .filter_map(|line| line.strip_prefix('\\'))
        .map(|rest| rest.split(['-', ' ']).next().unwrap())
        .collect();
    assert_eq!(
        markers,
        vec![
            "tx", "mb", "lc", "ge", "ps", "wg", "wc", "ap", "ft", "lt", "nt", "wa", "am", "ms",
            "sn"
        ]
    );
    assert!(text_md.contains("\\tx-qaa  kato pulo ."), "{text_md}");
    assert!(text_md.contains("\\ap  approved none *"), "{text_md}");

    let links_doc: Value =
        serde_json::from_str(&std::fs::read_to_string(out_a.join("links.json")).unwrap()).unwrap();
    let links = links_doc["links"].as_array().unwrap();
    assert!(links.iter().any(|l| {
        l["kind"] == "silfw"
            && l["origin"] == "authored"
            && l["from"] == "10000000-0000-4000-8000-000000000030"
            && l["to"] == "21000000-0000-4000-8000-000000000001"
            && l["resolved"] == true
    }));
    assert!(links.iter().any(|l| {
        l["kind"] == "shared-morpheme"
            && l["origin"] == "derived"
            && l["from"] == "71000000-0000-4000-8000-000000000001"
            && l["to"] == "10000000-0000-4000-8000-000000000010"
            && l["resolved"] == true
    }));
    assert!(links.iter().any(|l| {
        l["kind"] == "text-analysis"
            && l["origin"] == "derived"
            && l["from"] == "10000000-0000-4000-8000-000000000030"
            && l["to"] == "71000000-0000-4000-8000-000000000001"
    }));
    assert!(links.iter().any(|l| {
        l["kind"] == "text-entry"
            && l["origin"] == "derived"
            && l["from"] == "10000000-0000-4000-8000-000000000030"
            && l["to"] == "21000000-0000-4000-8000-000000000001"
    }));
    assert!(links_doc["danglingLinks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| {
            l["kind"] == "text-allomorph"
                && l["origin"] == "derived"
                && l["to"] == "deadbeef-0000-4000-8000-000000000099"
                && l["resolved"] == false
        }));

    // --kind links must match links.json written by --kind project byte for byte.
    let links_only_path = dir.path().join("only-links.json");
    let links_only = Command::new(BIN)
        .args([
            "export-fwmd",
            fwdata.to_str().unwrap(),
            "--kind",
            "links",
            "--out",
            links_only_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(links_only.status.success(), "{links_only:?}");
    assert_eq!(
        std::fs::read(&links_only_path).unwrap(),
        std::fs::read(out_a.join("links.json")).unwrap()
    );

    // Non-JSON stdout prints guide, issues, and texts and warns on missing targets.
    let stdout_res = Command::new(BIN)
        .args(["export-fwmd", fwdata.to_str().unwrap(), "--kind", "project"])
        .output()
        .unwrap();
    assert!(stdout_res.status.success(), "{stdout_res:?}");
    let stdout_text = String::from_utf8(stdout_res.stdout).unwrap();
    assert!(stdout_text.contains("GDR-1"));
    assert!(stdout_text.contains("BI-1"));
    assert!(stdout_text.contains("# Cat Story"));
    assert!(String::from_utf8_lossy(&stdout_res.stderr).contains("warning: missing allomorph"));
}
