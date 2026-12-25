//! Integration tests for the read-only `predict` serve op (`#1545` Slice C).

use std::sync::Arc;

use pg_lexicon::{AddRequest, LexiconDocument};
use pg_parse::EngineConfig;
use pg_service::morpheme_stats::{
    count_texts, decode_pack_morpheme_stats, encode_pack_morpheme_stats_with_words,
    inventory_digest_of, Training,
};
use pg_service::ranking::SurfaceWordCounts;
use pg_service::{CallCtx, CancelToken, GrammarInput, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

fn ask(session: &Session, op: &str, mut fields: Value) -> Value {
    fields["id"] = json!("p-1");
    fields["op"] = json!(op);
    let response = match Request::from_value(fields) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn open_xml(xml: &str) -> Session {
    Session::open_hc_xml(xml, EngineConfig::cli()).expect("fixture grammar loads")
}

fn open_xml_with_lang(xml: &str, lang: &str) -> Session {
    let grammar = Arc::new(pg_grammar::load(xml).expect("grammar compiles"));
    Session::open_multi(vec![GrammarInput {
        grammar,
        source: GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        config: EngineConfig::cli(),
        report: LoadReport::default(),
        language_override: Some(lang.to_string()),
    }])
    .expect("session opens with language override")
}

fn suffix_template_xml() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>SuffixPred</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cR"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAll">
        <Name>All</Name>
        <Segment segment="cA" /><Segment segment="cB" /><Segment segment="cE" /><Segment segment="cI" />
        <Segment segment="cK" /><Segment segment="cL" /><Segment segment="cM" /><Segment segment="cN" />
        <Segment segment="cO" /><Segment segment="cP" /><Segment segment="cR" /><Segment segment="cS" />
        <Segment segment="cT" /><Segment segment="cU" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S</Name>
        <AffixTemplates>
          <AffixTemplate id="tmplN" requiredPartsOfSpeech="posN" final="true">
            <Name>NounTmpl</Name>
            <Slot id="slotNum" optional="true" morphologicalRules="mrPl mrDu">
              <Name>Number</Name>
            </Slot>
            <Slot id="slotCase" optional="true" morphologicalRules="mrGen mrLoc">
              <Name>Case</Name>
            </Slot>
          </AffixTemplate>
        </AffixTemplates>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrPl" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>plural</Name><MorphemeId>PL</MorphemeId><Gloss>pl</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subPl">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>lar</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrDu" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>dual</Name><MorphemeId>DU</MorphemeId><Gloss>du</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subDu">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>ka</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrGen" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>genitive</Name><MorphemeId>GEN</MorphemeId><Gloss>gen</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subGen">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>in</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrLoc" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>locative</Name><MorphemeId>LOC</MorphemeId><Gloss>loc</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subLoc">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>ta</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eKala" partOfSpeech="posN"><Allomorphs><Allomorph id="aKala"><PhoneticShape>kala</PhoneticShape></Allomorph></Allomorphs><Gloss>pen</Gloss></LexicalEntry>
          <LexicalEntry id="eKama" partOfSpeech="posN"><Allomorphs><Allomorph id="aKama"><PhoneticShape>kama</PhoneticShape></Allomorph></Allomorphs><Gloss>lamp</Gloss></LexicalEntry>
          <LexicalEntry id="eKana" partOfSpeech="posN"><Allomorphs><Allomorph id="aKana"><PhoneticShape>kana</PhoneticShape></Allomorph></Allomorphs><Gloss>rope</Gloss></LexicalEntry>
          <LexicalEntry id="eKapa" partOfSpeech="posN"><Allomorphs><Allomorph id="aKapa"><PhoneticShape>kapa</PhoneticShape></Allomorph></Allomorphs><Gloss>hat</Gloss></LexicalEntry>
          <LexicalEntry id="eKara" partOfSpeech="posN"><Allomorphs><Allomorph id="aKara"><PhoneticShape>kara</PhoneticShape></Allomorph></Allomorphs><Gloss>rock</Gloss></LexicalEntry>
          <LexicalEntry id="eKasa" partOfSpeech="posN"><Allomorphs><Allomorph id="aKasa"><PhoneticShape>kasa</PhoneticShape></Allomorph></Allomorphs><Gloss>box</Gloss></LexicalEntry>
          <LexicalEntry id="eKata" partOfSpeech="posN"><Allomorphs><Allomorph id="aKata"><PhoneticShape>kata</PhoneticShape></Allomorph></Allomorphs><Gloss>door</Gloss></LexicalEntry>
          <LexicalEntry id="eKela" partOfSpeech="posN"><Allomorphs><Allomorph id="aKela"><PhoneticShape>kela</PhoneticShape></Allomorph></Allomorphs><Gloss>cup</Gloss></LexicalEntry>
          <LexicalEntry id="eKema" partOfSpeech="posN"><Allomorphs><Allomorph id="aKema"><PhoneticShape>kema</PhoneticShape></Allomorph></Allomorphs><Gloss>pot</Gloss></LexicalEntry>
          <LexicalEntry id="eKena" partOfSpeech="posN"><Allomorphs><Allomorph id="aKena"><PhoneticShape>kena</PhoneticShape></Allomorph></Allomorphs><Gloss>net</Gloss></LexicalEntry>
          <LexicalEntry id="eKepa" partOfSpeech="posN"><Allomorphs><Allomorph id="aKepa"><PhoneticShape>kepa</PhoneticShape></Allomorph></Allomorphs><Gloss>mat</Gloss></LexicalEntry>
          <LexicalEntry id="eKera" partOfSpeech="posN"><Allomorphs><Allomorph id="aKera"><PhoneticShape>kera</PhoneticShape></Allomorph></Allomorphs><Gloss>rod</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#
}

fn prefix_template_xml() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>PrefixPred</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAll">
        <Name>All</Name>
        <Segment segment="cA" /><Segment segment="cE" /><Segment segment="cI" /><Segment segment="cK" />
        <Segment segment="cL" /><Segment segment="cM" /><Segment segment="cN" /><Segment segment="cO" />
        <Segment segment="cP" /><Segment segment="cS" /><Segment segment="cT" /><Segment segment="cU" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S</Name>
        <AffixTemplates>
          <AffixTemplate id="tmplV" requiredPartsOfSpeech="posV" final="true">
            <Name>VerbTmpl</Name>
            <Slot id="slotTense" optional="true" morphologicalRules="mrNa mrTa">
              <Name>Tense</Name>
            </Slot>
            <Slot id="slotSubj" optional="false" morphologicalRules="mrNi mrTu">
              <Name>Subject</Name>
            </Slot>
          </AffixTemplate>
        </AffixTemplates>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrNi" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>1sg</Name><MorphemeId>SBJ1S</MorphemeId><Gloss>1sg</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subNi">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>ni</PhoneticShape></InsertSegments><CopyFromInput index="s1" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrTu" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>1pl</Name><MorphemeId>SBJ1P</MorphemeId><Gloss>1pl</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subTu">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>tu</PhoneticShape></InsertSegments><CopyFromInput index="s1" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrNa" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>prs</Name><MorphemeId>PRS</MorphemeId><Gloss>prs</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subNa">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>na</PhoneticShape></InsertSegments><CopyFromInput index="s1" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrTa" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>fut</Name><MorphemeId>FUT</MorphemeId><Gloss>fut</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subTa">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>ta</PhoneticShape></InsertSegments><CopyFromInput index="s1" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eKona" partOfSpeech="posV"><Allomorphs><Allomorph id="aKona"><PhoneticShape>kona</PhoneticShape></Allomorph></Allomorphs><Gloss>see</Gloss></LexicalEntry>
          <LexicalEntry id="eLeta" partOfSpeech="posV"><Allomorphs><Allomorph id="aLeta"><PhoneticShape>leta</PhoneticShape></Allomorph></Allomorphs><Gloss>bring</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#
}

