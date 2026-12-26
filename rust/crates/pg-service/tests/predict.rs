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
fn preferred_frames_surface_rare_inflection_within_tight_budget() {
    let session = open_xml(suffix_template_xml());
    let reply = ask(
        &session,
        "predict",
        json!({
            "root": {"entryGuid": "eKala"},
            "maxSynthesized": 2,
            "preferredFrames": [{"affixIds": ["mrDu", "mrLoc"]}]
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    let cands = reply["candidates"].as_array().unwrap();
    assert_eq!(
        cands[0]["word"], "kalakata",
        "preferred frame must lead: {cands:?}"
    );

    // Zero legacy alias: the old wire name is rejected as an unknown field.
    let legacy = ask(
        &session,
        "predict",
        json!({
            "root": {"entryGuid": "eKala"},
            "preferredShells": [{"affixIds": ["mrDu", "mrLoc"]}]
        }),
    );
    assert_eq!(legacy["type"], "error", "{legacy}");
    assert_eq!(legacy["code"], "bad_request", "{legacy}");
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

    let edit2 = ask(&session, "predict", json!({"prefix": "mi", "maxEdits": 2}));
    assert_eq!(edit2["type"], "error", "{edit2}");
    assert_eq!(edit2["code"], "bad_request");
    assert_eq!(edit2["reason"], "unsupported_max_edits");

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

#[test]
fn edit1_turkish_stem_final_softening_returns_edit0_prefix_and_exact() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>TurSoften</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cIdotless"><Representations><Representation>ı</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAll">
        <Name>All</Name>
        <Segment segment="cA" /><Segment segment="cB" /><Segment segment="cI" />
        <Segment segment="cIdotless" /><Segment segment="cK" /><Segment segment="cP" />
        <Segment segment="cT" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="prVoicing">
        <Name>voicing</Name>
        <PhoneticInput><PhoneticSequence><Segment segment="cP" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><Segment segment="cB" /></PhoneticSequence></PhoneticOutput>
            <Environment>
              <RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="cIdotless" /></PhoneticSequence></PhoneticTemplate></RightEnvironment>
            </Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" phonologicalRules="prVoicing">
        <Name>S</Name>
        <AffixTemplates>
          <AffixTemplate id="tmplN" requiredPartsOfSpeech="posN" final="true">
            <Name>NounTmpl</Name>
            <Slot id="slotAcc" optional="true" morphologicalRules="mrAcc">
              <Name>Acc</Name>
            </Slot>
          </AffixTemplate>
        </AffixTemplates>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrAcc" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>acc</Name><MorphemeId>ACC</MorphemeId><Gloss>acc</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subAcc">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>ı</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eKitap" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKitap"><PhoneticShape>kitap</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>book</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = open_xml_with_lang(xml, "tr");

    // At maxEdits: 0, `kitab` misses root `kitap`.
    let exact0 = ask(
        &session,
        "predict",
        json!({"prefix": "kitab", "maxEdits": 0}),
    );
    assert_eq!(exact0["type"], "result", "{exact0}");
    assert!(
        exact0["candidates"].as_array().unwrap().is_empty(),
        "maxEdits: 0 must miss softened root: {exact0}"
    );

    // At maxEdits: 1, root `kitap` is reached at edit-1, synthesized to `kitabı`, and graded edits: 0 / kind: "prefix"!
    let edit1 = ask(
        &session,
        "predict",
        json!({"prefix": "kitab", "maxEdits": 1}),
    );
    assert_eq!(edit1["type"], "result", "{edit1}");
    let cands = edit1["candidates"].as_array().unwrap();
    let kitabi = cands
        .iter()
        .find(|c| c["word"] == "kitabı")
        .unwrap_or_else(|| panic!("expected kitabı in {edit1}"));
    assert_eq!(kitabi["edits"], 0, "{kitabi}");
    assert_eq!(kitabi["kind"], "prefix", "{kitabi}");

    // Full softened word `kitabı` matches root `kitap` via intermediate accept and returns exact!
    let full = ask(
        &session,
        "predict",
        json!({"prefix": "kitabı", "maxEdits": 1}),
    );
    assert_eq!(full["type"], "result", "{full}");
    let kitabi_exact = full["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["word"] == "kitabı")
        .unwrap_or_else(|| panic!("expected kitabı in {full}"));
    assert_eq!(kitabi_exact["edits"], 0, "{kitabi_exact}");
    assert_eq!(kitabi_exact["kind"], "exact", "{kitabi_exact}");

    // Turkish uppercase `I` folds to dotless `ı` at `maxEdits: 1`, matching `kitabı` at `edits: 0`.
    let upper_i = ask(
        &session,
        "predict",
        json!({"prefix": "kitabI", "maxEdits": 1}),
    );
    assert_eq!(upper_i["type"], "result", "{upper_i}");
    let upper_hit = upper_i["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["word"] == "kitabı")
        .unwrap_or_else(|| panic!("expected kitabı from kitabI: {upper_i}"));
    assert_eq!(upper_hit["edits"], 0, "{upper_hit}");
    assert_eq!(upper_hit["kind"], "exact", "{upper_hit}");
}

#[test]
fn edit1_typo_cost_table_ranks_cheaper_edit_first_and_matches_supplied_root() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>CostPred</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cX"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="eKala" partOfSpeech="posN"><Allomorphs><Allomorph id="aKala"><PhoneticShape>kala</PhoneticShape></Allomorph></Allomorphs><Gloss>pen</Gloss></LexicalEntry>
          <LexicalEntry id="eKola" partOfSpeech="posN"><Allomorphs><Allomorph id="aKola"><PhoneticShape>kola</PhoneticShape></Allomorph></Allomorphs><Gloss>cola</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = open_xml(xml);
    // Add a supplied `pgl_...` root `kela` found only at edit-1 from `kxla`.
    let (doc, ids) = supplied_doc(&session, &["kela"]);
    let supplied_id = &ids[0];
    let lex_reply = ask(&session, "lexicon", json!({ "document": doc }));
    assert_eq!(lex_reply["type"], "result", "{lex_reply}");

    let reply = ask(
        &session,
        "predict",
        json!({
            "prefix": "kxla",
            "maxEdits": 1,
            "costTable": {
                "schema": "pangloss.costTable",
                "schemaVersion": 1,
                "id": "test",
                "version": "1",
                "source": "user",
                "sub": {
                    "o": { "x": 0.05 },
                    "e": { "x": 0.5 },
                    "a": { "x": 2.0 }
                }
            }
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    let words: Vec<&str> = reply["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert_eq!(words, vec!["kola", "kela", "kala"], "{reply}");
    for c in reply["candidates"].as_array().unwrap() {
        assert_eq!(c["edits"], 1, "{c}");
        assert_eq!(c["kind"], "edit", "{c}");
    }
    let kela = reply["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["word"] == "kela")
        .unwrap();
    assert_eq!(kela["source"], "supplied", "{kela}");
    assert_eq!(
        kela["root"]["suppliedEntry"],
        supplied_id.as_str(),
        "{kela}"
    );

    // Malformed costTable is rejected with bad_request.
    let bad_ct = ask(
        &session,
        "predict",
        json!({
            "prefix": "kxla",
            "maxEdits": 1,
            "costTable": {
                "schema": "pangloss.costTable",
                "schemaVersion": 99,
                "id": "bad",
                "version": "1",
                "source": "user"
            }
        }),
    );
    assert_eq!(bad_ct["type"], "error", "{bad_ct}");
    assert_eq!(bad_ct["code"], "bad_request");
}

#[test]
fn edit1_attested_word_counts_prioritizes_exact_before_edit1() {
    let session = open_xml(suffix_template_xml());
    let wc = SurfaceWordCounts::from_entries([("kala", 2u32), ("kola", 500u32), ("kela", 10u32)]);
    let wc_pairs = wc.to_sorted_pairs();
    let stats = count_texts(&session, [std::io::Cursor::new("kala")], 1).unwrap();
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
        json!({"prefix": "kala", "maxEdits": 1}),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    let cands = reply["candidates"].as_array().unwrap();
    assert_eq!(
        cands[0]["word"], "kala",
        "exact match must precede higher-freq edit-1: {cands:?}"
    );
    assert_eq!(cands[0]["edits"], 0);
    assert!(
        cands
            .iter()
            .any(|c| c["word"] == "kola" && c["edits"] == 1 && c["kind"] == "edit"),
        "expected edit-1 attested hit kola: {cands:?}"
    );
}

#[test]
fn coalescence_table_matches_fused_prefix_pair_at_max_edits_zero() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>SwahiliCoalesce</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cW"><Representations><Representation>w</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAll">
        <Name>All</Name>
        <Segment segment="cA" /><Segment segment="cE" /><Segment segment="cK" />
        <Segment segment="cN" /><Segment segment="cO" /><Segment segment="cT" />
        <Segment segment="cU" /><Segment segment="cW" />
      </SegmentNaturalClass>
      <SegmentNaturalClass id="ncV">
        <Name>V</Name>
        <Segment segment="cA" /><Segment segment="cE" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="prGlide">
        <Name>uToW</Name>
        <PhoneticInput><PhoneticSequence><Segment segment="cU" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><Segment segment="cW" /></PhoneticSequence></PhoneticOutput>
            <Environment>
              <RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></RightEnvironment>
            </Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" phonologicalRules="prGlide">
        <Name>S</Name>
        <AffixTemplates>
          <AffixTemplate id="tmplV" requiredPartsOfSpeech="posV" final="true">
            <Name>VerbTmpl</Name>
            <Slot id="slotTense" optional="true" morphologicalRules="mrA mrE">
              <Name>Tense</Name>
            </Slot>
            <Slot id="slotSubj" optional="false" morphologicalRules="mrTu mrKu">
              <Name>Subject</Name>
            </Slot>
          </AffixTemplate>
        </AffixTemplates>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrTu" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>1pl</Name><MorphemeId>SBJ1P</MorphemeId><Gloss>1pl</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subTu">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>tu</PhoneticShape></InsertSegments><CopyFromInput index="s1" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrKu" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>inf</Name><MorphemeId>INF</MorphemeId><Gloss>inf</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subKu">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>ku</PhoneticShape></InsertSegments><CopyFromInput index="s1" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrA" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>prs</Name><MorphemeId>PRS</MorphemeId><Gloss>prs</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subA">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments><CopyFromInput index="s1" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrE" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>sbjv</Name><MorphemeId>SBJV</MorphemeId><Gloss>sbjv</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subE">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>e</PhoneticShape></InsertSegments><CopyFromInput index="s1" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eKona" partOfSpeech="posV">
            <Allomorphs><Allomorph id="aKona"><PhoneticShape>kona</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>see</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = open_xml(xml);

    // Raw literal `tua` does NOT match `twa`; coalescence table maps `tu- + a- -> twa-` at maxEdits: 0!
    let twa = ask(&session, "predict", json!({"prefix": "twa", "maxEdits": 0}));
    assert_eq!(twa["type"], "result", "{twa}");
    let branches = twa["prefixBranches"].as_array().unwrap();
    assert!(
        branches.iter().any(|b| b["surfacePrefix"] == "twa"
            && b["morphemes"].as_array().is_some_and(|m| m.len() == 2)),
        "expected coalesced 2-morpheme twa branch in {twa}"
    );
    let words: Vec<&str> = twa["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(words.contains(&"twakona"), "expected twakona: {twa}");

    // Case A: partial fused prefix `tw` still surfaces the `twa` branch at maxEdits: 0.
    let tw = ask(&session, "predict", json!({"prefix": "tw", "maxEdits": 0}));
    assert_eq!(tw["type"], "result", "{tw}");
    assert!(
        tw["prefixBranches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["surfacePrefix"] == "twa"),
        "expected twa branch from prefix tw: {tw}"
    );

    // Case B residual: `twak` splits as `twa` + `k` -> root `kona` -> `twakona`.
    let twak = ask(
        &session,
        "predict",
        json!({"prefix": "twak", "maxEdits": 0}),
    );
    assert_eq!(twak["type"], "result", "{twak}");
    let twak_words: Vec<&str> = twak["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    assert!(
        twak_words.contains(&"twakona"),
        "expected twakona from twak: {twak}"
    );

    // Also verify `kwe` (`ku- + e- -> kwe-`).
    let kwe = ask(&session, "predict", json!({"prefix": "kwe", "maxEdits": 0}));
    assert_eq!(kwe["type"], "result", "{kwe}");
    assert!(
        kwe["prefixBranches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["surfacePrefix"] == "kwe"),
        "expected kwe branch: {kwe}"
    );

    // Negative control: raw literal `tua` does NOT yield `twa` branch or `twakona`.
    let tua = ask(&session, "predict", json!({"prefix": "tua", "maxEdits": 0}));
    assert_eq!(tua["type"], "result", "{tua}");
    assert!(
        !tua["prefixBranches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["surfacePrefix"] == "twa"),
        "tua must not emit coalesced twa branch: {tua}"
    );
    assert!(
        !tua["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["word"] == "twakona"),
        "tua must not match twakona at maxEdits: 0: {tua}"
    );

    // Negative control: removing phonological rules prevents `twa` from matching at maxEdits: 0.
    let no_prules_xml = xml.replace(" phonologicalRules=\"prGlide\"", "");
    let no_prules = open_xml(&no_prules_xml);
    let twa_off = ask(
        &no_prules,
        "predict",
        json!({"prefix": "twa", "maxEdits": 0}),
    );
    assert_eq!(twa_off["type"], "result", "{twa_off}");
    assert!(
        twa_off["prefixBranches"].as_array().unwrap().is_empty(),
        "without prules, twa must not match: {twa_off}"
    );
    assert!(
        twa_off["candidates"].as_array().unwrap().is_empty(),
        "without prules, twa must return no candidates: {twa_off}"
    );
}

#[test]
fn coalescence_table_ignores_word_final_rules() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>WordFinalGuard</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAll">
        <Name>All</Name>
        <Segment segment="cA" /><Segment segment="cK" /><Segment segment="cN" />
        <Segment segment="cO" /><Segment segment="cT" /><Segment segment="cU" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="prFinalDrop">
        <Name>finalDrop</Name>
        <PhoneticInput><PhoneticSequence><Segment segment="cA" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><Segment segment="cO" /></PhoneticSequence></PhoneticOutput>
            <Environment>
              <RightEnvironment><PhoneticTemplate finalBoundaryCondition="true" /></RightEnvironment>
            </Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" phonologicalRules="prFinalDrop">
        <Name>S</Name>
        <AffixTemplates>
          <AffixTemplate id="tmplV" requiredPartsOfSpeech="posV" final="true">
            <Name>VerbTmpl</Name>
            <Slot id="slotTense" optional="true" morphologicalRules="mrNa"><Name>Tense</Name></Slot>
            <Slot id="slotSubj" optional="false" morphologicalRules="mrTu"><Name>Subject</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <MorphologicalRuleDefinitions>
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
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eKona" partOfSpeech="posV">
            <Allomorphs><Allomorph id="aKona"><PhoneticShape>kon</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>see</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = open_xml(xml);
    // Word-final rule `a -> o / _#` must NOT fire on `tu- + na-` because a stem follows `na-`.
    let bogus = ask(
        &session,
        "predict",
        json!({"prefix": "tuno", "maxEdits": 0}),
    );
    assert_eq!(bogus["type"], "result", "{bogus}");
    assert!(
        !bogus["prefixBranches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["surfacePrefix"] == "tuno"),
        "word-final _# rule must not pollute prefixBranches with tuno: {bogus}"
    );
}

#[test]
fn coalescence_table_rejects_single_root_stem_initial_context_rule() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>StemInitGuard</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAll">
        <Name>All</Name>
        <Segment segment="cA" /><Segment segment="cK" /><Segment segment="cN" />
        <Segment segment="cO" /><Segment segment="cP" /><Segment segment="cT" /><Segment segment="cU" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="prBeforeP">
        <Name>beforeP</Name>
        <PhoneticInput><PhoneticSequence><Segment segment="cA" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><Segment segment="cO" /></PhoneticSequence></PhoneticOutput>
            <Environment>
              <RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="cP" /></PhoneticSequence></PhoneticTemplate></RightEnvironment>
            </Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" phonologicalRules="prBeforeP">
        <Name>S</Name>
        <AffixTemplates>
          <AffixTemplate id="tmplV" requiredPartsOfSpeech="posV" final="true">
            <Name>VerbTmpl</Name>
            <Slot id="slotTense" optional="true" morphologicalRules="mrNa"><Name>Tense</Name></Slot>
            <Slot id="slotSubj" optional="false" morphologicalRules="mrTu"><Name>Subject</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <MorphologicalRuleDefinitions>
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
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eKona" partOfSpeech="posV"><Allomorphs><Allomorph id="aKona"><PhoneticShape>kon</PhoneticShape></Allomorph></Allomorphs><Gloss>see</Gloss></LexicalEntry>
          <LexicalEntry id="ePona" partOfSpeech="posV"><Allomorphs><Allomorph id="aPona"><PhoneticShape>pon</PhoneticShape></Allomorph></Allomorphs><Gloss>heal</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = open_xml(xml);
    // `a -> o / _p` triggers only on `pon`, not `kon`; two-probe consensus must reject it.
    let reply = ask(
        &session,
        "predict",
        json!({"prefix": "tuno", "maxEdits": 0}),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    assert!(
        !reply["prefixBranches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["surfacePrefix"] == "tuno"),
        "stem-initial context rule must not pollute global coalescence table with tuno: {reply}"
    );
}

#[test]
fn predict_cache_hits_and_isolates_doc_lexicon_weights_frames_and_cost_table() {
    let session = open_xml(suffix_template_xml());
    let first = ask(&session, "predict", json!({"prefix": "kal"}));
    assert_eq!(first["type"], "result", "{first}");
    assert_eq!(first["complete"], true, "{first}");
    let stats_after_first = session.overlay.predictions.lock().unwrap().stats();
    assert_eq!(stats_after_first.insertions, 1);
    assert_eq!(stats_after_first.hits, 0);

    // Identical repeat hits PredictCache.
    let second = ask(&session, "predict", json!({"prefix": "kal"}));
    assert_eq!(second["candidates"], first["candidates"]);
    let stats_after_second = session.overlay.predictions.lock().unwrap().stats();
    assert_eq!(stats_after_second.hits, 1);

    // Changing suggestWeights never collides with the cached entry.
    let weighted = ask(
        &session,
        "predict",
        json!({"prefix": "kal", "suggestWeights": {"attestedWordWeight": 2.0}}),
    );
    assert_eq!(weighted["type"], "result", "{weighted}");
    assert_eq!(
        session.overlay.predictions.lock().unwrap().stats().misses,
        2
    );

    // Changing preferredFrames never collides.
    let framed = ask(
        &session,
        "predict",
        json!({"prefix": "kal", "preferredFrames": [{"affixIds": ["PL"]}]}),
    );
    assert_eq!(framed["type"], "result", "{framed}");
    assert_eq!(
        session.overlay.predictions.lock().unwrap().stats().misses,
        3
    );

    // Changing costTable never collides.
    let costed = ask(
        &session,
        "predict",
        json!({
            "prefix": "kal",
            "maxEdits": 1,
            "costTable": {
                "schema": "pangloss.costTable",
                "schemaVersion": 1,
                "id": "ct-1",
                "version": "1",
                "source": "user",
                "defaultCosts": {"sub": 0.5}
            }
        }),
    );
    assert_eq!(costed["type"], "result", "{costed}");
    assert_eq!(
        session.overlay.predictions.lock().unwrap().stats().misses,
        4
    );

    // Open two documents; editing doc-a invalidates doc-a without contaminating doc-b or doc-free.
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "doc-a", "replace": "kalata kalata", "maxChecks": 0})
        )["type"],
        "result"
    );
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "doc-b", "replace": "kalain kalain", "maxChecks": 0})
        )["type"],
        "result"
    );
    let a1 = ask(
        &session,
        "predict",
        json!({
            "prefix": "kal",
            "documentId": "doc-a",
            "suggestWeights": {"docWordWeight": 5.0}
        }),
    );
    let b1 = ask(
        &session,
        "predict",
        json!({
            "prefix": "kal",
            "documentId": "doc-b",
            "suggestWeights": {"docWordWeight": 5.0}
        }),
    );
    assert_eq!(a1["candidates"][0]["word"], "kalata", "{a1}");
    assert_eq!(b1["candidates"][0]["word"], "kalain", "{b1}");

    // Bump doc-a word_version by replacing its text.
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "doc-a", "replace": "kalozu kalozu kalozu", "maxChecks": 0})
        )["type"],
        "result"
    );
    let a2 = ask(
        &session,
        "predict",
        json!({
            "prefix": "kal",
            "documentId": "doc-a",
            "suggestWeights": {"docWordWeight": 5.0}
        }),
    );
    assert_eq!(a2["candidates"][0]["word"], "kalozu", "{a2}");
    let hits_before_b2 = session.overlay.predictions.lock().unwrap().stats().hits;
    let b2 = ask(
        &session,
        "predict",
        json!({
            "prefix": "kal",
            "documentId": "doc-b",
            "suggestWeights": {"docWordWeight": 5.0}
        }),
    );
    assert_eq!(b2["candidates"][0]["word"], "kalain", "{b2}");
    assert_eq!(
        session.overlay.predictions.lock().unwrap().stats().hits,
        hits_before_b2 + 1,
        "editing doc-a must not evict doc-b"
    );

    // Adding a supplied root bumps lexicon revision and invalidates prior slot entries.
    let (doc, ids) = supplied_doc(&session, &["kalo"]);
    assert_eq!(
        ask(&session, "lexicon", json!({"document": doc}))["type"],
        "result"
    );
    let hits_before_rev = session.overlay.predictions.lock().unwrap().stats().hits;
    let after_lex = ask(&session, "predict", json!({"prefix": "kal"}));
    assert_eq!(after_lex["type"], "result", "{after_lex}");
    assert_eq!(
        session.overlay.predictions.lock().unwrap().stats().hits,
        hits_before_rev,
        "lexicon revision bump must miss old cached entry"
    );
    assert!(
        after_lex["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["root"]["suppliedEntry"] == ids[0]),
        "expected new supplied root after lexicon invalidation: {after_lex}"
    );

    // Closing and reopening the same documentId with different text must never serve stale PredictCache entries.
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "doc-reopen", "replace": "kalata kalata", "maxChecks": 0})
        )["type"],
        "result"
    );
    let reopen_1 = ask(
        &session,
        "predict",
        json!({
            "prefix": "kal",
            "documentId": "doc-reopen",
            "suggestWeights": {"docWordWeight": 5.0}
        }),
    );
    assert_eq!(reopen_1["candidates"][0]["word"], "kalata", "{reopen_1}");
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "doc-reopen", "close": true})
        )["type"],
        "result"
    );
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "doc-reopen", "replace": "kalozu kalozu", "maxChecks": 0})
        )["type"],
        "result"
    );
    let reopen_2 = ask(
        &session,
        "predict",
        json!({
            "prefix": "kal",
            "documentId": "doc-reopen",
            "suggestWeights": {"docWordWeight": 5.0}
        }),
    );
    assert_eq!(
        reopen_2["candidates"][0]["word"], "kalozu",
        "reopened doc-reopen must never hit stale closed PredictCache entry: {reopen_2}"
    );

    // Changing maxMemMib produces a distinct cache key.
    let misses_before_mem = session.overlay.predictions.lock().unwrap().stats().misses;
    let mem_reply = ask(
        &session,
        "predict",
        json!({"prefix": "kal", "maxMemMib": 16}),
    );
    assert_eq!(mem_reply["type"], "result", "{mem_reply}");
    assert_eq!(
        session.overlay.predictions.lock().unwrap().stats().misses,
        misses_before_mem + 1,
        "maxMemMib must participate in PredictKey"
    );
}

