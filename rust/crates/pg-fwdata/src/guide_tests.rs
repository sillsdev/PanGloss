use std::io::Cursor;

use super::*;

fn sample_fwdata() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-4000-8000-000000000050">
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <CurVernWss><Uni>swh</Uni></CurVernWss>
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
        <Run ws="en" externalLink="silfw://localhost/link?database%3dswh%26tool%3dlexiconEdit%26guid%3d00000000-0000-4000-8000-000000000003%26tag%3d">Verb</Run>
        <Run ws="en"> and </Run>
        <Run ws="en" externalLink="silfw://localhost/link?database=swh&amp;tool=lexiconEdit&amp;guid=99999999-9999-4000-8000-999999999999">Missing</Run>
      </Str>
    </Contents>
  </rt>
  <rt class="RnResearchNbk" guid="30000000-0000-4000-8000-000000000001">
    <Records>
      <objsur guid="30000000-0000-4000-8000-000000000010" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000011" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000012" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000013" t="o" />
    </Records>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000010">
    <Title><Str><Run ws="en">Verb epic</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">1</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssuePos"><Str><Run ws="en">10</Run></Str></Custom>
    <Custom name="MotifIssueData"><Str><Run ws="en">by: alice&#x2028;labels: verb</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000011">
    <Title><Str><Run ws="en">Done task</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">2</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">done</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">{30000000-0000-4000-8000-000000000010}</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000012">
    <Title><Str><Run ws="en">Child task</Run></Str></Title>
    <Description><objsur guid="20000000-0000-4000-8000-000000000001" t="o" /></Description>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">3</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">30000000000040008000000000000010</Run></Str></Custom>
    <Custom name="MotifIssuePos"><Str><Run ws="en">20</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000013">
    <Title><Str><Run ws="en">Not an issue</Run></Str></Title>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
  </rt>
</languageproject>"#
}

#[test]
fn reads_guide_records_open_issues_and_silfw_links() {
    let parsed =
        read_guide_and_issues_from_reader(Cursor::new(sample_fwdata().as_bytes())).unwrap();
    assert_eq!(parsed.default_analysis_ws, "en");
    assert_eq!(parsed.default_vernacular_ws.as_deref(), Some("swh"));
    assert_eq!(parsed.guide_records.len(), 2);
    assert_eq!(parsed.guide_records[0].abbreviation, "GDR-1");
    assert_eq!(parsed.guide_records[0].position, 1);
    assert_eq!(parsed.guide_records[0].parent_guid, None);
    assert_eq!(parsed.guide_records[1].abbreviation, "GDR-2");
    assert_eq!(parsed.guide_records[1].position, 2);
    assert_eq!(
        parsed.guide_records[1].parent_guid.as_deref(),
        Some("10000000-0000-4000-8000-000000000010")
    );

    let g1_links = &parsed.guide_records[0].links;
    assert_eq!(g1_links.len(), 2);
    assert!(g1_links[0].resolved);
    assert_eq!(g1_links[0].target_class.as_deref(), Some("PartOfSpeech"));
    assert!(!g1_links[1].resolved);
    assert_eq!(
        g1_links[1].target_guid,
        "99999999-9999-4000-8000-999999999999"
    );

    assert_eq!(parsed.open_issues.len(), 2);
    assert_eq!(parsed.open_issues[0].raw_number, "1");
    assert_eq!(
        parsed.open_issues[0].data.get("by").map(String::as_str),
        Some("alice")
    );
    assert_eq!(
        parsed.open_issues[0].data.get("labels").map(String::as_str),
        Some("verb")
    );
    assert_eq!(parsed.open_issues[1].raw_number, "3");
    assert_eq!(
        parsed.open_issues[1].parent_guid.as_deref(),
        Some("30000000-0000-4000-8000-000000000010")
    );

    assert!(parsed.dangling_links.iter().any(|d| {
        d.from_guid == "10000000-0000-4000-8000-000000000010"
            && d.target_guid == "99999999-9999-4000-8000-999999999999"
            && d.kind == "silfw"
    }));
}

#[test]
fn breaks_issue_parent_cycle_only_for_cycle_members_and_reports_missing_parent() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="RnResearchNbk" guid="30000000-0000-4000-8000-000000000001">
    <Records>
      <objsur guid="30000000-0000-4000-8000-000000000010" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000011" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000012" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000013" t="o" />
    </Records>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000010">
    <Title><Str><Run ws="en">Loop A</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">1</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">30000000-0000-4000-8000-000000000011</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000011">
    <Title><Str><Run ws="en">Loop B</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">2</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">30000000-0000-4000-8000-000000000010</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000012">
    <Title><Str><Run ws="en">Orphan</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">3</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">00000000-0000-4000-8000-000000000999</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000013">
    <Title><Str><Run ws="en">Child C of Loop A</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">4</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">30000000-0000-4000-8000-000000000010</Run></Str></Custom>
  </rt>
