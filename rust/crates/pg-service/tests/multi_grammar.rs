//! Multi-grammar (`N grammars + M dictionaries`) session contract tests (#914).

use std::sync::Arc;

use pg_analyzer::{DictionaryIdentity, DictionaryPack};
use pg_parse::EngineConfig;
use pg_service::rich_trace::TraceMetadata;
use pg_service::{
    CallCtx, CancelToken, DocumentStatsLimits, GrammarInput, GrammarSource, LoadReport, Request,
    Session,
};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
const XX_AFF: &str = include_str!("data/dict/xx.aff");
const XX_DIC: &str = include_str!("data/dict/xx.dic");
const YY_DIC: &str = include_str!("data/dict/yy.dic");

fn grammar_input(
    semantic_hex: &str,
    vernacular: &[&str],
    language_override: Option<&str>,
) -> GrammarInput {
    let grammar = Arc::new(pg_grammar::load(TOY_XML).expect("fixture grammar loads"));
    GrammarInput {
        grammar,
        source: GrammarSource {
            semantic_hash: semantic_hex.repeat(32),
            writing_system_digest: if vernacular.is_empty() {
                None
            } else {
                Some(semantic_hex.repeat(32))
            },
        },
        config: EngineConfig::cli().with_work_cap(5_000_000),
        report: LoadReport {
            metadata: TraceMetadata {
                vernacular_writing_systems: vernacular.iter().map(|s| (*s).to_string()).collect(),
                exemplar_characters: if vernacular.is_empty() {
                    Vec::new()
                } else {
                    vec!["a".into(), "i".into(), "u".into(), "k".into(), "t".into()]
                },
                ..TraceMetadata::default()
            },
            ..LoadReport::default()
        },
        language_override: language_override.map(str::to_string),
    }
}

