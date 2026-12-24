//! Tests for sharing `session.overlay.verdicts` between `check` and `parse` (`analyses: true`, `!morph_spans`).

use std::sync::Arc;
use std::time::Duration;

use pg_grammar::model::{AllomorphOwner, MorphRuleDef};
use pg_lexicon::AddRequest;
use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};

const TOY_XML: &str = include_str!("../../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

/// A grammar with one lexical-pattern root (`[Any]*`) for testing `guess: true` alongside `check`.
const GUESS_PATTERN_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ParseCacheGuessProbe</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cG"><Representations><Representation>g</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="ePattern">
            <MorphemeId>PATTERN</MorphemeId>
            <Allomorphs><Allomorph id="aPattern"><PhoneticShape>[Any]*</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>pattern</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

/// A grammar whose segment uses combining acute (`e\u{0301}`), distinguishing NFC `"é"` from NFD `"e\u{0301}"`.
const COMBINING_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ParseCacheNfdProbe</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cEacute"><Representations><Representation>e&#x0301;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="eOne" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aOne"><PhoneticShape>e&#x0301;a</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>one</Gloss>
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

/// Opens `TOY_XML` with synthetic MSA/form GUIDs so `analyses` projects readings and `morphSpans`.
fn open_with_source_guids() -> Session {
    let mut grammar = pg_grammar::load(TOY_XML).expect("fixture grammar loads");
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

fn check_words(session: &Session, words: &[&str]) -> Value {
    let checks: Vec<Value> = words.iter().map(|w| json!({"word": w})).collect();
    call_json(session, json!({"id": "c", "op": "check", "checks": checks})).1
}

fn parse_analyses(session: &Session, word: &str, extra: Value) -> (String, Value) {
    let mut body = json!({"id": "p", "op": "parse", "word": word, "analyses": true});
    if let (Some(dst), Some(src)) = (body.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    call_json(session, body)
}

fn add_root(session: &Session, stem: &str) -> pg_lexicon::EntryId {
    let lexicon = session.lexicon().unwrap();
    let signature = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(AddRequest {
            stem: stem.into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap()
        .value
        .id
}

#[test]
fn check_then_parse_returns_byte_identical_json_and_parses_zero_times() {
    for (word, expected_status) in [("milusi", "ok"), ("lumi", "ok"), ("miluz", "SKIPPED")] {
        let cold = open(TOY_XML, EngineConfig::cli());
        let (uncached_text, uncached) = parse_analyses(&cold, word, json!({}));
        assert_eq!(uncached["status"], expected_status, "{word}: {uncached}");
        assert_eq!(cold.parse_runs(), 1, "{word}: cold parse runs once");

        let warm = open(TOY_XML, EngineConfig::cli());
        let _ = check_words(&warm, &[word]);
        assert_eq!(warm.parse_runs(), 1, "{word}: check runs once");
        assert_eq!(warm.cached_verdicts(), 1, "{word}: check populates cache");

        let before_stats = warm.verdict_cache_stats();
        let (cached_text, _) = parse_analyses(&warm, word, json!({}));
        assert_eq!(warm.parse_runs(), 1, "{word}: parse must not re-parse");
        assert_eq!(
            warm.verdict_cache_stats().hits,
            before_stats.hits + 1,
            "{word}: parse hits the shared cache"
        );
        assert_eq!(
            cached_text, uncached_text,
            "{word}: cached parse response must be byte-identical to uncached"
        );

        let verdict = warm.check_word(
            word,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        );
        let verdict_json = serde_json::to_value(&*verdict).unwrap();
        assert!(
            verdict_json.get("workSteps").is_none(),
            "internal work_steps must not leak into WordVerdict JSON: {verdict_json}"
        );
    }

    // With source GUIDs, projected `analyses` rows are also non-empty and byte-identical.
    let cold = open_with_source_guids();
    let (uncached_text, uncached) = parse_analyses(&cold, "milusi", json!({}));
    assert!(!uncached["analyses"].as_array().unwrap().is_empty());
    let warm = open_with_source_guids();
    let _ = check_words(&warm, &["milusi"]);
    let (cached_text, _) = parse_analyses(&warm, "milusi", json!({}));
    assert_eq!(warm.parse_runs(), 1);
    assert_eq!(cached_text, uncached_text);
}

#[test]
fn parse_then_parse_and_parse_then_check_hit_shared_cache() {
    let session = open(TOY_XML, EngineConfig::cli());
    for word in ["milusi", "lumi", "miluz"] {
        let runs_before = session.parse_runs();
        let (first_text, _) = parse_analyses(&session, word, json!({}));
        assert_eq!(session.parse_runs(), runs_before + 1, "{word}: first parse");

        let hits_before = session.verdict_cache_stats().hits;
        let (second_text, _) = parse_analyses(&session, word, json!({}));
        assert_eq!(
            session.parse_runs(),
            runs_before + 1,
            "{word}: second parse hits cache"
        );
        assert_eq!(session.verdict_cache_stats().hits, hits_before + 1);
        assert_eq!(second_text, first_text, "{word}: byte-identical repeat");

        let hits_before = session.verdict_cache_stats().hits;
        let checked = check_words(&session, &[word]);
        assert_eq!(
            session.parse_runs(),
            runs_before + 1,
            "{word}: check after parse hits cache"
        );
        assert_eq!(session.verdict_cache_stats().hits, hits_before + 1);
        let expected_check_status = match word {
            "milusi" => "accepted",
            "lumi" => "misspelled",
            "miluz" => "incomplete",
            _ => unreachable!(),
        };
        assert_eq!(checked["results"][0]["status"], expected_check_status);
    }
}

#[test]
fn word_stopped_by_work_cap_or_timeout_is_never_stored_as_finished() {
    // Request-level maxWork stop via parse: not stored; higher cap parses and succeeds.
    let session = open(TOY_XML, EngineConfig::cli());
    let (_, capped) = parse_analyses(&session, "milusi", json!({"maxWork": 1}));
    assert_eq!(capped["status"], "CAP", "{capped}");
    assert_eq!(session.cached_verdicts(), 0, "CAP must not be cached");
    assert_eq!(session.parse_runs(), 1);

    let (_, ok) = parse_analyses(&session, "milusi", json!({"maxWork": 100_000}));
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(session.parse_runs(), 2, "higher cap actually re-parses");
    assert_eq!(session.cached_verdicts(), 1, "finished parse is cached");

    // Request-level tighter maxWork after a finished verdict is cached must not serve `ok`.
    let (_, tighter) = parse_analyses(&session, "milusi", json!({"maxWork": 1}));
    assert_eq!(tighter["status"], "CAP", "{tighter}");
    assert_eq!(session.parse_runs(), 3, "tighter maxWork re-parses");
    assert_eq!(
        session.cached_verdicts(),
        1,
        "cached finished verdict stays intact"
    );

    // Request-level maxWork stop via check: not stored; subsequent parse succeeds.
    let session = open(TOY_XML, EngineConfig::cli());
    let checked = call_json(
        &session,
        json!({"id": "c", "op": "check", "checks": [{"word": "milusi"}], "maxWork": 1}),
    )
    .1;
    assert_eq!(checked["results"][0]["status"], "incomplete", "{checked}");
    assert_eq!(session.cached_verdicts(), 0);
    let (_, ok) = parse_analyses(&session, "milusi", json!({}));
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(session.cached_verdicts(), 1);

    // Zero timeout: never stored by parse.
    let timed = open(
        TOY_XML,
        EngineConfig::cli().with_word_timeout(Some(Duration::ZERO)),
    );
    let (_, t1) = parse_analyses(&timed, "milusi", json!({}));
    assert_eq!(t1["status"], "TIMEOUT", "{t1}");
    assert_eq!(timed.cached_verdicts(), 0, "TIMEOUT must not be cached");
    let (_, t2) = parse_analyses(&timed, "milusi", json!({}));
    assert_eq!(t2["status"], "TIMEOUT", "{t2}");
    assert_eq!(timed.parse_runs(), 2, "TIMEOUT is recomputed each time");
}

#[test]
fn traced_rule_costs_morph_spans_guess_and_nfc_bypass_cache_without_poisoning() {
    // traceDetails, ruleTrace, ruleCosts, and morphSpans: true all bypass the shared cache.
    let session = open_with_source_guids();
    let _ = call_json(
        &session,
        json!({"id": "t1", "op": "parse", "word": "milusi", "traceDetails": true}),
    );
    let _ = call_json(
        &session,
        json!({"id": "t2", "op": "parse", "word": "milusi", "ruleTrace": true}),
    );
    let _ = call_json(
        &session,
        json!({"id": "t3", "op": "parse", "word": "milusi", "ruleCosts": true}),
    );
    assert_eq!(session.cached_verdicts(), 0);
    assert_eq!(session.parse_runs(), 0);

    let (spans_cold_text, spans_cold) =
        parse_analyses(&session, "milusi", json!({"morphSpans": true}));
    assert_eq!(session.cached_verdicts(), 0, "morphSpans bypasses fill");
    assert!(spans_cold["analyses"][0]["morphSpans"].is_object());

    // Warm the cache via check; morphSpans: true must still produce exact spans (not miss them).
    let _ = check_words(&session, &["milusi"]);
    assert_eq!(session.cached_verdicts(), 1);
    let hits_before = session.verdict_cache_stats().hits;
    let (spans_warm_text, _) = parse_analyses(&session, "milusi", json!({"morphSpans": true}));
    assert_eq!(
        session.verdict_cache_stats().hits,
        hits_before,
        "morphSpans must not read from cache"
    );
    assert_eq!(spans_warm_text, spans_cold_text);

    // Non-default ParseOptions (guess: true): check never guesses, parse guesses, neither poisons the other.
    let guessing = open(
        GUESS_PATTERN_XML,
        EngineConfig::cli().with_guess(Some(true)),
    );
    let checked = check_words(&guessing, &["gag"]);
    assert_eq!(checked["results"][0]["status"], "misspelled", "{checked}");
    assert_eq!(guessing.cached_verdicts(), 1);
    let (_, parsed) = parse_analyses(&guessing, "gag", json!({}));
    assert_eq!(parsed["guessed"], true, "{parsed}");
    assert_eq!(
        parsed["result"], "gag\tgag|gag\nguessed:\ttrue\n",
        "{parsed}"
    );
    let checked_again = check_words(&guessing, &["gag"]);
    assert_eq!(
        checked_again["results"][0]["status"], "misspelled",
        "guessed parse must not poison check cache"
    );

    // Precomposed NFC input bypasses the cache so `workSteps` matches raw `word.chars()` count.
    let nfc_word = "\u{00e9}a";
    let nfd_word = "e\u{0301}a";
    let cold_nfc = open(COMBINING_XML, EngineConfig::cli());
    let (nfc_uncached_text, nfc_uncached) = parse_analyses(&cold_nfc, nfc_word, json!({}));
    let (_, nfd_uncached) = parse_analyses(&cold_nfc, nfd_word, json!({}));
    assert_ne!(
        nfc_uncached["workSteps"], nfd_uncached["workSteps"],
        "NFC and NFD consume different word.chars() analysis units"
    );

    let warm_nfc = open(COMBINING_XML, EngineConfig::cli());
    let _ = check_words(&warm_nfc, &[nfc_word]);
    let (nfc_after_check_text, _) = parse_analyses(&warm_nfc, nfc_word, json!({}));
    assert_eq!(
        nfc_after_check_text, nfc_uncached_text,
        "NFC parse after check keeps exact uncached workSteps"
    );
    let runs_before = warm_nfc.parse_runs();
    let (_, nfd_after_check) = parse_analyses(&warm_nfc, nfd_word, json!({}));
    assert_eq!(
        warm_nfc.parse_runs(),
        runs_before,
        "NFD parse hits the entry check stored"
    );
    assert_eq!(nfd_after_check["workSteps"], nfd_uncached["workSteps"]);
}

#[test]
fn supplied_root_add_edit_and_remove_invalidate_shared_cache_for_check_and_parse() {
    let session = open(TOY_XML, EngineConfig::cli());
    // Prime both `lumi` (not-word) and `milusi` (accepted) via check.
    let _ = check_words(&session, &["lumi", "milusi"]);
    assert_eq!(session.cached_verdicts(), 2);
    let (_, before_add) = parse_analyses(&session, "lumi", json!({}));
    assert_eq!(before_add["result"], "lumi\t-\n");
    assert_eq!(session.parse_runs(), 2);

    // Add supplied root `lumi`: invalidates both check and parse.
    let entry_id = add_root(&session, "lumi");
    let (_, after_add) = parse_analyses(&session, "lumi", json!({}));
    assert_eq!(after_add["result"], "lumi\tlumi|lumi\n", "{after_add}");
    assert_eq!(session.parse_runs(), 3);
    assert_eq!(
        check_words(&session, &["lumi"])["results"][0]["status"],
        "accepted"
    );
    assert_eq!(session.parse_runs(), 3, "check reuses parse's new entry");

    // Edit supplied root `lumi` -> `luma`: invalidates `lumi` again.
    let lexicon = session.lexicon().unwrap();
    let mut doc = lexicon.export_document();
    doc.entries
        .iter_mut()
        .find(|e| e.id == entry_id)
        .unwrap()
        .stem = "luma".into();
    lexicon.import_document(doc).unwrap();
    let (_, after_edit) = parse_analyses(&session, "lumi", json!({}));
    assert_eq!(after_edit["result"], "lumi\t-\n", "{after_edit}");
    assert_eq!(session.parse_runs(), 4);
    assert_eq!(
        check_words(&session, &["luma"])["results"][0]["status"],
        "accepted"
    );
    assert_eq!(session.parse_runs(), 5);
    let (_, luma_parsed) = parse_analyses(&session, "luma", json!({}));
    assert_eq!(luma_parsed["result"], "luma\tluma|luma\n");
    assert_eq!(session.parse_runs(), 5, "parse reuses check's luma entry");

    // Remove supplied root `luma`: invalidates `luma` for both check and parse.
    let mut doc = lexicon.export_document();
    doc.entries.retain(|e| e.id != entry_id);
    lexicon.import_document(doc).unwrap();
    let (_, after_remove) = parse_analyses(&session, "luma", json!({}));
    assert_eq!(after_remove["result"], "luma\t-\n", "{after_remove}");
    assert_eq!(session.parse_runs(), 6);
    assert_eq!(
        check_words(&session, &["luma"])["results"][0]["status"],
        "misspelled"
    );
    assert_eq!(
        session.parse_runs(),
        6,
        "check reuses parse's removal entry"
    );
}

#[test]
fn scripted_session_parses_each_unique_word_once_across_check_and_repeated_parses() {
    let session = open(TOY_XML, EngineConfig::cli());
    let words = ["milusi", "kolosi", "lumi", "miluz"];
    let _ = check_words(&session, &words);
    assert_eq!(session.parse_runs(), words.len());

    // Two repeated parse sweeps across all four words perform zero additional parses.
    for _ in 0..2 {
        for word in words {
            let _ = parse_analyses(&session, word, json!({}));
        }
    }
    assert_eq!(
        session.parse_runs(),
        words.len(),
        "4 unique words across 12 check+parse calls must only parse 4 times"
    );
    let stats = session.verdict_cache_stats();
    assert_eq!(stats.hits, (words.len() * 2) as u64);
    assert_eq!(stats.misses, words.len() as u64);
}

#[test]
fn duplicate_analyses_keep_raw_multiplicity_in_parse_and_dedup_in_check() {
    // Duplicate a real `ParseOutcome` so `verdict_from_outcome` dedups for `check` while `parse` bypasses the hit.
    let session = open(TOY_XML, EngineConfig::cli());
    let view = session.parse_view_of(0);
    let mut outcome = view
        .morpher
        .parse_word_opts("milusi", &pg_parse::ParseOptions::default());
    assert_eq!(outcome.analyses.len(), 1);
    assert_eq!(outcome.structured.len(), 1);
    let raw_pair = outcome.analyses[0].clone();
    let raw_analysis = outcome.structured[0].clone();
    outcome.analyses.push(raw_pair);
    outcome.structured.push(raw_analysis);

    let verdict = Arc::new(Session::verdict_from_outcome(
        outcome,
        false,
        view.revision.clone(),
    ));
    assert!(verdict.had_duplicates);
    assert_eq!(verdict.analyses.len(), 1, "check keeps deduped verdict");
    assert_eq!(verdict.structured.len(), 1);
    session.cache_verdict_of(0, "milusi", verdict);
    assert_eq!(session.cached_verdicts(), 1);

    let checked = session.check_word(
        "milusi",
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    assert!(checked.had_duplicates);
    assert_eq!(checked.analyses.len(), 1);
    assert_eq!(session.parse_runs(), 0, "check reuses cached verdict");

    let (_, parsed) = parse_analyses(&session, "milusi", json!({}));
    assert_eq!(parsed["status"], "ok", "{parsed}");
    assert_eq!(
        session.parse_runs(),
        1,
        "parse bypasses a cached had_duplicates entry"
    );
    let (_, parsed_again) = parse_analyses(&session, "milusi", json!({}));
    assert_eq!(parsed_again["status"], "ok", "{parsed_again}");
    assert_eq!(
        session.parse_runs(),
        2,
        "repeat parse keeps bypassing cached had_duplicates entry"
    );
}

#[test]
fn max_work_equality_and_mem_bounds_bypass_cache_and_mem_caps_or_cancel_are_not_cached() {
    // Requesting `maxWork == hit.work_steps` must bypass the cache instead of serving cached `ok`.
    let session = open(TOY_XML, EngineConfig::cli());
    let (_, warm) = parse_analyses(&session, "milusi", json!({}));
    assert_eq!(warm["status"], "ok", "{warm}");
    let steps = warm["workSteps"].as_u64().unwrap();
    assert_eq!(session.parse_runs(), 1);
    assert_eq!(session.cached_verdicts(), 1);

    let (_, exact) = parse_analyses(&session, "milusi", json!({"maxWork": steps}));
    assert_eq!(exact["status"], "ok", "{exact}");
    assert_eq!(
        session.parse_runs(),
        2,
        "maxWork == hit.work_steps bypasses the cache"
    );

    // `maxMemMib` must bypass a cached hit even when the cached verdict finished.
    let mem_session = open(
        TOY_XML,
        EngineConfig::cli().with_word_mem_cap(Some(8 * 1024 * 1024)),
    );
    let _ = check_words(&mem_session, &["milusi"]);
    assert_eq!(mem_session.parse_runs(), 1);
    let (_, mem_res) = parse_analyses(&mem_session, "milusi", json!({"maxMemMib": 1}));
    assert_eq!(mem_res["status"], "MEMCAP", "{mem_res}");
    assert_eq!(
        mem_session.parse_runs(),
        2,
        "maxMemMib bypasses the cached hit"
    );

    // `word_mem_capped` stop must never be stored in the cache.
    let tiny_mem = open(TOY_XML, EngineConfig::cli().with_word_mem_cap(Some(1)));
    let (_, word_mem) = parse_analyses(&tiny_mem, "milusi", json!({}));
    assert_eq!(word_mem["status"], "MEMCAP", "{word_mem}");
    assert_eq!(tiny_mem.cached_verdicts(), 0, "word_mem_capped not cached");

    // `capture_capped` stop must never be stored in the cache.
    let tiny_cap = open(TOY_XML, EngineConfig::cli().with_capture_cap(Some(1)));
    let (_, cap_res) = parse_analyses(&tiny_cap, "milusi", json!({}));
    assert_eq!(cap_res["status"], "MEMCAP", "{cap_res}");
    assert_eq!(tiny_cap.cached_verdicts(), 0, "capture_capped not cached");

    // Pre-cancelled `parse` must never store a verdict.
    let cancel_session = open(TOY_XML, EngineConfig::cli());
    let cancel = CancelToken::new();
    cancel.cancel();
    let req =
        Request::from_value(json!({"id": "p", "op": "parse", "word": "milusi", "analyses": true}))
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
    assert_eq!(cancel_session.cached_verdicts(), 0, "cancelled not cached");
}

#[test]
fn multi_slot_sessions_isolate_shared_parse_and_check_cache() {
    let other_xml = TOY_XML.replace(
        "<PhoneticShape>milu</PhoneticShape>",
        "<PhoneticShape>pala</PhoneticShape>",
    );
    let g0 = Arc::new(pg_grammar::load(TOY_XML).unwrap());
    let g1 = Arc::new(pg_grammar::load(&other_xml).unwrap());
    let session = Session::open_multi(vec![
        crate::GrammarInput {
            grammar: g0,
            source: GrammarSource {
                semantic_hash: "00".repeat(32),
                writing_system_digest: None,
            },
            config: EngineConfig::cli(),
            report: LoadReport::default(),
            language_override: Some("en".into()),
        },
        crate::GrammarInput {
            grammar: g1,
            source: GrammarSource {
                semantic_hash: "11".repeat(32),
                writing_system_digest: None,
            },
            config: EngineConfig::cli(),
            report: LoadReport::default(),
            language_override: Some("fr".into()),
        },
    ])
    .expect("multi-slot session opens");

    let checked_en = call_json(
        &session,
        json!({"id": "c0", "op": "check", "languages": ["en"], "checks": [{"word": "milusi"}]}),
    )
    .1;
    assert_eq!(checked_en["results"][0]["status"], "accepted");
    assert_eq!(session.parse_runs(), 1);

    let (_, parsed_en) = parse_analyses(&session, "milusi", json!({"language": "en"}));
    assert_eq!(session.parse_runs(), 1, "slot 0 parse hits slot 0 cache");
    assert_ne!(parsed_en["result"], "milusi\t-\n");

    let (_, parsed_fr) = parse_analyses(&session, "milusi", json!({"language": "fr"}));
    assert_eq!(session.parse_runs(), 2, "slot 1 misses slot 0 cache");
    assert_eq!(
        parsed_fr["result"], "milusi\t-\n",
        "slot 1 returns its own verdict"
    );
    let (_, parsed_fr_again) = parse_analyses(&session, "milusi", json!({"language": "fr"}));
    assert_eq!(session.parse_runs(), 2, "slot 1 repeat hits slot 1 cache");
    assert_eq!(parsed_fr_again["result"], "milusi\t-\n");
}