fn ambiguous_xml() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>AmbigPred</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAll">
        <Name>All</Name>
        <Segment segment="cA" /><Segment segment="cK" /><Segment segment="cL" />
        <Segment segment="cM" /><Segment segment="cO" /><Segment segment="cT" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S</Name>
        <AffixTemplates>
          <AffixTemplate id="tmplN" requiredPartsOfSpeech="posN" final="true">
            <Name>N</Name>
            <Slot id="slotCase" optional="true" morphologicalRules="mrDat mrAcc">
              <Name>Case</Name>
            </Slot>
          </AffixTemplate>
        </AffixTemplates>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrDat" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>dative</Name><MorphemeId>DAT</MorphemeId><Gloss>dat</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subDat">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>ma</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrAcc" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>accusative</Name><MorphemeId>ACC</MorphemeId><Gloss>acc</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subAcc">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>ma</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eKola" partOfSpeech="posN"><Allomorphs><Allomorph id="aKola"><PhoneticShape>kola</PhoneticShape></Allomorph></Allomorphs><Gloss>tool</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#
}

fn turkish_xml() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>TurkPred</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cDotless"><Representations><Representation>ı</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cR"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="eIpin" partOfSpeech="posN"><Allomorphs><Allomorph id="aIpin"><PhoneticShape>ipin</PhoneticShape></Allomorph></Allomorphs><Gloss>cord</Gloss></LexicalEntry>
          <LexicalEntry id="eIsik" partOfSpeech="posN"><Allomorphs><Allomorph id="aIsik"><PhoneticShape>ısık</PhoneticShape></Allomorph></Allomorphs><Gloss>light</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#
}

