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
    assert!(first.markdown.contains("\\ge-en  3SG- walk ? ? *"));
    assert!(first.markdown.contains("\\ps-en  AGR- V ? ? *"));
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
    assert!(second.markdown.contains("\\ge-en  3SG- walk *"));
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

fn gloss_words(text: &str) -> Vec<Vec<String>> {
    let is_sep = |c: char| c == '-' || c == '=';
    let morphs_of = |tok: &str| -> Vec<String> {
        let chars: Vec<char> = tok.chars().collect();
        let n = chars.len();
        let mut out = Vec::new();
        let mut i = 0;
        while i < n {
            while i < n && is_sep(chars[i]) {
                i += 1;
            }
            if i >= n {
                break;
            }
            let s = i;
            while i < n && !is_sep(chars[i]) {
                i += 1;
            }
            let e = i - 1;
            let from = if s == 1 && is_sep(chars[0]) { 0 } else { s };
            let to = if e + 1 < n && is_sep(chars[e + 1]) {
                e + 1
            } else {
                e
            };
            out.push(chars[from..=to].iter().collect());
        }
        out
    };
    let mut words: Vec<Vec<String>> = Vec::new();
    let mut cur: Option<Vec<String>> = None;
    let mut prev_join = false;
    for tok in text.split_whitespace() {
        let starts_join = tok.chars().next().is_some_and(is_sep);
        if !(prev_join || starts_join) {
            if let Some(w) = cur.take() {
                words.push(w);
            }
        }
        let bucket = cur.get_or_insert_with(Vec::new);
        bucket.extend(morphs_of(tok));
        prev_join = tok.chars().last().is_some_and(is_sep);
    }
    if let Some(w) = cur {
        words.push(w);
    }
    words
}

fn tier_value<'a>(md: &'a str, marker: &str) -> &'a str {
    let prefix = format!("\\{marker}");
    md.lines()
        .find_map(|line| {
            let rest = line.strip_prefix(&prefix)?;
            if rest.starts_with('-') || rest.starts_with(' ') {
                rest.split_once("  ").map(|(_, v)| v)
            } else {
                None
            }
        })
        .unwrap_or_else(|| panic!("missing tier {marker} in:\n{md}"))
}

#[test]
fn preserves_spaces_across_runs_and_slices_utf16_offsets() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <Texts><objsur guid="10000000-0000-0000-0000-000000000001" t="o" /></Texts>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">UTF16</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa">😀 </Run><Run ws="qaa">mopa </Run><Run ws="qaa">tulo</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000001">
    <BeginOffset val="3" />
    <EndOffset val="12" />
  </rt>
</languageproject>
"#;
    let res =
        export_texts_from_reader(Cursor::new(xml.as_bytes()), &ExportOptions::default(), None)
            .unwrap();
    assert_eq!(res.texts[0].words, 2);
    assert_eq!(tier_value(&res.texts[0].markdown, "tx"), "mopa tulo");
}

