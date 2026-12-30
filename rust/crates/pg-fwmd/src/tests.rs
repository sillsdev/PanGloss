use std::io::Cursor;

use crate::{export_texts_from_reader, ExportOptions, ParsedMorph, ParsedWord, WordParser};

const PREFIX_TYPE: &str = "d7f713db-e8cf-11d3-9764-00c04f186933";
const SUFFIX_TYPE: &str = "d7f713dd-e8cf-11d3-9764-00c04f186933";
const STEM_TYPE: &str = "d7f713e8-e8cf-11d3-9764-00c04f186933";

struct StubParser;

impl WordParser for StubParser {
    fn parse_word(&self, surface: &str) -> Option<ParsedWord> {
        if surface == "mopa" {
            Some(ParsedWord {
                morphs: vec![
                    ParsedMorph {
                        form: String::new(),
                        lemma: None,
                        gloss: None,
                        pos: None,
                        allomorph_guid: Some("30000000-0000-0000-0000-000000000001".to_string()),
                        msa_guid: Some("40000000-0000-0000-0000-000000000001".to_string()),
                        sense_guid: None,
                    },
                    ParsedMorph {
                        form: String::new(),
                        lemma: None,
                        gloss: None,
                        pos: None,
                        allomorph_guid: Some("30000000-0000-0000-0000-000000000002".to_string()),
                        msa_guid: Some("40000000-0000-0000-0000-000000000002".to_string()),
                        sense_guid: None,
                    },
                ],
                word_gloss: Some("walked".to_string()),
                word_pos: Some("V".to_string()),
                analysis_guid: None,
            })
        } else {
            None
        }
    }
}

