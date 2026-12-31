//! End-to-end tests for the batch `classify` serve op (#1462).

use std::sync::Arc;

use pg_analyzer::{DictionaryIdentity, DictionaryPack};
use pg_parse::EngineConfig;
use pg_service::rich_trace::TraceMetadata;
use pg_service::{
    CallCtx, CancelToken, GrammarInput, GrammarSource, LoadReport, MarksDocument, Request, Session,
    SpellingMark, SpellingMarks, WordListsDocument,
};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
const TRACE_XML: &str = include_str!("../../pg-parse/tests/data/trace-family.xml");
const KAT_SNAPSHOT: &str =
    include_str!("../../../../docs/divergences/evidence/071/kat-snapshot.json");
const XX_AFF: &str = include_str!("data/dict/xx.aff");

fn trace_session(vernacular: &[&str], exemplars: &[&str]) -> Session {
    let grammar = Arc::new(pg_grammar::load(TRACE_XML).expect("trace grammar loads"));
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: (!vernacular.is_empty()).then(|| "cd".repeat(32)),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata: TraceMetadata {
                vernacular_writing_systems: vernacular.iter().map(|s| (*s).to_string()).collect(),
                exemplar_characters: exemplars.iter().map(|s| (*s).to_string()).collect(),
                ..TraceMetadata::default()
            },
            ..LoadReport::default()
        },
    )
}

fn kat_session() -> Session {
    let snapshot = pg_snapshot::Snapshot::from_json(KAT_SNAPSHOT).expect("kat snapshot");
    let compiled =
        pg_grammar::compile_project(&snapshot, &pg_grammar::compile::CompileOptions::default())
            .expect("kat compiles");
    let metadata = TraceMetadata {
        vernacular_writing_systems: snapshot.project.vernacular_writing_systems.clone(),
        exemplar_characters: vec!["k".into(), "a".into(), "d".into(), "t".into(), "'".into()],
        ..TraceMetadata::default()
    };
    Session::open(
        Arc::new(compiled.grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata,
            ..LoadReport::default()
        },
    )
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

fn ask_full(
    session: &Session,
    marks: Option<&SpellingMarks>,
    cancel: &CancelToken,
    op: &str,
    fields: Value,
) -> Value {
    let mut line = fields;
    line["id"] = json!("c1");
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(session, request, &CallCtx { cancel, marks }),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).expect("response serializes")
}

fn ask(session: &Session, fields: Value) -> Value {
    ask_full(session, None, &CancelToken::new(), "classify", fields)
}

#[test]
fn classify_rejects_invalid_requests_with_bad_request() {
    let session = trace_session(&["qaa"], &[]);

    let too_many_words: Vec<String> = (0..65_537).map(|i| format!("w{i}")).collect();
    for bad in [
        json!({"words": []}),
        json!({"words": ["vem", ""]}),
        json!({"words": too_many_words}),
        json!({"words": ["vem"], "languages": []}),
        json!({"words": ["vem"], "languages": ["xx", ""]}),
        json!({"words": ["vem"], "languages": ["xx", "XX"]}),
        json!({"words": ["vem"], "similarity": {"enabled": true, "maxSimilarityWords": 0}}),
        json!({"words": ["vem"], "similarity": {"enabled": true, "maxSimilarityWords": 2001}}),
        json!({"words": ["vem"], "similarity": {"enabled": true, "maxCandidates": 0}}),
        json!({"words": ["vem"], "similarity": {"enabled": true, "maxCandidates": 257}}),
        json!({"words": ["vem"], "similarity": {"enabled": true, "maxResults": 0}}),
        json!({"words": ["vem"], "similarity": {"enabled": true, "maxResults": 21}}),
        json!({"words": ["vem"], "timeoutMs": 0}),
        json!({"words": ["vem"], "timeoutMs": 600_001}),
        json!({"words": ["vem"], "timeoutMs": u64::MAX}),
        json!({"words": ["vem"], "unknownField": true}),
        json!({"words": ["vem"], "similarity": {"enabled": false, "unknownField": true}}),
    ] {
        let err = ask(&session, bad);
        assert_eq!(err["type"], "error", "expected error: {err}");
        assert_eq!(err["code"], "bad_request", "{err}");
    }
}

