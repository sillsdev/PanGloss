//! `find` op integration tests: grammar queries, wordforms, context windows, screen fallback, and caps.

use pg_parse::EngineConfig;
use pg_service::screen::BuildLimits;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("../../pg-parse/tests/data/trace-family.xml");

fn open_session(with_screen: bool, build_limits: Option<BuildLimits>) -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    let mut session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    if !with_screen {
        session = session.without_screen();
    }
    if let Some(limits) = build_limits {
        session = session.with_build_limits(limits);
    }
    session
}

fn ask(session: &Session, request: Value) -> Value {
    let mut line = request;
    line["id"] = json!("f");
    line["op"] = json!("find");
    let response = match Request::from_value(line) {
        Ok(req) => pg_service::handle(
            session,
            req,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

#[test]
fn affix_query_confirm_true_vs_false_uses_screen_and_parse() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ScreenableFindFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cf"><Representations><Representation>f</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ci"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cn"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="co"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cz"><Representations><Representation>z</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1" morphologicalRuleOrder="linear" morphologicalRules="mrPl">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrPl" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>plural</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subPl">
                <MorphologicalInput><PhoneticSequence id="stemPl"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stemPl" /><InsertSegments><PhoneticShape>on</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>PL</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eKib" partOfSpeech="posV">
            <Allomorphs><Allomorph id="aKib"><PhoneticShape>kib</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KIB</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="eFom" partOfSpeech="posV">
            <Allomorphs><Allomorph id="aFom"><PhoneticShape>fom</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>FOM</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("screenable grammar loads"));
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    let confirmed = ask(
        &session,
        json!({
            "text": "kib kibon fomon baz.",
            "queries": [{"name": "pl", "objects": [{"kind": "affix", "id": "mrPl"}]}],
            "context": {"unit": "words", "before": 1, "after": 1},
            "confirm": true,
        }),
    );
    assert_eq!(confirmed["type"], "result", "{confirmed}");
    assert_eq!(confirmed["screenStatus"], "built", "{confirmed}");
    let rows = confirmed["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{confirmed}");
    assert_eq!(rows[0]["type"], "find-row");
    assert_eq!(rows[0]["query"], "pl");
    assert_eq!(rows[0]["wordform"], "kibon");
    assert_eq!(rows[0]["outcome"], "confirmed");
    assert!(rows[0]["signature"].as_str().unwrap().contains("PL"));
    assert_eq!(rows[0]["left"], json!(["kib"]));
    assert_eq!(rows[0]["right"], json!(["fomon"]));
    assert_eq!(rows[0]["range"], json!({"start": 4, "end": 9}));
    assert_eq!(rows[0]["sentence"], 0);
    assert_eq!(rows[1]["wordform"], "fomon");
    assert_eq!(rows[1]["outcome"], "confirmed");

    let unconfirmed = ask(
        &session,
        json!({
            "text": "kib kibon fomon baz.",
            "queries": [{"name": "pl", "objects": [{"kind": "affix", "id": "mrPl"}]}],
            "confirm": false,
        }),
    );
    assert_eq!(unconfirmed["type"], "result", "{unconfirmed}");
    assert_eq!(unconfirmed["screenStatus"], "built", "{unconfirmed}");
    let urows = unconfirmed["rows"].as_array().unwrap();
    assert!(!urows.is_empty(), "{unconfirmed}");
    for row in urows {
        assert!(
            row["outcome"] == "maybe" || row["outcome"] == "undecided",
            "{row}"
        );
        assert!(row.get("signature").is_none(), "{row}");
    }
}

#[test]
fn wordform_query_with_words_and_sentence_context_and_spans() {
    let session = open_session(false, None);
    let text = "kib zod. Kibon vem fom. baz";

    let by_words = ask(
        &session,
        json!({
            "text": text,
            "queries": [{"name": "wf", "wordform": "kibon"}],
            "context": {"unit": "words", "before": 2, "after": 2},
            "confirm": true,
        }),
    );
    assert_eq!(by_words["type"], "result", "{by_words}");
    assert_eq!(by_words["screenStatus"], "not_needed", "{by_words}");
    let wrows = by_words["rows"].as_array().unwrap();
    assert_eq!(wrows.len(), 1, "{by_words}");
    assert_eq!(wrows[0]["wordform"], "Kibon");
    assert_eq!(wrows[0]["sentence"], 1);
    assert_eq!(wrows[0]["left"], json!(["kib", "zod"]));
    assert_eq!(wrows[0]["right"], json!(["vem", "fom"]));
    assert_eq!(wrows[0]["outcome"], "confirmed");
    assert!(wrows[0]["signature"].as_str().is_some());

    let by_sent = ask(
        &session,
        json!({
            "text": text,
            "queries": [{"name": "wf", "wordform": "kibon"}],
            "context": {"unit": "sentence", "before": 0, "after": 0},
            "confirm": true,
        }),
    );
    let srows = by_sent["rows"].as_array().unwrap();
    assert_eq!(srows.len(), 1, "{by_sent}");
    assert_eq!(srows[0]["left"], json!([]));
    assert_eq!(srows[0]["right"], json!(["vem", "fom"]));

    let by_sent_wide = ask(
        &session,
        json!({
            "text": text,
            "queries": [{"name": "wf", "wordform": "kibon"}],
            "context": {"unit": "sentence", "before": 1, "after": 1},
            "confirm": false,
        }),
    );
    let swrows = by_sent_wide["rows"].as_array().unwrap();
    assert_eq!(swrows[0]["left"], json!(["kib", "zod"]));
    assert_eq!(swrows[0]["right"], json!(["vem", "fom", "baz"]));

    let spanned = ask(
        &session,
        json!({
            "text": text,
            "spans": [{"start": 0, "end": 8}, {"start": 9, "end": 23}],
            "queries": [{"name": "wf", "wordform": "kibon"}],
            "context": {"unit": "words", "before": 2, "after": 2},
            "confirm": false,
        }),
    );
    let sprows = spanned["rows"].as_array().unwrap();
    assert_eq!(sprows.len(), 1, "{spanned}");
    assert_eq!(sprows[0]["left"], json!([]), "{spanned}");
    assert_eq!(sprows[0]["right"], json!(["vem", "fom"]), "{spanned}");

    let exact_miss = ask(
        &session,
        json!({
            "text": text,
            "queries": [{"name": "wf", "wordform": "kibon"}],
            "casePolicy": "exact",
        }),
    );
    assert_eq!(exact_miss["rows"].as_array().unwrap().len(), 0);
}

#[test]
fn fallback_when_screen_disabled_or_refused_still_confirms() {
    let disabled = open_session(false, None);
    let res = ask(
        &disabled,
        json!({
            "text": "kib kibon fomon",
            "queries": [{"name": "pl", "objects": [{"kind": "affix", "id": "mrPl"}]}],
            "confirm": true,
        }),
    );
    assert_eq!(res["type"], "result", "{res}");
    assert_eq!(res["screenStatus"], "disabled", "{res}");
    assert_eq!(res["rows"].as_array().unwrap().len(), 2, "{res}");

    let refused = open_session(
        true,
        Some(BuildLimits {
            bytes: 1,
            ..BuildLimits::default()
        }),
    );
    let r_unconf = ask(
        &refused,
        json!({
            "text": "kib kibon fomon",
            "queries": [{"name": "pl", "objects": [{"kind": "affix", "id": "mrPl"}]}],
            "confirm": false,
        }),
    );
    assert_eq!(r_unconf["type"], "result", "{r_unconf}");
    assert_eq!(r_unconf["screenStatus"], "refused", "{r_unconf}");
    assert_eq!(r_unconf["counts"]["undecided"], 3, "{r_unconf}");

    let r_conf = ask(
        &refused,
        json!({
            "text": "kib kibon fomon",
            "queries": [{"name": "pl", "objects": [{"kind": "affix", "id": "mrPl"}]}],
            "confirm": true,
        }),
    );
    assert_eq!(r_conf["type"], "result", "{r_conf}");
    assert_eq!(r_conf["screenStatus"], "refused", "{r_conf}");
    assert_eq!(r_conf["counts"]["confirmed"], 2, "{r_conf}");
    assert_eq!(r_conf["rows"][0]["wordform"], "kibon");
    assert_eq!(r_conf["rows"][1]["wordform"], "fomon");
}

#[test]
fn undecided_screen_verdict_is_parsed_never_dropped() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>UndecidedScreenFindFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ci"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cn"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="co"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="pDel">
        <Name>delA</Name>
        <PhoneticInput><PhoneticSequence><Segment segment="ca" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence /></PhoneticOutput>
            <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="ck" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="table1" morphologicalRuleOrder="linear" morphologicalRules="mrPl" phonologicalRules="pDel">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrPl" partial="true" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>plural</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subPl">
                <MorphologicalInput><PhoneticSequence id="stemPl"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stemPl" /><InsertSegments><PhoneticShape>on</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>PL</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eKib" partOfSpeech="posV">
            <Allomorphs><Allomorph id="aKib"><PhoneticShape>kib</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KIB</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("phon-rule grammar loads"));
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "de".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    let unconf = ask(
        &session,
        json!({
            "text": "kibon",
            "queries": [{"name": "ph", "objects": [{"kind": "phon-rule", "id": "pDel"}]}],
            "confirm": false,
        }),
    );
    assert_eq!(unconf["type"], "result", "{unconf}");
    assert_eq!(unconf["screenStatus"], "built", "{unconf}");
    assert_eq!(unconf["counts"]["undecided"], 1, "{unconf}");
    assert_eq!(unconf["rows"][0]["outcome"], "undecided", "{unconf}");

    let conf = ask(
        &session,
        json!({
            "text": "kibon",
            "queries": [{"name": "ph", "objects": [{"kind": "phon-rule", "id": "pDel"}]}],
            "confirm": true,
        }),
    );
    assert_eq!(conf["type"], "result", "{conf}");
    assert_eq!(conf["screenStatus"], "built", "{conf}");
    assert_eq!(conf["counts"]["maybe"], 1, "{conf}");
    assert_eq!(conf["rows"][0]["wordform"], "kibon", "{conf}");
    assert_eq!(conf["rows"][0]["outcome"], "maybe", "{conf}");
    assert!(conf["rows"][0]["signature"].as_str().is_some(), "{conf}");
}

