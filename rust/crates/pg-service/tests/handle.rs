//! `handle()` over the trace-family grammar: parse answers, refusals and the `ready` record.

use pg_parse::EngineConfig;
use pg_service::{
    CallCtx, CancelToken, Engine, ErrorCode, GrammarIdParts, GrammarSource, LoadReport, Request,
    Session,
};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("../../pg-parse/tests/data/trace-family.xml");

fn with_session<T>(timing: bool, test: impl FnOnce(&Session) -> T) -> T {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: Some("cd".repeat(32)),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            load_ms: 3,
            diagnostics: json!([]),
            timing: timing.then_some(pg_service::LoadTiming {
                import_ms: 1,
                compile_ms: 2,
            }),
            ..LoadReport::default()
        },
    );
    test(&session)
}

/// The engine build text `grammarId` carries for this build of the engine.
fn engine_build_part() -> String {
    let engine = Engine {
        version: env!("CARGO_PKG_VERSION").to_string(),
        build: pg_service::ENGINE_BUILD.to_string(),
    };
    GrammarIdParts::new(
        &GrammarSource {
            semantic_hash: String::new(),
            writing_system_digest: None,
        },
        &engine,
    )
    .engine_build
}

fn ask(session: &Session, line: &str) -> Value {
    let cancel = CancelToken::new();
    ask_with(session, line, &cancel)
}

fn ask_with(session: &Session, line: &str, cancel: &CancelToken) -> Value {
    let response = match Request::from_line(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel,
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).expect("a response serializes")
}

#[test]
fn ready_names_the_contract_the_engine_and_what_it_answers() {
    with_session(false, |session| {
        let ready = serde_json::to_value(session.ready()).unwrap();
        assert_eq!(ready["type"], "ready");
        assert_eq!(ready["schema"], "pangloss.serve");
        assert_eq!(ready["schemaVersion"], 4);
        assert_eq!(ready["loadMs"], 3);
        assert_eq!(ready["diagnostics"], json!([]));
        assert_eq!(
            ready["engine"],
            json!({"version": env!("CARGO_PKG_VERSION"), "build": pg_service::ENGINE_BUILD})
        );
        let mut capabilities = vec![
            "parse",
            "generate",
            "inventory",
            "match",
            "effects",
            "segment",
            "find",
            "check",
            "classify",
            "classifyDelta",
            "intake",
            "suggest",
            "predict",
            "templates",
            "constrain",
            "constrainBatch",
            "stems",
            "lexicon",
            "lexiconEntry",
            "lexiconSearch",
            "lexiconSuppliedRoots",
            "wordLists",
            "wordStates",
            "textPolicy",
            "morphemeStats",
            "documentStats",
            "classificationMatrix",
            "classificationGuide",
            "cancel",
        ];
        capabilities.push("screen");
        capabilities.push("exportFwmd");
        capabilities.push("queryWords");
        if cfg!(feature = "keyboard") {
            capabilities.push("keyboardCostTable");
        }
        capabilities.push("compoundSplitMarks");
        assert_eq!(ready["capabilities"], json!(capabilities));
        assert_eq!(
            ready["limits"],
            json!({"workSteps": 5_000_000, "memMib": 100})
        );
        assert!(ready.get("timing").is_none(), "{ready}");
    });
    with_session(true, |session| {
        let ready = serde_json::to_value(session.ready()).unwrap();
        assert_eq!(ready["timing"], json!({"importMs": 1, "compileMs": 2}));
    });
}