#[test]
fn classify_covers_all_12_buckets_precedence_and_omissions() {
    let grammar_main = Arc::new(pg_grammar::load(TRACE_XML).expect("trace grammar loads"));
    let grammar_sec = Arc::new(pg_grammar::load(TOY_XML).expect("toy grammar loads"));
    let custom_dic = "2\nzama\nt\u{0430}y\n";
    let session = Session::open_multi(vec![
        GrammarInput {
            grammar: grammar_main,
            source: GrammarSource {
                semantic_hash: "aa".repeat(32),
                writing_system_digest: Some("aa".repeat(32)),
            },
            config: EngineConfig::cli().with_work_cap(5_000_000),
            report: LoadReport {
                metadata: TraceMetadata {
                    vernacular_writing_systems: vec!["qaa".into()],
                    ..TraceMetadata::default()
                },
                ..LoadReport::default()
            },
            language_override: None,
        },
        GrammarInput {
            grammar: grammar_sec,
            source: GrammarSource {
                semantic_hash: "bb".repeat(32),
                writing_system_digest: Some("bb".repeat(32)),
            },
            config: EngineConfig::cli().with_work_cap(5_000_000),
            report: LoadReport {
                metadata: TraceMetadata {
                    vernacular_writing_systems: vec!["qbb".into()],
                    ..TraceMetadata::default()
                },
                ..LoadReport::default()
            },
            language_override: None,
        },
    ])
    .expect("multi-grammar opens")
    .with_dictionaries(vec![pack("xx", custom_dic)])
    .expect("dictionaries attach");

    let policy = r#"
format = "pangloss-text-policy/v1"

# "123" must reach the grammar (bucket 10), so the default no_letter rule is off here (#1528).
[non_word_rules]
no_letter = false
urls = true
all_caps = true
"#;
    let tp = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "textPolicy",
        json!({"language": "qaa", "document": policy}),
    );
    assert_eq!(tp["type"], "result", "{tp}");

    let wl = WordListsDocument::from_lists("qaa", ["QXZA"], ["QXZI"]).unwrap();
    let wl_res = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "wordLists",
        json!({"document": wl.to_file_text()}),
    );
    assert_eq!(wl_res["type"], "result", "{wl_res}");

    let marks = SpellingMarks::bind(
        &session,
        vec![MarksDocument::from_marks(
            "qaa",
            None,
            [("QXZF", SpellingMark::Approved)],
        )],
    )
    .unwrap();

    // Exercise all 12 buckets and their precedence rules in one batch.
    let reply = ask_full(
        &session,
        Some(&marks),
        &CancelToken::new(),
        "classify",
        json!({
            "words": [
                "tay",
                "QXZA",
                "QXZF",
                "QXZI",
                "https://ex.invalid",
                "ta\u{fb01}y",
                "\u{03bb}\u{03bf}\u{03b3}\u{03bf}\u{03c2}",
                "t\u{0430}y",
                "t\u{03bb}y",
                "t\u{0251}y",
                "123",
                "zama",
                "taf",
                "zzzz"
            ],
            "language": "qaa",
            "languages": ["xx"],
            "similarity": {"enabled": true, "maxResults": 5},
            "includeSummary": true
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    assert_eq!(reply["complete"], true);
    assert!(reply.get("stopReason").is_none());
    assert_eq!(
        reply["inputsStamp"],
        session.ready().with_spelling_marks(&marks).inputs_stamp
    );

    let r = reply["results"].as_array().unwrap();
    // 0: accepted (grammar) - normalized & evidence omitted
    assert_eq!(r[0]["bucket"], "accepted");
    assert_eq!(r[0]["source"], "grammar");
    assert_eq!(r[0]["language"], "qaa");
    assert!(r[0].get("ruleId").is_none());
    assert!(r[0].get("normalized").is_none());
    assert!(r[0].get("evidence").is_none());

    // 1: accepted (wordlist beats non_word_rules)
    assert_eq!(r[1]["bucket"], "accepted");
    assert_eq!(r[1]["source"], "wordlist");
    assert_eq!(r[1]["ruleId"], "wordlist.accepted");
    assert!(r[1].get("evidence").is_none());

    // 2: accepted (fieldworks beats non_word_rules)
    assert_eq!(r[2]["bucket"], "accepted");
    assert_eq!(r[2]["source"], "fieldworks");
    assert_eq!(r[2]["ruleId"], "fieldworks.correct");

    // 3: ignored (wordlist beats non_word_rules)
    assert_eq!(r[3]["bucket"], "ignored");
    assert_eq!(r[3]["source"], "wordlist");
    assert_eq!(r[3]["ruleId"], "wordlist.ignored");

    // 4: non-word
    assert_eq!(r[4]["bucket"], "non-word");
    assert_eq!(r[4]["source"], "policy");
    assert_eq!(r[4]["ruleId"], "policy.urls");
    assert_eq!(r[4]["evidence"]["matched"]["matched"], "https://ex.invalid");

    // 5: encoding-defect
    assert_eq!(r[5]["bucket"], "encoding-defect");
    assert_eq!(r[5]["ruleId"], "script.encoding-defect");
    assert_eq!(
        r[5]["evidence"]["encodingDefects"][0]["kind"],
        "compatibility-ligature"
    );
    assert_eq!(r[5]["evidence"]["encodingDefects"][0]["at"], 2);

    // 6: other-script
    assert_eq!(r[6]["bucket"], "other-script");
    assert_eq!(r[6]["source"], "grammar");
    assert_eq!(r[6]["ruleId"], "script.other-script");
    assert_eq!(
        r[6]["evidence"]["foreignLetters"].as_array().unwrap().len(),
        2
    );

    // 7: wrong-script
    assert_eq!(r[7]["bucket"], "wrong-script");
    assert_eq!(r[7]["source"], "grammar");
    assert_eq!(r[7]["ruleId"], "script.wrong-script");
    assert_eq!(r[7]["evidence"]["fix"]["word"], "tay");
    assert_eq!(r[7]["evidence"]["fix"]["changes"][0]["at"], 1);

    // 8: mixed-script
    assert_eq!(r[8]["bucket"], "mixed-script");
    assert_eq!(r[8]["source"], "grammar");
    assert_eq!(r[8]["ruleId"], "script.mixed-script");
    assert_eq!(r[8]["evidence"]["foreignLetters"][0]["letter"], "\u{03bb}");

    // 9: out-of-inventory (with unsegmentableAt)
    assert_eq!(r[9]["bucket"], "out-of-inventory");
    assert_eq!(r[9]["source"], "grammar");
    assert_eq!(r[9]["ruleId"], "script.out-of-inventory");
    assert_eq!(
        r[9]["evidence"]["outOfInventoryLetters"][0]["letter"],
        "\u{0251}"
    );
    assert_eq!(
        r[9]["evidence"]["unsegmentableAt"],
        json!({"charIndex": 1, "offset": 1})
    );

    // 10: incomplete ("123" has no letters, invalid_shape)
    assert_eq!(r[10]["bucket"], "incomplete");
    assert_eq!(r[10]["source"], "grammar");
    assert_eq!(r[10]["evidence"]["limits"], json!(["invalid_shape"]));
    assert_eq!(
        r[10]["evidence"]["unsegmentableAt"],
        json!({"charIndex": 0, "offset": 0})
    );

    // 11: other-language ("zama" rejected by primary grammar, accepted by dictionary "xx")
    assert_eq!(r[11]["bucket"], "other-language");
    assert_eq!(r[11]["source"], "dictionary");
    assert_eq!(r[11]["language"], "xx");
    assert!(r[11].get("evidence").is_none());

    // 12: likely-typo ("taf" -> "tay", distance 1)
    assert_eq!(r[12]["bucket"], "likely-typo");
    assert_eq!(r[12]["source"], "similarity");
    assert_eq!(r[12]["ruleId"], "similarity.near-miss");
    let near_misses = r[12]["evidence"]["nearMisses"].as_array().unwrap();
    assert!(near_misses
        .iter()
        .any(|nm| nm["word"] == "tay" && nm["distance"] == 1));

    // 13: unknown ("zzzz", evidence omitted!)
    assert_eq!(r[13]["bucket"], "unknown");
    assert_eq!(r[13]["source"], "grammar");
    assert!(r[13].get("evidence").is_none(), "{}", r[13]);

    // Summary check: all 12 buckets present in pipeline-precedence enum order (not alphabetical).
    let summary = &reply["summary"];
    assert_eq!(summary["totalTokens"], 14);
    assert_eq!(summary["totalTypes"], 14);
    assert_eq!(summary["processedTokens"], 14);
    assert_eq!(summary["processedTypes"], 14);
    let bucket_order: Vec<&str> = summary["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["bucket"].as_str().unwrap())
        .collect();
    assert_eq!(
        bucket_order,
        vec![
            "accepted",
            "accepted",
            "accepted",
            "ignored",
            "non-word",
            "encoding-defect",
            "other-script",
            "wrong-script",
            "mixed-script",
            "out-of-inventory",
            "other-language",
            "likely-typo",
            "incomplete",
            "unknown",
        ]
    );
}

#[test]
fn classify_other_language_precedence_and_languages_override() {
    // Build a multi-grammar + dictionary session with disjoint and shared lexemes.
    let custom_dic_1 = "2\nkalin\nmalo\n";
    let custom_dic_2 = "2\nkalin\nsipu\n";
    let toy = Arc::new(pg_grammar::load(TOY_XML).expect("toy grammar loads"));
    let trace = Arc::new(pg_grammar::load(TRACE_XML).expect("trace grammar loads"));

    let session = Session::open_multi(vec![
        GrammarInput {
            grammar: toy,
            source: GrammarSource {
                semantic_hash: "11".repeat(32),
                writing_system_digest: Some("11".repeat(32)),
            },
            config: EngineConfig::cli().with_work_cap(5_000_000),
            report: LoadReport {
                metadata: TraceMetadata {
                    vernacular_writing_systems: vec!["qaa".into()],
                    ..TraceMetadata::default()
                },
                ..LoadReport::default()
            },
            language_override: None,
        },
        GrammarInput {
            grammar: trace,
            source: GrammarSource {
                semantic_hash: "22".repeat(32),
                writing_system_digest: Some("22".repeat(32)),
            },
            config: EngineConfig::cli().with_work_cap(5_000_000),
            report: LoadReport {
                metadata: TraceMetadata {
                    vernacular_writing_systems: vec!["qbb".into()],
                    ..TraceMetadata::default()
                },
                ..LoadReport::default()
            },
            language_override: None,
        },
    ])
    .unwrap()
    .with_dictionaries(vec![pack("d1", custom_dic_1), pack("d2", custom_dic_2)])
    .unwrap();

    // Configure [contact_languages].ordered = ["d1", "d2"] and verify default policy order.
    let tp = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "textPolicy",
        json!({"language": "qaa", "document": "format = \"pangloss-text-policy/v1\"\n[contact_languages]\nordered = [\"d1\", \"d2\"]\n"}),
    );
    assert_eq!(tp["type"], "result");

    // Dictionary d3 holds foreign-script and wrong-script words that primary script checks must intercept first.
    let custom_dic_foreign = pack(
        "d3",
        "2\n\u{03bb}\u{03bf}\u{03b3}\u{03bf}\u{03c2}\nm\u{0430}lo\n",
    );
    let session2 = Session::open(
        Arc::new(pg_grammar::load(TOY_XML).unwrap()),
        GrammarSource {
            semantic_hash: "11".repeat(32),
            writing_system_digest: Some("11".repeat(32)),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata: TraceMetadata {
                vernacular_writing_systems: vec!["qaa".into()],
                ..TraceMetadata::default()
            },
            ..LoadReport::default()
        },
    )
    .with_dictionaries(vec![
        pack("d1", custom_dic_1),
        pack("d2", custom_dic_2),
        custom_dic_foreign,
    ])
    .unwrap();
    ask_full(
        &session2,
        None,
        &CancelToken::new(),
        "textPolicy",
        json!({"document": "format = \"pangloss-text-policy/v1\"\n[contact_languages]\nordered = [\"d1\", \"d2\", \"d3\"]\n"}),
    );

    let default_order = ask(
        &session2,
        json!({"words": ["milu", "kalin", "sipu", "\u{03bb}\u{03bf}\u{03b3}\u{03bf}\u{03c2}", "milo_123"]}),
    );
    let r = default_order["results"].as_array().unwrap();
    assert_eq!(r[0]["bucket"], "accepted");
    assert_eq!(r[1]["bucket"], "other-language");
    assert_eq!(r[1]["source"], "dictionary");
    assert_eq!(r[1]["language"], "d1");
    assert_eq!(r[2]["bucket"], "other-language");
    assert_eq!(r[2]["language"], "d2");
    // d3 holds the Greek word, yet primary grammar script check catches other-script BEFORE contact_languages!
    assert_eq!(r[3]["bucket"], "other-script");
    // '_' is out-of-inventory/invalid_shape -> incomplete, NOT swallowed by contact_languages.
    assert_eq!(r[4]["bucket"], "incomplete");

    // Per-request `languages` overrides `[contact_languages].ordered` and skips primary `qaa`.
    let override_order = ask(
        &session2,
        json!({
            "words": ["kalin", "malo"],
            "languages": ["qaa", "d2"]
        }),
    );
    let ro = override_order["results"].as_array().unwrap();
    assert_eq!(ro[0]["bucket"], "other-language");
    assert_eq!(ro[0]["language"], "d2");
    // "malo" is only in d1, which is not in the per-request override ["qaa", "d2"].
    assert_eq!(ro[1]["bucket"], "unknown");

    // Multi-grammar secondary grammar slot (`qbb`) checked as contact language via `wordLists` or grammar.
    let wl_qbb = WordListsDocument::from_lists("qbb", ["kalin"], []).unwrap();
    ask_full(
        &session,
        None,
        &CancelToken::new(),
        "wordLists",
        json!({"document": wl_qbb.to_file_text()}),
    );
    let multi_res = ask(
        &session,
        json!({
            "words": ["kalin"],
            "language": "qaa",
            "languages": ["qaa", "qbb", "d1"]
        }),
    );
    assert_eq!(multi_res["results"][0]["bucket"], "other-language");
    assert_eq!(multi_res["results"][0]["language"], "qbb");
    assert_eq!(multi_res["results"][0]["source"], "wordlist");
}

#[test]
fn classify_equivalences_remap_unsegmentable_at_and_case_policy_override() {
    let session = kat_session();
    let policy = r#"
format = "pangloss-text-policy/v1"

[normalization]
case_policy = "title-case"

[[normalization.equivalences]]
id = "double-macron-a"
from = "āā"
to = "a"

[[normalization.equivalences]]
id = "macron-a"
from = "ā"
to = "a"
"#;
    ask_full(
        &session,
        None,
        &CancelToken::new(),
        "textPolicy",
        json!({"document": policy}),
    );

    let reply = ask(
        &session,
        json!({
            "words": ["kad", "Kad", "k\u{0101}d", "k\u{0101}\u{0101}xd"]
        }),
    );
    let r = reply["results"].as_array().unwrap();

    // Unchanged token omits `normalized` completely.
    assert_eq!(r[0]["bucket"], "accepted");
    assert!(r[0].get("normalized").is_none());

    // Effective policy title-case accepts "Kad" -> "kad".
    assert_eq!(r[1]["bucket"], "accepted");
    assert!(r[1].get("normalized").is_none());

    // Equivalence "macron-a" rewrites "kād" -> "kad" and accepts.
    assert_eq!(r[2]["bucket"], "accepted");
    assert_eq!(
        r[2]["normalized"],
        json!({"text": "kad", "appliedEquivalences": ["macron-a"]})
    );

    // Equivalence "double-macron-a" rewrites "kāāxd" -> "kaxd" and remaps coordinates back to (3, 5).
    assert_eq!(r[3]["bucket"], "out-of-inventory");
    assert_eq!(
        r[3]["normalized"],
        json!({"text": "kaxd", "appliedEquivalences": ["double-macron-a"]})
    );
    assert_eq!(r[3]["evidence"]["outOfInventoryLetters"][0]["at"], 3);
    assert_eq!(
        r[3]["evidence"]["unsegmentableAt"],
        json!({"charIndex": 3, "offset": 5})
    );

    // Explicit `casePolicy: "exact"` overrides effective policy `title-case` (mark on "qaa" tests exact vs lowercase).
    let wl = WordListsDocument::from_lists("qaa", ["milo"], []).unwrap();
    let wl_session = trace_session(&["qaa"], &[]);
    ask_full(
        &wl_session,
        None,
        &CancelToken::new(),
        "wordLists",
        json!({"document": wl.to_file_text()}),
    );
    ask_full(
        &wl_session,
        None,
        &CancelToken::new(),
        "textPolicy",
        json!({"document": "format = \"pangloss-text-policy/v1\"\n[normalization]\ncase_policy = \"title-case\"\n"}),
    );
    assert_eq!(
        ask(&wl_session, json!({"words": ["Milo"]}))["results"][0]["bucket"],
        "accepted"
    );
    let exact = ask(
        &wl_session,
        json!({
            "words": ["Milo"],
            "casePolicy": "exact"
        }),
    );
    assert_eq!(exact["results"][0]["bucket"], "out-of-inventory");
}

#[test]
fn classify_dedup_summary_and_similarity_caps() {
    let session = Session::open(
        Arc::new(pg_grammar::load(TOY_XML).unwrap()),
        GrammarSource {
            semantic_hash: "aa".repeat(32),
            writing_system_digest: Some("aa".repeat(32)),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata: TraceMetadata {
                vernacular_writing_systems: vec!["qaa".into()],
                ..TraceMetadata::default()
            },
            ..LoadReport::default()
        },
    );

    // Test maxSimilarityWords=2 across unique types with duplicate tokens ("pmpk" is >=3 edits away).
    let reply = ask(
        &session,
        json!({
            "words": ["milu", "milu", "milo", "milo", "pmpk", "kalo", "tapu", "tapu"],
            "similarity": {
                "enabled": true,
                "maxSimilarityWords": 2,
                "maxCandidates": 256,
                "maxResults": 3
            },
            "includeSummary": true
        }),
    );
    let r = reply["results"].as_array().unwrap();
    assert_eq!(r[0]["bucket"], "accepted");
    assert_eq!(r[1]["bucket"], "accepted");
    assert_eq!(r[2]["bucket"], "likely-typo");
    assert_eq!(r[3]["bucket"], "likely-typo");
    assert_eq!(r[4]["bucket"], "unknown");
    assert!(r[4].get("evidence").is_none());
    // "milo" (1) and "pmpk" (2) consume maxSimilarityWords=2, so "kalo" and "tapu" are skipped.
    assert_eq!(r[5]["bucket"], "unknown");
    assert_eq!(
        r[5]["evidence"]["similaritySkipped"],
        "max_similarity_words"
    );
    assert_eq!(r[6]["bucket"], "unknown");
    assert_eq!(
        r[6]["evidence"]["similaritySkipped"],
        "max_similarity_words"
    );
    assert_eq!(r[7]["bucket"], "unknown");
    assert_eq!(
        r[7]["evidence"]["similaritySkipped"],
        "max_similarity_words"
    );

    // Verify summary counts (tokens vs unique types, deterministic order).
    let summary = &reply["summary"];
    assert_eq!(summary["totalTokens"], 8);
    assert_eq!(summary["totalTypes"], 5);
    assert_eq!(summary["processedTokens"], 8);
    assert_eq!(summary["processedTypes"], 5);
    assert_eq!(
        summary["buckets"],
        json!([
            {"bucket": "accepted", "types": 1, "tokens": 2},
            {"bucket": "likely-typo", "ruleId": "similarity.near-miss", "types": 1, "tokens": 2},
            {"bucket": "unknown", "types": 3, "tokens": 4},
        ])
    );
}

#[test]
fn classify_cancel_and_timeout_return_prefix_and_stop_reason() {
    let session = trace_session(&["qaa"], &[]);
    let cancel = CancelToken::new();
    cancel.cancel();

    let cancelled = ask_full(
        &session,
        None,
        &cancel,
        "classify",
        json!({"words": ["tay", "vem", "tay"], "includeSummary": true}),
    );
    assert_eq!(cancelled["type"], "result", "{cancelled}");
    assert_eq!(cancelled["complete"], false);
    assert_eq!(cancelled["stopReason"], "cancelled");
    assert_eq!(cancelled["results"], json!([]));
    assert_eq!(cancelled["summary"]["totalTokens"], 3);
    assert_eq!(cancelled["summary"]["totalTypes"], 2);
    assert_eq!(cancelled["summary"]["processedTokens"], 0);
    assert_eq!(cancelled["summary"]["processedTypes"], 0);

    // Timeout with tight 1ms deadline across a huge batch of unique words returns prefix with timed_out.
    let many: Vec<String> = (0..5_000).map(|i| format!("w{i}zzzz")).collect();
    let timed_out = ask(
        &session,
        json!({
            "words": many,
            "timeoutMs": 1,
            "includeSummary": true
        }),
    );
    assert_eq!(timed_out["type"], "result");
    if timed_out["complete"] == false {
        assert_eq!(timed_out["stopReason"], "timed_out");
        let processed = timed_out["results"].as_array().unwrap().len();
        assert!(processed < 5_000);
        assert_eq!(timed_out["summary"]["processedTokens"], processed);
        assert_eq!(timed_out["summary"]["totalTokens"], 5_000);
    }
}

#[test]
fn classify_similarity_uses_edit2_when_screen_used_and_caps_edit1_when_refused() {
    let open_toy = || {
        Session::open(
            Arc::new(pg_grammar::load(TOY_XML).unwrap()),
            GrammarSource {
                semantic_hash: "aa".repeat(32),
                writing_system_digest: Some("aa".repeat(32)),
            },
            EngineConfig::cli().with_work_cap(5_000_000),
            LoadReport {
                metadata: TraceMetadata {
                    vernacular_writing_systems: vec!["qaa".into()],
                    ..TraceMetadata::default()
                },
                ..LoadReport::default()
            },
        )
    };

    // Screen ready (`used`) -> edit-2 runs via CostedTier2 ("mupu" -> "milu", distance 2).
    let session = open_toy();
    session
        .screen(&pg_cascade::Interrupt::never())
        .expect("toy screen builds");
    let after = ask(
        &session,
        json!({"words": ["mupu"], "similarity": {"enabled": true, "maxCandidates": 256}}),
    );
    assert_eq!(after["results"][0]["bucket"], "likely-typo", "{after}");
    let nms = after["results"][0]["evidence"]["nearMisses"]
        .as_array()
        .unwrap();
    assert!(
        nms.iter()
            .any(|nm| nm["word"] == "milu" && nm["distance"] == 2),
        "{after}"
    );

    // Tiny build byte ceiling (`refused`) -> capped at edit-1 ("mupu" -> unknown).
    let refused_session = open_toy().with_build_limits(pg_service::screen::BuildLimits {
        bytes: 1,
        ..Default::default()
    });
    let _ = refused_session.screen(&pg_cascade::Interrupt::never());
    let refused = ask(
        &refused_session,
        json!({"words": ["mupu"], "similarity": {"enabled": true}}),
    );
    assert_eq!(refused["results"][0]["bucket"], "unknown", "{refused}");
}

#[test]
fn classify_preserves_raw_encoding_defects_and_remaps_nfc_offsets() {
    let session = trace_session(&["qaa"], &["t", "y", "a"]);
    let policy = r#"
format = "pangloss-text-policy/v1"

[normalization]
unicode = "nfc"

[[normalization.equivalences]]
id = "fb1d-to-y"
from = "יִ"
to = "y"

[[normalization.equivalences]]
id = "a-acute-to-t"
from = "á"
to = "t"
"#;
    let tp = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "textPolicy",
        json!({"language": "qaa", "document": policy}),
    );
    assert_eq!(tp["type"], "result", "{tp}");

    let reply = ask(
        &session,
        json!({
            "words": [
                "t\u{fb1d}y",
                "a\u{0301}\u{0430}y",
                "a\u{0301}\u{03bb}",
                "\u{0438}\u{0306}\u{03bb}",
                "a\u{0301}\u{0251}"
            ]
        }),
    );
    let r = reply["results"].as_array().unwrap();

    // U+FB1D must be detected as an encoding-defect on raw_word BEFORE NFC folding or equivalences.
    assert_eq!(r[0]["bucket"], "encoding-defect", "{}", r[0]);
    assert_eq!(r[0]["evidence"]["encodingDefects"][0]["at"], 1);
    assert_eq!(r[0]["evidence"]["encodingDefects"][0]["char"], "\u{fb1d}");
    assert_eq!(
        r[0]["evidence"]["encodingDefects"][0]["kind"],
        "compatibility-ligature"
    );

    // NFD prefix "a\u{0301}" -> NFC "\u{00e1}" -> eq "t"; Cyrillic '\u{0430}' at raw index 2 stays at=2.
    assert_eq!(r[1]["bucket"], "wrong-script", "{}", r[1]);
    assert_eq!(r[1]["evidence"]["fix"]["changes"][0]["at"], 2);
    assert_eq!(r[1]["normalized"]["text"], "t\u{0430}y");
    assert_eq!(
        r[1]["normalized"]["appliedEquivalences"],
        json!(["a-acute-to-t"])
    );

    // Mixed-script "a\u{0301}\u{03bb}" remaps foreign Greek lambda back to raw at=2.
    assert_eq!(r[2]["bucket"], "mixed-script", "{}", r[2]);
    assert_eq!(r[2]["evidence"]["foreignLetters"][0]["at"], 2);

    // Other-script "\u{0438}\u{0306}\u{03bb}" NFC-folds prefix without equivalences and remaps raw at=2.
    assert_eq!(r[3]["bucket"], "other-script", "{}", r[3]);
    assert_eq!(r[3]["normalized"], json!({"text": "\u{0439}\u{03bb}"}));
    assert_eq!(r[3]["evidence"]["foreignLetters"][0]["at"], 0);
    assert_eq!(r[3]["evidence"]["foreignLetters"][1]["at"], 2);

    // Out-of-inventory "a\u{0301}\u{0251}" remaps both letter index and unsegmentableAt byte offset.
    assert_eq!(r[4]["bucket"], "out-of-inventory", "{}", r[4]);
    assert_eq!(r[4]["evidence"]["outOfInventoryLetters"][0]["at"], 2);
    assert_eq!(
        r[4]["evidence"]["unsegmentableAt"],
        json!({"charIndex": 2, "offset": 3})
    );
}

#[test]
fn classify_encoding_defects_precede_non_word_rules() {
    let session = trace_session(&["qaa"], &["t", "y", "a"]);
    let policy = r#"
format = "pangloss-text-policy/v1"

[non_word_rules]
no_letter = true
"#;
    let tp = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "textPolicy",
        json!({"language": "qaa", "document": policy}),
    );
    assert_eq!(tp["type"], "result", "{tp}");

    let reply = ask(
        &session,
        json!({"words": ["\u{FFFD}", "\u{0007}", "123\u{FFFD}", "123"]}),
    );
    let r = reply["results"].as_array().unwrap();
    assert_eq!(r[0]["bucket"], "encoding-defect", "{}", r[0]);
    assert_eq!(
        r[0]["evidence"]["encodingDefects"][0]["kind"],
        "replacement-char"
    );
    assert_eq!(r[1]["bucket"], "encoding-defect", "{}", r[1]);
    assert_eq!(
        r[1]["evidence"]["encodingDefects"][0]["kind"],
        "control-char"
    );
    assert_eq!(r[2]["bucket"], "encoding-defect", "{}", r[2]);
    assert_eq!(r[2]["evidence"]["encodingDefects"][0]["at"], 3);
    assert_eq!(
        r[2]["evidence"]["encodingDefects"][0]["kind"],
        "replacement-char"
    );
    // Pure digits without any encoding defect still classify as non-word.
    assert_eq!(r[3]["bucket"], "non-word", "{}", r[3]);
    assert_eq!(r[3]["ruleId"], "policy.no-letter");
}