fn synthetic_fwdata() -> String {
    format!(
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
  <rt class="PartOfSpeech" guid="20000000-0000-0000-0000-000000000001">
    <Abbreviation><AUni ws="en">V</AUni></Abbreviation>
  </rt>
  <rt class="PartOfSpeech" guid="20000000-0000-0000-0000-000000000002">
    <Abbreviation><AUni ws="en">AGR</AUni></Abbreviation>
  </rt>
  <rt class="MoMorphType" guid="{PREFIX_TYPE}">
    <Name><AUni ws="en">prefix</AUni></Name>
  </rt>
  <rt class="MoMorphType" guid="{SUFFIX_TYPE}">
    <Name><AUni ws="en">suffix</AUni></Name>
  </rt>
  <rt class="MoMorphType" guid="{STEM_TYPE}">
    <Name><AUni ws="en">stem</AUni></Name>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-0000-0000-000000000001">
    <CitationForm><AUni ws="qaa">mo-</AUni></CitationForm>
    <LexemeForm><objsur guid="30000000-0000-0000-0000-000000000001" t="o" /></LexemeForm>
    <MorphoSyntaxAnalyses><objsur guid="40000000-0000-0000-0000-000000000001" t="o" /></MorphoSyntaxAnalyses>
    <Senses><objsur guid="50000000-0000-0000-0000-000000000001" t="o" /></Senses>
  </rt>
  <rt class="MoAffixAllomorph" guid="30000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">mo</AUni></Form>
    <MorphType><objsur guid="{PREFIX_TYPE}" t="r" /></MorphType>
  </rt>
  <rt class="MoInflAffMsa" guid="40000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <PartOfSpeech><objsur guid="20000000-0000-0000-0000-000000000002" t="r" /></PartOfSpeech>
  </rt>
  <rt class="LexSense" guid="50000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <Gloss><AUni ws="en">3SG</AUni></Gloss>
    <MorphoSyntaxAnalysis><objsur guid="40000000-0000-0000-0000-000000000001" t="r" /></MorphoSyntaxAnalysis>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-0000-0000-000000000002">
    <CitationForm><AUni ws="qaa">pa</AUni></CitationForm>
    <LexemeForm><objsur guid="30000000-0000-0000-0000-000000000002" t="o" /></LexemeForm>
    <MorphoSyntaxAnalyses><objsur guid="40000000-0000-0000-0000-000000000002" t="o" /></MorphoSyntaxAnalyses>
    <Senses><objsur guid="50000000-0000-0000-0000-000000000002" t="o" /></Senses>
  </rt>
  <rt class="MoStemAllomorph" guid="30000000-0000-0000-0000-000000000002" ownerguid="21000000-0000-0000-0000-000000000002">
    <Form><AUni ws="qaa">pa</AUni></Form>
    <MorphType><objsur guid="{STEM_TYPE}" t="r" /></MorphType>
  </rt>
  <rt class="MoStemMsa" guid="40000000-0000-0000-0000-000000000002" ownerguid="21000000-0000-0000-0000-000000000002">
    <PartOfSpeech><objsur guid="20000000-0000-0000-0000-000000000001" t="r" /></PartOfSpeech>
  </rt>
  <rt class="LexSense" guid="50000000-0000-0000-0000-000000000002" ownerguid="21000000-0000-0000-0000-000000000002">
    <Gloss><AUni ws="en">walk</AUni></Gloss>
    <MorphoSyntaxAnalysis><objsur guid="40000000-0000-0000-0000-000000000002" t="r" /></MorphoSyntaxAnalysis>
  </rt>
  <rt class="CmAgent" guid="60000000-0000-0000-0000-000000000001">
    <Human val="true" />
    <Approves><objsur guid="61000000-0000-0000-0000-000000000001" t="o" /></Approves>
    <Disapproves><objsur guid="61000000-0000-0000-0000-000000000002" t="o" /></Disapproves>
  </rt>
  <rt class="CmAgent" guid="60000000-0000-0000-0000-000000000002">
    <Human val="false" />
    <Approves><objsur guid="61000000-0000-0000-0000-000000000003" t="o" /></Approves>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">mopa</AUni></Form>
    <Analyses>
      <objsur guid="71000000-0000-0000-0000-000000000001" t="o" />
      <objsur guid="71000000-0000-0000-0000-000000000002" t="o" />
    </Analyses>
  </rt>
  <rt class="WfiAnalysis" guid="71000000-0000-0000-0000-000000000001" ownerguid="70000000-0000-0000-0000-000000000001">
    <Category><objsur guid="20000000-0000-0000-0000-000000000001" t="r" /></Category>
    <Evaluations><objsur guid="61000000-0000-0000-0000-000000000001" t="r" /></Evaluations>
    <Meanings><objsur guid="72000000-0000-0000-0000-000000000001" t="o" /></Meanings>
    <MorphBundles>
      <objsur guid="73000000-0000-0000-0000-000000000001" t="o" />
      <objsur guid="73000000-0000-0000-0000-000000000002" t="o" />
    </MorphBundles>
  </rt>
  <rt class="WfiGloss" guid="72000000-0000-0000-0000-000000000001" ownerguid="71000000-0000-0000-0000-000000000001">
    <Form><AUni ws="en">walks</AUni></Form>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-0000-0000-000000000001" ownerguid="71000000-0000-0000-0000-000000000001">
    <Form><AStr ws="qaa"><Run ws="qaa">mo</Run></AStr></Form>
    <Gloss><AUni ws="en">3SG</AUni></Gloss>
    <Morph><objsur guid="30000000-0000-0000-0000-000000000001" t="r" /></Morph>
    <Msa><objsur guid="40000000-0000-0000-0000-000000000001" t="r" /></Msa>
    <Sense><objsur guid="50000000-0000-0000-0000-000000000001" t="r" /></Sense>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-0000-0000-000000000002" ownerguid="71000000-0000-0000-0000-000000000001">
    <Form><AStr ws="qaa"><Run ws="qaa">pa</Run></AStr></Form>
    <Gloss><AUni ws="en">walk</AUni></Gloss>
    <Morph><objsur guid="30000000-0000-0000-0000-000000000002" t="r" /></Morph>
    <Msa><objsur guid="40000000-0000-0000-0000-000000000002" t="r" /></Msa>
    <Sense><objsur guid="50000000-0000-0000-0000-000000000002" t="r" /></Sense>
  </rt>
  <rt class="WfiAnalysis" guid="71000000-0000-0000-0000-000000000002" ownerguid="70000000-0000-0000-0000-000000000001">
    <Evaluations><objsur guid="61000000-0000-0000-0000-000000000002" t="r" /></Evaluations>
    <MorphBundles><objsur guid="73000000-0000-0000-0000-000000000003" t="o" /></MorphBundles>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-0000-0000-000000000003" ownerguid="71000000-0000-0000-0000-000000000002">
    <Form><AStr ws="qaa"><Run ws="qaa">mopa</Run></AStr></Form>
    <Morph><objsur guid="deadbeef-0000-0000-0000-000000000099" t="r" /></Morph>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-0000-0000-000000000002">
    <Form><AUni ws="qaa">tulo</AUni></Form>
  </rt>
  <rt class="PunctuationForm" guid="74000000-0000-0000-0000-000000000001">
    <Form><Str><Run ws="qaa">.</Run></Str></Form>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">First Story</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa">mopa mopa tulo.</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000001">
    <Analyses>
      <objsur guid="72000000-0000-0000-0000-000000000001" t="r" />
      <objsur guid="71000000-0000-0000-0000-000000000002" t="r" />
      <objsur guid="70000000-0000-0000-0000-000000000002" t="r" />
      <objsur guid="74000000-0000-0000-0000-000000000001" t="r" />
    </Analyses>
    <FreeTranslation><AStr ws="en"><Run ws="en">She walks.</Run></AStr></FreeTranslation>
    <Notes><objsur guid="83000000-0000-0000-0000-000000000001" t="o" /></Notes>
  </rt>
  <rt class="Note" guid="83000000-0000-0000-0000-000000000001">
    <Content><AStr ws="en"><Run ws="en">First note</Run></AStr></Content>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000002">
    <Name><AUni ws="en">Second Story</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000002" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000002">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000002" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000002">
    <Contents><Str><Run ws="qaa">mopa.</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000002" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000002">
    <Analyses>
      <objsur guid="70000000-0000-0000-0000-000000000001" t="r" />
      <objsur guid="74000000-0000-0000-0000-000000000001" t="r" />
    </Analyses>
  </rt>
</languageproject>
"#
    )
}

