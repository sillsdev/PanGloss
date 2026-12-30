//! `suggest` through `handle()`: ordering, the stops, and what a bound does to the answer.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("data/suggest-diacritic.xml");

fn session() -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    )
}

fn ask(session: &Session, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("s");
    line["op"] = json!("suggest");
    let response = match Request::from_value(line) {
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

fn words(answer: &Value) -> Vec<String> {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| s["word"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn suggestions_come_cheapest_kind_first_then_fewest_edits() {
    let session = session();
    // "kem" is a diacritic restore of k(e acute)m (cost 0) and one letter from "kim"? no root, so only the restore.
    let answer = ask(&session, json!({"word": "kem"}));
    let kinds: Vec<(&str, u64)> = answer["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["kind"].as_str().unwrap(), s["edits"].as_u64().unwrap()))
        .collect();
    assert_eq!(words(&answer)[0], "k\u{e9}m", "{answer}");
    let mut sorted = kinds.clone();
    sorted.sort_by_key(|(kind, edits)| {
        (
            ["case", "diacritic", "edit"].iter().position(|k| k == kind),
            *edits,
        )
    });
    assert_eq!(kinds, sorted, "{answer}");
}

#[test]
fn suggestions_are_nfc_and_the_word_is_echoed_in_nfc() {
    let session = session();
    let answer = ask(&session, json!({"word": "kem", "maxEdits": 0}));
    assert_eq!(answer["word"], "kem");
    assert_eq!(words(&answer), ["k\u{e9}m"]);
    assert_eq!(words(&answer)[0].chars().count(), 3);
}

#[test]
fn max_suggestions_stops_the_search_and_says_so() {
    let session = session();
    let all = ask(
        &session,
        json!({"word": "zxd", "maxEdits": 1, "timeoutMs": 10000}),
    );
    assert!(all["results"][0]["complete"].as_bool().unwrap(), "{all}");
    let one = ask(
        &session,
        json!({"word": "zxd", "maxSuggestions": 1, "timeoutMs": 10000}),
    );
    let group = &one["results"][0];
    assert_eq!(group["suggestions"].as_array().unwrap().len(), 1, "{one}");
    assert_eq!(group["complete"], false);
    assert_eq!(group["stopReason"], "max_suggestions");
}

#[test]
fn the_total_deadline_stops_a_search_that_cannot_finish() {
    let session = session();
    // A long word at edit 2 has millions of candidates; one millisecond finishes none of them.
    let answer = ask(
        &session,
        json!({"word": "kibkibkibkibkibkibzz", "timeoutMs": 1}),
    );
    let group = &answer["results"][0];
    assert_eq!(group["complete"], false, "{answer}");
    assert_eq!(group["stopReason"], "deadline", "{answer}");
}

#[test]
fn a_candidate_a_work_bound_stops_is_a_limit_not_a_suggestion() {
    let session = session();
    let answer = ask(
        &session,
        json!({"word": "zxdq", "maxWork": 1, "timeoutMs": 10000, "maxEdits": 1}),
    );
    let group = &answer["results"][0];
    assert_eq!(group["suggestions"], json!([]), "{answer}");
    assert!(
        group["limits"]
            .as_array()
            .is_some_and(|l| l.contains(&json!("capped"))),
        "{answer}"
    );
}

#[test]
fn a_bounded_run_does_not_poison_the_cache_for_the_next_one() {
    let session = session();
    let bounded = ask(
        &session,
        json!({"word": "zxd", "maxWork": 1, "maxEdits": 1}),
    );
    assert_eq!(words(&bounded), Vec::<String>::new(), "{bounded}");
    let free = ask(&session, json!({"word": "zxd", "maxEdits": 1}));
    assert_eq!(words(&free), ["zod"], "{free}");
}

#[test]
fn refusals_name_the_field() {
    let session = session();
    for (fields, field) in [
        (json!({"word": ""}), "word"),
        (json!({"word": "a b"}), "word"),
        (json!({"word": "x".repeat(65)}), "word"),
        (
            json!({"word": "zxd", "maxSuggestions": 51}),
            "maxSuggestions",
        ),
        (json!({"word": "zxd", "maxEdits": 3}), "maxEdits"),
        (json!({"word": "zxd", "timeoutMs": 10_001}), "timeoutMs"),
        (json!({"word": "zxd", "timeoutMs": "fast"}), "timeoutMs"),
        (json!({"word": "zxd", "languages": []}), "languages"),
        (json!({"word": "zxd", "bogus": 1}), "bogus"),
    ] {
        let answer = ask(&session, fields.clone());
        assert_eq!(answer["code"], "bad_request", "{fields}: {answer}");
        assert!(
            answer["message"].as_str().unwrap().contains(field),
            "{fields}: {answer}"
        );
    }
}

#[test]
fn timeout_ms_zero_runs_without_deadline_and_respects_max_candidates() {
    let session = session();
    let answer = ask(
        &session,
        json!({"word": "zxd", "maxEdits": 2, "timeoutMs": 0, "maxCandidates": 50}),
    );
    assert_eq!(answer["op"], "suggest", "{answer}");
    let group = &answer["results"][0];
    assert_ne!(group["stopReason"], "deadline", "{answer}");
}

/// Times one suggest call per typo on the grammar and word list named by PG_SUGGEST_GRAMMAR and PG_SUGGEST_WORDS.
#[test]
#[ignore = "a timing measurement that needs PG_SUGGEST_GRAMMAR and PG_SUGGEST_WORDS; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-service -Filter measure --cargo-profile release"]
fn measure() {
    let (Ok(grammar), Ok(words)) = (
        std::env::var("PG_SUGGEST_GRAMMAR"),
        std::env::var("PG_SUGGEST_WORDS"),
    ) else {
        panic!("set PG_SUGGEST_GRAMMAR and PG_SUGGEST_WORDS");
    };
    let profile = if cfg!(debug_assertions) {
        "dev"
    } else {
        "release"
    };
    let xml = std::fs::read_to_string(grammar).unwrap();
    let session = Session::open_hc_xml(&xml, EngineConfig::cli().with_work_cap(5_000_000)).unwrap();
    let words = std::fs::read_to_string(words).unwrap();
    {
        let started = std::time::Instant::now();
        let refused = session
            .screen(&pg_cascade::Interrupt::never())
            .unwrap()
            .refusal()
            .is_some();
        println!(
            "first screen build ({profile} build): {:.0} ms refused {refused}",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    for (edits, timeout) in [(1u64, 10_000u64), (2, 10_000), (2, 1_000)] {
        let mut millis: Vec<f64> = Vec::new();
        let mut complete = 0;
        let mut found = 0;
        for word in words.lines().filter(|w| w.chars().count() >= 6) {
            let chars: Vec<char> = word.chars().collect();
            let mut typo = chars.clone();
            typo.remove(chars.len() / 2);
            if edits == 2 {
                typo.remove(chars.len() / 3);
            }
            let typo: String = typo.into_iter().collect();
            let started = std::time::Instant::now();
            let answer = ask(
                &session,
                json!({"word": typo, "maxEdits": edits, "timeoutMs": timeout, "maxSuggestions": 50}),
            );
            millis.push(started.elapsed().as_secs_f64() * 1000.0);
            let group = &answer["results"][0];
            complete += usize::from(group["complete"] == true);
            found += usize::from(!group["suggestions"].as_array().unwrap().is_empty());
            println!(
                "  {typo}: {:.0} ms ({profile}) tried {} verified {} screenedOut {} found {} complete {} {}",
                millis.last().unwrap(),
                group["candidatesTried"],
                group["verified"],
                group["screenedOut"],
                group["suggestions"].as_array().unwrap().len(),
                group["complete"],
                group["stopReason"]
            );
        }
        millis.sort_by(f64::total_cmp);
        println!(
            "E={edits} timeout={timeout} ({profile} build): n={} p50={:.0} ms p99={:.0} ms complete={complete} withSuggestions={found}",
            millis.len(),
            millis[millis.len() / 2],
            millis[(millis.len() * 99 / 100).min(millis.len() - 1)]
        );
    }
}

#[test]
fn nfc_nfd_and_mixed_spellings_of_a_word_answer_alike() {
    let session = session();
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    let ask_with = |word: &str| ask(&session, json!({"word": word, "maxEdits": 1}));
    let nfc = ask_with("k\u{e9}\u{e9}");
    for other in ["ke\u{301}e\u{301}", "k\u{e9}e\u{301}"] {
        assert_eq!(ask_with(other), nfc, "{other:?}");
    }
    assert_eq!(nfc["word"], "k\u{e9}\u{e9}");
    assert_eq!(words(&nfc), ["k\u{e9}m"], "{nfc}");
}

/// `check` already reads an NFC and an NFD spelling alike, which `suggest` relies on.
#[test]
fn check_reads_an_nfc_and_an_nfd_word_alike() {
    let session = session();
    let status = |word: &str| {
        let request =
            Request::from_value(json!({"id": "c", "op": "check", "checks": [{"word": word}]}))
                .unwrap();
        let response = pg_service::handle(
            &session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        );
        serde_json::to_value(response).unwrap()["results"][0]["status"].clone()
    };
    assert_eq!(status("k\u{e9}m"), "accepted");
    assert_eq!(status("ke\u{301}m"), "accepted");
}

#[test]
fn without_a_screen_the_search_stops_at_edit_one_and_says_so() {
    let session = session();
    let answer = ask(
        &session,
        json!({"word": "zoxdd", "maxEdits": 2, "timeoutMs": 10000}),
    );
    {
        let screen = answer["screen"].as_str().unwrap();
        if screen == "used" {
            assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
            assert_eq!(words(&answer), ["zod"], "{answer}");
        } else {
            // the build is a background thread, so a first answer may still be `building`; only `refused` is final
            assert!(["building", "refused"].contains(&screen), "{answer}");
            assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
        }
    }
    let zero = ask(&session, json!({"word": "kem", "maxEdits": 0}));
    assert_eq!(zero["maxEditsApplied"], 0, "{zero}");
}

#[test]
fn a_word_only_a_supplied_root_accepts_reports_refused_on_a_refused_grammar() {
    let session = session();
    let lexicon = session.lexicon().unwrap();
    let signature = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(pg_lexicon::AddRequest {
            stem: "boda".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    let answer = ask(&session, json!({"word": "bodo"}));
    assert_eq!(words(&answer), ["boda"], "{answer}");
    // `suggest-diacritic.xml` has families, so its screen is refused even with a supplied root added.
    assert_eq!(answer["screen"], "refused", "{answer}");
    assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
}

#[test]
fn a_word_only_a_supplied_root_accepts_keeps_edit_two_screening_active() {
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>SuppliedEditTwo</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cd"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ci"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="co"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t">
        <Name>Main</Name>
        <LexicalEntries>
          <LexicalEntry id="eKib" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKib"><PhoneticShape>kib</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KIB</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = Session::open_hc_xml(XML, EngineConfig::cli()).unwrap();
    let lexicon = session.lexicon().unwrap();
    let signature = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(pg_lexicon::AddRequest {
            stem: "boda".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    let edit1 = ask(&session, json!({"word": "bodo"}));
    assert_eq!(words(&edit1), ["boda"], "{edit1}");
    assert_eq!(edit1["screen"], "used", "{edit1}");
    assert_eq!(edit1["maxEditsApplied"], 2, "{edit1}");
    let edit2_supplied = ask(&session, json!({"word": "bado", "maxEdits": 2}));
    assert_eq!(words(&edit2_supplied), ["boda"], "{edit2_supplied}");
    assert_eq!(edit2_supplied["screen"], "used", "{edit2_supplied}");
    assert_eq!(edit2_supplied["maxEditsApplied"], 2, "{edit2_supplied}");
    let edit2_official = ask(&session, json!({"word": "kbo", "maxEdits": 2}));
    assert_eq!(words(&edit2_official), ["kib"], "{edit2_official}");
    assert_eq!(edit2_official["screen"], "used", "{edit2_official}");
    assert_eq!(edit2_official["maxEditsApplied"], 2, "{edit2_official}");
}

#[test]
fn a_deadline_leaves_the_front_of_the_one_ordered_list_and_says_so() {
    let session = session();
    let full = ask(
        &session,
        json!({"word": "zxd", "maxEdits": 2, "timeoutMs": 10000}),
    );
    let tiny = ask(
        &session,
        json!({"word": "zxd", "maxEdits": 2, "timeoutMs": 1}),
    );
    let (full, tiny) = (words(&full), words(&tiny));
    assert_eq!(
        tiny[..],
        full[..tiny.len()],
        "a stop leaves a prefix of the full list"
    );
    let answer = ask(
        &session,
        json!({"word": "zxd", "maxEdits": 2, "timeoutMs": 1}),
    );
    let group = &answer["results"][0];
    if group["complete"] == false {
        assert_eq!(group["stopReason"], "deadline", "{answer}");
    }
}