#[test]
fn a_plain_parse_answers_status_counts_and_the_cold_text() {
    with_session(false, |session| {
        let r = ask(session, r#"{"id":"7","op":"parse","word":"vem"}"#);
        assert_eq!(r["type"], "result", "{r}");
        assert_eq!(
            (r["id"].as_str(), r["op"].as_str()),
            (Some("7"), Some("parse"))
        );
        assert_eq!(r["exitCode"], 0);
        assert_eq!(r["status"], "ok");
        assert!(r["workSteps"].as_u64().unwrap() > 0, "{r}");
        assert_eq!(r["guessed"], false);
        assert!(r["result"].as_str().unwrap().starts_with("vem\t"), "{r}");
        for absent in ["ruleCosts", "analyses", "unavailable", "timing"] {
            assert!(r.get(absent).is_none(), "{absent} only when asked: {r}");
        }
    });
}

#[test]
fn trace_details_answers_the_document_and_analyses_the_readings() {
    with_session(true, |session| {
        let r = ask(
            session,
            r#"{"id":"d","op":"parse","word":"zodut","traceDetails":true}"#,
        );
        assert_eq!(r["result"]["schema"], "pangloss.trace-details", "{r}");
        assert!(r["timing"]["parseMs"].is_u64(), "{r}");
        let r = ask(
            session,
            r#"{"id":"a","op":"parse","word":"vem","analyses":true,"morphSpans":true}"#,
        );
        assert!(
            r["analyses"].is_array() && r["unavailable"].is_array(),
            "{r}"
        );
        let r = ask(
            session,
            r#"{"id":"c","op":"parse","word":"zodut","ruleCosts":2}"#,
        );
        assert!(r["ruleCosts"].is_object(), "{r}");
    });
}

#[test]
fn morph_occurrences_are_opt_in_on_analyses_and_trace_details() {
    use pg_grammar::model::{AllomorphOwner, MorphRuleDef, MorphemeOwner};
    let mut g = pg_grammar::load(GRAMMAR).expect("fixture grammar loads");
    for (idx, info) in g.morphemes.iter_mut().enumerate() {
        info.owner = Some(MorphemeOwner {
            entry_guid: format!("b0000000-0000-4000-8000-{:012}", idx + 1),
            keys_by_infl_type: false,
        });
        info.source_msa_guid = Some(format!("e0000000-0000-4000-8000-{:012}", idx + 1));
    }
    for (idx, owner) in g.allomorph_owners.iter().copied().enumerate() {
        if matches!(owner, AllomorphOwner::Root(_, _)) {
            g.allomorph_sources[idx].form_guids =
                vec![Some(format!("c0000000-0000-4000-8000-{:012}", idx + 1))];
        } else if let AllomorphOwner::Affix(rule_id, _) = owner {
            if !matches!(g.mrules[rule_id.0 as usize], MorphRuleDef::Compounding(_)) {
                g.allomorph_sources[idx].form_guids =
                    vec![Some(format!("d0000000-0000-4000-8000-{:012}", idx + 1))];
            }
        }
    }
    let session = Session::open(
        std::sync::Arc::new(g),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: Some("cd".repeat(32)),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    let plain = ask(
        &session,
        r#"{"id":"a0","op":"parse","word":"vem","analyses":true}"#,
    );
    assert!(!plain["analyses"].as_array().unwrap().is_empty(), "{plain}");
    assert!(plain["analyses"][0].get("morphOccurrences").is_none());

    let plain_false = ask(
        &session,
        r#"{"id":"a0","op":"parse","word":"vem","analyses":true,"morphOccurrences":false}"#,
    );
    assert_eq!(
        plain, plain_false,
        "morphOccurrences: false must be byte-identical to omitted"
    );

    let with_occ = ask(
        &session,
        r#"{"id":"a1","op":"parse","word":"vem","analyses":true,"morphOccurrences":true}"#,
    );
    assert_eq!(
        with_occ["analyses"][0]["morphs"],
        plain["analyses"][0]["morphs"]
    );
    let occs = with_occ["analyses"][0]["morphOccurrences"]
        .as_array()
        .expect("morphOccurrences array");
    assert!(!occs.is_empty());
    assert!(occs[0]["application"].is_u64(), "{occs:?}");
    assert!(occs[0]["entry"].is_string(), "{occs:?}");

    let td_plain = ask(
        &session,
        r#"{"id":"d0","op":"parse","word":"vem","traceDetails":true}"#,
    );
    assert!(td_plain["result"]["result"]["analyses"][0]
        .get("morphOccurrences")
        .is_none());

    let td_occ = ask(
        &session,
        r#"{"id":"d1","op":"parse","word":"vem","traceDetails":true,"morphOccurrences":true}"#,
    );
    let td_occs = td_occ["result"]["result"]["analyses"][0]["morphOccurrences"]
        .as_array()
        .expect("traceDetails morphOccurrences array");
    assert_eq!(td_occs.len(), occs.len());
    assert!(td_occs[0]["application"].is_u64(), "{td_occs:?}");
    assert_eq!(
        td_occs[0]["identity"]["entryId"], occs[0]["entry"],
        "traceDetails morphOccurrences must preserve occ.entry into identity.entryId without a snapshot"
    );

    let with_both = ask(
        &session,
        r#"{"id":"ab","op":"parse","word":"vem","analyses":true,"morphSpans":true,"morphOccurrences":true}"#,
    );
    assert!(with_both["analyses"][0]["morphSpans"].is_object());
    assert_eq!(
        with_both["analyses"][0]["morphOccurrences"],
        with_occ["analyses"][0]["morphOccurrences"]
    );
}

#[test]
fn verdict_push_unique_keeps_distinct_morph_occurrences() {
    let xml = include_str!("../../pg-parse/tests/data/compound-affixed-nonhead/grammar.xml")
        .replace(
            r#"<CompoundingRule id="cr1""#,
            r#"<CompoundingRule id="cr1" inflectBeforeCompounding="true""#,
        );
    let session = Session::open_hc_xml(&xml, EngineConfig::cli()).expect("loads");
    let v = ask(
        &session,
        r#"{"id":"v","op":"parse","word":"mtum-mtum","verdict":true}"#,
    );
    let structured = v["verdict"]["structured"].as_array().unwrap();
    assert!(!structured.is_empty(), "{v}");
    let occs = structured[0]["morphOccurrences"].as_array().unwrap();
    assert_eq!(occs.len(), 4, "expected 4 records for mtum-mtum: {occs:?}");
    assert_ne!(occs[1]["application"], occs[3]["application"]);
}

#[test]
fn a_cancel_seen_before_the_word_starts_parses_nothing() {
    with_session(false, |session| {
        let cancel = CancelToken::new();
        cancel.cancel();
        let r = ask_with(session, r#"{"id":"x","op":"parse","word":"vem"}"#, &cancel);
        assert_eq!(r["type"], "result");
        assert_eq!(
            (r["status"].as_str(), r["workSteps"].as_u64()),
            (Some("CANCELLED"), Some(0))
        );
    });
}

#[test]
fn refusals_name_the_field_and_echo_the_id() {
    with_session(false, |session| {
        let cases = [
            (r#"{not json"#, ErrorCode::MalformedJson, None),
            (r#"[1,2]"#, ErrorCode::BadRequest, None),
            (
                r#"{"op":"parse","word":"vem"}"#,
                ErrorCode::BadRequest,
                None,
            ),
            (
                r#"{"id":5,"op":"parse","word":"vem"}"#,
                ErrorCode::BadRequest,
                None,
            ),
            (
                r#"{"id":"u","op":"frobnicate"}"#,
                ErrorCode::UnknownOp,
                Some("u"),
            ),
            (
                r#"{"id":"u","op":"health"}"#,
                ErrorCode::UnknownOp,
                Some("u"),
            ),
            (r#"{"id":"o","op":7}"#, ErrorCode::BadRequest, Some("o")),
            (
                r#"{"id":"w","op":"parse"}"#,
                ErrorCode::BadRequest,
                Some("w"),
            ),
            (
                r#"{"id":"w","op":"parse","word":""}"#,
                ErrorCode::BadRequest,
                Some("w"),
            ),
            (
                r#"{"id":"t","op":"parse","word":"v","traceDetails":"yes"}"#,
                ErrorCode::BadRequest,
                Some("t"),
            ),
            (
                r#"{"id":"k","op":"parse","word":"v","ruleCosts":0}"#,
                ErrorCode::BadRequest,
                Some("k"),
            ),
            (
                r#"{"id":"k","op":"parse","word":"v","ruleCosts":"x"}"#,
                ErrorCode::BadRequest,
                Some("k"),
            ),
            (
                r#"{"id":"m","op":"parse","word":"v","morphSpans":true}"#,
                ErrorCode::BadRequest,
                Some("m"),
            ),
            (
                r#"{"id":"mo","op":"parse","word":"v","morphOccurrences":true}"#,
                ErrorCode::BadRequest,
                Some("mo"),
            ),
            (
                r#"{"id":"n","op":"parse","word":"v","analyses":true,"traceDetails":true}"#,
                ErrorCode::BadRequest,
                Some("n"),
            ),
            (
                r#"{"id":"z","op":"parse","word":"v","wrod":1}"#,
                ErrorCode::BadRequest,
                Some("z"),
            ),
            (
                r#"{"id":"s","schemaVersion":5,"op":"parse","word":"v"}"#,
                ErrorCode::UnsupportedVersion,
                Some("s"),
            ),
            (
                r#"{"id":"s","schemaVersion":"4","op":"parse","word":"v"}"#,
                ErrorCode::BadRequest,
                Some("s"),
            ),
        ];
        for (line, expected, id) in cases {
            let r = ask(session, line);
            let want = serde_json::to_value(expected).unwrap();
            assert_eq!(r["code"], want, "{line}: {r}");
            assert_eq!(r["id"], id.map_or(Value::Null, Value::from), "{line}: {r}");
        }
        let r = ask(
            session,
            r#"{"id":"t","op":"parse","word":"v","traceDetails":"yes"}"#,
        );
        assert!(
            r["message"].as_str().unwrap().contains("traceDetails"),
            "{r}"
        );
        let r = ask(session, r#"{"id":"z","op":"parse","word":"v","wrod":1}"#);
        assert!(r["message"].as_str().unwrap().contains("wrod"), "{r}");
    });
}

#[test]
fn an_older_or_current_schema_version_is_accepted() {
    with_session(false, |session| {
        for version in [0, 4] {
            let line =
                format!(r#"{{"id":"v","schemaVersion":{version},"op":"parse","word":"vem"}}"#);
            assert_eq!(ask(session, &line)["type"], "result", "{line}");
        }
    });
}

#[test]
fn a_null_optional_field_counts_as_absent() {
    with_session(false, |session| {
        let answer = ask(
            session,
            r#"{"id":"n","op":"inventory","maxWork":null,"wordTimeoutMs":null}"#,
        );
        assert_eq!(answer["type"], "result", "{answer}");
        let wrong = ask(session, r#"{"id":"n","op":"inventory","maxWork":"7"}"#);
        assert_eq!(wrong["code"], "bad_request", "{wrong}");
    });
}

#[test]
fn status_text_is_the_serde_name() {
    use pg_service::ops::parse::ParseStatus::*;
    for status in [Ok, Cap, MemCap, Timeout, Skipped, Cancelled] {
        assert_eq!(serde_json::to_value(status).unwrap(), status.as_str());
    }
}

#[test]
fn ready_and_every_result_carry_one_grammar_id_and_config_hash() {
    with_session(false, |session| {
        let ready = serde_json::to_value(session.ready()).unwrap();
        let (semantic, ws) = ("ab".repeat(16), "cd".repeat(8));
        assert_eq!(
            ready["grammarId"],
            format!("pg1:{semantic}:{ws}:{}", engine_build_part())
        );
        assert_eq!(
            ready["grammarIdParts"],
            json!({"semantic": semantic, "writingSystems": ws, "engineBuild": engine_build_part()})
        );
        let config = ready["configHash"].as_str().unwrap().to_string();
        assert_eq!(config.len(), 16);
        let stamp = ready["inputsStamp"].as_str().unwrap().to_string();
        assert_eq!(stamp.len(), 64);
        assert!(stamp.bytes().all(|b| b.is_ascii_hexdigit()));
        let r = ask(session, r#"{"id":"1","op":"parse","word":"vem"}"#);
        assert_eq!(r["grammarId"], ready["grammarId"], "{r}");
        assert_eq!(r["configHash"], config.as_str(), "{r}");
    });
}

#[test]
fn an_engine_build_keeps_its_version_and_a_short_revision() {
    let parts = |build: &str| {
        GrammarIdParts::new(
            &GrammarSource {
                semantic_hash: "ab".repeat(32),
                writing_system_digest: None,
            },
            &Engine {
                version: "0.39.19".into(),
                build: build.into(),
            },
        )
        .id()
    };
    let rev = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(
        parts(&format!("pangloss/0.39.19+{rev}")),
        format!("pg1:{}:none:0.39.19+0123456789ab", "ab".repeat(16))
    );
    assert!(parts("pangloss/0.39.19+unknown").ends_with(":0.39.19+unknown"));
}

fn config_hash_under(config: EngineConfig) -> String {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    let source = GrammarSource {
        semantic_hash: "ab".repeat(32),
        writing_system_digest: None,
    };
    Session::open(grammar, source, config, LoadReport::default())
        .config_hash()
        .to_string()
}

/// A configuration that sets what no request can (a switch, the capture cap, the final-template override) answers under another `configHash`.
#[test]
fn an_engine_override_no_request_can_set_changes_the_config_hash() {
    use pg_parse::engine_config::{CacheSwitches, EngineSwitches, SearchSwitches};
    let base = EngineConfig::cli().with_work_cap(5_000_000);
    let default_hash = config_hash_under(base);
    assert_eq!(
        default_hash,
        config_hash_under(base.with_switches(EngineSwitches::default()))
    );
    let off = |switches: EngineSwitches| config_hash_under(base.with_switches(switches));
    let production = EngineSwitches::default();
    let variants = [
        off(EngineSwitches {
            cache: CacheSwitches {
                edge_prefilter: false,
                ..production.cache
            },
            ..production
        }),
        off(EngineSwitches {
            cache: CacheSwitches {
                edge_index: false,
                ..production.cache
            },
            ..production
        }),
        off(EngineSwitches {
            cache: CacheSwitches {
                mpr_pair_gate: false,
                ..production.cache
            },
            ..production
        }),
        off(EngineSwitches {
            cache: CacheSwitches {
                allo_req_syn_prune: false,
                ..production.cache
            },
            ..production
        }),
        off(EngineSwitches {
            search: SearchSwitches {
                lookup_replay: false,
                ..production.search
            },
            ..production
        }),
        off(EngineSwitches {
            search: SearchSwitches {
                final_template_pruning: false,
                ..production.search
            },
            ..production
        }),
        off(EngineSwitches {
            search: SearchSwitches {
                early_root_check_from: None,
                ..production.search
            },
            ..production
        }),
        off(EngineSwitches {
            search: SearchSwitches {
                prune_disagreeing_copies: false,
                ..production.search
            },
            ..production
        }),
        off(EngineSwitches {
            search: SearchSwitches {
                required_slot_lookahead: Some(pg_rules::required_slots::RequiredSlotLookahead::Off),
                ..production.search
            },
            ..production
        }),
        config_hash_under(base.with_capture_cap(None)),
        config_hash_under(base.with_always_enforce_final_templates(Some(true))),
    ];
    for (n, hash) in variants.iter().enumerate() {
        assert_ne!(*hash, default_hash, "override {n}");
    }
    let distinct: std::collections::HashSet<_> = variants.iter().collect();
    assert_eq!(distinct.len(), variants.len());
}

#[test]
fn a_request_cannot_carry_an_engine_switch() {
    with_session(false, |session| {
        for field in ["edgePrefilter", "switches", "captureCap", "lookupReplay"] {
            let line = format!(r#"{{"id":"1","op":"parse","word":"vem","{field}":false}}"#);
            let r = ask(session, &line);
            assert_eq!(r["type"], "error", "{field}: {r}");
        }
    });
}

#[test]
fn ready_reports_whether_the_grammar_has_a_script_inventory() {
    const EMPTY_INVENTORY_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>EmptyInventory</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions/>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1"><Name>S</Name></Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let empty_grammar =
        std::sync::Arc::new(pg_grammar::load(EMPTY_INVENTORY_XML).expect("empty grammar loads"));
    let empty_session = Session::open(
        std::sync::Arc::clone(&empty_grammar),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    let empty_ready = serde_json::to_value(empty_session.ready()).unwrap();
    assert_eq!(empty_ready["hasScriptInventory"], false, "{empty_ready}");
    let unchecked = ask(
        &empty_session,
        r#"{"id":"1","op":"check","checks":[{"word":"k\u03bbm"}]}"#,
    );
    assert_eq!(
        unchecked["results"][0]["status"], "incomplete",
        "{unchecked}"
    );
    assert_eq!(
        unchecked["results"][0]["limits"],
        json!(["invalid_shape"]),
        "{unchecked}"
    );

    // Exemplar characters alone populate the script inventory.
    let mut exemplar_report = LoadReport::default();
    exemplar_report.metadata.exemplar_characters = vec!["a".to_string()];
    let exemplar_session = Session::open(
        empty_grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        exemplar_report,
    );
    let exemplar_ready = serde_json::to_value(exemplar_session.ready()).unwrap();
    assert_eq!(
        exemplar_ready["hasScriptInventory"], true,
        "{exemplar_ready}"
    );

    with_session(false, |session| {
        let ready = serde_json::to_value(session.ready()).unwrap();
        assert_eq!(ready["hasScriptInventory"], true, "{ready}");
        let flagged = ask(
            session,
            r#"{"id":"1","op":"check","checks":[{"word":"\u03bb"}]}"#,
        );
        assert_eq!(flagged["results"][0]["status"], "other-script", "{flagged}");
    });
}

#[test]
fn check_reports_out_of_inventory_letters_and_encoding_defects() {
    // Empty-inventory grammar still detects encoding defects on rejected words.
    let empty_grammar = std::sync::Arc::new(
        pg_grammar::load(
            r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>Empty</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions/></CharacterDefinitionTable>
    <Strata><Stratum characterDefinitionTable="t1"><Name>S</Name></Stratum></Strata>
  </Language>
</HermitCrabInput>"#,
        )
        .unwrap(),
    );
    let empty_session = Session::open(
        empty_grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    let empty_defects = ask(
        &empty_session,
        r#"{"id":"1","op":"check","checks":[{"word":"a\ufb01\ufffd\u0007"}]}"#,
    );
    assert_eq!(
        empty_defects["results"][0]["encodingDefects"],
        json!([
            {"at": 1, "char": "\u{fb01}", "kind": "compatibility-ligature"},
            {"at": 2, "char": "\u{fffd}", "kind": "replacement-char"},
            {"at": 3, "char": "\u{0007}", "kind": "control-char"}
        ]),
        "{empty_defects}"
    );

    // Grammar with Latin inventory reports same-script out-of-inventory letters and encoding defects.
    with_session(false, |session| {
        let checked = ask(
            session,
            r#"{"id":"2","op":"check","checks":[{"word":"kacac"},{"word":"a\ufb01"},{"word":"kib"}]}"#,
        );
        let results = checked["results"].as_array().unwrap();
        assert_eq!(results[0]["status"], "incomplete", "{checked}");
        assert_eq!(
            results[0]["outOfInventoryLetters"],
            json!([
                {"at": 2, "letter": "c", "script": "Latn"},
                {"at": 4, "letter": "c", "script": "Latn"}
            ]),
            "{checked}"
        );
        assert!(results[0].get("foreignLetters").is_none());

        assert_eq!(results[1]["status"], "incomplete", "{checked}");
        assert_eq!(
            results[1]["encodingDefects"],
            json!([{"at": 1, "char": "\u{fb01}", "kind": "compatibility-ligature"}]),
            "{checked}"
        );
        assert!(results[1].get("outOfInventoryLetters").is_none());
        assert!(results[1].get("foreignLetters").is_none());

        assert_eq!(results[2]["status"], "accepted", "{checked}");
        assert!(results[2].get("outOfInventoryLetters").is_none());
        assert!(results[2].get("encodingDefects").is_none());
    });
}

#[test]
fn parse_and_check_report_unsegmentable_at_with_nfc_and_omit_otherwise() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>Synth</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem/>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="s1"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s2"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s3"><Representations><Representation>e&#x0301;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s4"><Representations><Representation>&#x03bb;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s5"><Representations><Representation>&#x0958;</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="a1"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
          <LexicalEntry id="le2" partOfSpeech="posN"><Allomorphs><Allomorph id="a2"><PhoneticShape>e&#x0301;</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).unwrap());
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );

    // `serve parse`: SKIPPED carries `unsegmentableAt` in sent coordinates; `ok` omits it.
    let parsed_ok = ask(&session, r#"{"id":"p0","op":"parse","word":"ka"}"#);
    assert_eq!(parsed_ok["status"], "ok", "{parsed_ok}");
    assert!(parsed_ok.get("unsegmentableAt").is_none(), "{parsed_ok}");

    for (id, word, char_index, offset) in [
        ("p1", "xka", 0, 0),
        ("p2", "kax", 2, 2),
        ("p3", "éx", 1, 2),
        ("p4", "e\u{0301}x", 2, 3),
        ("p5", "e\u{0301}éx", 3, 5),
        ("p6", "\u{0958}x", 1, 3),
        ("p7", "λx", 1, 2),
    ] {
        let req = serde_json::json!({"id": id, "op": "parse", "word": word}).to_string();
        let resp = ask(&session, &req);
        assert_eq!(resp["status"], "SKIPPED", "{word}: {resp}");
        assert_eq!(
            resp["unsegmentableAt"],
            json!({"charIndex": char_index, "offset": offset}),
            "{word}: {resp}"
        );

        let details_req = serde_json::json!({
            "id": format!("{id}d"),
            "op": "parse",
            "word": word,
            "traceDetails": true
        })
        .to_string();
        let details = ask(&session, &details_req);
        assert_eq!(details["status"], "SKIPPED", "{word}: {details}");
        assert_eq!(
            details["result"]["search"]["unsegmentableAt"],
            json!({"charIndex": char_index, "offset": offset}),
            "{word}: {details}"
        );
    }

    // `serve match` uses the same sent-coordinate NFD mapping for unsegmentable words.
    let matched = ask(
        &session,
        r#"{"id":"m1","op":"match","pattern":"[Any]","words":["xka","kax","éx","e\u0301x","e\u0301éx","\u0958x","λx"]}"#,
    );
    let mwords = matched["words"]
        .as_array()
        .unwrap_or_else(|| panic!("expected words in {matched}"));
    for (idx, char_index, offset) in [
        (0, 0, 0),
        (1, 2, 2),
        (2, 1, 2),
        (3, 2, 3),
        (4, 3, 5),
        (5, 1, 3),
        (6, 1, 2),
    ] {
        assert_eq!(mwords[idx]["status"], "unsegmentable", "{matched}");
        assert_eq!(
            mwords[idx]["at"],
            json!({"charIndex": char_index, "offset": offset}),
            "match idx {idx}: {matched}"
        );
    }

    // `serve check`: NFC `éx`, NFD `e\u{0301}x`, mixed `e\u{0301}éx`, and NFC-excluded `\u{0958}x` report coordinates in the word as sent.
    let checked = ask(
        &session,
        r#"{"id":"c1","op":"check","checks":[{"word":"ka"},{"word":"kak"},{"word":"xka"},{"word":"kax"},{"word":"éx"},{"word":"e\u0301x"},{"word":"e\u0301éx"},{"word":"\u0958x"},{"word":"λx"}]}"#,
    );
    let results = checked["results"].as_array().unwrap();
    assert_eq!(results[0]["status"], "accepted");
    assert!(results[0].get("unsegmentableAt").is_none());
    assert_eq!(results[1]["status"], "misspelled");
    assert!(results[1].get("unsegmentableAt").is_none());
    for (idx, char_index, offset) in [
        (2, 0, 0),
        (3, 2, 2),
        (4, 1, 2),
        (5, 2, 3),
        (6, 3, 5),
        (7, 1, 3),
        (8, 1, 2),
    ] {
        assert_eq!(results[idx]["status"], "incomplete", "{checked}");
        assert_eq!(results[idx]["limits"], json!(["invalid_shape"]));
        assert_eq!(
            results[idx]["unsegmentableAt"],
            json!({"charIndex": char_index, "offset": offset}),
            "idx {idx}: {checked}"
        );
    }

    // `wrong-script`, `other-script`, `ignored`, `accepted`, and `misspelled` omit `unsegmentableAt`.
    with_session(false, |s| {
        let _ = ask(
            s,
            r#"{"id":"wl","op":"wordLists","document":"format = \"pangloss-word-lists/v2\"\nlanguage = \"xx\"\naccepted = []\nignored = [\"zzz\"]\n"}"#,
        );
        let res = ask(
            s,
            r#"{"id":"c2","op":"check","checks":[{"word":"tаy"},{"word":"λογος"},{"word":"zzz"},{"word":"tay"},{"word":"fomz"}]}"#,
        );
        for item in res["results"].as_array().unwrap() {
            assert!(item.get("unsegmentableAt").is_none(), "{item}");
        }
    });
}

#[test]
fn ready_language_name_matches_lexicon_lineage_key() {
    let toy_xml = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
    let padded_xml = toy_xml.replace("<Name>LexiconToy</Name>", "<Name>  LexiconToy  </Name>");
    let session = Session::open_hc_xml(&padded_xml, EngineConfig::cli()).expect("grammar loads");
    let ready = serde_json::to_value(session.ready()).unwrap();
    assert_eq!(ready["languageName"], "LexiconToy", "{ready}");

    let accepted = ask(
        &session,
        &json!({
            "id": "lex-ok",
            "op": "lexicon",
            "document": {
                "schemaVersion": 2,
                "grammarName": ready["languageName"],
                "sourceGrammarFingerprint": "sha256_any",
                "glossLanguage": null,
                "signatures": [],
                "entries": []
            }
        })
        .to_string(),
    );
    assert_eq!(accepted["type"], "result", "{accepted}");

    let rejected = ask(
        &session,
        &json!({
            "id": "lex-bad",
            "op": "lexicon",
            "document": {
                "schemaVersion": 2,
                "grammarName": "OtherName",
                "sourceGrammarFingerprint": "sha256_any",
                "glossLanguage": null,
                "signatures": [],
                "entries": []
            }
        })
        .to_string(),
    );
    assert_eq!(rejected["code"], "lexicon_grammar_mismatch", "{rejected}");
    assert_eq!(rejected["grammarName"], ready["languageName"], "{rejected}");

    let blank_xml = toy_xml.replace("<Name>LexiconToy</Name>", "<Name>   </Name>");
    let blank_session =
        Session::open_hc_xml(&blank_xml, EngineConfig::cli()).expect("blank grammar loads");
    let blank_ready = serde_json::to_value(blank_session.ready()).unwrap();
    assert!(blank_ready.get("languageName").is_none(), "{blank_ready}");
}