fn supplied_doc(session: &Session, stems: &[&str]) -> (LexiconDocument, Vec<String>) {
    let lex = session.lexicon().unwrap();
    let sig = lex.catalog().signatures()[0].id.clone();
    let mut ids = Vec::new();
    for stem in stems {
        let added = lex
            .add(AddRequest {
                stem: (*stem).into(),
                gloss: String::new(),
                signatures: vec![sig.clone()],
                expected_revision: None,
            })
            .unwrap();
        ids.push(added.value.id.as_str().to_string());
    }
    (lex.export_document(), ids)
}

#[test]
fn suffixing_exact_prefix_returns_bare_and_inflected_with_rich_metadata() {
    let session = open_xml(suffix_template_xml());
    let reply = ask(&session, "predict", json!({"prefix": "kal"}));
    assert_eq!(reply["type"], "result", "{reply}");
    assert_eq!(reply["op"], "predict");
    assert_eq!(reply["prefix"], "kal");
    let cands = reply["candidates"].as_array().unwrap();
    let words: Vec<&str> = cands.iter().map(|c| c["word"].as_str().unwrap()).collect();
    assert!(words.contains(&"kala"), "missing bare stem: {words:?}");
    assert!(words.contains(&"kalalar"), "missing plural form: {words:?}");

    let plural = cands.iter().find(|c| c["word"] == "kalalar").unwrap();
    assert_eq!(plural["source"], "grammar");
    assert_eq!(plural["kind"], "prefix");
    assert_eq!(plural["verified"], true);
    assert_eq!(plural["edits"], 0);
    assert_eq!(plural["root"]["pos"], "posN");
    assert!(plural["root"]["stemClass"].as_str().is_some());
    let affixes = plural["affixes"].as_array().unwrap();
    assert_eq!(affixes.len(), 1);
    assert_eq!(affixes[0]["id"], "mrPl");
    assert!(
        affixes[0].get("slot").is_none(),
        "HC XML slot has no source_guid (aligned with batch --analyses --rules-fired): {}",
        affixes[0]
    );
    assert_eq!(affixes[0]["side"], "suffix");
    assert_eq!(affixes[0]["zone"], "suffix");
}

