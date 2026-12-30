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