#[test]
fn attested_overlap_with_synthesis_still_enriches_alt_readings_and_rescores() {
    let session = open_xml(ambiguous_xml());
    let stats = count_texts(&session, [std::io::Cursor::new("kolama")], 1).unwrap();
    let wc = SurfaceWordCounts::from_entries([("kolama", 3u32)]);
    let blob = encode_pack_morpheme_stats_with_words(
        &stats,
        None,
        None,
        None,
        None,
        Some(&wc.to_sorted_pairs()),
    )
    .unwrap();
    let decoded = decode_pack_morpheme_stats(&blob, 4 * 1024 * 1024).unwrap();
    let training = Training::load(&session, &decoded.stats)
        .unwrap()
        .with_word_counts(Arc::new(
            SurfaceWordCounts::from_sorted_pairs(&decoded.word_counts.unwrap()).unwrap(),
        ));
    session.replace_training_of(0, Some(training));

    let cold = ask(
        &session,
        "predict",
        json!({
            "prefix": "kolam",
            "suggestWeights": {"unitsPerNat": 2.0, "attestedWordWeight": 0.0}
        }),
    );
    assert_eq!(cold["type"], "result", "{cold}");
    let cold_cand = cold["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["word"] == "kolama")
        .expect("kolama");
    assert_eq!(cold_cand["source"], "attested", "{cold_cand}");
    assert_eq!(cold_cand["verified"], true, "{cold_cand}");
    assert!(
        cold_cand["alternativeReadings"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "overlap with synthesis must still enrich all alternative readings: {cold_cand}"
    );

    // A second uncached call (different maxCandidates) with warm VerdictCache must produce identical costUnits.
    let warm = ask(
        &session,
        "predict",
        json!({
            "prefix": "kolam",
            "maxCandidates": 5,
            "suggestWeights": {"unitsPerNat": 2.0, "attestedWordWeight": 0.0}
        }),
    );
    let warm_cand = warm["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["word"] == "kolama")
        .expect("kolama");
    assert_eq!(
        warm_cand["costUnits"], cold_cand["costUnits"],
        "cold vs warm VerdictCache must produce identical costUnits for winning attested candidate"
    );
}

#[test]
fn predict_cap_reports_complete_true_and_protects_exact_supplied_stem_under_edit1() {
    // Build a grammar with many official stems within edit distance 1 of `bap` (`baa`, `bab`, ..., `baz`).
    let mut entries_xml = String::new();
    for ch in 'a'..='p' {
        entries_xml.push_str(&format!(
            r#"<LexicalEntry id="e_{ch}" partOfSpeech="posN"><Allomorphs><Allomorph id="a_{ch}"><PhoneticShape>ba{ch}u</PhoneticShape></Allomorph></Allomorphs><Gloss>g{ch}</Gloss></LexicalEntry>"#
        ));
    }
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>QuotaEdit1</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="cdt">
      <Name>CDT</Name>
      <SegmentDefinitions>
        {}
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum id="s0" characterDefinitionTable="cdt">
        <Name>Main</Name>
        <LexicalEntries>{entries_xml}</LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#,
        ('a'..='z')
            .map(|c| format!(
                r#"<SegmentDefinition id="s_{c}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"#
            ))
            .collect::<Vec<_>>()
            .join("")
    );
    let session = open_xml(&xml);
    let (doc, ids) = supplied_doc(&session, &["baqu"]);
    assert_eq!(
        ask(&session, "lexicon", json!({"document": doc}))["type"],
        "result"
    );

    // Under tight caps and maxEdits: 1, exact supplied `baqu` survives official edit-1 matches with complete: true.
    let reply = ask(
        &session,
        "predict",
        json!({
            "prefix": "baq",
            "maxEdits": 1,
            "maxStems": 4,
            "maxSynthesized": 4,
            "maxCandidates": 4
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    assert_eq!(reply["complete"], true, "{reply}");
    assert!(reply.get("stopReason").is_none(), "{reply}");
    let cands = reply["candidates"].as_array().unwrap();
    assert!(
        cands
            .iter()
            .any(|c| c["word"] == "baqu" && c["root"]["suppliedEntry"] == ids[0]),
        "exact supplied root baqu must survive official edit-1 competition: {cands:?}"
    );
}

#[test]
fn preferred_frames_do_not_evict_attested_or_doc_words_and_keep_tail_quota() {
    let stems = [
        "kala", "kama", "kana", "kapa", "kara", "kasa", "kata", "kela", "kema", "kena", "kepa",
        "kera", "kesa", "keta", "kila", "kima", "kina", "kipa", "kira", "kisa", "kita", "kola",
        "koma", "kona", "kopa",
    ];
    let mut entries_xml = String::new();
    for (i, stem) in stems.iter().enumerate() {
        entries_xml.push_str(&format!(
            r#"<LexicalEntry id="e_{i}" partOfSpeech="posN"><Allomorphs><Allomorph id="a_{i}"><PhoneticShape>{stem}</PhoneticShape></Allomorph></Allomorphs><Gloss>g{i}</Gloss></LexicalEntry>"#
        ));
    }
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>PrefQuota</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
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
        <SegmentDefinition id="cR"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAll">
        <Name>All</Name>
        <Segment segment="cA" /><Segment segment="cE" /><Segment segment="cI" /><Segment segment="cK" />
        <Segment segment="cL" /><Segment segment="cM" /><Segment segment="cN" /><Segment segment="cO" />
        <Segment segment="cP" /><Segment segment="cR" /><Segment segment="cS" /><Segment segment="cT" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S</Name>
        <AffixTemplates>
          <AffixTemplate id="tmplN" requiredPartsOfSpeech="posN" final="true">
            <Name>NounTmpl</Name>
            <Slot id="slotNum" optional="true" morphologicalRules="mrPl mrDu"><Name>Number</Name></Slot>
            <Slot id="slotCase" optional="true" morphologicalRules="mrGen mrLoc"><Name>Case</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrPl" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>plural</Name><MorphemeId>PL</MorphemeId><Gloss>pl</Gloss>
            <MorphologicalSubrules><MorphologicalSubrule id="subPl">
              <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>lar</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrDu" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>dual</Name><MorphemeId>DU</MorphemeId><Gloss>du</Gloss>
            <MorphologicalSubrules><MorphologicalSubrule id="subDu">
              <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>ka</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrGen" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>genitive</Name><MorphemeId>GEN</MorphemeId><Gloss>gen</Gloss>
            <MorphologicalSubrules><MorphologicalSubrule id="subGen">
              <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>in</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrLoc" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>locative</Name><MorphemeId>LOC</MorphemeId><Gloss>loc</Gloss>
            <MorphologicalSubrules><MorphologicalSubrule id="subLoc">
              <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s1" /><InsertSegments><PhoneticShape>ta</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>{entries_xml}</LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#
    );

    // Sub-case A: 15 TRNG attested words + 7 open-doc words vs 25 zero-count preferredFrames grammar words.
    let session = open_xml(&xml);
    let stem_class = session.lexicon().unwrap().catalog().signatures()[0]
        .id
        .as_str()
        .to_string();

    let stats = count_texts(&session, [std::io::Cursor::new("kala kalalar")], 1).unwrap();
    let trng_entries: Vec<(String, u32)> = stems[..15]
        .iter()
        .enumerate()
        .map(|(i, s)| (s.to_string(), 500u32 - (i as u32) * 10))
        .collect();
    let wc = SurfaceWordCounts::from_entries(trng_entries.iter().map(|(w, c)| (w.as_str(), *c)));
    let blob = encode_pack_morpheme_stats_with_words(
        &stats,
        None,
        None,
        None,
        None,
        Some(&wc.to_sorted_pairs()),
    )
    .unwrap();
    let decoded = decode_pack_morpheme_stats(&blob, 4 * 1024 * 1024).unwrap();
    let training = Training::load(&session, &decoded.stats)
        .unwrap()
        .with_word_counts(Arc::new(
            SurfaceWordCounts::from_sorted_pairs(&decoded.word_counts.unwrap()).unwrap(),
        ));
    session.replace_training_of(0, Some(training));

    let mut doc_tokens = Vec::new();
    for (i, s) in stems[15..22].iter().enumerate() {
        let count = 500usize - i * 50;
        for _ in 0..count {
            doc_tokens.push(*s);
        }
    }
    let doc_text = doc_tokens.join(" ");
    let doc_open = ask(
        &session,
        "documentStats",
        json!({"documentId": "d-pref", "replace": doc_text, "maxChecks": 0}),
    );
    assert_eq!(doc_open["type"], "result", "{doc_open}");

    let reply = ask(
        &session,
        "predict",
        json!({
            "prefix": "k",
            "documentId": "d-pref",
            "maxCandidates": 20,
            "maxStems": 32,
            "maxSynthesized": 64,
            "preferredFrames": [{"stemClass": stem_class, "affixIds": ["mrDu", "mrLoc"]}]
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    let cands = reply["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 20, "{cands:?}");

    // Leading 16 slots are strictly attested/open-doc words in frequency order.
    let leading_words: Vec<&str> = cands[..16]
        .iter()
        .map(|c| c["word"].as_str().unwrap())
        .collect();
    let mut expected_leading: Vec<&str> = stems[..15].to_vec();
    expected_leading.push(stems[15]);
    assert_eq!(
        leading_words, expected_leading,
        "top 16 slots must stay attested/open-doc in frequency order: {cands:?}"
    );
    for c in &cands[..16] {
        let tr = c["counts"]["training"].as_u64().unwrap();
        let doc = c["counts"]["document"].as_u64().unwrap();
        assert!(tr > 0 || doc > 0, "leading slot must be seen: {c}");
    }
    // Tail 4 slots hold unseen preferredFrames grammar words.
    for c in &cands[16..] {
        assert_eq!(c["source"], "grammar", "tail slot must be grammar: {c}");
        assert_eq!(c["counts"]["training"], 0, "{c}");
        assert_eq!(c["counts"]["document"], 0, "{c}");
        assert!(
            c["word"].as_str().unwrap().ends_with("kata"),
            "tail slot must match preferredFrame mrDu+mrLoc: {c}"
        );
    }
    let max_leading_cost = cands[..16]
        .iter()
        .map(|c| c["costUnits"].as_u64().unwrap())
        .max()
        .unwrap();
    let min_tail_cost = cands[16..]
        .iter()
        .map(|c| c["costUnits"].as_u64().unwrap())
        .min()
        .unwrap();
    assert!(
        max_leading_cost < min_tail_cost,
        "leading seen words must strictly out-score 0-count preferredFrames words: max_leading={max_leading_cost}, min_tail={min_tail_cost}"
    );

    // Same split holds with includeMetadata: false.
    let no_meta = ask(
        &session,
        "predict",
        json!({
            "prefix": "k",
            "documentId": "d-pref",
            "maxCandidates": 20,
            "maxStems": 32,
            "maxSynthesized": 64,
            "includeMetadata": false,
            "preferredFrames": [{"stemClass": stem_class, "affixIds": ["mrDu", "mrLoc"]}]
        }),
    );
    assert_eq!(no_meta["type"], "result", "{no_meta}");
    let nm_cands = no_meta["candidates"].as_array().unwrap();
    assert_eq!(
        nm_cands[..16]
            .iter()
            .map(|c| c["word"].as_str().unwrap())
            .collect::<Vec<_>>(),
        expected_leading,
        "includeMetadata: false must preserve leading seen words: {nm_cands:?}"
    );
    for c in &nm_cands[16..] {
        assert_eq!(c["source"], "grammar", "{c}");
        assert!(c["word"].as_str().unwrap().ends_with("kata"), "{c}");
    }

    // Sub-case B: doc-only (no TRNG word_counts), 22 open-doc words vs 25 preferredFrames grammar forms.
    let doc_session = open_xml(&xml);
    let mut doc_only_tokens = Vec::new();
    for (i, s) in stems[..22].iter().enumerate() {
        let count = 500usize - i * 10;
        for _ in 0..count {
            doc_only_tokens.push(*s);
        }
    }
    let doc_only_open = ask(
        &doc_session,
        "documentStats",
        json!({
            "documentId": "d-only",
            "replace": doc_only_tokens.join(" "),
            "maxChecks": 0
        }),
    );
    assert_eq!(doc_only_open["type"], "result", "{doc_only_open}");
    let doc_reply = ask(
        &doc_session,
        "predict",
        json!({
            "prefix": "k",
            "documentId": "d-only",
            "maxCandidates": 20,
            "maxStems": 32,
            "maxSynthesized": 64,
            "preferredFrames": [{"stemClass": stem_class, "affixIds": ["mrDu", "mrLoc"]}]
        }),
    );
    assert_eq!(doc_reply["type"], "result", "{doc_reply}");
    let doc_cands = doc_reply["candidates"].as_array().unwrap();
    assert_eq!(doc_cands.len(), 20, "{doc_cands:?}");
    assert_eq!(
        doc_cands[..16]
            .iter()
            .map(|c| c["word"].as_str().unwrap())
            .collect::<Vec<_>>(),
        stems[..16].to_vec(),
        "top 16 doc-only slots must stay in descending doc frequency order: {doc_cands:?}"
    );
    for c in &doc_cands[16..] {
        assert_eq!(c["source"], "grammar", "{c}");
        assert_eq!(c["counts"]["document"], 0, "{c}");
        assert!(c["word"].as_str().unwrap().ends_with("kata"), "{c}");
    }
    assert!(
        doc_cands
            .windows(2)
            .all(|w| w[0]["costUnits"].as_u64().unwrap() <= w[1]["costUnits"].as_u64().unwrap()),
        "costUnits must remain non-decreasing: {doc_cands:?}"
    );

    // Without preferredFrames, all 20 slots go to open-doc words.
    let no_pref = ask(
        &doc_session,
        "predict",
        json!({
            "prefix": "k",
            "documentId": "d-only",
            "maxCandidates": 20,
            "maxStems": 32,
            "maxSynthesized": 64
        }),
    );
    assert_eq!(no_pref["type"], "result", "{no_pref}");
    let np_cands = no_pref["candidates"].as_array().unwrap();
    assert_eq!(
        np_cands
            .iter()
            .map(|c| c["word"].as_str().unwrap())
            .collect::<Vec<_>>(),
        stems[..20].to_vec(),
        "without preferredFrames, all 20 slots must go to seen words: {np_cands:?}"
    );

    // preferredClasses alone must not evict open-doc words either.
    let pref_cls = ask(
        &doc_session,
        "predict",
        json!({
            "prefix": "k",
            "documentId": "d-only",
            "maxCandidates": 20,
            "maxStems": 32,
            "maxSynthesized": 64,
            "preferredClasses": [stem_class]
        }),
    );
    assert_eq!(pref_cls["type"], "result", "{pref_cls}");
    assert_eq!(
        pref_cls["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["word"].as_str().unwrap())
            .collect::<Vec<_>>(),
        stems[..20].to_vec(),
        "preferredClasses must not evict seen words: {pref_cls}"
    );

    // maxCandidates < 4 disables tail reservation so all 3 slots stay seen.
    let small_cap = ask(
        &doc_session,
        "predict",
        json!({
            "prefix": "k",
            "documentId": "d-only",
            "maxCandidates": 3,
            "maxStems": 32,
            "maxSynthesized": 64,
            "preferredFrames": [{"stemClass": stem_class, "affixIds": ["mrDu", "mrLoc"]}]
        }),
    );
    assert_eq!(small_cap["type"], "result", "{small_cap}");
    assert_eq!(
        small_cap["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["word"].as_str().unwrap())
            .collect::<Vec<_>>(),
        stems[..3].to_vec(),
        "maxCandidates < 4 must not reserve tail slots: {small_cap}"
    );

    // Single-root mode keeps full maxCandidates without tail-cap truncation.
    let single_root = ask(
        &doc_session,
        "predict",
        json!({
            "root": {"entryGuid": "e_0"},
            "maxCandidates": 4,
            "maxSynthesized": 16,
            "preferredFrames": [{"stemClass": stem_class, "affixIds": ["mrDu", "mrLoc"]}]
        }),
    );
    assert_eq!(single_root["type"], "result", "{single_root}");
    let sr_cands = single_root["candidates"].as_array().unwrap();
    assert_eq!(sr_cands.len(), 4, "{sr_cands:?}");
    assert_eq!(sr_cands[0]["word"], "kalakata", "{sr_cands:?}");
    for c in sr_cands {
        assert_eq!(c["root"]["entryGuid"], "e_0", "{c}");
    }

    // Sub-case C: cold vs warm VerdictCache parity when a count-1 seen word matches preferredFrames.
    let parity_session = open_xml(&xml);
    let p_stats = count_texts(
        &parity_session,
        [std::io::Cursor::new("kalalar kalakata")],
        1,
    )
    .unwrap();
    let p_wc = SurfaceWordCounts::from_entries([("kalalar", 500u32), ("kalakata", 1u32)]);
    let p_blob = encode_pack_morpheme_stats_with_words(
        &p_stats,
        None,
        None,
        None,
        None,
        Some(&p_wc.to_sorted_pairs()),
    )
    .unwrap();
    let p_decoded = decode_pack_morpheme_stats(&p_blob, 4 * 1024 * 1024).unwrap();
    let p_training = Training::load(&parity_session, &p_decoded.stats)
        .unwrap()
        .with_word_counts(Arc::new(
            SurfaceWordCounts::from_sorted_pairs(&p_decoded.word_counts.unwrap()).unwrap(),
        ));
    parity_session.replace_training_of(0, Some(p_training));

    let cold = ask(
        &parity_session,
        "predict",
        json!({
            "prefix": "kal",
            "maxCandidates": 20,
            "includeMetadata": true,
            "preferredFrames": [{"stemClass": stem_class, "affixIds": ["mrDu", "mrLoc"]}]
        }),
    );
    assert_eq!(cold["type"], "result", "{cold}");
    let cold_cands = cold["candidates"].as_array().unwrap();
    assert_eq!(
        cold_cands[0]["word"], "kalalar",
        "count-500 non-preferred seen word must stay ahead of count-1 preferred seen word on cold run: {cold_cands:?}"
    );
    assert_eq!(cold_cands[1]["word"], "kalakata", "{cold_cands:?}");
    assert!(
        cold_cands[0]["costUnits"].as_u64().unwrap() < cold_cands[1]["costUnits"].as_u64().unwrap(),
        "cold costUnits must not invert seen words: {cold_cands:?}"
    );

    // Warm VerdictCache run (PredictCache miss via maxCandidates: 10) must match cold order and costUnits.
    let warm = ask(
        &parity_session,
        "predict",
        json!({
            "prefix": "kal",
            "maxCandidates": 10,
            "includeMetadata": true,
            "preferredFrames": [{"stemClass": stem_class, "affixIds": ["mrDu", "mrLoc"]}]
        }),
    );
    assert_eq!(warm["type"], "result", "{warm}");
    let warm_cands = warm["candidates"].as_array().unwrap();
    assert_eq!(warm_cands[0]["word"], "kalalar", "{warm_cands:?}");
    assert_eq!(warm_cands[1]["word"], "kalakata", "{warm_cands:?}");
    assert_eq!(
        warm_cands[0]["costUnits"], cold_cands[0]["costUnits"],
        "cold vs warm costUnits must match for kalalar"
    );
    assert_eq!(
        warm_cands[1]["costUnits"], cold_cands[1]["costUnits"],
        "cold vs warm costUnits must match for kalakata"
    );
}