</languageproject>"#;
    let parsed = read_guide_and_issues_from_reader(Cursor::new(xml.as_bytes())).unwrap();
    assert_eq!(parsed.open_issues.len(), 4);
    let by_num = |num: &str| {
        parsed
            .open_issues
            .iter()
            .find(|i| i.raw_number == num)
            .unwrap()
    };
    assert_eq!(by_num("1").parent_guid, None);
    assert_eq!(by_num("2").parent_guid, None);
    assert_eq!(by_num("3").parent_guid, None);
    assert_eq!(
        by_num("4").parent_guid.as_deref(),
        Some("30000000-0000-4000-8000-000000000010")
    );
    assert!(parsed
        .findings
        .iter()
        .any(|f| f.contains("30000000-0000-4000-8000-000000000010")));
    assert!(parsed
        .findings
        .iter()
        .any(|f| f.contains("30000000-0000-4000-8000-000000000011")));
    assert!(!parsed
        .findings
        .iter()
        .any(|f| f.contains("30000000-0000-4000-8000-000000000013")));
    assert!(parsed.dangling_links.iter().any(|d| {
        d.kind == "issue-parent" && d.target_guid == "00000000-0000-4000-8000-000000000999"
    }));
}

#[test]
fn empty_or_whitespace_issue_status_defaults_to_open() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="RnResearchNbk" guid="30000000-0000-4000-8000-000000000001">
    <Records>
      <objsur guid="30000000-0000-4000-8000-000000000010" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000011" t="o" />
    </Records>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000010">
    <Title><Str><Run ws="en">Blank status</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">1</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">   </Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000011">
    <Title><Str><Run ws="en">Empty status</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">2</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en"></Run></Str></Custom>
  </rt>
</languageproject>"#;
    let parsed = read_guide_and_issues_from_reader(Cursor::new(xml.as_bytes())).unwrap();
    assert_eq!(parsed.open_issues.len(), 2);
    assert!(parsed.open_issues.iter().all(|i| i.status == "open"));
}

#[test]
fn parse_silfw_url_handles_non_ascii_utf8_urls_without_panicking() {
    let known = BTreeMap::new();
    assert_eq!(parse_silfw_url("http://über.example", &known), None);
    assert_eq!(parse_silfw_url("https://é", &known), None);
    let parsed = parse_silfw_url(
        "SILFW://localhost/link?database=swh&guid=00000000-0000-4000-8000-000000000003",
        &known,
    )
    .unwrap();
    assert_eq!(parsed.target_guid, "00000000-0000-4000-8000-000000000003");
}

#[test]
fn canonicalizes_braced_and_compact_guids() {
    assert_eq!(
        canonical_guid("{00000000000040008000000000000010}"),
        "00000000-0000-4000-8000-000000000010"
    );
    assert_eq!(
        canonical_guid("01A21DBD-FA38-CAAC-704F-46C51BEEB9F0"),
        "01a21dbd-fa38-caac-704f-46c51beeb9f0"
    );
}

#[test]
fn rejects_non_fwdata_input() {
    let err = read_guide_and_issues_from_reader(Cursor::new(b"<root/>")).unwrap_err();
    assert!(matches!(err, ImportError::NotFwdata));
}

#[test]
fn reads_legacy_guide_list_name_when_new_name_is_absent() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="CmPossibilityList" guid="10000000-0000-4000-8000-000000000001">
    <Name><AUni ws="en">Grammar Design Records</AUni></Name>
    <Possibilities>
      <objsur guid="10000000-0000-4000-8000-000000000010" t="o" />
    </Possibilities>
  </rt>
  <rt class="CmPossibility" guid="10000000-0000-4000-8000-000000000010">
    <Abbreviation><AUni ws="en">GDR-9</AUni></Abbreviation>
    <Name><AUni ws="en">Legacy record</AUni></Name>
  </rt>
</languageproject>"#;
    let parsed = read_guide_and_issues_from_reader(Cursor::new(xml.as_bytes())).unwrap();
    assert_eq!(parsed.guide_records.len(), 1);
    assert_eq!(parsed.guide_records[0].abbreviation, "GDR-9");
}