#[test]
fn aligns_word_and_morpheme_counts_across_tiers_with_internal_hyphen_and_hyphen_punct() {
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <Texts><objsur guid="10000000-0000-0000-0000-000000000001" t="o" /></Texts>
  </rt>
  <rt class="PartOfSpeech" guid="20000000-0000-0000-0000-000000000001">
    <Abbreviation><AUni ws="en">V-tr</AUni></Abbreviation>
  </rt>
  <rt class="MoMorphType" guid="{PREFIX_TYPE}">
    <Name><AUni ws="en">prefix</AUni></Name>
  </rt>
  <rt class="MoMorphType" guid="{SUFFIX_TYPE}">
    <Name><AUni ws="en">suffix</AUni></Name>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-0000-0000-000000000001">
    <CitationForm><AUni ws="qaa">ka</AUni></CitationForm>
    <LexemeForm><objsur guid="30000000-0000-0000-0000-000000000001" t="o" /></LexemeForm>
    <MorphoSyntaxAnalyses><objsur guid="40000000-0000-0000-0000-000000000001" t="o" /></MorphoSyntaxAnalyses>
  </rt>
  <rt class="MoAffixAllomorph" guid="30000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">ka</AUni></Form>
    <MorphType><objsur guid="{PREFIX_TYPE}" t="r" /></MorphType>
  </rt>
  <rt class="MoInflAffMsa" guid="40000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <PartOfSpeech><objsur guid="20000000-0000-0000-0000-000000000001" t="r" /></PartOfSpeech>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-0000-0000-000000000002">
    <CitationForm><AUni ws="qaa">lo</AUni></CitationForm>
    <LexemeForm><objsur guid="30000000-0000-0000-0000-000000000002" t="o" /></LexemeForm>
    <MorphoSyntaxAnalyses><objsur guid="40000000-0000-0000-0000-000000000002" t="o" /></MorphoSyntaxAnalyses>
  </rt>
  <rt class="MoAffixAllomorph" guid="30000000-0000-0000-0000-000000000002" ownerguid="21000000-0000-0000-0000-000000000002">
    <Form><AUni ws="qaa">lo</AUni></Form>
    <MorphType><objsur guid="{SUFFIX_TYPE}" t="r" /></MorphType>
  </rt>
  <rt class="MoInflAffMsa" guid="40000000-0000-0000-0000-000000000002" ownerguid="21000000-0000-0000-0000-000000000002">
    <PartOfSpeech><objsur guid="20000000-0000-0000-0000-000000000001" t="r" /></PartOfSpeech>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">kalo</AUni></Form>
    <Analyses><objsur guid="71000000-0000-0000-0000-000000000001" t="o" /></Analyses>
  </rt>
  <rt class="WfiAnalysis" guid="71000000-0000-0000-0000-000000000001" ownerguid="70000000-0000-0000-0000-000000000001">
    <MorphBundles>
      <objsur guid="73000000-0000-0000-0000-000000000001" t="o" />
      <objsur guid="73000000-0000-0000-0000-000000000002" t="o" />
    </MorphBundles>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-0000-0000-000000000001" ownerguid="71000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">ka</AUni></Form>
    <Gloss><AUni ws="en">well-known</AUni></Gloss>
    <Morph><objsur guid="30000000-0000-0000-0000-000000000001" t="r" /></Morph>
    <Msa><objsur guid="40000000-0000-0000-0000-000000000001" t="r" /></Msa>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-0000-0000-000000000002" ownerguid="71000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">lo</AUni></Form>
    <Gloss><AUni ws="en">to-go</AUni></Gloss>
    <Morph><objsur guid="30000000-0000-0000-0000-000000000002" t="r" /></Morph>
    <Msa><objsur guid="40000000-0000-0000-0000-000000000002" t="r" /></Msa>
  </rt>
  <rt class="PunctuationForm" guid="74000000-0000-0000-0000-000000000001">
    <Form><Str><Run ws="qaa">-</Run></Str></Form>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">Align</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa">kalo -</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000001">
    <Analyses>
      <objsur guid="71000000-0000-0000-0000-000000000001" t="r" />
      <objsur guid="74000000-0000-0000-0000-000000000001" t="r" />
    </Analyses>
  </rt>
</languageproject>
"#
    );
    let res =
        export_texts_from_reader(Cursor::new(xml.as_bytes()), &ExportOptions::default(), None)
            .unwrap();
    let md = &res.texts[0].markdown;
    let tx_words: Vec<&str> = tier_value(md, "tx").split_whitespace().collect();
    let mb = gloss_words(tier_value(md, "mb"));
    let lc = gloss_words(tier_value(md, "lc"));
    let ge = gloss_words(tier_value(md, "ge"));
    let ps = gloss_words(tier_value(md, "ps"));
    assert_eq!(tx_words, vec!["kalo", "-"]);
    for (name, words) in [("mb", &mb), ("lc", &lc), ("ge", &ge), ("ps", &ps)] {
        assert_eq!(words.len(), tx_words.len(), "{name} word count mismatch");
        assert_eq!(
            words.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![2, 1],
            "{name} morph counts mismatch: {words:?}"
        );
    }
    let total_morphs: usize = mb.iter().map(Vec::len).sum();
    for id_tier in ["am", "ms", "sn"] {
        assert_eq!(
            tier_value(md, id_tier).split_whitespace().count(),
            total_morphs,
            "{id_tier} token count mismatch"
        );
    }
    assert!(md.contains("silfw://localhost/link?database%3dthis%24%26tool%3dinterlinearEdit"));
    assert!(!md.contains('+'));
}