#[test]
fn classify_skips_similarity_for_words_over_max_word_chars_without_spending_budget() {
    let session = trace_session(&["qaa"], &["t", "a", "y"]);
    let long_word = "t".repeat(pg_service::ops::suggest::MAX_WORD_CHARS + 1);
    let reply = ask(
        &session,
        json!({
            "words": [long_word, "taf"],
            "similarity": {
                "enabled": true,
                "maxSimilarityWords": 1,
                "maxCandidates": 256,
                "maxResults": 3
            }
        }),
    );
    let r = reply["results"].as_array().unwrap();
    assert_eq!(r[0]["bucket"], "unknown", "{}", r[0]);
    assert_eq!(r[0]["evidence"]["similaritySkipped"], "word_too_long");
    // The over-long word must NOT consume maxSimilarityWords=1, so "taf" still finds "tay".
    assert_eq!(r[1]["bucket"], "likely-typo", "{}", r[1]);
    assert!(r[1]["evidence"]["nearMisses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|nm| nm["word"] == "tay" && nm["distance"] == 1));
}

#[test]
fn classify_fieldworks_rejected_skips_script_and_preserves_source() {
    let session = trace_session(&["qaa"], &["t", "a", "y"]);
    let long_rejected = "t".repeat(pg_service::ops::suggest::MAX_WORD_CHARS + 1);
    let marks = SpellingMarks::bind(
        &session,
        vec![MarksDocument::from_marks(
            "qaa",
            None,
            [
                ("t\u{0430}y", SpellingMark::Rejected),
                ("\u{03bb}\u{03bf}\u{03b3}", SpellingMark::Rejected),
                (long_rejected.as_str(), SpellingMark::Rejected),
            ],
        )],
    )
    .unwrap();

    // Without similarity, FieldWorks rejections skip classify_script and keep source "fieldworks".
    let reply = ask_full(
        &session,
        Some(&marks),
        &CancelToken::new(),
        "classify",
        json!({
            "words": ["t\u{0430}y", "\u{03bb}\u{03bf}\u{03b3}", long_rejected]
        }),
    );
    let r = reply["results"].as_array().unwrap();
    for (idx, item) in r.iter().enumerate() {
        assert_eq!(item["bucket"], "unknown", "word {idx}: {item}");
        assert_eq!(item["source"], "fieldworks", "word {idx}: {item}");
        assert!(item.get("ruleId").is_none(), "word {idx}: {item}");
        assert!(item.get("evidence").is_none(), "word {idx}: {item}");
    }

    // With similarity enabled, skipped over-long FieldWorks rejections also preserve source "fieldworks".
    let with_sim = ask_full(
        &session,
        Some(&marks),
        &CancelToken::new(),
        "classify",
        json!({
            "words": ["\u{03bb}\u{03bf}\u{03b3}", long_rejected],
            "similarity": {"enabled": true}
        }),
    );
    let rs = with_sim["results"].as_array().unwrap();
    assert_eq!(rs[0]["bucket"], "unknown", "{}", rs[0]);
    assert_eq!(rs[0]["source"], "fieldworks", "{}", rs[0]);
    assert_eq!(rs[1]["bucket"], "unknown", "{}", rs[1]);
    assert_eq!(rs[1]["source"], "fieldworks", "{}", rs[1]);
    assert_eq!(rs[1]["evidence"]["similaritySkipped"], "word_too_long");
}

#[test]
fn classify_non_word_runs_after_normalization_and_remaps_evidence() {
    let session = trace_session(&["qaa"], &["t", "y", "a"]);
    let policy = r#"
format = "pangloss-text-policy/v1"

[normalization]
unicode = "nfc"

[[normalization.equivalences]]
id = "a-acute-to-t"
from = "á"
to = "t"

[non_word_rules]
digit_mixed = true
"#;
    let tp = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "textPolicy",
        json!({"language": "qaa", "document": policy}),
    );
    assert_eq!(tp["type"], "result", "{tp}");

    // NFD "a\u{0301}" (2 chars, 3 bytes) -> NFC "\u{00e1}" -> eq "t": digit '7' at sent (1, 1) remaps to raw (2, 3).
    let reply = ask(&session, json!({"words": ["a\u{0301}7"]}));
    let item = &reply["results"][0];
    assert_eq!(item["bucket"], "non-word", "{item}");
    assert_eq!(item["source"], "policy", "{item}");
    assert_eq!(item["ruleId"], "policy.digit-mixed", "{item}");
    assert_eq!(
        item["normalized"],
        json!({"text": "t7", "appliedEquivalences": ["a-acute-to-t"]}),
        "{item}"
    );
    assert_eq!(
        item["evidence"]["matched"],
        json!({"charIndex": 2, "offset": 3, "matched": "7"}),
        "{item}"
    );
}

#[test]
fn classify_delta_reports_non_word_and_equivalence_cells_with_bounded_samples() {
    let session = trace_session(&["qaa"], &["t", "a", "y"]);
    let candidate = r#"
format = "pangloss-text-policy/v1"

[normalization]
unicode = "nfc"

[[normalization.equivalences]]
id = "dot-to-t"
from = "•"
to = "t"

[non_word_rules]
digit_mixed = true
"#;
    // "t1", "t2", "t3" move unknown -> non-word (policy.digit-mixed).
    // "•ay" moves unknown -> accepted (normalized to "tay").
    // "tay" stays accepted.
    let reply = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "classifyDelta",
        json!({
            "words": ["t1", "t2", "t3", "•ay", "tay"],
            "candidatePolicy": candidate,
            "sampleLimit": 2,
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    assert_eq!(reply["op"], "classifyDelta");
    assert_eq!(reply["complete"], true);
    assert!(reply.get("stopReason").is_none());
    assert_eq!(reply["totalTokens"], 5);
    assert_eq!(reply["totalTypes"], 5);
    assert_eq!(reply["processedTokens"], 5);
    assert_eq!(reply["processedTypes"], 5);
    assert_eq!(reply["unchanged"], json!({"types": 1, "tokens": 1}));

    let cells = reply["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 2, "{cells:?}");

    let accepted_cell = cells
        .iter()
        .find(|c| c["toBucket"] == "accepted")
        .expect("equivalence rule moves •ay to accepted");
    assert_eq!(accepted_cell["fromBucket"], "incomplete");
    assert!(accepted_cell.get("ruleId").is_none(), "{accepted_cell}");
    assert_eq!(accepted_cell["types"], 1);
    assert_eq!(accepted_cell["tokens"], 1);
    assert_eq!(accepted_cell["sampleTypes"], json!(["•ay"]));

    let non_word_cell = cells
        .iter()
        .find(|c| c["toBucket"] == "non-word")
        .expect("non-word rule moves t1/t2/t3 to non-word");
    assert_eq!(non_word_cell["fromBucket"], "incomplete");
    assert_eq!(non_word_cell["ruleId"], "policy.digit-mixed");
    assert_eq!(non_word_cell["types"], 3);
    assert_eq!(non_word_cell["tokens"], 3);
    assert_eq!(non_word_cell["sampleTypes"], json!(["t1", "t2"]));
}

#[test]
fn classify_delta_leaves_active_text_policy_and_inputs_stamp_untouched() {
    let session = trace_session(&["qaa"], &["t", "a", "y"]);
    let before_policy = ask_full(&session, None, &CancelToken::new(), "textPolicy", json!({}));
    let before_classify = ask(&session, json!({"words": ["t7", "123"]}));
    assert_eq!(before_classify["results"][0]["bucket"], "incomplete");

    let candidate = r#"
format = "pangloss-text-policy/v1"

[non_word_rules]
digit_mixed = true
"#;
    let delta = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "classifyDelta",
        json!({
            "words": ["t7", "123"],
            "candidatePolicy": candidate,
        }),
    );
    assert_eq!(delta["type"], "result", "{delta}");
    assert_eq!(delta["inputsStamp"], before_policy["inputsStamp"]);
    assert_eq!(delta["cells"].as_array().unwrap().len(), 1);
    assert_eq!(delta["cells"][0]["ruleId"], "policy.digit-mixed");

    let after_policy = ask_full(&session, None, &CancelToken::new(), "textPolicy", json!({}));
    assert_eq!(after_policy["policy"], before_policy["policy"]);
    assert_eq!(after_policy["inputsStamp"], before_policy["inputsStamp"]);

    let after_classify = ask(&session, json!({"words": ["t7", "123"]}));
    assert_eq!(after_classify["results"][0]["bucket"], "incomplete");
    assert_eq!(
        after_classify["inputsStamp"],
        before_classify["inputsStamp"]
    );
}

#[test]
fn classify_delta_deduplicates_repeated_tokens_without_duplicating_types_or_samples() {
    let session = trace_session(&["qaa"], &["t", "a", "y"]);
    let candidate = r#"
format = "pangloss-text-policy/v1"

[non_word_rules]
digit_mixed = true
"#;
    let mut words = Vec::with_capacity(200);
    words.extend(std::iter::repeat_n("t7", 80));
    words.extend(std::iter::repeat_n("y9", 50));
    words.extend(std::iter::repeat_n("tay", 70));

    let reply = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "classifyDelta",
        json!({
            "words": words,
            "candidatePolicy": candidate,
            "sampleLimit": 10,
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    assert_eq!(reply["totalTokens"], 200);
    assert_eq!(reply["totalTypes"], 3);
    assert_eq!(reply["processedTokens"], 200);
    assert_eq!(reply["processedTypes"], 3);
    assert_eq!(reply["unchanged"], json!({"types": 1, "tokens": 70}));

    let cells = reply["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 1, "{cells:?}");
    assert_eq!(cells[0]["fromBucket"], "incomplete");
    assert_eq!(cells[0]["toBucket"], "non-word");
    assert_eq!(cells[0]["ruleId"], "policy.digit-mixed");
    assert_eq!(cells[0]["types"], 2);
    assert_eq!(cells[0]["tokens"], 130);
    assert_eq!(cells[0]["sampleTypes"], json!(["t7", "y9"]));
}

#[test]
fn classify_delta_replaces_workspace_layer_matching_validate_and_set() {
    let session = trace_session(&["qaa"], &["t", "a", "y"]);
    let active_ws = r#"
format = "pangloss-text-policy/v1"

[non_word_rules]
urls = true
"#;
    let set = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "textPolicy",
        json!({"document": active_ws}),
    );
    assert_eq!(set["type"], "result", "{set}");

    // Candidate replaces workspace layer (urls becomes false, digit_mixed becomes true).
    let candidate = r#"
format = "pangloss-text-policy/v1"

[non_word_rules]
digit_mixed = true
"#;
    let reply = ask_full(
        &session,
        None,
        &CancelToken::new(),
        "classifyDelta",
        json!({
            "words": ["https://example.org", "t7"],
            "candidatePolicy": candidate,
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    let cells = reply["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 2, "{cells:?}");
    assert!(
        cells.iter().any(|c| c["fromBucket"] == "non-word"
            && c["toBucket"] == "out-of-inventory"
            && c["ruleId"] == "script.out-of-inventory"),
        "expected urls non-word -> out-of-inventory, got {cells:?}"
    );
    assert!(
        cells.iter().any(|c| c["fromBucket"] == "incomplete"
            && c["toBucket"] == "non-word"
            && c["ruleId"] == "policy.digit-mixed"),
        "expected t7 incomplete -> non-word, got {cells:?}"
    );

    // Active workspace policy still flags URLs and does not flag digit-mixed tokens.
    let check = ask(&session, json!({"words": ["https://example.org", "t7"]}));
    assert_eq!(check["results"][0]["bucket"], "non-word");
    assert_eq!(check["results"][0]["ruleId"], "policy.urls");
    assert_eq!(check["results"][1]["bucket"], "incomplete");
}

#[test]
fn classify_delta_rejects_invalid_requests_and_supports_cancel() {
    let session = trace_session(&["qaa"], &["t", "a", "y"]);
    let valid_policy = "format = \"pangloss-text-policy/v1\"\n";

    for bad in [
        json!({"words": [], "candidatePolicy": valid_policy}),
        json!({"words": ["tay"], "candidatePolicy": ""}),
        json!({"words": ["tay"], "candidatePolicy": "bad = @"}),
        json!({"words": ["tay"], "candidatePolicy": valid_policy, "sampleLimit": 0}),
        json!({"words": ["tay"], "candidatePolicy": valid_policy, "sampleLimit": 101}),
        json!({"words": ["tay"], "candidatePolicy": valid_policy, "timeoutMs": 0}),
        json!({"words": ["tay"], "candidatePolicy": valid_policy, "timeoutMs": 600_001}),
    ] {
        let got = ask_full(
            &session,
            None,
            &CancelToken::new(),
            "classifyDelta",
            bad.clone(),
        );
        assert_eq!(got["type"], "error", "expected error for {bad}: {got}");
        assert_eq!(got["code"], "bad_request", "{got}");
    }

    let cancel = CancelToken::new();
    cancel.cancel();
    let stopped = ask_full(
        &session,
        None,
        &cancel,
        "classifyDelta",
        json!({"words": ["tay", "t7"], "candidatePolicy": valid_policy}),
    );
    assert_eq!(stopped["type"], "result", "{stopped}");
    assert_eq!(stopped["complete"], false);
    assert_eq!(stopped["stopReason"], "cancelled");
    assert_eq!(stopped["processedTokens"], 0);
    assert_eq!(stopped["processedTypes"], 0);
    assert_eq!(stopped["totalTokens"], 2);
    assert_eq!(stopped["totalTypes"], 2);
    assert_eq!(stopped["unchanged"], json!({"types": 0, "tokens": 0}));
    assert_eq!(stopped["cells"], json!([]));
}