fn pack(language: &str, dic: &str) -> DictionaryPack {
    DictionaryPack::new(
        DictionaryIdentity {
            language: language.into(),
            source_id: format!("tests/data/dict/{language}"),
            source_sha256: "ef".repeat(32),
            version: "test-1".into(),
            licence: "CC0-1.0".into(),
        },
        XX_AFF,
        dic,
    )
    .expect("fixture pack loads")
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("m1");
    line["op"] = json!(op);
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

fn two_grammar_session() -> Session {
    Session::open_multi(vec![
        grammar_input("aa", &["ga"], None),
        grammar_input("bb", &["gb"], None),
    ])
    .expect("two grammars open")
    .with_dictionaries(vec![pack("xx", XX_DIC), pack("yy", YY_DIC)])
    .expect("two dictionaries attach")
}

#[test]
fn single_grammar_omits_ready_grammars_and_capability() {
    let session = Session::open_multi(vec![grammar_input("aa", &["ga"], None)]).unwrap();
    let ready = serde_json::to_value(session.ready()).unwrap();
    assert!(ready.get("grammars").is_none());
    let caps: Vec<&str> = ready["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(!caps.contains(&"multiGrammar"));
}

#[test]
fn multi_grammar_ready_and_conflicts_enforced() {
    let session = two_grammar_session();
    let ready = serde_json::to_value(session.ready()).unwrap();
    let grammars = ready["grammars"].as_array().unwrap();
    assert_eq!(grammars.len(), 2);
    assert_eq!(grammars[0]["default"], true);
    assert!(grammars[1].get("default").is_none());
    assert_eq!(grammars[0]["languages"], json!(["ga"]));
    assert_eq!(grammars[1]["languages"], json!(["gb"]));
    assert_ne!(grammars[0]["grammarId"], grammars[1]["grammarId"]);
    assert!(grammars[0]["inputsStamp"].is_string());
    assert!(grammars[1]["inputsStamp"].is_string());
    let caps: Vec<&str> = ready["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(caps.contains(&"multiGrammar"));
    assert!(caps.contains(&"dictionaries"));

    // Duplicate language across grammars is refused (ADR 0020).
    let err = Session::open_multi(vec![
        grammar_input("aa", &["ga"], None),
        grammar_input("bb", &["GA"], None),
    ])
    .err()
    .expect("duplicate grammar language must be refused");
    assert_eq!(err.fields.get("language"), Some(&json!("GA")));

    // Explicit override allows two grammars that share a fallback WS tag to coexist.
    let overridden = Session::open_multi(vec![
        grammar_input("aa", &["und"], Some("g1")),
        grammar_input("bb", &["und"], Some("g2")),
    ])
    .expect("explicit language overrides avoid conflict");
    let r = serde_json::to_value(overridden.ready()).unwrap();
    assert_eq!(r["grammars"][0]["languages"], json!(["g1"]));
    assert_eq!(r["grammars"][1]["languages"], json!(["g2"]));

    // Unlabelled HC XML (0 writing systems) is refused when N > 1.
    let hc_err = Session::open_multi(vec![
        grammar_input("aa", &["ga"], None),
        grammar_input("bb", &[], None),
    ])
    .err()
    .expect("unlabelled HC XML must be refused when N > 1");
    assert_eq!(
        hc_err.fields.get("reason"),
        Some(&json!("language_required"))
    );

    // Dictionary colliding with secondary grammar's bound language is refused.
    let dict_err = Session::open_multi(vec![
        grammar_input("aa", &["ga"], None),
        grammar_input("bb", &["gb"], None),
    ])
    .unwrap()
    .with_dictionaries(vec![pack("GB", XX_DIC)])
    .err()
    .expect("dictionary colliding with second grammar must be refused");
    assert_eq!(dict_err.fields.get("language"), Some(&json!("GB")));

    // All vernacular writing systems are bound when no override is given.
    let multi_ws = Session::open_multi(vec![
        grammar_input("aa", &["swh", "swh-Latn"], None),
        grammar_input("bb", &["sme"], None),
    ])
    .unwrap();
    let multi_ws_dict_err = multi_ws
        .with_dictionaries(vec![pack("swh-latn", XX_DIC)])
        .err()
        .expect("secondary vernacular WS must be bound and conflict with dictionary");
    assert_eq!(
        multi_ws_dict_err.fields.get("language"),
        Some(&json!("swh-latn"))
    );
}

#[test]
fn multi_grammar_selectors_fail_closed_and_echo_targeted_grammar_id() {
    let session = two_grammar_session();
    let ready = session.ready();
    let id0 = ready.grammars[0].grammar_id.clone();
    let id1 = ready.grammars[1].grammar_id.clone();

    // Omitted selector on grammar-scoped op returns grammar_required.
    let missing = ask(&session, "inventory", json!({}));
    assert_eq!(missing["type"], "error");
    assert_eq!(missing["reason"], "grammar_required");

    // Both language and grammarId returns bad_combination.
    let both = ask(
        &session,
        "inventory",
        json!({"language": "ga", "grammarId": id0}),
    );
    assert_eq!(both["reason"], "bad_combination");

    // Unknown grammarId returns grammar_unknown.
    let bad_gid = ask(&session, "inventory", json!({"grammarId": "pg1:missing"}));
    assert_eq!(bad_gid["reason"], "grammar_unknown");

    // Dictionary language returns not_grammar_language.
    let dict_lang = ask(&session, "inventory", json!({"language": "xx"}));
    assert_eq!(dict_lang["reason"], "not_grammar_language");

    // Unknown language returns language_unknown.
    let unk = ask(&session, "inventory", json!({"language": "zz"}));
    assert_eq!(unk["reason"], "language_unknown");

    // Targeting slot 1 by language or grammarId echoes slot 1's grammarId.
    let inv_by_lang = ask(&session, "inventory", json!({"language": "GB"}));
    assert_eq!(inv_by_lang["type"], "result");
    assert_eq!(inv_by_lang["grammarId"], id1);

    let inv_by_id = ask(&session, "inventory", json!({"grammarId": id1}));
    assert_eq!(inv_by_id["type"], "result");
    assert_eq!(inv_by_id["grammarId"], id1);

    // Cross-grammar ops fail closed when languages / lang is omitted.
    let check_missing = ask(&session, "check", json!({"checks": [{"word": "foo"}]}));
    assert_eq!(check_missing["reason"], "languages_required");

    let suggest_missing = ask(&session, "suggest", json!({"word": "foo"}));
    assert_eq!(suggest_missing["reason"], "languages_required");

    let seg_char_missing = ask(
        &session,
        "segment",
        json!({"mode": "isWordForming", "chars": ["a"]}),
    );
    assert_eq!(seg_char_missing["reason"], "language_required");

    let seg_words_missing = ask(&session, "segment", json!({"mode": "words", "text": "ab"}));
    assert_eq!(seg_words_missing["reason"], "language_required");

    // Cross-grammar ops echo primary grammarId when given languages.
    let check_ok = ask(
        &session,
        "check",
        json!({"languages": ["ga", "gb", "xx"], "checks": [{"word": "foo"}]}),
    );
    assert_eq!(check_ok["type"], "result");
    assert_eq!(check_ok["grammarId"], id0);
    // Checking the same word against two grammar slots counts 2 distinct (slot, word) pairs.
    assert_eq!(check_ok["wordforms"], 2);

    // Suggest emits per-group screen when N > 1.
    let suggest_ok = ask(
        &session,
        "suggest",
        json!({"languages": ["ga", "gb", "xx"], "word": "foo", "maxEdits": 0}),
    );
    assert_eq!(suggest_ok["type"], "result");
    assert_eq!(suggest_ok["grammarId"], id0);
    assert!(suggest_ok["results"][0].get("screen").is_some());
    assert!(suggest_ok["results"][1].get("screen").is_some());
    assert!(suggest_ok["results"][2].get("screen").is_none());
}

#[test]
fn multi_grammar_document_stats_owner_and_session_caps() {
    let session = Session::open_multi(vec![
        grammar_input("aa", &["ga"], None),
        grammar_input("bb", &["gb"], None),
    ])
    .unwrap()
    .with_document_stats_limits(DocumentStatsLimits::new(1024 * 1024, 1));
    let ready = session.ready();
    let id0 = ready.grammars[0].grammar_id.clone();

    // Open doc1 on grammar ga without selector fails closed.
    let no_sel = ask(
        &session,
        "documentStats",
        json!({"documentId": "doc1", "replace": "ka"}),
    );
    assert_eq!(no_sel["reason"], "grammar_required");

    // Open doc1 on grammar ga succeeds.
    let opened = ask(
        &session,
        "documentStats",
        json!({"documentId": "doc1", "language": "ga", "replace": "ka"}),
    );
    assert_eq!(opened["type"], "result");
    assert_eq!(opened["grammarId"], id0);
    assert_eq!(opened["openDocs"], 1);

    // Follow-up without selector resolves to owning grammar slot.
    let follow = ask(
        &session,
        "documentStats",
        json!({"documentId": "doc1", "include": "stats"}),
    );
    assert_eq!(follow["type"], "result");
    assert_eq!(follow["grammarId"], id0);

    // Colliding open on second grammar returns document_wrong_grammar.
    let wrong = ask(
        &session,
        "documentStats",
        json!({"documentId": "doc1", "language": "gb", "replace": "ta"}),
    );
    assert_eq!(wrong["reason"], "document_wrong_grammar");

    // Session-wide maxDocs=1 prevents opening a second doc on grammar gb.
    let full = ask(
        &session,
        "documentStats",
        json!({"documentId": "doc2", "language": "gb", "replace": "ta"}),
    );
    assert_eq!(full["reason"], "documents_full");
}

#[test]
fn multi_grammar_word_lists_emits_grammar_stamp_only_for_grammar_sources() {
    let session = two_grammar_session();
    let wl_grammar = ask(
        &session,
        "wordLists",
        json!({"document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"gb\"\naccepted = [\"xyz\"]\nignored = []\n"}),
    );
    assert_eq!(wl_grammar["type"], "result");
    assert!(wl_grammar.get("grammarStamp").is_some());

    let wl_dict = ask(
        &session,
        "wordLists",
        json!({"document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"xx\"\naccepted = [\"xyz\"]\nignored = []\n"}),
    );
    assert_eq!(wl_dict["type"], "result");
    assert!(wl_dict.get("grammarStamp").is_none());
}

fn lexicon_doc_with_stem(stem: &str) -> Value {
    let scratch = Session::open_multi(vec![grammar_input("bb", &["gb"], None)]).unwrap();
    let lex = scratch.lexicon().unwrap();
    let sig = lex.catalog().signatures()[0].id.clone();
    lex.add(pg_lexicon::AddRequest {
        stem: stem.into(),
        gloss: String::new(),
        signatures: vec![sig],
        expected_revision: None,
    })
    .unwrap();
    serde_json::to_value(lex.export_document()).unwrap()
}

#[test]
fn multi_grammar_prebuild_and_suggest_slot1_nonblocking() {
    let session = two_grammar_session();
    session.prebuild_screen();
    let reply = ask(
        &session,
        "suggest",
        json!({"languages": ["gb"], "word": "zzzq", "maxEdits": 0}),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    let screen = reply["results"][0]["screen"]
        .as_str()
        .expect("multi-grammar suggest emits per-group screen");
    assert!(
        matches!(
            screen,
            "building" | "used" | "refused" | "absent" | "failed"
        ),
        "unexpected screen state: {screen}"
    );
}

#[test]
fn multi_grammar_lexicon_isolates_verdicts_and_invalidates_suggest_cache() {
    let session = two_grammar_session();
    let ready = session.ready();
    let id0 = ready.grammars[0].grammar_id.clone();
    let id1 = ready.grammars[1].grammar_id.clone();

    // Seed caches on both slots with a word absent from both grammars.
    let before = ask(
        &session,
        "check",
        json!({"languages": ["ga", "gb"], "checks": [{"word": "paka"}]}),
    );
    assert_eq!(before["results"][0]["status"], "misspelled");
    let before_sg0 = ask(
        &session,
        "suggest",
        json!({"languages": ["ga"], "word": "paka", "maxEdits": 0}),
    );
    let before_sg1 = ask(
        &session,
        "suggest",
        json!({"languages": ["gb"], "word": "paka", "maxEdits": 0}),
    );
    assert_eq!(before_sg0["results"][0]["status"], "none");
    assert_eq!(before_sg1["results"][0]["status"], "none");

    // Open doc on slot 0 and confirm suggest on slot 1 does not crash/leak doc coverage from wrong owner.
    let doc_open = ask(
        &session,
        "documentStats",
        json!({"documentId": "d0", "language": "ga", "replace": "paka"}),
    );
    assert_eq!(doc_open["type"], "result", "{doc_open}");
    let sg_doc = ask(
        &session,
        "suggest",
        json!({"languages": ["ga", "gb"], "word": "paka", "maxEdits": 0, "documentId": "d0"}),
    );
    assert_eq!(sg_doc["type"], "result", "{sg_doc}");
    assert!(sg_doc.get("documentCoverage").is_some());

    // Load a supplied root into slot 1 only.
    let lex_reply = ask(
        &session,
        "lexicon",
        json!({"language": "gb", "document": lexicon_doc_with_stem("paka")}),
    );
    assert_eq!(lex_reply["type"], "result", "{lex_reply}");
    assert_eq!(lex_reply["grammarId"], id1);
    assert!(lex_reply["grammarStamp"].is_string());

    // Verdict cache stays isolated: slot 0 still rejects, slot 1 now accepts.
    let c0 = ask(
        &session,
        "check",
        json!({"languages": ["ga"], "checks": [{"word": "paka"}]}),
    );
    let c1 = ask(
        &session,
        "check",
        json!({"languages": ["gb"], "checks": [{"word": "paka"}]}),
    );
    assert_eq!(c0["results"][0]["status"], "misspelled");
    assert_eq!(c1["results"][0]["status"], "accepted");

    // Suggest cache reflects slot 1's new lexicon revision without disturbing slot 0.
    let after_sg0 = ask(
        &session,
        "suggest",
        json!({"languages": ["ga"], "word": "paka", "maxEdits": 0}),
    );
    let after_sg1 = ask(
        &session,
        "suggest",
        json!({"languages": ["gb"], "word": "paka", "maxEdits": 0}),
    );
    assert_eq!(after_sg0["results"][0]["status"], "none");
    assert_eq!(after_sg1["results"][0]["status"], "accepted");

    // Re-query with documentId across both slots after slot 1's revision change.
    let sg_doc_after = ask(
        &session,
        "suggest",
        json!({"languages": ["ga", "gb"], "word": "paka", "maxEdits": 0, "documentId": "d0"}),
    );
    assert_eq!(sg_doc_after["type"], "result", "{sg_doc_after}");
    assert!(sg_doc_after.get("documentCoverage").is_some());
    assert_eq!(sg_doc_after["results"][0]["language"], "ga");
    assert_eq!(sg_doc_after["results"][0]["status"], "none");
    assert_eq!(sg_doc_after["results"][1]["language"], "gb");
    assert_eq!(sg_doc_after["results"][1]["status"], "accepted");

    // stems with doc0 belonging to slot 0 must fail on slot 1 with document_wrong_grammar.
    let stems_wrong = ask(
        &session,
        "stems",
        json!({"language": "gb", "words": ["paka"], "documentId": "d0"}),
    );
    assert_eq!(stems_wrong["type"], "error", "{stems_wrong}");
    assert_eq!(stems_wrong["reason"], "document_wrong_grammar");
    assert_eq!(stems_wrong["grammarId"], id0);
}

#[test]
fn multi_grammar_targets_slot1_across_remaining_grammar_scoped_ops() {
    let session = two_grammar_session();
    let ready = session.ready();
    let id1 = ready.grammars[1].grammar_id.clone();

    let parse = ask(&session, "parse", json!({"language": "gb", "word": "paka"}));
    assert_eq!(parse["type"], "result", "{parse}");
    assert_eq!(parse["grammarId"], id1);

    // generate reaches slot 1 (fixture has no authored GUID, so error still proves routing/validation).
    let gen = ask(
        &session,
        "generate",
        json!({"language": "gb", "request": {"schemaVersion": 1, "morphemes": []}}),
    );
    assert_ne!(gen.get("reason"), Some(&json!("grammar_required")));

    let matching = ask(
        &session,
        "match",
        json!({"language": "gb", "pattern": "/a/", "words": ["paka"]}),
    );
    assert_eq!(matching["type"], "result", "{matching}");
    assert_eq!(matching["grammarId"], id1);

    let effects = ask(
        &session,
        "effects",
        json!({"language": "gb", "morpheme": {"entryGuid": "00000000-0000-0000-0000-000000000001", "msaGuid": "00000000-0000-0000-0000-000000000002"}}),
    );
    assert_ne!(effects.get("reason"), Some(&json!("grammar_required")));

    let templates = ask(&session, "templates", json!({"language": "gb"}));
    assert_eq!(templates["type"], "result", "{templates}");
    assert_eq!(templates["grammarId"], id1);

    let lex_entry = ask(
        &session,
        "lexiconEntry",
        json!({"language": "gb", "entryIds": []}),
    );
    assert_eq!(lex_entry["type"], "result", "{lex_entry}");
    assert_eq!(lex_entry["grammarId"], id1);

    let lex_search = ask(
        &session,
        "lexiconSearch",
        json!({"language": "gb", "query": ""}),
    );
    assert_eq!(lex_search["type"], "result", "{lex_search}");
    assert_eq!(lex_search["grammarId"], id1);

    let lex_supplied = ask(&session, "lexiconSuppliedRoots", json!({"language": "gb"}));
    assert_eq!(lex_supplied["type"], "result", "{lex_supplied}");
    assert_eq!(lex_supplied["grammarId"], id1);

    let mstats = ask(
        &session,
        "morphemeStats",
        json!({"language": "gb", "clear": true}),
    );
    assert_eq!(mstats["type"], "result", "{mstats}");
    assert_eq!(mstats["grammarId"], id1);

    {
        let screen = ask(
            &session,
            "screen",
            json!({"language": "gb", "words": ["paka"]}),
        );
        assert_eq!(screen["type"], "result", "{screen}");
        assert_eq!(screen["grammarId"], id1);
    }
}

#[test]
fn multi_grammar_segment_override_and_analysis_do_not_shadow_vernacular_profile() {
    let mut slot0 = grammar_input("aa", &["qaa"], Some("g1"));
    slot0.report.metadata.analysis_writing_systems = vec!["qbb".into()];
    slot0.report.metadata.exemplar_characters = vec!["a".into()];

    let mut slot1 = grammar_input("bb", &["qaa"], None);
    slot1.report.metadata.exemplar_characters = vec!["'".into(), "a".into(), "b".into()];

    let mut slot2 = grammar_input("cc", &["qbb"], None);
    slot2.report.metadata.exemplar_characters = vec!["-".into(), "c".into()];

    let session = Session::open_multi(vec![slot0, slot1, slot2]).unwrap();

    // slot0's overridden vernacular tag "qaa" must NOT shadow slot1's exemplar "'".
    let qaa = ask(
        &session,
        "segment",
        json!({"mode": "isWordForming", "lang": "qaa", "chars": ["'"]}),
    );
    assert_eq!(qaa["type"], "result", "{qaa}");
    assert_eq!(qaa["results"], json!([true]));

    // slot0's analysis WS "qbb" must NOT shadow slot2's vernacular exemplar "-".
    let qbb = ask(
        &session,
        "segment",
        json!({"mode": "isWordForming", "lang": "qbb", "chars": ["-"]}),
    );
    assert_eq!(qbb["type"], "result", "{qbb}");
    assert_eq!(qbb["results"], json!([true]));
}

#[test]
fn multi_grammar_check_empty_without_languages_refuses_and_unbound_lists_all_languages() {
    let session = two_grammar_session();

    // checks: [] with omitted languages must still refuse with languages_required when N > 1.
    let empty_check = ask(&session, "check", json!({"checks": []}));
    assert_eq!(empty_check["type"], "error", "{empty_check}");
    assert_eq!(empty_check["reason"], "languages_required");

    // Passing languages explicitly allows an empty checks list.
    let empty_with_langs = ask(
        &session,
        "check",
        json!({"languages": ["ga"], "checks": []}),
    );
    assert_eq!(empty_with_langs["type"], "result", "{empty_with_langs}");
    assert_eq!(empty_with_langs["results"], json!([]));

    // Unbound wordLists refusal must name all bound languages when N > 1.
    let wl = ask(
        &session,
        "wordLists",
        json!({
            "document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"zz\"\naccepted = []\nignored = []\n"
        }),
    );
    assert_eq!(wl["type"], "error", "{wl}");
    let wl_msg = wl["message"].as_str().unwrap_or("");
    assert!(
        wl_msg.contains("ga") && wl_msg.contains("gb"),
        "expected bound languages ga and gb in wordLists refusal: {wl_msg}"
    );
    assert!(
        !wl_msg.contains("the grammar checks"),
        "unexpected single-grammar wording in multi-grammar refusal: {wl_msg}"
    );

    // Unbound SpellingMarks::bind refusal must name all bound languages when N > 1.
    let marks_doc = pg_service::MarksDocument::from_marks("zz", None, []);
    let err = pg_service::SpellingMarks::bind(&session, vec![marks_doc]).unwrap_err();
    assert!(
        err.message.contains("ga") && err.message.contains("gb"),
        "expected bound languages ga and gb in spelling marks refusal: {}",
        err.message
    );
    assert!(
        !err.message.contains("the grammar checks"),
        "unexpected single-grammar wording in multi-grammar refusal: {}",
        err.message
    );
}

#[test]
fn multi_grammar_classify_selector_flips_primary_and_sibling_verdicts() {
    // N = 1 works without a selector and echoes slot 0's grammarId.
    let single = Session::open_multi(vec![grammar_input("aa", &["ga"], None)]).unwrap();
    let single_id = single.ready().grammar_id;
    let single_reply = ask(&single, "classify", json!({"words": ["paka"]}));
    assert_eq!(single_reply["type"], "result", "{single_reply}");
    assert_eq!(single_reply["grammarId"], single_id);
    assert_eq!(single_reply["results"][0]["language"], "ga");

    // N = 2 session with disjoint supplied roots: "pama" only in ga, "pata" only in gb.
    let session = two_grammar_session();
    let ready = session.ready();
    let id0 = ready.grammars[0].grammar_id.clone();
    let id1 = ready.grammars[1].grammar_id.clone();
    let lex0 = ask(
        &session,
        "lexicon",
        json!({"language": "ga", "document": lexicon_doc_with_stem("pama")}),
    );
    assert_eq!(lex0["type"], "result", "{lex0}");
    let lex1 = ask(
        &session,
        "lexicon",
        json!({"language": "gb", "document": lexicon_doc_with_stem("pata")}),
    );
    assert_eq!(lex1["type"], "result", "{lex1}");

    // Omitting selector when N > 1 fails closed with grammar_required.
    let missing = ask(&session, "classify", json!({"words": ["pama"]}));
    assert_eq!(missing["type"], "error", "{missing}");
    assert_eq!(missing["code"], "bad_request");
    assert_eq!(missing["reason"], "grammar_required");

    // Conflicting and invalid selectors fail closed with the standard reasons.
    let both = ask(
        &session,
        "classify",
        json!({"words": ["pama"], "language": "ga", "grammarId": id0}),
    );
    assert_eq!(both["reason"], "bad_combination");
    let bad_gid = ask(
        &session,
        "classify",
        json!({"words": ["pama"], "grammarId": "pg1:missing"}),
    );
    assert_eq!(bad_gid["reason"], "grammar_unknown");
    let bad_lang = ask(
        &session,
        "classify",
        json!({"words": ["pama"], "language": "zz"}),
    );
    assert_eq!(bad_lang["reason"], "language_unknown");
    let dict_lang = ask(
        &session,
        "classify",
        json!({"words": ["pama"], "language": "xx"}),
    );
    assert_eq!(dict_lang["reason"], "not_grammar_language");

    // Selecting slot 0 treats ga as primary and gb as sibling other-language.
    let as_ga = ask(
        &session,
        "classify",
        json!({
            "words": ["pama", "pata"],
            "language": "ga",
            "languages": ["ga", "gb"]
        }),
    );
    assert_eq!(as_ga["type"], "result", "{as_ga}");
    assert_eq!(as_ga["grammarId"], id0);
    assert_eq!(as_ga["results"][0]["bucket"], "accepted");
    assert_eq!(as_ga["results"][0]["source"], "grammar");
    assert_eq!(as_ga["results"][0]["language"], "ga");
    assert_eq!(as_ga["results"][1]["bucket"], "other-language");
    assert_eq!(as_ga["results"][1]["source"], "grammar");
    assert_eq!(as_ga["results"][1]["language"], "gb");

    // Selecting slot 1 by language (ASCII case-insensitive) flips primary vs sibling.
    let as_gb = ask(
        &session,
        "classify",
        json!({
            "words": ["pama", "pata"],
            "language": "GB",
            "languages": ["ga", "gb"]
        }),
    );
    assert_eq!(as_gb["type"], "result", "{as_gb}");
    assert_eq!(as_gb["grammarId"], id1);
    assert_eq!(as_gb["results"][0]["bucket"], "other-language");
    assert_eq!(as_gb["results"][0]["source"], "grammar");
    assert_eq!(as_gb["results"][0]["language"], "ga");
    assert_eq!(as_gb["results"][1]["bucket"], "accepted");
    assert_eq!(as_gb["results"][1]["source"], "grammar");
    assert_eq!(as_gb["results"][1]["language"], "gb");

    // Selecting slot 1 by exact grammarId also routes primary grammar and similarity to slot 1.
    let as_gb_by_id = ask(
        &session,
        "classify",
        json!({
            "words": ["pama", "pata", "pati"],
            "grammarId": id1,
            "languages": ["ga", "gb"],
            "similarity": {"enabled": true, "maxResults": 5}
        }),
    );
    assert_eq!(as_gb_by_id["type"], "result", "{as_gb_by_id}");
    assert_eq!(as_gb_by_id["grammarId"], id1);
    assert_eq!(as_gb_by_id["results"][0]["bucket"], "other-language");
    assert_eq!(as_gb_by_id["results"][0]["language"], "ga");
    assert_eq!(as_gb_by_id["results"][1]["bucket"], "accepted");
    assert_eq!(as_gb_by_id["results"][1]["language"], "gb");
    assert_eq!(as_gb_by_id["results"][2]["bucket"], "likely-typo");
    assert_eq!(as_gb_by_id["results"][2]["language"], "gb");
    let near_misses = as_gb_by_id["results"][2]["evidence"]["nearMisses"]
        .as_array()
        .unwrap();
    assert!(
        near_misses.iter().any(|m| m["word"] == "pata"),
        "expected slot 1 near-miss 'pata', got {near_misses:?}"
    );
}

#[test]
fn multi_grammar_check_and_classify_emit_per_grammar_inputs_stamps() {
    let session = two_grammar_session();
    let ready = session.ready();
    let id_a = ready.grammars[0].grammar_id.clone();
    let id_b = ready.grammars[1].grammar_id.clone();
    let stamp_a0 = ready.grammars[0].inputs_stamp.clone();
    let stamp_b0 = ready.grammars[1].inputs_stamp.clone();
    let session_stamp0 = ready.inputs_stamp.clone();

    let check0 = ask(
        &session,
        "check",
        json!({"languages": ["ga", "gb"], "checks": [{"word": "paka"}]}),
    );
    assert_eq!(check0["type"], "result", "{check0}");
    assert_eq!(check0["inputsStamp"], session_stamp0);
    assert_eq!(
        check0["grammarInputsStamps"],
        json!({ id_a.clone(): stamp_a0.clone(), id_b.clone(): stamp_b0.clone() })
    );

    let classify0 = ask(
        &session,
        "classify",
        json!({"language": "ga", "languages": ["ga", "gb"], "words": ["paka"]}),
    );
    assert_eq!(classify0["type"], "result", "{classify0}");
    assert_eq!(classify0["inputsStamp"], session_stamp0);
    assert_eq!(
        classify0["grammarInputsStamps"],
        json!({ id_a.clone(): stamp_a0.clone(), id_b.clone(): stamp_b0.clone() })
    );

    let wl = ask(
        &session,
        "wordLists",
        json!({
            "document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"ga\"\naccepted = [\"xyz\"]\nignored = []\n"
        }),
    );
    assert_eq!(wl["type"], "result", "{wl}");
    let session_stamp1 = wl["inputsStamp"].as_str().unwrap().to_string();
    let stamp_a1 = wl["grammarStamp"].as_str().unwrap().to_string();
    assert_ne!(session_stamp1, session_stamp0);
    assert_ne!(stamp_a1, stamp_a0);

    let check1 = ask(
        &session,
        "check",
        json!({"languages": ["ga", "gb"], "checks": [{"word": "paka"}]}),
    );
    assert_eq!(check1["type"], "result", "{check1}");
    assert_eq!(check1["inputsStamp"], session_stamp1);
    assert_eq!(check1["grammarInputsStamps"][&id_a], stamp_a1);
    assert_eq!(check1["grammarInputsStamps"][&id_b], stamp_b0);

    let classify1 = ask(
        &session,
        "classify",
        json!({"language": "ga", "languages": ["ga", "gb"], "words": ["paka"]}),
    );
    assert_eq!(classify1["type"], "result", "{classify1}");
    assert_eq!(classify1["inputsStamp"], session_stamp1);
    assert_eq!(classify1["grammarInputsStamps"][&id_a], stamp_a1);
    assert_eq!(classify1["grammarInputsStamps"][&id_b], stamp_b0);
}

#[test]
fn single_grammar_check_and_classify_emit_grammar_inputs_stamps() {
    let session = Session::open_multi(vec![grammar_input("aa", &["ga"], None)]).unwrap();
    let ready = session.ready();
    let id = ready.grammar_id.clone();
    let stamp = ready.inputs_stamp.clone();

    let check = ask(&session, "check", json!({"checks": [{"word": "paka"}]}));
    assert_eq!(check["type"], "result", "{check}");
    assert_eq!(check["inputsStamp"], stamp);
    assert_eq!(
        check["grammarInputsStamps"],
        json!({ id.clone(): stamp.clone() })
    );

    let classify = ask(&session, "classify", json!({"words": ["paka"]}));
    assert_eq!(classify["type"], "result", "{classify}");
    assert_eq!(classify["inputsStamp"], stamp);
    assert_eq!(classify["grammarInputsStamps"], json!({ id: stamp }));
}

#[test]
fn single_grammar_with_dictionary_separates_grammar_and_session_stamps() {
    let session = Session::open_multi(vec![grammar_input("aa", &["ga"], None)])
        .unwrap()
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let ready = session.ready();
    let id_ga = ready.grammar_id.clone();

    let check0 = ask(&session, "check", json!({"checks": [{"word": "paka"}]}));
    let session_stamp0 = check0["inputsStamp"].as_str().unwrap().to_string();
    let ga_stamp0 = check0["grammarInputsStamps"][&id_ga]
        .as_str()
        .unwrap()
        .to_string();

    // Editing a dictionary's word list changes session inputsStamp but not the grammar's entry.
    let wl_dict = ask(
        &session,
        "wordLists",
        json!({
            "document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"xx\"\naccepted = [\"xyz\"]\nignored = []\n"
        }),
    );
    assert_eq!(wl_dict["type"], "result", "{wl_dict}");
    let check1 = ask(&session, "check", json!({"checks": [{"word": "paka"}]}));
    assert_ne!(check1["inputsStamp"], session_stamp0);
    assert_eq!(check1["grammarInputsStamps"][&id_ga], ga_stamp0);
    assert_ne!(check1["grammarInputsStamps"][&id_ga], check1["inputsStamp"]);

    // Editing the grammar's own word list changes both stamps.
    let wl_ga = ask(
        &session,
        "wordLists",
        json!({
            "document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"ga\"\naccepted = [\"abc\"]\nignored = []\n"
        }),
    );
    assert_eq!(wl_ga["type"], "result", "{wl_ga}");
    let classify2 = ask(&session, "classify", json!({"words": ["paka"]}));
    assert_ne!(classify2["inputsStamp"], check1["inputsStamp"]);
    assert_ne!(classify2["grammarInputsStamps"][&id_ga], ga_stamp0);
}

#[test]
fn multi_grammar_duplicate_grammar_id_combines_stamps() {
    let session = Session::open_multi(vec![
        grammar_input("aa", &["ga"], None),
        grammar_input("aa", &["gb"], None),
    ])
    .unwrap();
    let ready = session.ready();
    let shared_id = ready.grammars[0].grammar_id.clone();
    assert_eq!(ready.grammars[1].grammar_id, shared_id);

    let check0 = ask(
        &session,
        "check",
        json!({"languages": ["ga", "gb"], "checks": [{"word": "paka"}]}),
    );
    let combined0 = check0["grammarInputsStamps"][&shared_id]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(check0["grammarInputsStamps"].as_object().unwrap().len(), 1);

    // Editing slot 0 must change the combined entry rather than being overwritten by slot 1.
    let wl_a = ask(
        &session,
        "wordLists",
        json!({
            "document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"ga\"\naccepted = [\"xyz\"]\nignored = []\n"
        }),
    );
    assert_eq!(wl_a["type"], "result", "{wl_a}");
    let check1 = ask(
        &session,
        "check",
        json!({"languages": ["ga", "gb"], "checks": [{"word": "paka"}]}),
    );
    let combined1 = check1["grammarInputsStamps"][&shared_id]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(combined1, combined0);

    // Editing slot 1 must also change the combined entry.
    let wl_b = ask(
        &session,
        "wordLists",
        json!({
            "document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"gb\"\naccepted = [\"uvw\"]\nignored = []\n"
        }),
    );
    assert_eq!(wl_b["type"], "result", "{wl_b}");
    let classify2 = ask(
        &session,
        "classify",
        json!({"language": "ga", "languages": ["ga", "gb"], "words": ["paka"]}),
    );
    let combined2 = classify2["grammarInputsStamps"][&shared_id]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(combined2, combined1);
}

#[test]
fn multi_grammar_ready_language_name_matches_each_slot() {
    let input_with_name = |xml_name: &str, semantic_hex: &str, lang: &str| {
        let xml = TOY_XML.replace(
            "<Name>LexiconToy</Name>",
            &format!("<Name>{xml_name}</Name>"),
        );
        let grammar = Arc::new(pg_grammar::load(&xml).expect("fixture grammar loads"));
        GrammarInput {
            grammar,
            source: GrammarSource {
                semantic_hash: semantic_hex.repeat(32),
                writing_system_digest: Some(semantic_hex.repeat(32)),
            },
            config: EngineConfig::cli().with_work_cap(5_000_000),
            report: LoadReport {
                metadata: TraceMetadata {
                    vernacular_writing_systems: vec![lang.to_string()],
                    exemplar_characters: vec!["a".into(), "i".into(), "u".into()],
                    ..TraceMetadata::default()
                },
                ..LoadReport::default()
            },
            language_override: None,
        }
    };

    let session = Session::open_multi(vec![
        input_with_name("  FirstLang  ", "11", "ga"),
        input_with_name("SecondLang", "22", "gb"),
    ])
    .unwrap();
    let ready = serde_json::to_value(session.ready()).unwrap();
    assert_eq!(ready["languageName"], "FirstLang", "{ready}");
    assert_eq!(ready["grammars"][0]["languageName"], "FirstLang", "{ready}");
    assert_eq!(
        ready["grammars"][1]["languageName"], "SecondLang",
        "{ready}"
    );

    for (lang, own, other) in [
        ("ga", "FirstLang", "SecondLang"),
        ("gb", "SecondLang", "FirstLang"),
    ] {
        let ok = ask(
            &session,
            "lexicon",
            json!({
                "language": lang,
                "document": {
                    "schemaVersion": 2,
                    "grammarName": own,
                    "sourceGrammarFingerprint": "sha256_any",
                    "glossLanguage": null,
                    "signatures": [],
                    "entries": []
                }
            }),
        );
        assert_eq!(ok["type"], "result", "{ok}");

        let err = ask(
            &session,
            "lexicon",
            json!({
                "language": lang,
                "document": {
                    "schemaVersion": 2,
                    "grammarName": other,
                    "sourceGrammarFingerprint": "sha256_any",
                    "glossLanguage": null,
                    "signatures": [],
                    "entries": []
                }
            }),
        );
        assert_eq!(err["code"], "lexicon_grammar_mismatch", "{err}");
        assert_eq!(err["grammarName"], own, "{err}");
    }
}

#[test]
fn multi_grammar_text_policy_selectors_isolation_and_stamps() {
    let session = two_grammar_session();
    let ready = serde_json::to_value(session.ready()).unwrap();
    let ga_id = ready["grammars"][0]["grammarId"].as_str().unwrap();
    let gb_id = ready["grammars"][1]["grammarId"].as_str().unwrap();
    let initial_session_stamp = ready["inputsStamp"].as_str().unwrap().to_string();
    let initial_ga_stamp = ready["grammars"][0]["inputsStamp"]
        .as_str()
        .unwrap()
        .to_string();
    let initial_gb_stamp = ready["grammars"][1]["inputsStamp"]
        .as_str()
        .unwrap()
        .to_string();

    // Multi-grammar selector refusals.
    for (fields, expected_reason) in [
        (json!({"mode": "get"}), Some("grammar_required")),
        (json!({"mode": "clear"}), Some("grammar_required")),
        (
            json!({"mode": "get", "language": "ga", "grammarId": ga_id}),
            Some("bad_combination"),
        ),
        (
            json!({"mode": "get", "language": "xx"}),
            Some("not_grammar_language"),
        ),
        (
            json!({"mode": "get", "language": "zz"}),
            Some("language_unknown"),
        ),
        (
            json!({"mode": "get", "grammarId": "pg1:missing"}),
            Some("grammar_unknown"),
        ),
        (json!({"mode": "get", "language": "  "}), None),
        (json!({"mode": "get", "grammarId": ""}), None),
        (
            json!({"mode": "patch", "language": "ga", "grammarId": ga_id, "edits": [{"op": "setNonWordRule", "key": "urls", "value": true}]}),
            Some("bad_combination"),
        ),
    ] {
        let err = ask(&session, "textPolicy", fields);
        assert_eq!(err["type"], "error", "{err}");
        assert_eq!(err["code"], "bad_request", "{err}");
        if let Some(reason) = expected_reason {
            assert_eq!(err["reason"], reason, "{err}");
        }
    }

    // Policy document language must match the targeted slot, not another slot.
    let mismatch_set = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "set",
            "language": "ga",
            "document": "format = \"pangloss-text-policy/v1\"\nlanguage = \"gb\"\n"
        }),
    );
    assert_eq!(mismatch_set["code"], "bad_request", "{mismatch_set}");
    assert_eq!(mismatch_set["reason"], "language", "{mismatch_set}");

    let mismatch_validate = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "validate",
            "grammarId": gb_id,
            "document": "format = \"pangloss-text-policy/v1\"\nlanguage = \"ga\"\n"
        }),
    );
    assert_eq!(mismatch_validate["type"], "result", "{mismatch_validate}");
    assert_eq!(mismatch_validate["ok"], false, "{mismatch_validate}");
    assert_eq!(
        mismatch_validate["errors"][0]["key"], "language",
        "{mismatch_validate}"
    );

    // Setting slot 0 via ASCII case-insensitive `language` updates only slot 0 and session stamps.
    let set_ga = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "set",
            "language": "GA",
            "document": "format = \"pangloss-text-policy/v1\"\nlanguage = \"ga\"\n[non_word_rules]\nurls = true\n"
        }),
    );
    assert_eq!(set_ga["type"], "result", "{set_ga}");
    assert_eq!(set_ga["grammarId"], ga_id, "{set_ga}");
    assert_eq!(set_ga["changed"], true, "{set_ga}");
    assert_eq!(set_ga["hasWorkspaceOverride"], true, "{set_ga}");
    let ga_stamp_after = set_ga["grammarStamp"].as_str().unwrap().to_string();
    assert_ne!(ga_stamp_after, initial_ga_stamp);
    assert_ne!(
        set_ga["inputsStamp"].as_str().unwrap(),
        initial_session_stamp
    );

    let get_gb = ask(
        &session,
        "textPolicy",
        json!({"mode": "get", "language": "gb"}),
    );
    assert_eq!(get_gb["grammarId"], gb_id, "{get_gb}");
    assert_eq!(get_gb["hasWorkspaceOverride"], false, "{get_gb}");
    assert_eq!(get_gb["policy"]["nonWordRules"]["urls"], false, "{get_gb}");
    assert_eq!(get_gb["grammarStamp"], initial_gb_stamp, "{get_gb}");

    // Setting slot 1 via `grammarId` updates only slot 1 and session stamps.
    let set_gb = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "set",
            "grammarId": gb_id,
            "document": "format = \"pangloss-text-policy/v1\"\nlanguage = \"gb\"\n[non_word_rules]\nemails = true\n"
        }),
    );
    assert_eq!(set_gb["type"], "result", "{set_gb}");
    assert_eq!(set_gb["grammarId"], gb_id, "{set_gb}");
    assert_eq!(set_gb["changed"], true, "{set_gb}");
    let gb_stamp_after = set_gb["grammarStamp"].as_str().unwrap().to_string();
    assert_ne!(gb_stamp_after, initial_gb_stamp);
    assert_ne!(set_gb["inputsStamp"], set_ga["inputsStamp"]);

    // Slot 0 remains untouched with its own policy and grammarStamp.
    let get_ga = ask(
        &session,
        "textPolicy",
        json!({"mode": "get", "grammarId": ga_id}),
    );
    assert_eq!(get_ga["policy"]["nonWordRules"]["urls"], true, "{get_ga}");
    assert_eq!(
        get_ga["policy"]["nonWordRules"]["emails"], false,
        "{get_ga}"
    );
    assert_eq!(get_ga["grammarStamp"], ga_stamp_after, "{get_ga}");

    // Patch stays read-only, works for non-session languages, and validates `[language]` under `grammarId`.
    let patched = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "patch",
            "language": "zz",
            "edits": [{"op": "setNonWordRule", "key": "urls", "value": true}]
        }),
    );
    assert_eq!(patched["type"], "result", "{patched}");
    assert_eq!(patched["changed"], false, "{patched}");
    assert_eq!(patched["documentChanged"], true, "{patched}");
    assert!(patched.get("grammarStamp").is_none(), "{patched}");
    assert_eq!(patched["inputsStamp"], set_gb["inputsStamp"], "{patched}");

    let patch_mismatch = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "patch",
            "grammarId": ga_id,
            "document": "format = \"pangloss-text-policy/v1\"\nlanguage = \"gb\"\n",
            "edits": [{"op": "setNonWordRule", "key": "urls", "value": true}]
        }),
    );
    assert_eq!(patch_mismatch["code"], "bad_request", "{patch_mismatch}");
    assert_eq!(patch_mismatch["reason"], "language", "{patch_mismatch}");

    // `check` and `classify` `grammarInputsStamps` reflect each slot's own policy independently.
    let chk_both = ask(
        &session,
        "check",
        json!({"languages": ["ga", "gb"], "checks": [{"word": "milu"}]}),
    );
    assert_eq!(chk_both["grammarInputsStamps"][ga_id], ga_stamp_after);
    assert_eq!(chk_both["grammarInputsStamps"][gb_id], gb_stamp_after);
    let cls_both = ask(
        &session,
        "classify",
        json!({"language": "ga", "languages": ["ga", "gb"], "words": ["milu"]}),
    );
    assert_eq!(cls_both["grammarInputsStamps"][ga_id], ga_stamp_after);
    assert_eq!(cls_both["grammarInputsStamps"][gb_id], gb_stamp_after);

    // Clearing slot 0 leaves slot 1 intact; clearing slot 1 restores initial stamps.
    let clear_ga = ask(
        &session,
        "textPolicy",
        json!({"mode": "clear", "language": "ga"}),
    );
    assert_eq!(clear_ga["changed"], true, "{clear_ga}");
    assert_eq!(clear_ga["grammarStamp"], initial_ga_stamp, "{clear_ga}");
    let get_gb_still = ask(
        &session,
        "textPolicy",
        json!({"mode": "get", "language": "gb"}),
    );
    assert_eq!(get_gb_still["hasWorkspaceOverride"], true, "{get_gb_still}");
    assert_eq!(
        get_gb_still["grammarStamp"], gb_stamp_after,
        "{get_gb_still}"
    );

    let clear_gb = ask(
        &session,
        "textPolicy",
        json!({"mode": "clear", "grammarId": gb_id}),
    );
    assert_eq!(clear_gb["changed"], true, "{clear_gb}");
    assert_eq!(clear_gb["grammarStamp"], initial_gb_stamp, "{clear_gb}");
    assert_eq!(clear_gb["inputsStamp"], initial_session_stamp, "{clear_gb}");
}