#[test]
fn rejects_unsafe_path_traversal_guids() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <Texts>
      <objsur guid="../../x" t="o" />
      <objsur guid="a/b" t="o" />
    </Texts>
  </rt>
  <rt class="Text" guid="../../x">
    <Name><AUni ws="en">Bad</AUni></Name>
  </rt>
  <rt class="Text" guid="a/b">
    <Name><AUni ws="en">Bad2</AUni></Name>
  </rt>
</languageproject>
"#;
    let res =
        export_texts_from_reader(Cursor::new(xml.as_bytes()), &ExportOptions::default(), None)
            .unwrap();
    assert!(res.texts.is_empty());
    assert!(!crate::is_safe_guid("../../x"));
    assert!(!crate::is_safe_guid("a/b"));
    assert!(!crate::is_safe_guid("a b"));
    assert!(crate::is_safe_guid("10000000-0000-0000-0000-000000000001"));
}

#[test]
fn rejects_windows_reserved_device_names_in_is_safe_guid() {
    for reserved in [
        "CON",
        "con",
        "PrN",
        "AUX",
        "nul",
        "COM1",
        "com9",
        "LPT1",
        "lpt9",
        "con.txt",
        "NUL.fw.md",
    ] {
        assert!(
            !crate::is_safe_guid(reserved),
            "{reserved} should be rejected"
        );
    }
    for safe in ["console", "COM10", "LPT0", "con-1"] {
        assert!(crate::is_safe_guid(safe), "{safe} should be allowed");
    }
}

#[test]
fn yaml_quote_escapes_control_chars_and_unicode_line_separators() {
    assert_eq!(
        crate::format::yaml_quote("a\tb\nc\rd\\e\"f"),
        "\"a\\tb\\nc\\rd\\\\e\\\"f\""
    );
    assert_eq!(
        crate::format::yaml_quote("\x00\x07\x1b\x1f\x7f\u{0085}\u{2028}\u{2029}"),
        "\"\\u0000\\u0007\\u001b\\u001f\\u007f\\u0085\\u2028\\u2029\""
    );
    assert_eq!(crate::format::yaml_quote("plain text"), "\"plain text\"");
}

