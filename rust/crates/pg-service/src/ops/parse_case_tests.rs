//! Tests for `parse` with optional `casePolicy` (#1584).

use std::sync::Arc;
use std::time::Duration;

use pg_grammar::model::{AllomorphOwner, MorphRuleDef};
use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};

const TOY_XML: &str = include_str!("../../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

/// A case-sensitive grammar where `K`, `k`, `a`, `t`, `I`, `ı`, `z` are valid segments:
/// - `kat` is accepted, `Kat` is rejected (`ok`, 0 analyses, NOT `SKIPPED`)
/// - `Kaz` is rejected, `kaz` is rejected (both `ok`)
/// - `\u{0131}kaz\u{0131}` is accepted so Turkish `case_locale = "tr"` matches `IKAZI`
const CASED_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ParseCaseProbe</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cK"><Representations><Representation>K</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>I</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cDotlessI"><Representations><Representation>&#x0131;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cz"><Representations><Representation>z</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>A</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cZ"><Representations><Representation>Z</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="eKat" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKat"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>kat</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eCap" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aCap"><PhoneticShape>Kat</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>Kat</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eTr" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aTr"><PhoneticShape>&#x0131;kaz&#x0131;</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>tr</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

/// Same segments, without `Kat` so `Kat` is rejected (`ok`, 0 analyses) while `kat` is accepted.
const LOWER_ONLY_ROOT_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ParseCaseLowerOnly</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cK"><Representations><Representation>K</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>I</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cDotlessI"><Representations><Representation>&#x0131;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cz"><Representations><Representation>z</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>A</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cZ"><Representations><Representation>Z</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="eKat" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKat"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>kat</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eTr" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aTr"><PhoneticShape>&#x0131;kaz&#x0131;</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>tr</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

fn open(xml: &str, config: EngineConfig) -> Session {
    Session::open_hc_xml(xml, config).expect("fixture grammar loads")
}

fn open_with_source_guids(xml: &str) -> Session {
    let mut grammar = pg_grammar::load(xml).expect("fixture grammar loads");
    for morpheme in &mut grammar.morphemes {
        morpheme.source_msa_guid = Some("44444444-4444-4444-8444-444444444444".into());
    }
    for rule in &grammar.mrules {
        if let MorphRuleDef::AffixProcess(def) = rule {
            grammar.morphemes[def.morpheme.0 as usize].source_msa_guid =
                Some("22222222-2222-4222-8222-222222222222".into());
        }
    }
    for (allomorph, owner) in grammar.allomorph_owners.iter().enumerate() {
        let form = match owner {
            AllomorphOwner::Root(..) => "55555555-5555-4555-8555-555555555555",
            AllomorphOwner::Affix(..) => "33333333-3333-4333-8333-333333333333",
        };
        grammar.allomorph_sources[allomorph].form_guids = vec![Some(form.into())];
    }
    Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn call_json(session: &Session, body: Value) -> (String, Value) {
    let req = Request::from_value(body).expect("valid request");
    let cancel = CancelToken::new();
    let resp = crate::handle(
        session,
        req,
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    let text = serde_json::to_string(&resp).expect("response serializes");
    let value = serde_json::from_str(&text).expect("response parses");
    (text, value)
}

#[test]
fn omitted_case_policy_leaves_response_unchanged_without_form() {
    let session = open(LOWER_ONLY_ROOT_XML, EngineConfig::cli());
    for extra in [json!({}), json!({"analyses": true})] {
        let mut req = json!({"id": "p", "op": "parse", "word": "Kat"});
        if let (Some(dst), Some(src)) = (req.as_object_mut(), extra.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        let (_, val) = call_json(&session, req);
        assert_eq!(val["status"], "ok", "{val}");
        assert_eq!(val["result"], "Kat\t-\n", "{val}");
        assert!(val.get("form").is_none(), "form must be omitted: {val}");
    }
}

#[test]
fn written_then_lower_and_exact_follow_judge_case_policy() {
    // Written accepted stops at written (`Kat` exists in CASED_XML).
    let both = open(CASED_XML, EngineConfig::cli());
    let (_, w_ok) = call_json(
        &both,
        json!({"id": "p1", "op": "parse", "word": "Kat", "casePolicy": "written-then-lower"}),
    );
    assert_eq!(w_ok["status"], "ok", "{w_ok}");
    assert_eq!(w_ok["form"], "written", "{w_ok}");
    assert_eq!(w_ok["result"], "Kat\t|Kat\n", "{w_ok}");

    // Written rejected (ok, 0 analyses), lowercase accepted -> returns lowercase.
    let lower_only = open(LOWER_ONLY_ROOT_XML, EngineConfig::cli());
    let (_, l_ok) = call_json(
        &lower_only,
        json!({"id": "p2", "op": "parse", "word": "Kat", "casePolicy": "written-then-lower"}),
    );
    assert_eq!(l_ok["status"], "ok", "{l_ok}");
    assert_eq!(l_ok["form"], "lowercase", "{l_ok}");
    assert_eq!(l_ok["result"], "kat\t|kat\n", "{l_ok}");

    // Exact does not try lowercase.
    let (_, exact) = call_json(
        &lower_only,
        json!({"id": "p3", "op": "parse", "word": "Kat", "casePolicy": "exact"}),
    );
    assert_eq!(exact["status"], "ok", "{exact}");
    assert_eq!(exact["form"], "written", "{exact}");
    assert_eq!(exact["result"], "Kat\t-\n", "{exact}");

    // Both rejected (ok, 0 analyses) -> keeps written.
    let (_, both_fail) = call_json(
        &lower_only,
        json!({"id": "p4", "op": "parse", "word": "Kaz", "casePolicy": "written-then-lower"}),
    );
    assert_eq!(both_fail["status"], "ok", "{both_fail}");
    assert_eq!(both_fail["form"], "written", "{both_fail}");
    assert_eq!(both_fail["result"], "Kaz\t-\n", "{both_fail}");

    // Written unsegmentable (`SKIPPED`), lowercase accepted (`TOY_XML` lacks `M`) -> returns lowercase.
    let toy = open(TOY_XML, EngineConfig::cli());
    let (_, skip_then_ok) = call_json(
        &toy,
        json!({"id": "p5", "op": "parse", "word": "Milusi", "casePolicy": "written-then-lower"}),
    );
    assert_eq!(skip_then_ok["status"], "ok", "{skip_then_ok}");
    assert_eq!(skip_then_ok["form"], "lowercase", "{skip_then_ok}");
    assert_ne!(skip_then_ok["result"], "milusi\t-\n", "{skip_then_ok}");
    assert!(skip_then_ok.get("unsegmentableAt").is_none());

    // Written unsegmentable (`SKIPPED`), lowercase unsegmentable (`SKIPPED`) -> returns written (`SKIPPED`).
    let (_, both_skip) = call_json(
        &toy,
        json!({"id": "p6", "op": "parse", "word": "Miluz", "casePolicy": "written-then-lower"}),
    );
    assert_eq!(both_skip["status"], "SKIPPED", "{both_skip}");
    assert_eq!(both_skip["form"], "written", "{both_skip}");
    assert!(both_skip["unsegmentableAt"].is_object(), "{both_skip}");

    // Written unsegmentable (`SKIPPED`), lowercase rejected (`ok`) -> returns lowercase (`ok`), matching `check`'s `misspelled`.
    let (_, skip_then_rej) = call_json(
        &toy,
        json!({"id": "p7", "op": "parse", "word": "Lumi", "casePolicy": "written-then-lower"}),
    );
    assert_eq!(skip_then_rej["status"], "ok", "{skip_then_rej}");
    assert_eq!(skip_then_rej["form"], "lowercase", "{skip_then_rej}");
    assert_eq!(skip_then_rej["result"], "lumi\t-\n", "{skip_then_rej}");

    // Invalid casePolicy value and verdict + casePolicy are refused as bad_request.
    let bad_val = Request::from_value(
        json!({"id": "b1", "op": "parse", "word": "kat", "casePolicy": "lower-only"}),
    )
    .unwrap_err();
    let bad_val_json = serde_json::to_value(bad_val).unwrap();
    assert_eq!(bad_val_json["code"], "bad_request", "{bad_val_json}");

    let verdict_conflict = Request::from_value(
        json!({"id": "b2", "op": "parse", "word": "kat", "verdict": true, "casePolicy": "written-then-lower"}),
    )
    .unwrap_err();
    let vc_json = serde_json::to_value(verdict_conflict).unwrap();
    assert_eq!(vc_json["code"], "bad_request", "{vc_json}");
    assert!(
        vc_json["message"].as_str().unwrap().contains("casePolicy"),
        "{vc_json}"
    );
}

#[test]
fn text_policy_locale_applies_to_parse_case_policy() {
    let session = open(LOWER_ONLY_ROOT_XML, EngineConfig::cli());
    // Without Turkish locale, `IKAZI` lowercases to `ikazi`, which is not in the grammar.
    let (_, without_tr) = call_json(
        &session,
        json!({"id": "p1", "op": "parse", "word": "IKAZI", "casePolicy": "written-then-lower"}),
    );
    assert_eq!(without_tr["result"], "IKAZI\t-\n", "{without_tr}");
    assert_eq!(without_tr["form"], "written", "{without_tr}");

    // With Turkish `case_locale = "tr"`, `IKAZI` lowercases to `\u{0131}kaz\u{0131}` and matches.
    let _ = call_json(
        &session,
        json!({
            "id": "tp",
            "op": "textPolicy",
            "document": "format = \"pangloss-text-policy/v1\"\n[normalization]\ncase_locale = \"tr\"\n"
        }),
    );
    let (_, with_tr) = call_json(
        &session,
        json!({"id": "p2", "op": "parse", "word": "IKAZI", "casePolicy": "written-then-lower"}),
    );
    assert_eq!(with_tr["status"], "ok", "{with_tr}");
    assert_eq!(with_tr["form"], "lowercase", "{with_tr}");
    assert_eq!(
        with_tr["result"], "\u{0131}kaz\u{0131}\t|\u{0131}kaz\u{0131}\n",
        "{with_tr}"
    );
}

#[test]
fn traced_rule_costs_and_morph_spans_report_winning_form_and_bypass_cache() {
    let session = open_with_source_guids(TOY_XML);
    let (_, td) = call_json(
        &session,
        json!({"id": "td", "op": "parse", "word": "Milusi", "traceDetails": true, "casePolicy": "written-then-lower"}),
    );
    assert_eq!(td["status"], "ok", "{td}");
    assert_eq!(td["form"], "lowercase", "{td}");
    assert_eq!(td["result"]["word"], "milusi", "{td}");

    let (_, rt) = call_json(
        &session,
        json!({"id": "rt", "op": "parse", "word": "Milusi", "ruleTrace": true, "casePolicy": "written-then-lower"}),
    );
    assert_eq!(rt["status"], "ok", "{rt}");
    assert_eq!(rt["form"], "lowercase", "{rt}");
    assert!(rt["result"].as_str().unwrap().starts_with("milusi\t"));

    let (_, rc) = call_json(
        &session,
        json!({"id": "rc", "op": "parse", "word": "Milusi", "ruleCosts": true, "casePolicy": "written-then-lower"}),
    );
    assert_eq!(rc["status"], "ok", "{rc}");
    assert_eq!(rc["form"], "lowercase", "{rc}");
    assert_eq!(rc["ruleCosts"]["workSteps"], rc["workSteps"]);

    assert_eq!(session.cached_verdicts(), 0);
    assert_eq!(session.parse_runs(), 0);

    let (_, ms) = call_json(
        &session,
        json!({"id": "ms", "op": "parse", "word": "Milusi", "analyses": true, "morphSpans": true, "casePolicy": "written-then-lower"}),
    );
    assert_eq!(ms["status"], "ok", "{ms}");
    assert_eq!(ms["form"], "lowercase", "{ms}");
    assert!(ms["analyses"][0]["morphSpans"].is_object(), "{ms}");
    assert_eq!(session.cached_verdicts(), 0, "morphSpans bypasses cache");
}

#[test]
fn verdict_cache_is_shared_and_stops_or_cancels_never_poison() {
    let session = open(LOWER_ONLY_ROOT_XML, EngineConfig::cli());
    // Warm via `check` on `Kat` with `written-then-lower`: stores both `Kat` and `kat`.
    let checked = call_json(
        &session,
        json!({"id": "c", "op": "check", "checks": [{"word": "Kat"}], "casePolicy": "written-then-lower"}),
    )
    .1;
    assert_eq!(checked["results"][0]["status"], "accepted");
    assert_eq!(checked["results"][0]["form"], "lowercase");
    assert_eq!(session.parse_runs(), 2);
    assert_eq!(session.cached_verdicts(), 2);

    // `parse` with `analyses: true` and `casePolicy: "written-then-lower"` hits both entries with zero parses.
    let hits_before = session.verdict_cache_stats().hits;
    let (_, parsed) = call_json(
        &session,
        json!({"id": "p", "op": "parse", "word": "Kat", "analyses": true, "casePolicy": "written-then-lower"}),
    );
    assert_eq!(parsed["status"], "ok", "{parsed}");
    assert_eq!(parsed["form"], "lowercase", "{parsed}");
    assert_eq!(parsed["result"], "kat\t|kat\n", "{parsed}");
    assert_eq!(session.parse_runs(), 2, "must reuse both cached verdicts");
    assert_eq!(session.verdict_cache_stats().hits, hits_before + 2);

    // Reverse direction: `parse` warms cache, `check` hits it.
    let session2 = open(LOWER_ONLY_ROOT_XML, EngineConfig::cli());
    let (_, parsed2) = call_json(
        &session2,
        json!({"id": "p2", "op": "parse", "word": "Kat", "analyses": true, "casePolicy": "written-then-lower"}),
    );
    assert_eq!(parsed2["form"], "lowercase");
    assert_eq!(session2.parse_runs(), 2);
    let hits_before = session2.verdict_cache_stats().hits;
    let checked2 = call_json(
        &session2,
        json!({"id": "c2", "op": "check", "checks": [{"word": "Kat"}], "casePolicy": "written-then-lower"}),
    )
    .1;
    assert_eq!(checked2["results"][0]["form"], "lowercase");
    assert_eq!(session2.parse_runs(), 2, "check reuses parse entries");
    assert_eq!(session2.verdict_cache_stats().hits, hits_before + 2);

    // Written accepted stops early and does not even parse lowercase.
    let both = open(CASED_XML, EngineConfig::cli());
    let (_, w_only) = call_json(
        &both,
        json!({"id": "pw", "op": "parse", "word": "Kat", "analyses": true, "casePolicy": "written-then-lower"}),
    );
    assert_eq!(w_only["form"], "written");
    assert_eq!(both.parse_runs(), 1, "written hit stops before lowercase");

    // Pre-cancelled request omits `form` and does not touch cache.
    let cancel_session = open(LOWER_ONLY_ROOT_XML, EngineConfig::cli());
    let cancel = CancelToken::new();
    cancel.cancel();
    let req = Request::from_value(json!({
        "id": "pc",
        "op": "parse",
        "word": "Kat",
        "analyses": true,
        "casePolicy": "written-then-lower"
    }))
    .unwrap();
    let resp = crate::handle(
        &cancel_session,
        req,
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    let val = serde_json::to_value(&resp).unwrap();
    assert_eq!(val["status"], "CANCELLED", "{val}");
    assert!(val.get("form").is_none(), "pre-cancelled omits form: {val}");
    assert_eq!(cancel_session.cached_verdicts(), 0);

    // Zero timeout never caches either form.
    let timed = open(
        LOWER_ONLY_ROOT_XML,
        EngineConfig::cli().with_word_timeout(Some(Duration::ZERO)),
    );
    let (_, timed_res) = call_json(
        &timed,
        json!({"id": "pt", "op": "parse", "word": "Kat", "analyses": true, "casePolicy": "written-then-lower"}),
    );
    assert_eq!(timed_res["status"], "TIMEOUT", "{timed_res}");
    assert_eq!(timed_res["form"], "written", "{timed_res}");
    assert_eq!(timed.cached_verdicts(), 0);

    // Tight `maxWork` cap stops without poisoning cache.
    let capped = open(LOWER_ONLY_ROOT_XML, EngineConfig::cli());
    let (_, cap_res) = call_json(
        &capped,
        json!({"id": "pm", "op": "parse", "word": "Kat", "analyses": true, "casePolicy": "written-then-lower", "maxWork": 1}),
    );
    assert_eq!(cap_res["status"], "CAP", "{cap_res}");
    assert_eq!(capped.cached_verdicts(), 0, "CAP must not be cached");
}