#[test]
fn prefixing_grammar_emits_prefix_branches_and_crosses_into_stems() {
    let session = open_xml(prefix_template_xml());

    let inside = ask(&session, "predict", json!({"prefix": "ni"}));
    assert_eq!(inside["type"], "result", "{inside}");
    let branches = inside["prefixBranches"].as_array().unwrap();
    assert!(!branches.is_empty(), "expected prefixBranches: {inside}");
    let surfaces: Vec<&str> = branches
        .iter()
        .map(|b| b["surfacePrefix"].as_str().unwrap())
        .collect();
    assert!(surfaces.contains(&"ni"), "{surfaces:?}");
    assert!(surfaces.contains(&"nina"), "{surfaces:?}");
    assert!(surfaces.contains(&"nita"), "{surfaces:?}");

    let crossing = ask(&session, "predict", json!({"prefix": "ninak"}));
    assert_eq!(crossing["type"], "result", "{crossing}");
    let words: Vec<&str> = crossing["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(
        words.contains(&"ninakona"),
        "expected prefixed verb ninakona: {words:?}"
    );
}

#[test]
fn single_root_paradigm_mode_works_for_official_and_supplied_roots() {
    let session = open_xml(suffix_template_xml());
    let (doc, ids) = supplied_doc(&session, &["pamu"]);
    let rep = ask(&session, "lexicon", json!({"document": doc}));
    assert_eq!(rep["type"], "result", "{rep}");

    let official = ask(&session, "predict", json!({"root": {"entryGuid": "eKala"}}));
    assert_eq!(official["type"], "result", "{official}");
    assert!(official.get("prefix").is_none());
    let off_words: Vec<&str> = official["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(off_words.contains(&"kala"), "{off_words:?}");
    assert!(off_words.contains(&"kalalar"), "{off_words:?}");

    let supplied = ask(
        &session,
        "predict",
        json!({"root": {"suppliedEntry": ids[0]}}),
    );
    assert_eq!(supplied["type"], "result", "{supplied}");
    let sup_cands = supplied["candidates"].as_array().unwrap();
    let sup_words: Vec<&str> = sup_cands
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(sup_words.contains(&"pamu"), "{sup_words:?}");
    assert!(sup_words.contains(&"pamular"), "{sup_words:?}");
    let bare = sup_cands.iter().find(|c| c["word"] == "pamu").unwrap();
    assert_eq!(bare["source"], "supplied");
    assert_eq!(bare["root"]["suppliedEntry"], ids[0]);
}

#[test]
fn supplied_root_is_not_starved_at_one_char_prefix() {
    let session = open_xml(suffix_template_xml());
    let (doc, ids) = supplied_doc(&session, &["kumu"]);
    let rep = ask(&session, "lexicon", json!({"document": doc}));
    assert_eq!(rep["type"], "result", "{rep}");

    let reply = ask(
        &session,
        "predict",
        json!({"prefix": "k", "maxStems": 8, "maxCandidates": 50}),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    let cands = reply["candidates"].as_array().unwrap();
    assert!(
        cands.iter().any(|c| {
            c["word"].as_str().is_some_and(|w| w.starts_with("kumu"))
                && c["root"]["suppliedEntry"] == ids[0]
        }),
        "expected supplied root kumu under reserved quota at 1-char prefix: {cands:?}"
    );
}

#[test]
fn preferred_shells_surface_rare_inflection_within_tight_budget() {
    let session = open_xml(suffix_template_xml());
    let reply = ask(
        &session,
        "predict",
        json!({
            "root": {"entryGuid": "eKala"},
            "maxSynthesized": 2,
            "preferredShells": [{"affixIds": ["mrDu", "mrLoc"]}]
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    let cands = reply["candidates"].as_array().unwrap();
    assert_eq!(
        cands[0]["word"], "kalakata",
        "preferred shell must lead: {cands:?}"
    );
}

#[test]
fn layer1_word_counts_doc_counts_max_checks_zero_and_doc_root_count() {
    let session = open_xml(suffix_template_xml());
    let stats = count_texts(&session, [std::io::Cursor::new("kala kalalar")], 1).unwrap();
    let wc = SurfaceWordCounts::from_entries([("kala", 2u32), ("kalata", 50u32)]);
    let wc_pairs = wc.to_sorted_pairs();
    let blob =
        encode_pack_morpheme_stats_with_words(&stats, None, None, None, None, Some(&wc_pairs))
            .unwrap();
    let decoded = decode_pack_morpheme_stats(&blob, 4 * 1024 * 1024).unwrap();
    assert_eq!(
        decoded.stats.inventory_digest,
        inventory_digest_of(session.grammar_of(0)).unwrap()
    );
    let training = Training::load(&session, &decoded.stats)
        .unwrap()
        .with_word_counts(Arc::new(
            SurfaceWordCounts::from_sorted_pairs(
                &decoded.word_counts.expect("TRNG v2 word counts"),
            )
            .unwrap(),
        ));
    session.replace_training_of(0, Some(training));
    let tr_reply = ask(
        &session,
        "predict",
        json!({
            "prefix": "kal",
            "suggestWeights": {"attestedWordWeight": 5.0}
        }),
    );
    assert_eq!(tr_reply["type"], "result", "{tr_reply}");
    assert_eq!(tr_reply["sources"]["trainingShape"], true);
    assert_eq!(tr_reply["sources"]["wordCounts"], true);
    let tr_cands = tr_reply["candidates"].as_array().unwrap();
    assert_eq!(
        tr_cands[0]["word"], "kalata",
        "TRNG word_counts must rank kalata first: {tr_cands:?}"
    );
    assert_eq!(tr_cands[0]["counts"]["training"], 50);

    // Open a document with maxChecks: 0 and verify raw doc word counts boost ranking with zero parsing.
    let doc_open = ask(
        &session,
        "documentStats",
        json!({
            "documentId": "d-raw",
            "replace": "kalain kalain kalain kalain kalain kala",
            "maxChecks": 0
        }),
    );
    assert_eq!(doc_open["type"], "result", "{doc_open}");
    let raw_reply = ask(
        &session,
        "predict",
        json!({
            "prefix": "kal",
            "documentId": "d-raw",
            "suggestWeights": {"docWordWeight": 5.0}
        }),
    );
    assert_eq!(raw_reply["type"], "result", "{raw_reply}");
    assert_eq!(raw_reply["sources"]["documentWords"], true);
    let raw_cands = raw_reply["candidates"].as_array().unwrap();
    assert_eq!(raw_cands[0]["word"], "kalain", "{raw_cands:?}");
    assert!(raw_cands[0]["counts"]["document"].as_u64().unwrap() >= 5);
    assert!(
        raw_cands[0]["counts"].get("docRootCount").is_none(),
        "maxChecks: 0 must not fabricate docRootCount: {}",
        raw_cands[0]
    );

    // Now step parsing so docRootCount appears on root-matched candidates.
    let stepped = ask(
        &session,
        "documentStats",
        json!({"documentId": "d-raw", "maxChecks": 10}),
    );
    assert_eq!(stepped["type"], "result", "{stepped}");
    let parsed_reply = ask(
        &session,
        "predict",
        json!({"prefix": "kal", "documentId": "d-raw"}),
    );
    assert_eq!(parsed_reply["type"], "result", "{parsed_reply}");
    let parsed_cand = parsed_reply["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["word"] == "kalain")
        .unwrap();
    assert!(
        parsed_cand["counts"]["docRootCount"].as_u64().unwrap() >= 1,
        "expected docRootCount after parsing: {parsed_cand}"
    );
}

#[test]
fn ambiguous_surface_emits_alternative_readings() {
    let session = open_xml(ambiguous_xml());
    let reply = ask(&session, "predict", json!({"prefix": "kolam"}));
    assert_eq!(reply["type"], "result", "{reply}");
    let cand = reply["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["word"] == "kolama")
        .expect("expected kolama");
    let alts = cand["alternativeReadings"]
        .as_array()
        .expect("expected alternativeReadings for ambiguous kolama");
    assert_eq!(alts.len(), 1, "{cand}");
    let mut ids = vec![
        cand["affixes"][0]["id"].as_str().unwrap(),
        alts[0]["affixes"][0]["id"].as_str().unwrap(),
    ];
    ids.sort();
    assert_eq!(ids, vec!["mrAcc", "mrDat"]);
}

#[test]
fn turkish_case_folding_distinguishes_dotted_and_dotless_i() {
    let session = open_xml_with_lang(turkish_xml(), "tr");

    // Composed Turkish dotted İ -> i matches "ipin", not "ısık".
    let dotted = ask(&session, "predict", json!({"prefix": "İp"}));
    assert_eq!(dotted["type"], "result", "{dotted}");
    let dotted_words: Vec<&str> = dotted["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(dotted_words.contains(&"ipin"), "{dotted_words:?}");
    assert!(!dotted_words.contains(&"ısık"), "{dotted_words:?}");

    // Decomposed I + U+0307 (canonically İ) also folds to i.
    let decomposed = ask(&session, "predict", json!({"prefix": "I\u{0307}p"}));
    assert_eq!(decomposed["type"], "result", "{decomposed}");
    let dec_words: Vec<&str> = decomposed["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(dec_words.contains(&"ipin"), "{dec_words:?}");

    // Dotless uppercase I -> ı matches "ısık", not "ipin".
    let dotless = ask(&session, "predict", json!({"prefix": "Is"}));
    assert_eq!(dotless["type"], "result", "{dotless}");
    let dotless_words: Vec<&str> = dotless["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(dotless_words.contains(&"ısık"), "{dotless_words:?}");
    assert!(!dotless_words.contains(&"ipin"), "{dotless_words:?}");
}

#[test]
fn bad_request_validation_refuses_invalid_inputs() {
    let session = open_xml(TOY_XML);

    let missing_both = ask(&session, "predict", json!({}));
    assert_eq!(missing_both["type"], "error", "{missing_both}");
    assert_eq!(missing_both["code"], "bad_request");

    let empty_prefix = ask(&session, "predict", json!({"prefix": ""}));
    assert_eq!(empty_prefix["type"], "error", "{empty_prefix}");
    assert_eq!(empty_prefix["code"], "bad_request");

    let edit1 = ask(&session, "predict", json!({"prefix": "mi", "maxEdits": 1}));
    assert_eq!(edit1["type"], "error", "{edit1}");
    assert_eq!(edit1["code"], "bad_request");
    assert_eq!(edit1["reason"], "unsupported_max_edits");

    let bad_entry = ask(
        &session,
        "predict",
        json!({"root": {"entryGuid": "no-such-entry"}}),
    );
    assert_eq!(bad_entry["type"], "error", "{bad_entry}");
    assert_eq!(bad_entry["code"], "bad_request");
    assert_eq!(bad_entry["reason"], "unknown_entry");

    let bad_msa = ask(
        &session,
        "predict",
        json!({"root": {"msaGuid": "no-such-msa"}}),
    );
    assert_eq!(bad_msa["type"], "error", "{bad_msa}");
    assert_eq!(bad_msa["code"], "bad_request");
    assert_eq!(bad_msa["reason"], "unknown_msa");

    let bad_sup = ask(
        &session,
        "predict",
        json!({"root": {"suppliedEntry": "pgl_missing"}}),
    );
    assert_eq!(bad_sup["type"], "error", "{bad_sup}");
    assert_eq!(bad_sup["code"], "bad_request");
    assert_eq!(bad_sup["reason"], "unknown_supplied_root");
}

#[test]
fn shape_top_seqs_and_reverse_mapper_order_by_descending_count() {
    let session = open_xml(suffix_template_xml());
    let stats = count_texts(
        &session,
        [std::io::Cursor::new("kalalar kamalar kanalar kalain kala")],
        1,
    )
    .unwrap();
    let training = Training::load(&session, &stats).unwrap();
    let mapper = training.mapper();
    let shape = training.shape();
    let grammar = session.grammar_of(0);
    let kala_entry = grammar
        .entries
        .iter()
        .find(|e| e.source_guid.as_deref() == Some("eKala"))
        .or_else(|| {
            grammar
                .entries
                .iter()
                .find(|e| grammar.morphemes[e.morpheme.0 as usize].xml_key == "eKala")
        })
        .expect("eKala entry");
    let dense_root = mapper
        .root_id_for_morpheme(kala_entry.morpheme.0 as usize)
        .expect("dense root id");
    let dense_class = shape.lexicon().root_class(dense_root);

    let root_top = shape.top_root_seqs(dense_root, 10);
    assert!(!root_top.is_empty());
    assert!(root_top.windows(2).all(|w| w[0].1 >= w[1].1));
    let root_key_sets: Vec<Vec<&str>> = root_top
        .iter()
        .map(|(seq, _)| {
            seq.iter()
                .map(|&id| mapper.affix_key(id).expect("affix key"))
                .collect()
        })
        .collect();
    assert!(
        root_key_sets.contains(&vec!["mrPl"]),
        "expected mrPl in root_top: {root_key_sets:?}"
    );

    let class_top = shape.top_class_seqs(dense_class, 3);
    assert!(!class_top.is_empty());
    assert!(class_top.windows(2).all(|w| w[0].1 >= w[1].1));
    let top_class_keys: Vec<&str> = class_top[0]
        .0
        .iter()
        .map(|&id| mapper.affix_key(id).expect("affix key"))
        .collect();
    assert_eq!(top_class_keys, vec!["mrPl"]);
    assert_eq!(shape.top_root_seqs(dense_root, 0).len(), 0);
    assert_eq!(shape.top_class_seqs(dense_class, 0).len(), 0);
}

#[test]
fn precomposed_non_ascii_prefix_and_decomposed_turkish_prefix_crossing() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>TurkNonAscii</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cG"><Representations><Representation>g</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cR"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cUml"><Representations><Representation>ü</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAll">
        <Name>All</Name>
        <Segment segment="cA" /><Segment segment="cE" /><Segment segment="cG" /><Segment segment="cI" />
        <Segment segment="cK" /><Segment segment="cL" /><Segment segment="cR" /><Segment segment="cUml" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S</Name>
        <AffixTemplates>
          <AffixTemplate id="tmplN" requiredPartsOfSpeech="posN" final="true">
            <Name>N</Name>
            <Slot id="slotPre" optional="true" morphologicalRules="mrI">
              <Name>Pre</Name>
            </Slot>
            <Slot id="slotPl" optional="true" morphologicalRules="mrLer">
              <Name>Pl</Name>
            </Slot>
          </AffixTemplate>
        </AffixTemplates>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrI" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>pre</Name><MorphemeId>PRE</MorphemeId><Gloss>pre</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subI">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>i</PhoneticShape></InsertSegments><CopyFromInput index="s1" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrLer" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>pl</Name><MorphemeId>PL</MorphemeId><Gloss>pl</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subLer">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>ler</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eGul" partOfSpeech="posN"><Allomorphs><Allomorph id="aGul"><PhoneticShape>gül</PhoneticShape></Allomorph></Allomorphs><Gloss>rose</Gloss></LexicalEntry>
          <LexicalEntry id="eKala" partOfSpeech="posN"><Allomorphs><Allomorph id="aKala"><PhoneticShape>kala</PhoneticShape></Allomorph></Allomorphs><Gloss>pen</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = open_xml_with_lang(xml, "tr");

    // Precomposed NFC `gü` must match synthesized `gül` and `güller`.
    let precomposed = ask(&session, "predict", json!({"prefix": "gü"}));
    assert_eq!(precomposed["type"], "result", "{precomposed}");
    let words: Vec<&str> = precomposed["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(words.contains(&"gül"), "missing gül: {words:?}");
    assert!(words.contains(&"güller"), "missing güller: {words:?}");

    // Decomposed Turkish `I\u{0307}k` crossing prefix `i-` must leave residual `k` (not `\u{0307}k`).
    let decomposed = ask(&session, "predict", json!({"prefix": "I\u{0307}k"}));
    assert_eq!(decomposed["type"], "result", "{decomposed}");
    let dec_words: Vec<&str> = decomposed["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(
        dec_words.contains(&"ikala"),
        "expected ikala crossing decomposed I+dot prefix: {dec_words:?}"
    );
}

#[test]
fn turkish_get_folded_and_small_max_work_and_multi_allomorph_root() {
    let counts = SurfaceWordCounts::from_entries([("İzmir", 50u32), ("Irmak", 30u32)]);
    assert_eq!(counts.get_folded("izmir", true), 50);
    assert_eq!(counts.get_folded("irmak", true), 0);
    assert_eq!(counts.get_folded("ırmak", true), 30);

    // Explicit root with two allomorphs synthesizes both in single-root paradigm mode.
    let multi_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>MultiAllo</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="eTwo" partOfSpeech="posN">
            <Allomorphs>
              <Allomorph id="aOne"><PhoneticShape>kala</PhoneticShape></Allomorph>
              <Allomorph id="aTwo"><PhoneticShape>bama</PhoneticShape></Allomorph>
            </Allomorphs>
            <Gloss>pair</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let multi = open_xml(multi_xml);
    let reply = ask(&multi, "predict", json!({"root": {"entryGuid": "eTwo"}}));
    assert_eq!(reply["type"], "result", "{reply}");
    let words: Vec<&str> = reply["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(words.contains(&"kala"), "{words:?}");
    assert!(words.contains(&"bama"), "{words:?}");

    // Tiny maxWork reports incomplete with stopReason work_limit.
    let session = open_xml(suffix_template_xml());
    let capped = ask(&session, "predict", json!({"prefix": "kal", "maxWork": 1}));
    assert_eq!(capped["type"], "result", "{capped}");
    assert_eq!(capped["complete"], false, "{capped}");
    assert_eq!(capped["stopReason"], "work_limit", "{capped}");
}

#[test]
fn overlap_keeps_attested_source_and_stage4_applies_shape_penalty() {
    let session = open_xml(suffix_template_xml());
    let stats = count_texts(
        &session,
        [std::io::Cursor::new("kalalar kamalar kanalar kala")],
        1,
    )
    .unwrap();
    let wc = SurfaceWordCounts::from_entries([("kala", 2u32)]);
    let wc_pairs = wc.to_sorted_pairs();
    let blob =
        encode_pack_morpheme_stats_with_words(&stats, None, None, None, None, Some(&wc_pairs))
            .unwrap();
    let decoded = decode_pack_morpheme_stats(&blob, 4 * 1024 * 1024).unwrap();
    let training = Training::load(&session, &decoded.stats)
        .unwrap()
        .with_word_counts(Arc::new(
            SurfaceWordCounts::from_sorted_pairs(&decoded.word_counts.unwrap()).unwrap(),
        ));
    session.replace_training_of(0, Some(training));

    let reply = ask(
        &session,
        "predict",
        json!({
            "prefix": "kal",
            "suggestWeights": {"unitsPerNat": 2.0, "attestedWordWeight": 0.0}
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    let cands = reply["candidates"].as_array().unwrap();
    let kala = cands.iter().find(|c| c["word"] == "kala").unwrap();
    assert_eq!(
        kala["source"], "attested",
        "Stage 4 overlap must not flip verified attested source: {kala}"
    );
    let kalalar = cands.iter().find(|c| c["word"] == "kalalar").unwrap();
    assert!(
        kalalar["costUnits"].as_u64().unwrap() > 10_000,
        "Stage 4 must pass synthesized reading into score_predict for Shape penalty: {kalalar}"
    );
}