#[test]
fn resolves_subsense_owner_chain_for_lemma_and_parser_fallback() {
    struct SubsenseParser;
    impl WordParser for SubsenseParser {
        fn parse_word(&self, _surface: &str) -> Option<ParsedWord> {
            Some(ParsedWord {
                morphs: vec![ParsedMorph {
                    form: "pelo".to_string(),
                    lemma: None,
                    gloss: None,
                    pos: None,
                    allomorph_guid: None,
                    msa_guid: Some("40000000-0000-0000-0000-000000000001".to_string()),
                    sense_guid: None,
                }],
                word_gloss: None,
                word_pos: None,
                analysis_guid: None,
            })
        }
    }

    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <Texts><objsur guid="10000000-0000-0000-0000-000000000001" t="o" /></Texts>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-0000-0000-000000000001">
    <CitationForm><AUni ws="qaa">pelo</AUni></CitationForm>
    <MorphoSyntaxAnalyses><objsur guid="40000000-0000-0000-0000-000000000001" t="o" /></MorphoSyntaxAnalyses>
    <Senses><objsur guid="50000000-0000-0000-0000-000000000001" t="o" /></Senses>
  </rt>
  <rt class="MoStemMsa" guid="40000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001" />
  <rt class="LexSense" guid="50000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <Gloss><AUni ws="en">top</AUni></Gloss>
    <Senses><objsur guid="50000000-0000-0000-0000-000000000002" t="o" /></Senses>
  </rt>
  <rt class="LexSense" guid="50000000-0000-0000-0000-000000000002" ownerguid="50000000-0000-0000-0000-000000000001">
    <Gloss><AUni ws="en">deep</AUni></Gloss>
    <MorphoSyntaxAnalysis><objsur guid="40000000-0000-0000-0000-000000000001" t="r" /></MorphoSyntaxAnalysis>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">pelo</AUni></Form>
    <Analyses><objsur guid="71000000-0000-0000-0000-000000000001" t="o" /></Analyses>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-0000-0000-000000000002">
    <Form><AUni ws="qaa">pelo</AUni></Form>
  </rt>
  <rt class="WfiAnalysis" guid="71000000-0000-0000-0000-000000000001" ownerguid="70000000-0000-0000-0000-000000000001">
    <MorphBundles><objsur guid="73000000-0000-0000-0000-000000000001" t="o" /></MorphBundles>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-0000-0000-000000000001" ownerguid="71000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">pelo</AUni></Form>
    <Sense><objsur guid="50000000-0000-0000-0000-000000000002" t="r" /></Sense>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">Subsense</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa">pelo pelo</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000001">
    <Analyses>
      <objsur guid="71000000-0000-0000-0000-000000000001" t="r" />
      <objsur guid="70000000-0000-0000-0000-000000000002" t="r" />
    </Analyses>
  </rt>
</languageproject>
"#;
    let res = export_texts_from_reader(
        Cursor::new(xml.as_bytes()),
        &ExportOptions {
            parse_missing: true,
            ..Default::default()
        },
        Some(&SubsenseParser),
    )
    .unwrap();
    let md = &res.texts[0].markdown;
    assert_eq!(tier_value(md, "lc"), "pelo pelo");
    assert_eq!(tier_value(md, "ge"), "deep deep");
    assert_eq!(
        tier_value(md, "sn"),
        "50000000-0000-0000-0000-000000000002 50000000-0000-0000-0000-000000000002"
    );
}

#[test]
fn resolves_subsense_from_senses_collection_without_ownerguid() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <Texts><objsur guid="10000000-0000-0000-0000-000000000001" t="o" /></Texts>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-0000-0000-000000000001">
    <CitationForm><AUni ws="qaa">pelo</AUni></CitationForm>
    <MorphoSyntaxAnalyses><objsur guid="40000000-0000-0000-0000-000000000001" t="o" /></MorphoSyntaxAnalyses>
    <Senses><objsur guid="50000000-0000-0000-0000-000000000001" t="o" /></Senses>
  </rt>
  <rt class="MoStemMsa" guid="40000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001" />
  <rt class="LexSense" guid="50000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <Gloss><AUni ws="en">top</AUni></Gloss>
    <Senses><objsur guid="50000000-0000-0000-0000-000000000002" t="o" /></Senses>
  </rt>
  <rt class="LexSense" guid="50000000-0000-0000-0000-000000000002">
    <Gloss><AUni ws="en">deep</AUni></Gloss>
    <MorphoSyntaxAnalysis><objsur guid="40000000-0000-0000-0000-000000000001" t="r" /></MorphoSyntaxAnalysis>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">pelo</AUni></Form>
    <Analyses><objsur guid="71000000-0000-0000-0000-000000000001" t="o" /></Analyses>
  </rt>
  <rt class="WfiAnalysis" guid="71000000-0000-0000-0000-000000000001" ownerguid="70000000-0000-0000-0000-000000000001">
    <MorphBundles><objsur guid="73000000-0000-0000-0000-000000000001" t="o" /></MorphBundles>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-0000-0000-000000000001" ownerguid="71000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">pelo</AUni></Form>
    <Sense><objsur guid="50000000-0000-0000-0000-000000000002" t="r" /></Sense>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">SubsenseNoOwner</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa">pelo</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000001">
    <Analyses><objsur guid="71000000-0000-0000-0000-000000000001" t="r" /></Analyses>
  </rt>
