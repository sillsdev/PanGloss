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

    // Missing vowel sign `\u{0b95}` matches `\u{0b95}\u{0bbe}` non-fuzzily via diacritic folding.
    let tamil_hit = search(&tamil_session, json!({"query": "\u{0b95}"}));
    assert_eq!(tamil_hit["totalMatched"], 1, "{tamil_hit}");
    assert_eq!(tamil_hit["didYouMean"], Value::Null);
    assert_eq!(tamil_hit["rows"][0]["form"], "\u{0b95}\u{0bbe}");
    assert!(
        tamil_hit["rows"][0]["score"].as_f64().unwrap() < 0.1,
        "{tamil_hit}"
    );
    assert_eq!(
        tamil_hit["rows"][0]["matchedSpans"],
        json!([{"start": 0, "end": 6}])
    );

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
        kannada_folded["rows"][0]["score"].as_f64().unwrap() < 0.1,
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
    lexicon
        .set_gloss_language(pg_lexicon::SetGlossLanguageRequest {
            gloss_language: Some("en".into()),
            expected_revision: None,
        })
        .unwrap();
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