#[test]
fn max_per_wordform_limit_and_truncated() {
    let session = open_session(false, None);
    let capped = ask(
        &session,
        json!({
            "text": "kibon kibon kibon fomon fomon zod",
            "queries": [{"name": "pl", "objects": [{"kind": "affix", "id": "mrPl"}]}],
            "maxPerWordform": 1,
            "confirm": true,
        }),
    );
    assert_eq!(capped["type"], "result", "{capped}");
    assert_eq!(capped["truncated"], false, "{capped}");
    let crows = capped["rows"].as_array().unwrap();
    assert_eq!(crows.len(), 2, "{capped}");
    assert_eq!(crows[0]["wordform"], "kibon");
    assert_eq!(crows[1]["wordform"], "fomon");

    let limited = ask(
        &session,
        json!({
            "text": "kibon kibon kibon fomon fomon",
            "queries": [{"name": "pl", "objects": [{"kind": "affix", "id": "mrPl"}]}],
            "limit": 2,
            "confirm": true,
        }),
    );
    assert_eq!(limited["type"], "result", "{limited}");
    assert_eq!(limited["truncated"], true, "{limited}");
    assert_eq!(limited["rows"].as_array().unwrap().len(), 2, "{limited}");
}

#[test]
fn validation_refuses_bad_queries_and_bounds() {
    let session = open_session(false, None);
    let empty = ask(&session, json!({"text": "kib", "queries": []}));
    assert_eq!(empty["type"], "error");
    assert_eq!(empty["code"], "bad_request");

    let both = ask(
        &session,
        json!({"text": "kib", "queries": [{"name": "q", "wordform": "kib", "objects": [{"kind": "root", "id": "eKib"}]}]}),
    );
    assert_eq!(both["type"], "error");
    assert_eq!(both["code"], "bad_request");

    let zero_limit = ask(
        &session,
        json!({"text": "kib", "queries": [{"name": "q", "wordform": "kib"}], "limit": 0}),
    );
    assert_eq!(zero_limit["type"], "error");
    assert_eq!(zero_limit["code"], "bad_request");
}