</languageproject>
"#;
    let res =
        export_texts_from_reader(Cursor::new(xml.as_bytes()), &ExportOptions::default(), None)
            .unwrap();
    let md = &res.texts[0].markdown;
    assert_eq!(tier_value(md, "lc"), "pelo");
    assert_eq!(tier_value(md, "ge"), "deep");
    assert_eq!(tier_value(md, "sn"), "50000000-0000-0000-0000-000000000002");
}

#[test]
fn fwbackup_matches_uppercase_extension_and_last_top_level_entry() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("project.fwbackup");
    let file = std::fs::File::create(&zip_path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    let first_xml = r#"<languageproject><rt class="LangProject" guid="00000000-0000-0000-0000-000000000001"><Texts><objsur guid="10000000-0000-0000-0000-000000000001" t="o" /></Texts></rt><rt class="Text" guid="10000000-0000-0000-0000-000000000001"><Name><AUni ws="en">First</AUni></Name></rt></languageproject>"#;
    let last_xml = r#"<languageproject><rt class="LangProject" guid="00000000-0000-0000-0000-000000000001"><Texts><objsur guid="10000000-0000-0000-0000-000000000002" t="o" /></Texts></rt><rt class="Text" guid="10000000-0000-0000-0000-000000000002"><Name><AUni ws="en">Last</AUni></Name></rt></languageproject>"#;
    zip.start_file("sub\\nested.FWDATA", options).unwrap();
    zip.write_all(first_xml.as_bytes()).unwrap();
    zip.start_file("alpha.fwdata", options).unwrap();
    zip.write_all(first_xml.as_bytes()).unwrap();
    zip.start_file("beta.FWDATA", options).unwrap();
    zip.write_all(last_xml.as_bytes()).unwrap();
    zip.finish().unwrap();

    let res = crate::export_texts_from_path(&zip_path, &ExportOptions::default(), None).unwrap();
    assert_eq!(res.texts.len(), 1);
    assert_eq!(res.texts[0].title, "Last");
    assert!(res.texts[0]
        .markdown
        .contains("database%3dbeta%26tool%3dinterlinearEdit"));
}

#[test]
fn fwbackup_entry_cap_rejects_oversized_xml() {
    let xml = br#"<languageproject><rt class="LangProject" guid="00000000-0000-0000-0000-000000000001" /></languageproject>"#;
    let exact = crate::xml::parse_limited_fwdata(
        Cursor::new(xml.as_slice()),
        "exact.fwdata",
        xml.len() as u64,
    );
    assert!(exact.is_ok());

    let err = crate::xml::parse_limited_fwdata(
        Cursor::new(xml.as_slice()),
        "too-big.fwdata",
        (xml.len() - 1) as u64,
    )
    .expect_err("oversized entry must fail");
    assert!(matches!(err, crate::ExportError::Backup(_)), "{err}");
    assert!(err.to_string().contains("too-big.fwdata"), "{err}");
}

