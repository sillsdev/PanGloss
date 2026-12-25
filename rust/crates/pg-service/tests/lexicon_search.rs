//! Service-level tests for the read-only `lexiconSearch` op.

use std::sync::Arc;

use pg_lexicon::{AddRequest, LexiconDocument};
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const SEARCH_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>LexiconSearchFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
      <PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech>
    </PartsOfSpeech>
    <HeadFeatures>
      <SymbolicFeature id="featTense">
        <Name>tense</Name>
        <Symbols>
          <Symbol id="symPst">PST</Symbol>
          <Symbol id="symPrs">PRS</Symbol>
        </Symbols>
      </SymbolicFeature>
    </HeadFeatures>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprIrreg">irregular</MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cc"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cd"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ce"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ce_acute"><Representations><Representation>e&#x0301;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cf"><Representations><Representation>f</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cg"><Representations><Representation>g</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ci"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cl"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cn"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="co"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cr"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cs"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cu"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cv"><Representations><Representation>v</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cw"><Representations><Representation>w</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRules="mrPref mrSuf mrInf">
        <Name>Morphology</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrPref" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>negation</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subPref">
                <MorphologicalInput><PhoneticSequence id="sPref"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>ta</PhoneticShape></InsertSegments><CopyFromInput index="sPref" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>NEG</MorphemeId>
            <Gloss>not</Gloss>
          </MorphologicalRule>
          <MorphologicalRule id="mrSuf" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>past</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subSuf">
                <MorphologicalInput><PhoneticSequence id="sSuf"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="sSuf" /><InsertSegments><PhoneticShape>ed</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <OutputHeadFeatures><FeatureValue feature="featTense" symbolValues="symPst" /></OutputHeadFeatures>
            <MorphemeId>PST</MorphemeId>
            <Gloss>past.tense</Gloss>
          </MorphologicalRule>
          <MorphologicalRule id="mrInf" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>inf</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subInf">
                <MorphologicalInput>
                  <PhoneticSequence id="sInf1"><SimpleContext naturalClass="ncAny" /></PhoneticSequence>
                  <PhoneticSequence id="sInf2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="sInf1" />
                  <InsertSegments><PhoneticShape>um</PhoneticShape></InsertSegments>
                  <CopyFromInput index="sInf2" />
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>ACT</MorphemeId>
            <Gloss>actor</Gloss>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate id="tmplV" requiredPartsOfSpeech="posV">
            <Name>VerbTemplate</Name>
            <Slot id="slotTense" optional="true" morphologicalRules="mrSuf"><Name>TenseSlot</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="eCafe" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aCafe"><PhoneticShape>cafe&#x0301;</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>CAFE</MorphemeId>
            <Gloss>coffee</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eGo" partOfSpeech="posV" ruleFeatures="mprIrreg">
            <Allomorphs>
              <Allomorph id="aGo"><PhoneticShape>go</PhoneticShape></Allomorph>
              <Allomorph id="aWent"><PhoneticShape>went</PhoneticShape></Allomorph>
            </Allomorphs>
            <AssignedHeadFeatures><FeatureValue feature="featTense" symbolValues="symPrs" /></AssignedHeadFeatures>
            <MorphemeId>GO</MorphemeId>
            <Gloss>go.PST</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eBat" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aBat"><PhoneticShape>bat</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>BAT</MorphemeId>
            <Gloss>flying mammal</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eCat" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aCat"><PhoneticShape>cat</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>CAT</MorphemeId>
            <Gloss>feline</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eKitabu" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKitabu"><PhoneticShape>kitabu</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KITABU</MorphemeId>
            <Gloss>Book</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
      <Stratum characterDefinitionTable="t1" morphologicalRules="mrCl">
        <Name>Clitics</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrCl" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>clitic</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subCl">
                <MorphologicalInput><PhoneticSequence id="sCl"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="sCl" /><InsertSegments><PhoneticShape>ku</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>CL</MorphemeId>
            <Gloss>locative.clitic</Gloss>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

fn session_of(xml: &str) -> Session {
    Session::open_hc_xml(xml, EngineConfig::cli().with_work_cap(5_000_000)).unwrap()
}