#[test]
fn multi_grammar_check_and_classify_apply_each_slots_text_policy() {
    let session = two_grammar_session();
    let set_ga = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "set",
            "language": "ga",
            "document": "format = \"pangloss-text-policy/v1\"\nlanguage = \"ga\"\n[non_word_rules]\nurls = true\n"
        }),
    );
    assert_eq!(set_ga["type"], "result", "{set_ga}");
    let set_gb = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "set",
            "language": "gb",
            "document": "format = \"pangloss-text-policy/v1\"\nlanguage = \"gb\"\n[non_word_rules]\nemails = true\n[segmentation]\njoiners = [\"+\"]\n"
        }),
    );
    assert_eq!(set_gb["type"], "result", "{set_gb}");

    // `check` applies each grammar's own [non_word_rules].
    let check_ga = ask(
        &session,
        "check",
        json!({
            "languages": ["ga"],
            "checks": [
                {"word": "https://example.org/a"},
                {"word": "a@example.org"}
            ]
        }),
    );
    assert_eq!(check_ga["results"][0]["status"], "ignored", "{check_ga}");
    assert_eq!(check_ga["results"][0]["source"], "policy", "{check_ga}");
    assert_ne!(check_ga["results"][1]["status"], "ignored", "{check_ga}");
    assert_ne!(check_ga["results"][1]["source"], "policy", "{check_ga}");

    let check_gb = ask(
        &session,
        "check",
        json!({
            "languages": ["gb"],
            "checks": [
                {"word": "https://example.org/a"},
                {"word": "a@example.org"}
            ]
        }),
    );
    assert_ne!(check_gb["results"][0]["status"], "ignored", "{check_gb}");
    assert_ne!(check_gb["results"][0]["source"], "policy", "{check_gb}");
    assert_eq!(check_gb["results"][1]["status"], "ignored", "{check_gb}");
    assert_eq!(check_gb["results"][1]["source"], "policy", "{check_gb}");

    // `check` in text mode segments each span using that span's grammar slot policy.
    let text_spans = ask(
        &session,
        "check",
        json!({
            "text": "a+b c+d",
            "spans": [
                {"start": 0, "end": 3, "languages": ["ga"]},
                {"start": 4, "end": 7, "languages": ["gb"]}
            ]
        }),
    );
    let span_results = text_spans["results"].as_array().unwrap();
    assert_eq!(
        span_results.len(),
        3,
        "ga splits a+b, gb joins c+d: {text_spans}"
    );
    assert_eq!(
        (
            span_results[0]["start"].as_u64(),
            span_results[0]["end"].as_u64()
        ),
        (Some(0), Some(1))
    );
    assert_eq!(
        (
            span_results[1]["start"].as_u64(),
            span_results[1]["end"].as_u64()
        ),
        (Some(2), Some(3))
    );
    assert_eq!(
        (
            span_results[2]["start"].as_u64(),
            span_results[2]["end"].as_u64()
        ),
        (Some(4), Some(7))
    );

    // `segment` applies each grammar slot's own `[segmentation].joiners`.
    let seg_ga = ask(
        &session,
        "segment",
        json!({"mode": "joinsWords", "lang": "ga", "chars": ["+"]}),
    );
    assert_eq!(seg_ga["results"], json!([false]), "{seg_ga}");
    let seg_gb = ask(
        &session,
        "segment",
        json!({"mode": "joinsWords", "lang": "gb", "chars": ["+"]}),
    );
    assert_eq!(seg_gb["results"], json!([true]), "{seg_gb}");
    let seg_words = ask(
        &session,
        "segment",
        json!({
            "mode": "words",
            "text": "a+b c+d",
            "spans": [
                {"start": 0, "end": 3, "lang": "ga"},
                {"start": 4, "end": 7, "lang": "gb"}
            ]
        }),
    );
    assert_eq!(
        seg_words["words"].as_array().unwrap().len(),
        3,
        "{seg_words}"
    );
    assert_eq!(seg_words["words"][2]["text"], "c+d", "{seg_words}");

    // `classify` applies the selected primary grammar's non-word rules independently.
    let classified = ask(
        &session,
        "classify",
        json!({
            "language": "ga",
            "words": ["https://example.org/a", "a@example.org"],
            "languages": ["gb"]
        }),
    );
    assert_eq!(
        classified["results"][0]["bucket"], "non-word",
        "{classified}"
    );
    assert_eq!(
        classified["results"][0]["ruleId"], "policy.urls",
        "{classified}"
    );
    assert_ne!(
        classified["results"][1]["bucket"], "non-word",
        "{classified}"
    );
    let classified_gb = ask(
        &session,
        "classify",
        json!({
            "language": "gb",
            "words": ["https://example.org/a", "a@example.org"],
            "languages": ["ga"]
        }),
    );
    assert_ne!(
        classified_gb["results"][0]["bucket"], "non-word",
        "{classified_gb}"
    );
    assert_eq!(
        classified_gb["results"][1]["bucket"], "non-word",
        "{classified_gb}"
    );
    assert_eq!(
        classified_gb["results"][1]["ruleId"], "policy.emails",
        "{classified_gb}"
    );

    // Supply `kati` and a `p -> k` equivalence only on `gb` so `check`/`classify` isolate slots.
    let gb_stem = ask(
        &session,
        "lexicon",
        json!({"language": "gb", "document": lexicon_doc_with_stem("kati")}),
    );
    assert_eq!(gb_stem["type"], "result", "{gb_stem}");
    let eq_gb = ask(
        &session,
        "textPolicy",
        json!({
            "mode": "set",
            "language": "gb",
            "document": "format = \"pangloss-text-policy/v1\"\nlanguage = \"gb\"\n[[normalization.equivalences]]\nid = \"p-to-k\"\nfrom = \"p\"\nto = \"k\"\n"
        }),
    );
    assert_eq!(eq_gb["type"], "result", "{eq_gb}");

    // `pati` matches `gb`'s equivalence rule and fails `ga`.
    let eq_check_ga = ask(
        &session,
        "check",
        json!({"languages": ["ga"], "checks": [{"word": "pati"}]}),
    );
    assert_eq!(
        eq_check_ga["results"][0]["status"], "misspelled",
        "{eq_check_ga}"
    );
    let eq_check_gb = ask(
        &session,
        "check",
        json!({"languages": ["gb"], "checks": [{"word": "pati"}]}),
    );
    assert_eq!(
        eq_check_gb["results"][0]["status"], "accepted",
        "{eq_check_gb}"
    );
    assert_eq!(eq_check_gb["results"][0]["language"], "gb", "{eq_check_gb}");

    // `check` with both languages accepts `pati` via gb's equivalence even when ga is listed first.
    let eq_check_both = ask(
        &session,
        "check",
        json!({"languages": ["ga", "gb"], "checks": [{"word": "pati"}]}),
    );
    assert_eq!(
        eq_check_both["results"][0]["status"], "accepted",
        "{eq_check_both}"
    );
    assert_eq!(
        eq_check_both["results"][0]["language"], "gb",
        "{eq_check_both}"
    );

    // `classify` rewrites `pati` with gb's own policy when checking gb as a contact language.
    let cls_contact = ask(
        &session,
        "classify",
        json!({"language": "ga", "words": ["pati"], "languages": ["gb"]}),
    );
    assert_eq!(
        cls_contact["results"][0]["bucket"], "other-language",
        "{cls_contact}"
    );
    assert_eq!(cls_contact["results"][0]["language"], "gb", "{cls_contact}");
    assert_eq!(
        cls_contact["results"][0]["normalized"]["text"], "kati",
        "{cls_contact}"
    );
    assert_eq!(
        cls_contact["results"][0]["normalized"]["appliedEquivalences"],
        json!(["p-to-k"]),
        "{cls_contact}"
    );

    // Slot 1's word list is checked against slot 1's own normalized form even when slot 0 lacks the equivalence.
    let wl_gb = ask(
        &session,
        "wordLists",
        json!({
            "document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"gb\"\naccepted = [\"maka\"]\nignored = []\n"
        }),
    );
    assert_eq!(wl_gb["type"], "result", "{wl_gb}");
    let wl_check = ask(
        &session,
        "check",
        json!({"languages": ["ga", "gb"], "checks": [{"word": "mapa"}]}),
    );
    assert_eq!(wl_check["results"][0]["status"], "accepted", "{wl_check}");
    assert_eq!(wl_check["results"][0]["language"], "gb", "{wl_check}");
    assert_eq!(wl_check["results"][0]["source"], "wordlist", "{wl_check}");

    // Single-grammar backward compatibility: omitting selectors works and omits grammarStamp.
    let single = Session::open_multi(vec![grammar_input("aa", &["ga"], None)]).unwrap();
    let get_single = ask(&single, "textPolicy", json!({"mode": "get"}));
    assert_eq!(get_single["type"], "result", "{get_single}");
    assert!(get_single.get("grammarStamp").is_none(), "{get_single}");
    let set_single = ask(
        &single,
        "textPolicy",
        json!({"document": "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nurls = true\n"}),
    );
    assert_eq!(set_single["type"], "result", "{set_single}");
    assert!(set_single.get("grammarStamp").is_none(), "{set_single}");
}