#[test]
fn sanitizes_hyphenated_and_word_edge_affix_citation_forms_and_skips_blank_punct() {
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <Texts><objsur guid="10000000-0000-0000-0000-000000000001" t="o" /></Texts>
  </rt>
  <rt class="MoMorphType" guid="{PREFIX_TYPE}">
    <Name><AUni ws="en">prefix</AUni></Name>
  </rt>
  <rt class="MoMorphType" guid="{SUFFIX_TYPE}">
    <Name><AUni ws="en">suffix</AUni></Name>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-0000-0000-000000000001">
    <CitationForm><AUni ws="qaa">hala-hala</AUni></CitationForm>
    <LexemeForm><objsur guid="30000000-0000-0000-0000-000000000001" t="o" /></LexemeForm>
  </rt>
  <rt class="MoStemAllomorph" guid="30000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">hala</AUni></Form>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-0000-0000-000000000002">
    <CitationForm><AUni ws="qaa">-mo</AUni></CitationForm>
    <LexemeForm><objsur guid="30000000-0000-0000-0000-000000000002" t="o" /></LexemeForm>
  </rt>
  <rt class="MoAffixAllomorph" guid="30000000-0000-0000-0000-000000000002" ownerguid="21000000-0000-0000-0000-000000000002">
    <Form><AUni ws="qaa">-mo</AUni></Form>
    <MorphType><objsur guid="{SUFFIX_TYPE}" t="r" /></MorphType>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">hala</AUni></Form>
    <Analyses><objsur guid="71000000-0000-0000-0000-000000000001" t="o" /></Analyses>
  </rt>
  <rt class="WfiAnalysis" guid="71000000-0000-0000-0000-000000000001" ownerguid="70000000-0000-0000-0000-000000000001">
    <MorphBundles><objsur guid="73000000-0000-0000-0000-000000000001" t="o" /></MorphBundles>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-0000-0000-000000000001" ownerguid="71000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">hala</AUni></Form>
    <Morph><objsur guid="30000000-0000-0000-0000-000000000001" t="r" /></Morph>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-0000-0000-000000000002">
    <Form><AUni ws="qaa">mo</AUni></Form>
    <Analyses><objsur guid="71000000-0000-0000-0000-000000000002" t="o" /></Analyses>
  </rt>
  <rt class="WfiAnalysis" guid="71000000-0000-0000-0000-000000000002" ownerguid="70000000-0000-0000-0000-000000000002">
    <MorphBundles><objsur guid="73000000-0000-0000-0000-000000000002" t="o" /></MorphBundles>
  </rt>
  <rt class="WfiMorphBundle" guid="73000000-0000-0000-0000-000000000002" ownerguid="71000000-0000-0000-0000-000000000002">
    <Form><AUni ws="qaa">-mo</AUni></Form>
    <Morph><objsur guid="30000000-0000-0000-0000-000000000002" t="r" /></Morph>
  </rt>
  <rt class="PunctuationForm" guid="74000000-0000-0000-0000-000000000001">
    <Form><Str><Run ws="qaa">   </Run></Str></Form>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">Edge</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa">hala   mo</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000001">
    <Analyses>
      <objsur guid="71000000-0000-0000-0000-000000000001" t="r" />
      <objsur guid="74000000-0000-0000-0000-000000000001" t="r" />
      <objsur guid="71000000-0000-0000-0000-000000000002" t="r" />
    </Analyses>
  </rt>
</languageproject>
"#
    );
    let res =
        export_texts_from_reader(Cursor::new(xml.as_bytes()), &ExportOptions::default(), None)
            .unwrap();
    let md = &res.texts[0].markdown;
    assert_eq!(tier_value(md, "tx"), "hala mo");
    assert_eq!(tier_value(md, "lc"), "hala.hala mo");
    assert_eq!(
        gloss_words(tier_value(md, "lc")),
        vec![vec!["hala.hala"], vec!["mo"]]
    );
    assert_eq!(
        gloss_words(tier_value(md, "mb")),
        vec![vec!["hala"], vec!["mo"]]
    );
}