fn call_op(session: &Session, op: &str, mut req: Value) -> Value {
    req["id"] = json!("ls-1");
    req["op"] = json!(op);
    let response = match Request::from_value(req) {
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

fn search(session: &Session, req: Value) -> Value {
    let ans = call_op(session, "lexiconSearch", req);
    assert_eq!(ans["type"], "result", "{ans}");
    assert_eq!(ans["op"], "lexiconSearch", "{ans}");
    ans
}

#[test]
fn exact_form_allomorph_gloss_token_and_feature_matching() {
    let session = session_of(SEARCH_XML);

    // Exact form match.
    let res = search(&session, json!({"query": "kitabu"}));
    assert_eq!(res["totalMatched"], 1, "{res}");
    assert_eq!(res["didYouMean"], Value::Null, "{res}");
    let row = &res["rows"][0];
    assert_eq!(row["form"], "kitabu");
    assert_eq!(row["matchedField"], "form");
    assert_eq!(row["matchedSpans"], json!([{"start": 0, "end": 6}]));
    assert_eq!(row["score"], 0.0);

    // Allomorph match (`went` is the second allomorph of `go`).
    let res = search(&session, json!({"query": "went"}));
    assert_eq!(res["rows"][0]["form"], "go", "{res}");
    assert_eq!(res["rows"][0]["allomorphs"], json!(["go", "went"]));
    assert_eq!(res["rows"][0]["matchedField"], "allomorph");
    assert_eq!(
        res["rows"][0]["matchedSpans"],
        json!([{"start": 0, "end": 4}])
    );
    assert_eq!(res["rows"][0]["score"], 0.0);

    // Gloss token match: `PST` matches `go.PST` cleanly as a token match (`3..6`).
    let res = search(&session, json!({"query": "PST", "wholeWord": true}));
    let pst_forms: Vec<&str> = res["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["form"].as_str().unwrap())
        .collect();
    assert!(pst_forms.contains(&"go"), "{res}");
    assert!(pst_forms.contains(&"-ed"), "{res}");
    let go_row = res["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["form"] == "go")
        .unwrap();
    assert_eq!(go_row["matchedField"], "gloss");
    assert_eq!(go_row["matchedSpans"], json!([{"start": 3, "end": 6}]));

    // `go` matches `go` exact on form (0.0), and `go` on gloss `go.PST` is also a token match.
    let res = search(&session, json!({"query": "go", "wholeWord": true}));
    assert_eq!(res["rows"][0]["form"], "go");
    assert_eq!(res["rows"][0]["matchedField"], "form");

    // Feature abbreviation match (`irregular` MPR feature on `go`).
    let res = search(&session, json!({"query": "irregular"}));
    assert_eq!(res["rows"][0]["form"], "go", "{res}");
    assert_eq!(res["rows"][0]["matchedField"], "feature");
}

#[test]
fn case_folding_and_whole_word_filtering() {
    let session = session_of(SEARCH_XML);

    // Default case-insensitive: `book` matches gloss `"Book"`.
    let insensitive = search(&session, json!({"query": "book"}));
    assert_eq!(insensitive["totalMatched"], 1, "{insensitive}");
    assert_eq!(insensitive["rows"][0]["form"], "kitabu");

    // Case-sensitive: `book` does NOT match `"Book"` non-fuzzily; only fuzzy if within distance 1.
    let sensitive_miss = search(&session, json!({"query": "book", "matchCase": true}));
    // `book` vs `Book` has 1 substitution (`b`->`B`), so it is fuzzy only with `didYouMean: "Book"`.
    assert_eq!(sensitive_miss["didYouMean"], "Book", "{sensitive_miss}");

    let sensitive_hit = search(&session, json!({"query": "Book", "matchCase": true}));
    assert_eq!(sensitive_hit["totalMatched"], 1, "{sensitive_hit}");
    assert_eq!(sensitive_hit["didYouMean"], Value::Null);
    assert_eq!(sensitive_hit["rows"][0]["score"], 0.0);

    // Substring match (`tabu` in `kitabu`) succeeds when `wholeWord` is false, fails when true.
    let sub_ok = search(&session, json!({"query": "tabu", "wholeWord": false}));
    assert_eq!(sub_ok["totalMatched"], 1, "{sub_ok}");
    assert_eq!(sub_ok["rows"][0]["form"], "kitabu", "{sub_ok}");
    assert_eq!(
        sub_ok["rows"][0]["matchedSpans"],
        json!([{"start": 2, "end": 6}])
    );
    assert!(sub_ok["rows"][0]["score"].as_f64().unwrap() < 0.5);

    let sub_blocked = search(&session, json!({"query": "tabu", "wholeWord": true}));
    assert_eq!(sub_blocked["totalMatched"], 0, "{sub_blocked}");
}

#[test]
fn missing_diacritic_and_combining_mark_forgiveness() {
    let session = session_of(SEARCH_XML);

    // `cafe` (no diacritic) matches `café` (NFC in output row) non-fuzzily!
    let res = search(&session, json!({"query": "cafe"}));
    assert_eq!(res["totalMatched"], 1, "{res}");
    assert_eq!(res["didYouMean"], Value::Null, "{res}");
    assert_eq!(res["rows"][0]["form"], "caf\u{00e9}");
    assert_eq!(res["rows"][0]["matchedField"], "form");
    // UTF-8 byte length of `"café"` in NFC is 5 bytes (`c`+`a`+`f`+`é` (2 bytes)).
    assert_eq!(
        res["rows"][0]["matchedSpans"],
        json!([{"start": 0, "end": 5}])
    );
    assert!(res["rows"][0]["score"].as_f64().unwrap() < 0.5, "{res}");

    // Exact NFD query `cafe\u{0301}` scores 0.0 (strictly better than stripped `cafe`).
    let exact = search(&session, json!({"query": "cafe\u{0301}"}));
    assert_eq!(exact["rows"][0]["score"], 0.0, "{exact}");
    assert!(
        exact["rows"][0]["score"].as_f64().unwrap() < res["rows"][0]["score"].as_f64().unwrap()
    );

    // Spacing combining mark (`Mc` vowel sign, e.g. Tamil `\u{0bbe}`) is also forgiven.
    let tamil_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>TamilMark</Name>
  <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
  <CharacterDefinitionTable id="t1"><Name>T</Name><SegmentDefinitions>
    <SegmentDefinition id="c_ka"><Representations><Representation>&#x0b95;&#x0bbe;</Representation><Representation>&#x0b95;</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions></CharacterDefinitionTable>
  <Strata><Stratum characterDefinitionTable="t1"><Name>S</Name>
    <LexicalEntries><LexicalEntry id="eKa" partOfSpeech="posN">
      <Allomorphs><Allomorph id="aKa"><PhoneticShape>&#x0b95;&#x0bbe;</PhoneticShape></Allomorph></Allomorphs>
    </LexicalEntry></LexicalEntries>
  </Stratum></Strata>
</Language></HermitCrabInput>"#;
    let tamil_session = session_of(tamil_xml);
    // Exact Tamil syllable with `ccc=0` vowel sign (`Mc`) must score 0.0, never fall back to fuzzy.
    let tamil_exact = search(&tamil_session, json!({"query": "\u{0b95}\u{0bbe}"}));
    assert_eq!(tamil_exact["totalMatched"], 1, "{tamil_exact}");
    assert_eq!(tamil_exact["didYouMean"], Value::Null, "{tamil_exact}");
    assert_eq!(tamil_exact["rows"][0]["form"], "\u{0b95}\u{0bbe}");
    assert_eq!(tamil_exact["rows"][0]["score"], 0.0, "{tamil_exact}");
    assert_eq!(
        tamil_exact["rows"][0]["matchedSpans"],
        json!([{"start": 0, "end": 6}])
    );

    // Missing Tamil vowel sign `\u{0b95}` still matches `\u{0b95}\u{0bbe}`, ranked as an edit (>= 1.0).
    let tamil_hit = search(&tamil_session, json!({"query": "\u{0b95}"}));
    assert_eq!(tamil_hit["totalMatched"], 1, "{tamil_hit}");
    assert_eq!(tamil_hit["didYouMean"], "\u{0b95}\u{0bbe}");
    assert_eq!(tamil_hit["rows"][0]["form"], "\u{0b95}\u{0bbe}");
    assert!(
        tamil_hit["rows"][0]["score"].as_f64().unwrap() >= 1.0,
        "{tamil_hit}"
    );
    assert_eq!(
        tamil_hit["rows"][0]["matchedSpans"],
        json!([{"start": 0, "end": 6}])
    );

    // Tamil prefix match with typed vowel signs outranks vowel-stripped whole-word matches.
    let tamil_rank_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>TamilRank</Name>
  <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
  <CharacterDefinitionTable id="t1"><Name>T</Name><SegmentDefinitions>
    <SegmentDefinition id="c_ca"><Representations><Representation>&#x0b9a;</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="c_l"><Representations><Representation>&#x0bb2;</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="c_v"><Representations><Representation>&#x0bb5;</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="c_n"><Representations><Representation>&#x0ba8;</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="c_t"><Representations><Representation>&#x0ba4;</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="c_nn"><Representations><Representation>&#x0ba9;</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="c_aa"><Representations><Representation>&#x0bbe;</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="c_i"><Representations><Representation>&#x0bbf;</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="c_e"><Representations><Representation>&#x0bc6;</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="c_ai"><Representations><Representation>&#x0bc8;</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="c_vir"><Representations><Representation>&#x0bcd;</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions></CharacterDefinitionTable>
  <Strata><Stratum characterDefinitionTable="t1"><Name>S</Name>
    <LexicalEntries>
      <LexicalEntry id="e1" partOfSpeech="posN"><Allomorphs><Allomorph id="a1"><PhoneticShape>&#x0b9a;&#x0bbe;&#x0bb2;&#x0bc8;</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
      <LexicalEntry id="e2" partOfSpeech="posN"><Allomorphs><Allomorph id="a2"><PhoneticShape>&#x0b9a;&#x0bbf;&#x0bb2;&#x0bc8;</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
      <LexicalEntry id="e3" partOfSpeech="posN"><Allomorphs><Allomorph id="a3"><PhoneticShape>&#x0b9a;&#x0bc6;&#x0bb2;&#x0bcd;&#x0bb5;&#x0ba8;&#x0bcd;&#x0ba4;&#x0ba9;&#x0bcd;</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
    </LexicalEntries>
  </Stratum></Strata>
</Language></HermitCrabInput>"#;
    let tamil_rank_session = session_of(tamil_rank_xml);
    let ranked = search(
        &tamil_rank_session,
        json!({"query": "\u{0b9a}\u{0bc6}\u{0bb2}\u{0bcd}"}),
    );
    assert_eq!(ranked["totalMatched"], 3, "{ranked}");
    assert_eq!(ranked["didYouMean"], Value::Null, "{ranked}");
    assert_eq!(
        ranked["rows"][0]["form"],
        "\u{0b9a}\u{0bc6}\u{0bb2}\u{0bcd}\u{0bb5}\u{0ba8}\u{0bcd}\u{0ba4}\u{0ba9}\u{0bcd}",
        "{ranked}"
    );
    assert!(ranked["rows"][0]["score"].as_f64().unwrap() < 0.5);
    assert!(ranked["rows"][1]["score"].as_f64().unwrap() >= 1.0);
    assert!(ranked["rows"][2]["score"].as_f64().unwrap() >= 1.0);

    // Kannada `\u{0c95}\u{0ccb}` (vowel sign decomposes into two `Mc` marks in NFD) matches exact & folded.
    let kannada_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>KannadaMark</Name>
  <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
  <CharacterDefinitionTable id="t1"><Name>T</Name><SegmentDefinitions>
    <SegmentDefinition id="c_ko"><Representations><Representation>&#x0c95;&#x0ccb;</Representation><Representation>&#x0c95;</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions></CharacterDefinitionTable>
  <Strata><Stratum characterDefinitionTable="t1"><Name>S</Name>
    <LexicalEntries><LexicalEntry id="eKo" partOfSpeech="posN">
      <Allomorphs><Allomorph id="aKo"><PhoneticShape>&#x0c95;&#x0ccb;</PhoneticShape></Allomorph></Allomorphs>
    </LexicalEntry></LexicalEntries>
  </Stratum></Strata>
</Language></HermitCrabInput>"#;
    let kannada_session = session_of(kannada_xml);
    let kannada_exact = search(&kannada_session, json!({"query": "\u{0c95}\u{0ccb}"}));
    assert_eq!(kannada_exact["totalMatched"], 1, "{kannada_exact}");
    assert_eq!(kannada_exact["rows"][0]["score"], 0.0, "{kannada_exact}");
    assert_eq!(
        kannada_exact["rows"][0]["matchedSpans"],
        json!([{"start": 0, "end": 6}])
    );
    let kannada_folded = search(&kannada_session, json!({"query": "\u{0c95}"}));
    assert_eq!(kannada_folded["totalMatched"], 1, "{kannada_folded}");
    assert!(
        kannada_folded["rows"][0]["score"].as_f64().unwrap() >= 1.0,
        "{kannada_folded}"
    );
}

#[test]
fn fuzzy_edits_did_you_mean_and_cost_table_weighting() {
    let session = session_of(SEARCH_XML);

    // Dropped letter (`kitbu` -> `kitabu`), extra letter (`kiitabu` -> `kitabu`), swapped (`iktbu` / `iktabu` -> `kitabu`).
    for typo in ["kitbu", "kiitabu", "iktabu"] {
        let res = search(&session, json!({"query": typo}));
        assert!(res["totalMatched"].as_u64().unwrap() >= 1, "{typo}: {res}");
        assert_eq!(res["rows"][0]["form"], "kitabu", "{typo}: {res}");
        assert_eq!(res["didYouMean"], "kitabu", "{typo}: {res}");
        assert!(res["rows"][0]["score"].as_f64().unwrap() >= 1.0, "{res}");
    }

    // With `sub["c"]["p"] = 0.2`, `cat` must outrank `bat` for query `pat`.
    let default_res = search(&session, json!({"query": "pat", "category": "N"}));
    assert_eq!(default_res["rows"][0]["form"], "bat", "{default_res}");
    assert_eq!(default_res["rows"][1]["form"], "cat", "{default_res}");

    let weighted_res = search(
        &session,
        json!({
            "query": "pat",
            "category": "N",
            "costTable": {
                "schema": "pangloss.costTable",
                "schemaVersion": 1,
                "id": "test-table",
                "version": "1",
                "source": "user",
                "sub": {"c": {"p": 0.2}}
            }
        }),
    );
    assert_eq!(weighted_res["rows"][0]["form"], "cat", "{weighted_res}");
    assert_eq!(weighted_res["rows"][1]["form"], "bat", "{weighted_res}");
    assert_eq!(weighted_res["didYouMean"], "cat");
    assert!(
        weighted_res["rows"][0]["score"].as_f64().unwrap()
            < weighted_res["rows"][1]["score"].as_f64().unwrap()
    );
}

#[test]
fn filters_counts_and_empty_query_browsing() {
    let session = session_of(SEARCH_XML);

    // Empty query browse returns all 9 entries (5 roots, 1 prefix, 1 suffix, 1 infix, 1 clitic).
    let browse = search(&session, json!({"query": "   "}));
    assert_eq!(browse["totalMatched"], 9, "{browse}");
    assert_eq!(browse["didYouMean"], Value::Null);
    assert_eq!(
        browse["counts"]["kind"],
        json!({"clitic": 1, "infix": 1, "prefix": 1, "root": 5, "suffix": 1})
    );
    assert_eq!(browse["counts"]["category"], json!({"N": 5, "V": 4}));
    assert_eq!(browse["counts"]["slot"], json!({"TenseSlot": 1}));

    // Limit truncates rows while `totalMatched` and `counts` reflect all matches.
    let limited = search(&session, json!({"query": "", "limit": 2}));
    assert_eq!(limited["rows"].as_array().unwrap().len(), 2);
    assert_eq!(limited["totalMatched"], 9);

    // Kind + category + slot filters.
    let suffixes = search(&session, json!({"query": "", "kind": "suffix"}));
    assert_eq!(suffixes["totalMatched"], 1, "{suffixes}");
    assert_eq!(suffixes["rows"][0]["form"], "-ed");
    assert_eq!(suffixes["rows"][0]["slot"], "TenseSlot");
    // Cross-filter facets keep other kinds visible in `counts.kind`.
    assert_eq!(suffixes["counts"]["kind"]["root"], 5);

    let slot_only = search(&session, json!({"query": "", "slot": "TenseSlot"}));
    assert_eq!(slot_only["totalMatched"], 1, "{slot_only}");
    assert_eq!(slot_only["rows"][0]["form"], "-ed");

    let verbs = search(&session, json!({"query": "", "category": "V"}));
    assert_eq!(verbs["totalMatched"], 4, "{verbs}");
}

#[test]
fn supplied_lexicon_entries_become_immediately_searchable_after_lexicon_op() {
    let session = session_of(SEARCH_XML);
    let lexicon = session.lexicon().unwrap();
    let n_sig = lexicon
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.pos.as_ref().is_some_and(|p| p.label == "N"))
        .unwrap()
        .id
        .clone();
    let mut document = lexicon.export_document();
    document.gloss_language = Some("en".into());
    lexicon.import_document(document).unwrap();
    lexicon
        .add(AddRequest {
            stem: "mwalimu".into(),
            gloss: "teacher".into(),
            signatures: vec![n_sig],
            expected_revision: None,
        })
        .unwrap();
    let doc: LexiconDocument = lexicon.export_document();

    // Fresh session searches before and after `lexicon` op.
    let session2 = session_of(SEARCH_XML);
    assert_eq!(
        search(&session2, json!({"query": "mwalimu"}))["totalMatched"],
        0
    );

    let replace = call_op(&session2, "lexicon", json!({"document": doc}));
    assert_eq!(replace["type"], "result", "{replace}");

    let found = search(&session2, json!({"query": "teacher"}));
    assert_eq!(found["totalMatched"], 1, "{found}");
    assert_eq!(found["rows"][0]["form"], "mwalimu");
    assert_eq!(found["rows"][0]["gloss"], "teacher");
    assert_eq!(found["rows"][0]["category"], "N");
    assert_eq!(found["rows"][0]["matchedField"], "gloss");
}

#[test]
fn snapshot_grammar_exposes_sense_entry_and_msa_guids() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/divergences/evidence/071/kat-snapshot.json");
    let loaded = pg_load::load(
        pg_load::Source::Path(&path),
        &pg_load::LoadOptions::default(),
    )
    .unwrap();
    let session = Session::open(
        Arc::clone(&loaded.grammar),
        GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    );
    let res = search(&session, json!({"query": "kat"}));
    assert!(res["totalMatched"].as_u64().unwrap() >= 1, "{res}");
    let row = &res["rows"][0];
    assert!(row["entryGuid"].is_string(), "{row}");
    assert!(row["msaGuid"].is_string(), "{row}");
    assert!(row["senseGuid"].is_string(), "{row}");
}

#[test]
fn validation_refuses_bad_requests() {
    let session = session_of(SEARCH_XML);

    for bad in [
        json!({"query": "a", "limit": 0}),
        json!({"query": "a", "limit": 501}),
        json!({"query": "a", "category": "  "}),
        json!({"query": "a", "slot": ""}),
        json!({"query": "a", "unknownField": true}),
    ] {
        let res = call_op(&session, "lexiconSearch", bad.clone());
        assert_eq!(res["type"], "error", "{bad}: {res}");
        assert_eq!(res["code"], "bad_request", "{bad}: {res}");
    }
}

#[test]
fn deduplicates_across_strata_and_counts_multi_slot_rules() {
    use pg_grammar::model::{
        AffixTemplateDef, AllomorphId, AllomorphOwner, AllomorphSource, MRuleId, MorphemeId,
        MorphemeInfo, RootAllomorphDef, SegmentedText, SlotDef, SourceMorphPlacement, StratumId,
        TemplateSlotZone,
    };

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/divergences/evidence/071/kat-snapshot.json");
    let loaded = pg_load::load(
        pg_load::Source::Path(&path),
        &pg_load::LoadOptions::default(),
    )
    .unwrap();
    let mut grammar = Arc::try_unwrap(loaded.grammar).unwrap();

    // Duplicate `kat` root in a second stratum with an additional allomorph, sharing `(entryGuid, msaGuid)`.
    let kat_idx = grammar
        .entries
        .iter()
        .position(|e| e.allomorphs.first().is_some_and(|a| a.shape.text == "kat"))
        .expect("kat root present");
    let orig_morpheme_id = grammar.entries[kat_idx].morpheme;
    let orig_info = grammar.morphemes[orig_morpheme_id.0 as usize].clone();
    let dup_morpheme_id = MorphemeId(grammar.morphemes.len() as u32);
    grammar.morphemes.push(MorphemeInfo {
        stratum: StratumId(1),
        xml_key: "kat_stratum1".to_string(),
        ..orig_info
    });
    let dup_entry_id = pg_grammar::model::LexEntryId(grammar.entries.len() as u32);
    let new_allo_id = AllomorphId(grammar.allomorph_owners.len() as u32);
    grammar
        .allomorph_owners
        .push(AllomorphOwner::Root(dup_entry_id, 0));
    grammar.allomorph_sources.push(AllomorphSource {
        form_guids: vec![Some("guid-kat-stratum1".to_string())],
        form_texts: vec![Some("kat-alt".to_string())],
        omitted: false,
        placement: SourceMorphPlacement::Append,
    });
    let dup_entry = pg_grammar::model::LexEntryDef {
        authored_id: grammar.entries[kat_idx].authored_id.clone(),
        source_guid: grammar.entries[kat_idx].source_guid.clone(),
        morpheme: dup_morpheme_id,
        syn_fs: grammar.entries[kat_idx].syn_fs,
        mpr: grammar.entries[kat_idx].mpr.clone(),
        partial_reason: None,
        allomorphs: vec![RootAllomorphDef {
            id: new_allo_id,
            xml_key: "a_kat_s1".to_string(),
            shape: SegmentedText {
                text: "kat-alt".to_string(),
                shape: grammar.entries[kat_idx].allomorphs[0].shape.shape.clone(),
            },
            is_bound: false,
            environments: Vec::new(),
            co_occurrence: Vec::new(),
            properties: Vec::new(),
            stem_name: None,
            is_pattern: false,
        }],
        family: grammar.entries[kat_idx].family,
        lexeme_morph_type: grammar.entries[kat_idx].lexeme_morph_type,
    };
    let kat_entry_guid = dup_entry.source_guid.clone().unwrap();
    grammar.entries.push(dup_entry);

    // Put the first morpheme-bearing rule into two slots so `counts.slot` tracks both slots.
    let rule_id = MRuleId(
        grammar
            .mrules
            .iter()
            .position(|r| r.morpheme().is_some())
            .expect("mrule present") as u32,
    );
    grammar.templates.push(AffixTemplateDef {
        source_guid: Some("tmpl-multi-slot".to_string()),
        name: Some("MultiSlotTmpl".to_string()),
        is_final: false,
        required_syn_fs: grammar.entries[kat_idx].syn_fs,
        slots: vec![
            SlotDef {
                source_guid: Some("slot-alpha-guid".to_string()),
                name: Some("SlotAlpha".to_string()),
                optional: true,
                zone: TemplateSlotZone::Suffix,
                rules: vec![rule_id, rule_id],
            },
            SlotDef {
                source_guid: Some("slot-beta-guid".to_string()),
                name: Some("SlotBeta".to_string()),
                optional: true,
                zone: TemplateSlotZone::Suffix,
                rules: vec![rule_id],
            },
        ],
    });

    let session = Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: "ef".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    );

    let kat_rows = search(&session, json!({"query": "kat", "wholeWord": true}));
    let kat_entry_rows: Vec<&Value> = kat_rows["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["entryGuid"] == kat_entry_guid)
        .collect();
    // Deduplicated to one row for `(entryGuid, senseGuid, msaGuid)`, with merged `kat-alt` allomorph.
    assert_eq!(kat_entry_rows.len(), 1, "{kat_rows}");
    let allomorphs = kat_entry_rows[0]["allomorphs"].as_array().unwrap();
    assert!(
        allomorphs.iter().any(|a| a == "kat-alt"),
        "expected merged second-stratum allomorph: {kat_entry_rows:?}"
    );

    // Multi-slot rule counts each distinct slot once per row (`SlotAlpha` once despite two refs, plus `SlotBeta`).
    let browse = search(&session, json!({"query": ""}));
    assert_eq!(browse["counts"]["slot"]["SlotAlpha"], 1, "{browse}");
    assert_eq!(browse["counts"]["slot"]["SlotBeta"], 1, "{browse}");
    assert_eq!(
        search(&session, json!({"query": "", "slot": "SlotBeta"}))["totalMatched"],
        1
    );
}

fn load_kat_snapshot() -> pg_snapshot::Snapshot {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/divergences/evidence/071/kat-snapshot.json");
    let text = std::fs::read_to_string(&path).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn session_of_snapshot(snapshot: &pg_snapshot::Snapshot) -> Session {
    let (grammar, _) = pg_grammar::compile::test_support::compile_grammar(snapshot).unwrap();
    Session::open(
        Arc::new(grammar),
        pg_service::GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

#[test]
fn multi_sense_entries_return_and_match_distinct_per_sense_glosses() {
    use pg_snapshot::lexicon::Sense;
    use pg_snapshot::WsForm;

    let mut snapshot = load_kat_snapshot();

    // Give root `kat` a second sense with a distinct gloss and a third with no gloss (entry fallback).
    let kat = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000030")
        .expect("kat entry");
    let kat_msa = kat.senses[0].msa.clone().unwrap();
    let kat_sense2 = "00000000-0000-0000-0000-000000000133".to_string();
    let kat_sense3 = "00000000-0000-0000-0000-000000000233".to_string();
    kat.senses.push(Sense {
        guid: kat_sense2.clone(),
        gloss: vec![WsForm {
            ws: "en".into(),
            form: "cougar".into(),
        }],
        definition: Vec::new(),
        msa: Some(kat_msa.clone()),
    });
    kat.senses.push(Sense {
        guid: kat_sense3.clone(),
        gloss: Vec::new(),
        definition: Vec::new(),
        msa: Some(kat_msa),
    });

    // Give suffix `-s` a second sense pointing to its existing MSA with a distinct gloss.
    let suf = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000050")
        .expect("-s entry");
    let suf_msa = suf.senses[0].msa.clone().unwrap();
    let suf_sense2 = "00000000-0000-0000-0000-000000000153".to_string();
    suf.senses.push(Sense {
        guid: suf_sense2.clone(),
        gloss: vec![WsForm {
            ws: "en".into(),
            form: "associative.plural".into(),
        }],
        definition: Vec::new(),
        msa: Some(suf_msa),
    });

    let session = session_of_snapshot(&snapshot);

    // Querying `kat` returns 3 rows, each with its own senseGuid and gloss (`None` for empty sense 3).
    let by_form = search(&session, json!({"query": "kat", "wholeWord": true}));
    let kat_rows: Vec<&Value> = by_form["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["entryGuid"] == "00000000-0000-0000-0000-000000000030")
        .collect();
    assert_eq!(kat_rows.len(), 3, "{by_form}");
    let gloss_of = |sid: &str| {
        kat_rows
            .iter()
            .find(|r| r["senseGuid"] == sid)
            .and_then(|r| r["gloss"].as_str())
    };
    assert_eq!(
        gloss_of("00000000-0000-0000-0000-000000000033"),
        Some("cat")
    );
    assert_eq!(gloss_of(&kat_sense2), Some("cougar"));
    assert_eq!(gloss_of(&kat_sense3), None);

    // Searching by the second root sense's gloss finds sense 2 alone.
    let by_root_gloss2 = search(&session, json!({"query": "cougar"}));
    assert_eq!(by_root_gloss2["totalMatched"], 1, "{by_root_gloss2}");
    assert_eq!(by_root_gloss2["rows"][0]["senseGuid"], kat_sense2);
    assert_eq!(by_root_gloss2["rows"][0]["gloss"], "cougar");
    assert_eq!(by_root_gloss2["rows"][0]["matchedField"], "gloss");

    // Searching by the second affix sense's gloss finds that affix sense.
    let by_affix_gloss2 = search(&session, json!({"query": "associative"}));
    assert_eq!(by_affix_gloss2["totalMatched"], 1, "{by_affix_gloss2}");
    assert_eq!(by_affix_gloss2["rows"][0]["senseGuid"], suf_sense2);
    assert_eq!(by_affix_gloss2["rows"][0]["gloss"], "associative.plural");
    assert_eq!(by_affix_gloss2["rows"][0]["matchedField"], "gloss");
}

#[test]
fn citation_form_returned_matched_and_omitted_when_absent() {
    use pg_snapshot::WsForm;

    let mut snapshot = load_kat_snapshot();

    // Root `kat`: set a distinct citationForm (with combining mark normalized to NFC on output).
    let kat = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000030")
        .expect("kat entry");
    kat.citation_form = vec![WsForm {
        ws: "fx".into(),
        form: "k\u{0061}\u{0301}ttus".into(),
    }];

    // Root `ranna`: clear citationForm so it must be omitted on the wire.
    let ranna = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000040")
        .expect("ranna entry");
    ranna.citation_form.clear();

    // Suffix `-s`: set a distinct citationForm.
    let suf = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000050")
        .expect("-s entry");
    suf.citation_form = vec![WsForm {
        ws: "fx".into(),
        form: "-es".into(),
    }];

    let session = session_of_snapshot(&snapshot);

    // Querying by distinct root citationForm (without diacritic) matches `citationForm`.
    let by_cit = search(&session, json!({"query": "kattus"}));
    assert_eq!(by_cit["totalMatched"], 1, "{by_cit}");
    let row = &by_cit["rows"][0];
    assert_eq!(row["form"], "kat");
    assert_eq!(row["citationForm"], "k\u{00e1}ttus");
    assert_eq!(row["matchedField"], "citationForm");
    // UTF-8 byte length of NFC "káttus" is 7 bytes (`k` + `á`(2) + `ttus`(4)).
    assert_eq!(row["matchedSpans"], json!([{"start": 0, "end": 7}]));

    // Querying by distinct affix citationForm matches `citationForm`.
    let by_suf_cit = search(&session, json!({"query": "-es", "wholeWord": true}));
    let suf_row = by_suf_cit["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["entryGuid"] == "00000000-0000-0000-0000-000000000050")
        .expect("affix row matched by citationForm");
    assert_eq!(suf_row["citationForm"], "-es");
    assert_eq!(suf_row["matchedField"], "citationForm");

    // Entry without citationForm omits the field completely on the wire.
    let ranna_res = search(&session, json!({"query": "ranna", "wholeWord": true}));
    assert_eq!(ranna_res["totalMatched"], 1, "{ranna_res}");
    assert!(
        ranna_res["rows"][0].get("citationForm").is_none(),
        "expected citationForm omitted when absent: {}",
        ranna_res["rows"][0]
    );

    // HC XML entries also omit citationForm.
    let xml_session = session_of(SEARCH_XML);
    let xml_res = search(&xml_session, json!({"query": "kitabu"}));
    assert!(xml_res["rows"][0].get("citationForm").is_none());
}

#[test]
fn grammar_id_unchanged_by_citation_form_and_per_sense_glosses() {
    use pg_service::GrammarIdParts;
    use pg_snapshot::lexicon::Sense;
    use pg_snapshot::WsForm;

    let mut snapshot = load_kat_snapshot();
    let kat = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000030")
        .expect("kat entry");
    kat.citation_form = vec![WsForm {
        ws: "fx".into(),
        form: "kattus".into(),
    }];
    let kat_msa = kat.senses[0].msa.clone().unwrap();
    kat.senses.push(Sense {
        guid: "00000000-0000-0000-0000-000000000333".into(),
        gloss: vec![WsForm {
            ws: "en".into(),
            form: "puma".into(),
        }],
        definition: Vec::new(),
        msa: Some(kat_msa),
    });

    let (grammar, _) = pg_grammar::compile::test_support::compile_grammar(&snapshot).unwrap();
    assert!(grammar
        .entry_citation_forms
        .contains_key("00000000-0000-0000-0000-000000000030"));
    assert!(grammar
        .sense_glosses
        .contains_key("00000000-0000-0000-0000-000000000333"));

    let (mut stripped, _) = pg_grammar::compile::test_support::compile_grammar(&snapshot).unwrap();
    stripped.entry_citation_forms.clear();
    stripped.sense_glosses.clear();

    let source = GrammarSource {
        semantic_hash: snapshot.grammar_hash(),
        writing_system_digest: Some(snapshot.writing_system_digest()),
    };
    let with_meta = Session::open(
        Arc::new(grammar),
        source.clone(),
        EngineConfig::cli(),
        LoadReport::default(),
    );
    let without_meta = Session::open(
        Arc::new(stripped),
        source.clone(),
        EngineConfig::cli(),
        LoadReport::default(),
    );

    let ready_with = with_meta.ready();
    let ready_without = without_meta.ready();
    let expected = GrammarIdParts::new(&source, &ready_with.engine);
    assert_eq!(ready_with.grammar_id, expected.id());
    assert_eq!(ready_with.grammar_id_parts.semantic, expected.semantic);
    assert_eq!(ready_with.grammar_id, ready_without.grammar_id);
    assert_eq!(
        ready_with.grammar_id_parts.semantic,
        ready_without.grammar_id_parts.semantic
    );
}

#[test]
fn lexeme_form_headword_homograph_and_circumfix_display() {
    use pg_snapshot::lexicon::{Allomorph, LexEntry, Msa, Sense};
    use pg_snapshot::morphology::MorphType;
    use pg_snapshot::WsForm;

    let mut snapshot = load_kat_snapshot();
    // `kat`: distinct citationForm ("kattus") vs lexemeForm ("kat"), homograph 2.
    let kat = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000030")
        .unwrap();
    kat.citation_form = vec![WsForm {
        ws: "fx".into(),
        form: "kattus".into(),
    }];
    snapshot
        .lexicon
        .homograph_numbers
        .insert("00000000-0000-0000-0000-000000000030".into(), 2);

    // `ranna`: no citationForm, so headword falls back to lexemeForm; homograph 0 omitted.
    let ranna = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000040")
        .unwrap();
    ranna.citation_form.clear();

    // Circumfix entry: display form is `ka- ... -ta`, real lexemeForm is `ka-...-ta`.
    let circ_guid = "00000000-0000-0000-0000-000000000060".to_string();
    let circ_msa = "00000000-0000-0000-0000-000000000062".to_string();
    let circ_sense = "00000000-0000-0000-0000-000000000063".to_string();
    snapshot.lexicon.entries.push(LexEntry {
        guid: circ_guid.clone(),
        citation_form: Vec::new(),
        lexeme_morph_type: MorphType::Circumfix,
        allomorphs: vec![
            Allomorph {
                guid: "00000000-0000-0000-0000-00000000006a".into(),
                morph_type: MorphType::Prefix,
                is_abstract: false,
                forms: vec![WsForm {
                    ws: "fx".into(),
                    form: "ka".into(),
                }],
                environments: Vec::new(),
                positions: Vec::new(),
                stem_name: None,
                inflection_classes: Vec::new(),
                ms_env_features: None,
                ms_env_part_of_speech: None,
                process: None,
            },
            Allomorph {
                guid: "00000000-0000-0000-0000-00000000006b".into(),
                morph_type: MorphType::Suffix,
                is_abstract: false,
                forms: vec![WsForm {
                    ws: "fx".into(),
                    form: "ta".into(),
                }],
                environments: Vec::new(),
                positions: Vec::new(),
                stem_name: None,
                inflection_classes: Vec::new(),
                ms_env_features: None,
                ms_env_part_of_speech: None,
                process: None,
            },
            Allomorph {
                guid: "00000000-0000-0000-0000-00000000006c".into(),
                morph_type: MorphType::Circumfix,
                is_abstract: false,
                forms: vec![WsForm {
                    ws: "fx".into(),
                    form: "ka...ta".into(),
                }],
                environments: Vec::new(),
                positions: Vec::new(),
                stem_name: None,
                inflection_classes: Vec::new(),
                ms_env_features: None,
                ms_env_part_of_speech: None,
                process: None,
            },
        ],
        msas: vec![Msa::Inflectional {
            guid: circ_msa.clone(),
            part_of_speech: Some("00000000-0000-0000-0000-00000000000c".into()),
            slots: vec!["00000000-0000-0000-0000-00000000000d".into()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: circ_sense,
            gloss: vec![WsForm {
                ws: "en".into(),
                form: "circumfix.pst".into(),
            }],
            definition: Vec::new(),
            msa: Some(circ_msa),
        }],
        entry_refs: Vec::new(),
    });

    let session = session_of_snapshot(&snapshot);

    let kat_res = search(
        &session,
        json!({"query": "kat", "entryGuids": ["00000000-0000-0000-0000-000000000030"]}),
    );
    let kat_row = &kat_res["rows"][0];
    assert_eq!(kat_row["form"], "kat");
    assert_eq!(kat_row["lexemeForm"], "kat");
    assert_eq!(kat_row["citationForm"], "kattus");
    assert_eq!(kat_row["headword"], "kattus");
    assert_eq!(kat_row["homograph"], 2);
    assert_eq!(kat_row["matchKind"], "exact");

    let ranna_res = search(
        &session,
        json!({"query": "ranna", "entryGuids": ["00000000-0000-0000-0000-000000000040"]}),
    );
    let ranna_row = &ranna_res["rows"][0];
    assert_eq!(ranna_row["lexemeForm"], "ranna");
    assert_eq!(ranna_row["headword"], "ranna");
    assert!(ranna_row.get("citationForm").is_none());
    assert!(ranna_row.get("homograph").is_none());

    let circ_res = search(
        &session,
        json!({"query": "circumfix.pst", "kind": "circumfix"}),
    );
    assert_eq!(circ_res["totalMatched"], 1, "{circ_res}");
    let circ_row = &circ_res["rows"][0];
    assert_eq!(circ_row["form"], "ka- ... -ta");
    assert_eq!(circ_row["lexemeForm"], "ka...ta");
    assert_eq!(circ_row["headword"], "ka...ta");
    assert_eq!(circ_row["kind"], "circumfix");
}

#[test]
fn gloss_ws_selection_multi_ws_map_and_fallback() {
    use pg_snapshot::WsForm;

    let mut snapshot = load_kat_snapshot();
    let kat = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000030")
        .unwrap();
    kat.senses[0].gloss = vec![
        WsForm {
            ws: "en".into(),
            form: "cat".into(),
        },
        WsForm {
            ws: "fr".into(),
            form: "chat".into(),
        },
    ];
    let session = session_of_snapshot(&snapshot);

    // Default WS returns `en` plus the full multi-WS `glosses` map.
    let def = search(
        &session,
        json!({"query": "kat", "entryGuids": ["00000000-0000-0000-0000-000000000030"]}),
    );
    assert_eq!(def["rows"][0]["gloss"], "cat");
    assert_eq!(def["rows"][0]["glossWs"], "en");
    assert_eq!(
        def["rows"][0]["glosses"],
        json!({"en": "cat", "fr": "chat"})
    );

    // Requesting `fr` selects and matches `chat`.
    let fr = search(&session, json!({"query": "chat", "glossWs": "FR"}));
    assert_eq!(fr["totalMatched"], 1, "{fr}");
    assert_eq!(fr["rows"][0]["gloss"], "chat");
    assert_eq!(fr["rows"][0]["glossWs"], "fr");
    assert_eq!(fr["rows"][0]["matchedField"], "gloss");
    assert_eq!(fr["rows"][0]["matchKind"], "exact");

    // Requesting an absent WS falls back cleanly and reports the actual returned `glossWs`.
    let de = search(
        &session,
        json!({"query": "kat", "glossWs": "de", "entryGuids": ["00000000-0000-0000-0000-000000000030"]}),
    );
    assert_eq!(de["rows"][0]["gloss"], "cat");
    assert_eq!(de["rows"][0]["glossWs"], "en");

    // Empty `glossWs` is rejected as bad_request.
    let err = call_op(
        &session,
        "lexiconSearch",
        json!({"query": "", "glossWs": "  "}),
    );
    assert_eq!(err["type"], "error", "{err}");
    assert_eq!(err["code"], "bad_request");
}

#[test]
fn guid_filters_match_case_insensitively_and_match_kind_distinguishes_tiers() {
    let snapshot = load_kat_snapshot();
    let session = session_of_snapshot(&snapshot);

    let by_entry = search(
        &session,
        json!({"query": "", "entryGuids": ["00000000-0000-0000-0000-000000000030".to_uppercase()]}),
    );
    assert_eq!(by_entry["totalMatched"], 1, "{by_entry}");
    assert!(by_entry["rows"][0].get("matchKind").is_none());

    let by_sense = search(
        &session,
        json!({"query": "", "senseGuids": ["00000000-0000-0000-0000-000000000043".to_uppercase()]}),
    );
    assert_eq!(by_sense["totalMatched"], 1, "{by_sense}");
    assert_eq!(by_sense["rows"][0]["form"], "ranna");

    let by_msa = search(
        &session,
        json!({"query": "", "msaGuids": ["00000000-0000-0000-0000-000000000052".to_uppercase()]}),
    );
    assert_eq!(by_msa["totalMatched"], 1, "{by_msa}");
    assert_eq!(
        by_msa["rows"][0]["entryGuid"],
        "00000000-0000-0000-0000-000000000050"
    );

    let empty_filter = search(&session, json!({"query": "", "entryGuids": []}));
    assert_eq!(empty_filter["totalMatched"], 0, "{empty_filter}");

    for field in ["entryGuids", "senseGuids", "msaGuids"] {
        let err = call_op(
            &session,
            "lexiconSearch",
            json!({"query": "", field: ["  "]}),
        );
        assert_eq!(err["type"], "error", "{err}");
        assert_eq!(err["code"], "bad_request", "{err}");
    }

    // Match kinds across exact, prefix, substring, and fuzzy tiers.
    let xml = session_of(SEARCH_XML);
    assert_eq!(
        search(&xml, json!({"query": "kitabu"}))["rows"][0]["matchKind"],
        "exact"
    );
    assert_eq!(
        search(&xml, json!({"query": "kit"}))["rows"][0]["matchKind"],
        "prefix"
    );
    assert_eq!(
        search(&xml, json!({"query": "tabu"}))["rows"][0]["matchKind"],
        "substring"
    );
    assert_eq!(
        search(&xml, json!({"query": "kitaba"}))["rows"][0]["matchKind"],
        "fuzzy"
    );
}

#[test]
fn grammar_id_unchanged_by_homograph_and_lexicon_catalog() {
    let mut snapshot = load_kat_snapshot();
    snapshot
        .lexicon
        .homograph_numbers
        .insert("00000000-0000-0000-0000-000000000030".into(), 3);
    let (with_catalog, _) = pg_grammar::compile::test_support::compile_grammar(&snapshot).unwrap();
    assert!(with_catalog.lexicon_catalog.is_some());

    let (mut without_catalog, _) =
        pg_grammar::compile::test_support::compile_grammar(&snapshot).unwrap();
    without_catalog.lexicon_catalog = None;

    let source = GrammarSource {
        semantic_hash: snapshot.grammar_hash(),
        writing_system_digest: Some(snapshot.writing_system_digest()),
    };
    let s1 = Session::open(
        Arc::new(with_catalog),
        source.clone(),
        EngineConfig::cli(),
        LoadReport::default(),
    );
    let s2 = Session::open(
        Arc::new(without_catalog),
        source,
        EngineConfig::cli(),
        LoadReport::default(),
    );
    assert_eq!(s1.ready().grammar_id, s2.ready().grammar_id);
}

#[test]
fn missing_lexeme_form_does_not_report_alternate_as_lexeme_form() {
    use pg_snapshot::lexicon::Allomorph;
    use pg_snapshot::morphology::MorphType;
    use pg_snapshot::WsForm;

    let mut snapshot = load_kat_snapshot();
    let kat = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == "00000000-0000-0000-0000-000000000030")
        .unwrap();
    kat.citation_form.clear();
    kat.allomorphs = vec![Allomorph {
        guid: "00000000-0000-0000-0000-00000000003a".into(),
        morph_type: MorphType::Stem,
        is_abstract: false,
        forms: vec![WsForm {
            ws: "fx".into(),
            form: "kat".into(),
        }],
        environments: Vec::new(),
        positions: Vec::new(),
        stem_name: None,
        inflection_classes: Vec::new(),
        ms_env_features: None,
        ms_env_part_of_speech: None,
        process: None,
    }];
    snapshot
        .lexicon
        .missing_lexeme_forms
        .insert("00000000-0000-0000-0000-000000000030".into());

    let session = session_of_snapshot(&snapshot);
    let res = search(
        &session,
        json!({"query": "kat", "entryGuids": ["00000000-0000-0000-0000-000000000030"]}),
    );
    assert_eq!(res["totalMatched"], 1, "{res}");
    assert_eq!(res["rows"][0]["form"], "kat");
    assert!(
        res["rows"][0].get("lexemeForm").is_none(),
        "alternate form must not masquerade as lexemeForm: {}",
        res["rows"][0]
    );
    assert!(
        res["rows"][0].get("headword").is_none(),
        "headword must be omitted when both citationForm and lexemeForm are absent: {}",
        res["rows"][0]
    );
}