#[test]
fn phon_rule_or_refused_query_does_not_silently_drop_matches() {
    let session = open_session(false, None);
    let refused = ask(
        &session,
        json!({
            "text": "kibon",
            "queries": [{"name": "missing", "objects": [{"kind": "root", "id": "no-such-id"}]}],
            "confirm": true,
        }),
    );
    assert_eq!(refused["type"], "result", "{refused}");
    assert_eq!(refused["counts"]["undecided"], 1, "{refused}");
    assert_eq!(refused["rows"][0]["outcome"], "undecided");
}

#[test]
fn non_morpheme_queries_emit_maybe_never_false_confirmed() {
    let session = open_session(true, None);
    for (name, obj) in [
        ("pos", json!({"kind": "part-of-speech", "id": "posV"})),
        ("nc", json!({"kind": "natural-class", "id": "ncAny"})),
        ("feat", json!({"kind": "feature", "id": "featTense"})),
    ] {
        let res = ask(
            &session,
            json!({
                "text": "kibon baz",
                "queries": [{"name": name, "objects": [obj]}],
                "confirm": true,
            }),
        );
        assert_eq!(res["type"], "result", "{name}: {res}");
        assert_eq!(res["counts"]["confirmed"], 0, "{name}: {res}");
        let rows = res["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{name}: {res}");
        assert_eq!(rows[0]["wordform"], "kibon", "{name}: {res}");
        assert_eq!(rows[0]["outcome"], "maybe", "{name}: {res}");
    }
}