#[test]
fn graph_builder_matches_reader_and_fwbackup_picks_last_duplicate_entry_by_index() {
    use std::io::Write;

    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <Texts><objsur guid="10000000-0000-0000-0000-000000000001" t="o" /></Texts>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">BuilderTest</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa">  kato  </Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000001">
    <BeginOffset val="2" />
    <EndOffset val="6" />
  </rt>
</languageproject>
"#;
    let from_reader =
        export_texts_from_reader(Cursor::new(xml.as_bytes()), &ExportOptions::default(), None)
            .unwrap();

    let mut builder = crate::GraphBuilder::new();
    let mut xml_reader = quick_xml::reader::Reader::from_str(xml);
    xml_reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut in_rt = false;
    let mut skip = Vec::new();
    loop {
        match xml_reader.read_event_into(&mut buf).unwrap() {
            quick_xml::events::Event::Eof => break,
            quick_xml::events::Event::Start(e) if e.local_name().as_ref() == b"rt" => {
                let mut class = String::new();
                let mut guid = None;
                let mut owner = None;
                for a in e.attributes().flatten() {
                    let v = a.unescape_value().unwrap().into_owned();
                    match a.key.as_ref() {
                        b"class" => class = v,
                        b"guid" => guid = Some(v),
                        b"ownerguid" => owner = Some(v),
                        _ => {}
                    }
                }
                in_rt = builder.begin_rt(&class, guid.as_deref(), owner.as_deref());
                if !in_rt {
                    xml_reader.read_to_end_into(e.name(), &mut skip).unwrap();
                    skip.clear();
                }
            }
            quick_xml::events::Event::End(e) if e.local_name().as_ref() == b"rt" => {
                if in_rt {
                    builder.end_rt();
                    in_rt = false;
                }
            }
            quick_xml::events::Event::Start(e) if in_rt => {
                let tag = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                let attrs: Vec<(String, String)> = e
                    .attributes()
                    .flatten()
                    .map(|a| {
                        (
                            String::from_utf8_lossy(a.key.as_ref()).into_owned(),
                            a.unescape_value().unwrap().into_owned(),
                        )
                    })
                    .collect();
                let refs: Vec<(&str, &str)> = attrs
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                builder.start_elem(&tag, &refs);
            }
            quick_xml::events::Event::Empty(e) if in_rt => {
                let tag = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                let attrs: Vec<(String, String)> = e
                    .attributes()
                    .flatten()
                    .map(|a| {
                        (
                            String::from_utf8_lossy(a.key.as_ref()).into_owned(),
                            a.unescape_value().unwrap().into_owned(),
                        )
                    })
                    .collect();
                let refs: Vec<(&str, &str)> = attrs
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                builder.empty_elem(&tag, &refs);
            }
            quick_xml::events::Event::Text(t) if in_rt => {
                builder.text(&t.unescape().unwrap());
            }
            quick_xml::events::Event::End(_) if in_rt => {
                builder.end_elem();
            }
            _ => {}
        }
        buf.clear();
    }
    let from_builder =
        crate::export_texts_from_builder(builder, &ExportOptions::default(), None, None).unwrap();
    assert_eq!(from_builder, from_reader);

    // Duplicate entry name in a crafted backup must reopen the scanned index, not by_name.
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("dup.fwbackup");
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let first = r#"<languageproject><rt class="LangProject" guid="00000000-0000-0000-0000-000000000001"><Texts><objsur guid="10000000-0000-0000-0000-000000000001" t="o" /></Texts></rt><rt class="Text" guid="10000000-0000-0000-0000-000000000001"><Name><AUni ws="en">First</AUni></Name></rt></languageproject>"#;
    let second = r#"<languageproject><rt class="LangProject" guid="00000000-0000-0000-0000-000000000001"><Texts><objsur guid="10000000-0000-0000-0000-000000000002" t="o" /></Texts></rt><rt class="Text" guid="10000000-0000-0000-0000-000000000002"><Name><AUni ws="en">Second</AUni></Name></rt></languageproject>"#;
    let mut raw = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut raw);
        zip.start_file("same.fwdata", opts).unwrap();
        zip.write_all(first.as_bytes()).unwrap();
        zip.start_file("xame.fwdata", opts).unwrap();
        zip.write_all(second.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    let mut bytes = raw.into_inner();
    for win in 0..bytes.len().saturating_sub(b"xame.fwdata".len()) {
        if &bytes[win..win + b"xame.fwdata".len()] == b"xame.fwdata" {
            bytes[win] = b's';
        }
    }
    std::fs::write(&zip_path, bytes).unwrap();
    let dup = crate::export_texts_from_path(&zip_path, &ExportOptions::default(), None).unwrap();
    assert_eq!(dup.texts.len(), 1);
    assert_eq!(dup.texts[0].title, "Second");
}