#[test]
fn multi_grammar_classify_delta_enforces_selector_and_routes_primary_grammar() {
    let session = two_grammar_session();
    let ready = session.ready();
    let id0 = ready.grammars[0].grammar_id.clone();
    let id1 = ready.grammars[1].grammar_id.clone();

    let lex0 = ask(
        &session,
        "lexicon",
        json!({"language": "ga", "document": lexicon_doc_with_stem("pama")}),
    );
    assert_eq!(lex0["type"], "result", "{lex0}");
    let lex1 = ask(
        &session,
        "lexicon",
        json!({"language": "gb", "document": lexicon_doc_with_stem("pata")}),
    );
    assert_eq!(lex1["type"], "result", "{lex1}");

    let candidate = r#"
format = "pangloss-text-policy/v1"

[normalization]
unicode = "nfc"

[[normalization.equivalences]]
id = "dot-to-m"
from = "•"
to = "m"
"#;

    // Omitting selector when N > 1 fails closed with grammar_required.
    let missing = ask(
        &session,
        "classifyDelta",
        json!({"words": ["pa•a"], "candidatePolicy": candidate}),
    );
    assert_eq!(missing["type"], "error", "{missing}");
    assert_eq!(missing["code"], "bad_request");
    assert_eq!(missing["reason"], "grammar_required");

    // Selecting grammar ga moves "pa•a" -> "pama" (unknown -> accepted).
    let as_ga = ask(
        &session,
        "classifyDelta",
        json!({
            "words": ["pa•a"],
            "candidatePolicy": candidate,
            "language": "ga",
        }),
    );
    assert_eq!(as_ga["type"], "result", "{as_ga}");
    assert_eq!(as_ga["grammarId"], id0);
    assert_eq!(as_ga["cells"].as_array().unwrap().len(), 1, "{as_ga}");
    assert_eq!(as_ga["cells"][0]["fromBucket"], "incomplete");
    assert_eq!(as_ga["cells"][0]["toBucket"], "accepted");
    assert_eq!(as_ga["cells"][0]["sampleTypes"], json!(["pa•a"]));

    // Selecting grammar gb by grammarId normalizes "pa•a" -> "pama" (incomplete -> unknown in gb).
    let as_gb = ask(
        &session,
        "classifyDelta",
        json!({
            "words": ["pa•a"],
            "candidatePolicy": candidate,
            "grammarId": id1,
        }),
    );
    assert_eq!(as_gb["type"], "result", "{as_gb}");
    assert_eq!(as_gb["grammarId"], id1);
    assert_eq!(
        as_gb["cells"],
        json!([{
            "fromBucket": "incomplete",
            "toBucket": "unknown",
            "types": 1,
            "tokens": 1,
            "sampleTypes": ["pa•a"],
        }])
    );
    assert_eq!(as_gb["unchanged"], json!({"types": 0, "tokens": 0}));
}