#[test]
fn null_affix_does_not_falsely_confirm_unrelated_root() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>NullAffixFindFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ci"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cn"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="mrNull">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrNull" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>nullAfterA</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subNull">
                <MorphologicalInput>
                  <PhoneticSequence id="stem">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                    <Segment segment="ca" />
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stem" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>NULL_AFTER_A</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eKib" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKib"><PhoneticShape>kib</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KIB</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="eKina" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKina"><PhoneticShape>kina</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KINA</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("null affix grammar loads"));
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ef".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    let res = ask(
        &session,
        json!({
            "text": "kib kina",
            "queries": [{"name": "null", "objects": [{"kind": "affix", "id": "mrNull"}]}],
            "confirm": true,
        }),
    );
    assert_eq!(res["type"], "result", "{res}");
    assert_eq!(res["screenStatus"], "built", "{res}");
    let rows = res["rows"].as_array().unwrap();
    assert!(
        rows.iter().all(|r| r["wordform"] != "kib"),
        "kib must not falsely confirm: {res}"
    );
    assert!(
        rows.iter()
            .any(|r| r["wordform"] == "kina" && r["outcome"] == "confirmed"),
        "kina must confirm null affix: {res}"
    );
}

#[test]
fn wordform_normalizes_equivalences_and_reports_parsed_vs_unparsed() {
    let session = open_session(false, None);
    let policy = r#"
format = "pangloss-text-policy/v1"

[[normalization.equivalences]]
id = "macron-i"
from = "ī"
to = "i"
"#;
    let tp_req = Request::from_value(json!({
        "id": "tp",
        "op": "textPolicy",
        "document": policy,
    }))
    .unwrap();
    let tp_res = serde_json::to_value(pg_service::handle(
        &session,
        tp_req,
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    ))
    .unwrap();
    assert_eq!(tp_res["type"], "result", "{tp_res}");

    let res = ask(
        &session,
        json!({
            "text": "kib k\u{012b}bon baz",
            "queries": [
                {"name": "eq", "wordform": "k\u{012b}bon"},
                {"name": "miss", "wordform": "baz"},
            ],
            "confirm": true,
        }),
    );
    assert_eq!(res["type"], "result", "{res}");
    let rows = res["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{res}");
    assert_eq!(rows[0]["query"], "eq");
    assert_eq!(rows[0]["outcome"], "confirmed");
    assert!(rows[0]["signature"].as_str().is_some(), "{res}");
    assert_eq!(rows[1]["query"], "miss");
    assert_eq!(rows[1]["outcome"], "confirmed");
    assert!(rows[1].get("signature").is_none(), "{res}");

    let cross = ask(
        &session,
        json!({
            "text": "kib k\u{012b}b",
            "queries": [{"name": "plain", "wordform": "kib"}],
            "confirm": true,
            "maxPerWordform": 1,
        }),
    );
    assert_eq!(cross["rows"].as_array().unwrap().len(), 1, "{cross}");
}

#[test]
fn multi_grammar_find_forwards_language_without_spans() {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    let g = |hex: &str, lang: &str| pg_service::GrammarInput {
        grammar: std::sync::Arc::clone(&grammar),
        source: GrammarSource {
            semantic_hash: hex.repeat(32),
            writing_system_digest: Some(hex.repeat(32)),
        },
        config: EngineConfig::cli().with_work_cap(5_000_000),
        report: LoadReport {
            metadata: pg_service::rich_trace::TraceMetadata {
                vernacular_writing_systems: vec![lang.to_string()],
                ..pg_service::rich_trace::TraceMetadata::default()
            },
            ..LoadReport::default()
        },
        language_override: None,
    };
    let session = Session::open_multi(vec![g("11", "la"), g("22", "lb")]).expect("open_multi");
    let res = ask(
        &session,
        json!({
            "language": "la",
            "text": "kib kibon fomon",
            "queries": [{"name": "pl", "objects": [{"kind": "affix", "id": "mrPl"}]}],
            "confirm": true,
        }),
    );
    assert_eq!(res["type"], "result", "{res}");
    assert_eq!(res["counts"]["confirmed"], 2, "{res}");
    let empty = ask(
        &session,
        json!({
            "language": "lb",
            "text": "",
            "queries": [{"name": "wf", "wordform": "kib"}],
        }),
    );
    assert_eq!(empty["type"], "result", "{empty}");
    assert_eq!(empty["rows"].as_array().unwrap().len(), 0, "{empty}");
}