#[test]
fn exports_approved_unapproved_unanalyzed_punctuation_and_stale_guids() {
    let xml = synthetic_fwdata();
    let opts = ExportOptions {
        project_name: Some("Demo".to_string()),
        ..Default::default()
    };
    let result = export_texts_from_reader(Cursor::new(xml.as_bytes()), &opts, None).unwrap();
    assert_eq!(result.texts.len(), 2);

    let first = &result.texts[0];
    assert_eq!(first.guid, "10000000-0000-0000-0000-000000000001");
    assert_eq!(first.title, "First Story");
    assert_eq!(first.paragraphs, 1);
    assert_eq!(first.segments, 1);
    assert_eq!(first.words, 4);
    assert!(!first.markdown.contains('\r'));
    assert!(first.markdown.ends_with('\n'));
    assert!(first.markdown.contains("silfw://localhost/link?"));
    assert!(first
        .markdown
        .contains("10000000-0000-0000-0000-000000000001"));

    let markers: Vec<&str> = first
        .markdown
        .lines()
        .filter_map(|line| line.strip_prefix('\\'))
        .map(|rest| rest.split(['-', ' ']).next().unwrap())
        .collect();
    // Optional `lt` is absent and must be omitted; `ft` and `nt` are present in order.
    assert_eq!(
        markers,
        vec!["tx", "mb", "lc", "ge", "ps", "wg", "wc", "ap", "ft", "nt", "wa", "am", "ms", "sn"]
    );
    assert!(first.markdown.contains("\\tx-qaa  mopa mopa tulo ."));
    assert!(first.markdown.contains("\\mb-qaa  mo- pa mopa ? *"));
    assert!(first.markdown.contains("\\lc-qaa  mo- pa ? ? *"));
    assert!(first.markdown.contains("\\ge-en  3SG walk ? ? *"));
    assert!(first.markdown.contains("\\ps-en  AGR V ? ? *"));
    assert!(first.markdown.contains("\\wg-en  walks ? ? *"));
    assert!(first.markdown.contains("\\wc-en  V ? ? *"));
    assert!(first.markdown.contains("\\ap  approved unapproved none *"));
    assert!(first.markdown.contains("\\ft-en  She walks."));
    assert!(first.markdown.contains("\\nt-en  First note"));
    assert!(first.markdown.contains(
        "\\wa  71000000-0000-0000-0000-000000000001 71000000-0000-0000-0000-000000000002 * *"
    ));
    assert!(first.markdown.contains(
        "\\am  30000000-0000-0000-0000-000000000001 30000000-0000-0000-0000-000000000002 * * *"
    ));

    assert!(first.stale_targets.iter().any(|t| {
        t.guid == "deadbeef-0000-0000-0000-000000000099"
            && t.kind == "allomorph"
            && t.reason == "missing"
    }));
    assert!(result
        .missing_targets
        .iter()
        .any(|t| t.guid == "deadbeef-0000-0000-0000-000000000099"));
}

#[test]
fn parse_missing_fills_unanalyzed_words_with_parser_approval() {
    let xml = synthetic_fwdata();
    let opts = ExportOptions {
        text_guids: vec!["10000000-0000-0000-0000-000000000002".to_string()],
        parse_missing: true,
        project_name: Some("Demo".to_string()),
    };
    let result =
        export_texts_from_reader(Cursor::new(xml.as_bytes()), &opts, Some(&StubParser)).unwrap();
    assert_eq!(result.texts.len(), 1);
    let second = &result.texts[0];
    assert!(second.markdown.contains("\\mb-qaa  mo- pa *"));
    assert!(second.markdown.contains("\\ge-en  3SG walk *"));
    assert!(second.markdown.contains("\\ap  parser *"));
    assert!(second.markdown.contains("\\wa  * *"));
    assert!(second.markdown.contains(
        "\\am  30000000-0000-0000-0000-000000000001 30000000-0000-0000-0000-000000000002 *"
    ));
    assert!(second.markdown.contains(
        "\\sn  50000000-0000-0000-0000-000000000001 50000000-0000-0000-0000-000000000002 *"
    ));
}

#[test]
fn text_filter_and_missing_requested_guid_and_determinism() {
    let xml = synthetic_fwdata();
    let opts = ExportOptions {
        text_guids: vec![
            "10000000-0000-0000-0000-000000000002".to_string(),
            "99999999-0000-0000-0000-000000000009".to_string(),
        ],
        parse_missing: false,
        project_name: Some("Demo".to_string()),
    };
    let a = export_texts_from_reader(Cursor::new(xml.as_bytes()), &opts, None).unwrap();
    let b = export_texts_from_reader(Cursor::new(xml.as_bytes()), &opts, None).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.texts.len(), 1);
    assert_eq!(a.texts[0].guid, "10000000-0000-0000-0000-000000000002");
    assert!(a.missing_targets.iter().any(|t| {
        t.guid == "99999999-0000-0000-0000-000000000009"
            && t.kind == "text"
            && t.reason == "missing"
    }));
}
