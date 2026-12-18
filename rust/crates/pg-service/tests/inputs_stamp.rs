//! `inputsStamp`: one content-based stamp across `ready`, `check`, `lexicon` and `wordLists` for everything a `check` answer depends on (#1397).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Barrier;

use pg_analyzer::{DictionaryIdentity, DictionaryPack};
use pg_lexicon::{AddRequest, EntryAuthority, LexiconDocument};
use pg_parse::EngineConfig;
use pg_service::rich_trace::TraceMetadata;
use pg_service::{
    CallCtx, CancelToken, GrammarSource, LoadReport, MarksDocument, MarksProvenance, Request,
    Session, SpellingMark, SpellingMarks, WordListsDocument,
};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
const XX_AFF: &str = include_str!("data/dict/xx.aff");
const YY_DIC: &str = include_str!("data/dict/yy.dic");

fn open_with(
    semantic_hash: &str,
    ws_digest: Option<&str>,
    vernacular: &[&str],
    exemplars: &[&str],
    config: EngineConfig,
    packs: Vec<DictionaryPack>,
) -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(TOY_XML).expect("fixture grammar loads"));
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: semantic_hash.to_string(),
            writing_system_digest: ws_digest.map(str::to_string),
        },
        config,
        LoadReport {
            metadata: TraceMetadata {
                vernacular_writing_systems: vernacular.iter().map(|s| (*s).to_string()).collect(),
                exemplar_characters: exemplars.iter().map(|s| (*s).to_string()).collect(),
                ..TraceMetadata::default()
            },
            ..LoadReport::default()
        },
    );
    if packs.is_empty() {
        session
    } else {
        session.with_dictionaries(packs).unwrap()
    }
}

fn default_session() -> Session {
    open_with(
        &"ab".repeat(32),
        Some(&"cd".repeat(32)),
        &["xx"],
        &["a", "i", "u"],
        EngineConfig::cli().with_work_cap(5_000_000),
        Vec::new(),
    )
}

fn pack(language: &str, dic: &str, sha: &str) -> DictionaryPack {
    DictionaryPack::new(
        DictionaryIdentity {
            language: language.into(),
            source_id: format!("tests/data/dict/{language}"),
            source_sha256: sha.into(),
            version: "test-1".into(),
            licence: "CC0-1.0".into(),
        },
        XX_AFF,
        dic,
    )
    .expect("fixture pack loads")
}

fn ask_with_marks_id(
    session: &Session,
    marks: Option<&SpellingMarks>,
    id: &str,
    op: &str,
    fields: Value,
) -> Value {
    let mut line = fields;
    line["id"] = json!(id);
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn ask_with_marks(
    session: &Session,
    marks: Option<&SpellingMarks>,
    op: &str,
    fields: Value,
) -> Value {
    ask_with_marks_id(session, marks, "s", op, fields)
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    ask_with_marks(session, None, op, fields)
}

fn stamp_of(reply: &Value, label: &str) -> String {
    let stamp = reply["inputsStamp"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} missing inputsStamp: {reply}"));
    assert!(!stamp.is_empty(), "{label} has empty inputsStamp: {reply}");
    stamp.to_string()
}

fn document_with(stems: &[&str]) -> LexiconDocument {
    let scratch = default_session();
    let lexicon = scratch.lexicon().unwrap();
    let signature = lexicon.catalog().signatures()[0].id.clone();
    for stem in stems {
        lexicon
            .add(AddRequest {
                stem: (*stem).into(),
                gloss: String::new(),
                signatures: vec![signature.clone()],
                expected_revision: None,
            })
            .unwrap();
    }
    lexicon.export_document()
}

#[test]
fn ready_check_lexicon_and_word_lists_all_emit_matching_inputs_stamp() {
    let session = default_session();
    let marks = SpellingMarks::bind(
        &session,
        vec![MarksDocument::from_marks(
            "xx",
            None,
            [("zzqx", SpellingMark::Approved)],
        )],
    )
    .unwrap();
    let ready = serde_json::to_value(session.ready().with_spelling_marks(&marks)).unwrap();
    let initial = stamp_of(&ready, "ready");

    let checked = ask_with_marks(
        &session,
        Some(&marks),
        "check",
        json!({"checks": [{"word": "pani"}]}),
    );
    assert_eq!(stamp_of(&checked, "check initial"), initial);

    let wl_reply = ask_with_marks(
        &session,
        Some(&marks),
        "wordLists",
        json!({"document": WordListsDocument::from_lists("xx", ["wlist"], []).unwrap().to_file_text()}),
    );
    let after_wl = stamp_of(&wl_reply, "wordLists");
    assert_ne!(after_wl, initial);
    assert_eq!(
        stamp_of(
            &ask_with_marks(
                &session,
                Some(&marks),
                "check",
                json!({"checks": [{"word": "wlist"}]}),
            ),
            "check after wordLists",
        ),
        after_wl
    );

    let lex_reply = ask_with_marks(
        &session,
        Some(&marks),
        "lexicon",
        json!({"document": document_with(&["lumi"])}),
    );
    let after_lex = stamp_of(&lex_reply, "lexicon");
    assert_ne!(after_lex, after_wl);
    assert_eq!(
        stamp_of(
            &ask_with_marks(
                &session,
                Some(&marks),
                "check",
                json!({"checks": [{"word": "lumi"}]}),
            ),
            "check after lexicon",
        ),
        after_lex
    );
    assert_eq!(
        stamp_of(
            &serde_json::to_value(session.ready().with_spelling_marks(&marks)).unwrap(),
            "ready after mutations",
        ),
        after_lex
    );
}

#[test]
fn restarting_a_fresh_session_with_identical_inputs_produces_the_identical_stamp() {
    let build = || {
        let session = open_with(
            &"ab".repeat(32),
            Some(&"cd".repeat(32)),
            &["xx"],
            &["a", "i", "u"],
            EngineConfig::cli().with_work_cap(5_000_000),
            vec![pack("yy", YY_DIC, &"ef".repeat(32))],
        );
        let marks = SpellingMarks::bind(
            &session,
            vec![MarksDocument::from_marks(
                "xx",
                Some(MarksProvenance {
                    kind: "fieldworks".into(),
                    project_guid: Some("00000000-0000-0000-0000-000000000001".into()),
                }),
                [("markword", SpellingMark::Approved)],
            )],
        )
        .unwrap();
        ask_with_marks(
            &session,
            Some(&marks),
            "wordLists",
            json!({"document": WordListsDocument::from_lists("xx", ["listword"], ["ignword"]).unwrap().to_file_text()}),
        );
        ask_with_marks(
            &session,
            Some(&marks),
            "lexicon",
            json!({"document": document_with(&["lumi"])}),
        );
        let ready = serde_json::to_value(session.ready().with_spelling_marks(&marks)).unwrap();
        let check = ask_with_marks(
            &session,
            Some(&marks),
            "check",
            json!({"checks": [{"word": "lumi"}]}),
        );
        (stamp_of(&ready, "ready"), stamp_of(&check, "check"))
    };

    let (r1, c1) = build();
    let (r2, c2) = build();
    assert_eq!(r1, c1);
    assert_eq!(r1, r2);
    assert_eq!(c1, c2);
}

#[test]
fn every_check_input_changes_the_stamp_and_reverting_restores_the_exact_stamp() {
    let base_session = default_session();
    let base_ready = serde_json::to_value(base_session.ready()).unwrap();
    let base_stamp = stamp_of(&base_ready, "base");

    // 1. Grammar semantic hash, writing-system digest, vernacular tag, exemplars, config caps.
    let changed_grammar = open_with(
        &"11".repeat(32),
        Some(&"cd".repeat(32)),
        &["xx"],
        &["a", "i", "u"],
        EngineConfig::cli().with_work_cap(5_000_000),
        Vec::new(),
    );
    let changed_ws_digest = open_with(
        &"ab".repeat(32),
        Some(&"22".repeat(32)),
        &["xx"],
        &["a", "i", "u"],
        EngineConfig::cli().with_work_cap(5_000_000),
        Vec::new(),
    );
    let changed_lang = open_with(
        &"ab".repeat(32),
        Some(&"cd".repeat(32)),
        &["yy"],
        &["a", "i", "u"],
        EngineConfig::cli().with_work_cap(5_000_000),
        Vec::new(),
    );
    let changed_exemplars = open_with(
        &"ab".repeat(32),
        Some(&"cd".repeat(32)),
        &["xx"],
        &["a", "i", "u", "e"],
        EngineConfig::cli().with_work_cap(5_000_000),
        Vec::new(),
    );
    let changed_config = open_with(
        &"ab".repeat(32),
        Some(&"cd".repeat(32)),
        &["xx"],
        &["a", "i", "u"],
        EngineConfig::cli().with_work_cap(1_000_000),
        Vec::new(),
    );
    let with_dict = open_with(
        &"ab".repeat(32),
        Some(&"cd".repeat(32)),
        &["xx"],
        &["a", "i", "u"],
        EngineConfig::cli().with_work_cap(5_000_000),
        vec![pack("yy", YY_DIC, &"33".repeat(32))],
    );
    let with_dict_changed_hash = open_with(
        &"ab".repeat(32),
        Some(&"cd".repeat(32)),
        &["xx"],
        &["a", "i", "u"],
        EngineConfig::cli().with_work_cap(5_000_000),
        vec![pack("yy", YY_DIC, &"44".repeat(32))],
    );
    let with_dict_changed_case = open_with(
        &"ab".repeat(32),
        Some(&"cd".repeat(32)),
        &["xx"],
        &["a", "i", "u"],
        EngineConfig::cli().with_work_cap(5_000_000),
        vec![pack("YY", YY_DIC, &"33".repeat(32))],
    );

    let mut distinct = BTreeSet::new();
    distinct.insert(base_stamp.clone());
    for (name, s) in [
        ("grammar", &changed_grammar),
        ("ws_digest", &changed_ws_digest),
        ("lang", &changed_lang),
        ("exemplars", &changed_exemplars),
        ("config", &changed_config),
        ("dict", &with_dict),
        ("dict_sha", &with_dict_changed_hash),
        ("dict_case", &with_dict_changed_case),
    ] {
        let stamp = stamp_of(&serde_json::to_value(s.ready()).unwrap(), name);
        assert!(
            distinct.insert(stamp),
            "{name} collided with an earlier stamp"
        );
    }

    // 2. Spelling marks change the stamp; removing marks restores base_stamp.
    let marks_a = SpellingMarks::bind(
        &base_session,
        vec![MarksDocument::from_marks(
            "xx",
            None,
            [("zzqx", SpellingMark::Approved)],
        )],
    )
    .unwrap();
    let marks_b = SpellingMarks::bind(
        &base_session,
        vec![MarksDocument::from_marks(
            "xx",
            None,
            [("zzqx", SpellingMark::Rejected)],
        )],
    )
    .unwrap();
    let stamp_ma = stamp_of(
        &serde_json::to_value(base_session.ready().with_spelling_marks(&marks_a)).unwrap(),
        "marks_a",
    );
    let stamp_mb = stamp_of(
        &serde_json::to_value(base_session.ready().with_spelling_marks(&marks_b)).unwrap(),
        "marks_b",
    );
    assert_ne!(stamp_ma, base_stamp);
    assert_ne!(stamp_mb, base_stamp);
    assert_ne!(stamp_ma, stamp_mb);

    // 3. Supplied lexicon: add, replace, signature change, override change, and revert (proving not a counter!).
    let lex_lumi = document_with(&["lumi"]);
    let lex_pani = document_with(&["pani"]);
    let r_lumi1 = ask(&base_session, "lexicon", json!({"document": lex_lumi}));
    let s_lumi1 = stamp_of(&r_lumi1, "lex lumi 1");
    assert_ne!(s_lumi1, base_stamp);

    let r_pani = ask(&base_session, "lexicon", json!({"document": lex_pani}));
    let s_pani = stamp_of(&r_pani, "lex pani");
    assert_ne!(s_pani, s_lumi1);
    assert_ne!(s_pani, base_stamp);

    // Different signature on same stem changes stamp.
    let mut lex_other_sig = document_with(&["lumi"]);
    let sigs = base_session.lexicon().unwrap().catalog().signatures();
    if sigs.len() > 1 {
        lex_other_sig.entries[0].signatures = vec![sigs[1].id.clone()];
        lex_other_sig.signatures = vec![sigs[1].clone()];
        let s_other_sig = stamp_of(
            &ask(&base_session, "lexicon", json!({"document": lex_other_sig})),
            "lex other sig",
        );
        assert_ne!(s_other_sig, s_lumi1);
    }

    // Override authority changes stamp.
    let official_id = "00000000-0000-0000-0000-000000000000";
    let override_xml = TOY_XML.replace("id=\"eHouse\"", &format!("id=\"{official_id}\""));
    let override_grammar =
        std::sync::Arc::new(pg_grammar::load(&override_xml).expect("override fixture loads"));
    let override_session = Session::open(
        override_grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: Some("cd".repeat(32)),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    let mut lex_plain = document_with(&["lumi"]);
    lex_plain.entries[0].id = pg_lexicon::EntryId::from_bytes([0; 16]);
    let s_plain_override_session = stamp_of(
        &ask(&override_session, "lexicon", json!({"document": lex_plain})),
        "lex plain on override session",
    );
    let mut lex_override = lex_plain.clone();
    lex_override.entries[0].authority = EntryAuthority::SuppliedOverride {
        official_entry_id: official_id.to_string(),
        note: None,
    };
    let s_override = stamp_of(
        &ask(
            &override_session,
            "lexicon",
            json!({"document": lex_override}),
        ),
        "lex override",
    );
    assert_ne!(s_override, s_plain_override_session);

    // Reverting to lumi gives the EXACT same stamp even though revision moved forward.
    let r_lumi2 = ask(&base_session, "lexicon", json!({"document": lex_lumi}));
    assert_ne!(r_lumi2["revision"], r_lumi1["revision"]);
    assert_eq!(stamp_of(&r_lumi2, "lex lumi 2"), s_lumi1);

    // Clearing lexicon restores the exact base_stamp.
    let r_empty = ask(
        &base_session,
        "lexicon",
        json!({"document": document_with(&[])}),
    );
    assert_eq!(stamp_of(&r_empty, "lex empty"), base_stamp);

    // 4. Word lists: accepted, ignored, replace, clear -> restores exact base_stamp.
    let wl_acc = WordListsDocument::from_lists("xx", ["zzqx"], [])
        .unwrap()
        .to_file_text();
    let wl_ign = WordListsDocument::from_lists("xx", [], ["zzqx"])
        .unwrap()
        .to_file_text();
    let wl_empty = WordListsDocument::from_lists("xx", [], [])
        .unwrap()
        .to_file_text();

    let s_wl_acc = stamp_of(
        &ask(&base_session, "wordLists", json!({"document": wl_acc})),
        "wl acc",
    );
    let s_wl_ign = stamp_of(
        &ask(&base_session, "wordLists", json!({"document": wl_ign})),
        "wl ign",
    );
    assert_ne!(s_wl_acc, base_stamp);
    assert_ne!(s_wl_ign, base_stamp);
    assert_ne!(s_wl_acc, s_wl_ign);

    // Reverting to wl_acc restores exact s_wl_acc.
    assert_eq!(
        stamp_of(
            &ask(&base_session, "wordLists", json!({"document": wl_acc})),
            "wl acc again",
        ),
        s_wl_acc
    );
    // Clearing restores exact base_stamp.
    assert_eq!(
        stamp_of(
            &ask(&base_session, "wordLists", json!({"document": wl_empty})),
            "wl empty",
        ),
        base_stamp
    );
}

#[test]
fn request_only_fields_and_non_check_inputs_do_not_change_the_stamp() {
    let session = open_with(
        &"ab".repeat(32),
        Some(&"cd".repeat(32)),
        &["xx"],
        &["a", "i", "u"],
        EngineConfig::cli().with_work_cap(5_000_000),
        vec![pack("yy", YY_DIC, &"ef".repeat(32))],
    );
    let base = stamp_of(&serde_json::to_value(session.ready()).unwrap(), "ready");

    let variants = [
        json!({"checks": [{"word": "pani"}]}),
        json!({"checks": [{"word": "Pani"}, {"word": "zzzz"}], "casePolicy": "exact"}),
        json!({"checks": [{"word": "pani"}], "casePolicy": "written-then-lower", "languages": ["yy", "xx"]}),
        json!({"checks": [{"word": "pani", "languages": ["xx", "yy"], "detectedLanguage": "yy"}]}),
        json!({"checks": [{"runs": [{"text": "pa", "language": "xx"}, {"text": "ni", "language": "xx"}]}]}),
        json!({"checks": [{"word": "pani"}], "maxWork": 100, "wordTimeoutMs": 500, "maxMemMib": 10}),
    ];
    for (i, req) in variants.iter().enumerate() {
        let reply = ask(&session, "check", req.clone());
        assert_eq!(
            stamp_of(&reply, &format!("variant {i}")),
            base,
            "request-only fields changed inputsStamp on variant {i}: {reply}"
        );
    }

    // Loading morphemeStats changes suggest ranking, never check answers, so inputsStamp stays unchanged.
    let stats = pg_service::morpheme_stats::count_texts(&session, [&b"pani\n"[..]], 1).unwrap();
    let ms_reply = ask(
        &session,
        "morphemeStats",
        json!({"document": serde_json::to_value(&stats).unwrap()}),
    );
    assert_eq!(ms_reply["type"], "result", "{ms_reply}");
    assert_eq!(
        stamp_of(
            &ask(&session, "check", json!({"checks": [{"word": "pani"}]})),
            "check after morphemeStats",
        ),
        base
    );

    // Live documentStats never changes check answers or inputsStamp either.
    let ds_open = ask(
        &session,
        "documentStats",
        json!({"documentId": "d1", "replace": "pani"}),
    );
    assert_eq!(ds_open["type"], "result", "{ds_open}");
    assert!(ds_open.get("inputsStamp").is_none(), "{ds_open}");
    assert_eq!(
        stamp_of(
            &serde_json::to_value(session.ready()).unwrap(),
            "ready after documentStats"
        ),
        base
    );
    assert_eq!(
        stamp_of(
            &ask(&session, "check", json!({"checks": [{"word": "pani"}]})),
            "check after documentStats",
        ),
        base
    );
    let limited_ready = open_with(
        &"ab".repeat(32),
        Some(&"cd".repeat(32)),
        &["xx"],
        &["a", "i", "u"],
        EngineConfig::cli().with_work_cap(5_000_000),
        vec![pack("yy", YY_DIC, &"ef".repeat(32))],
    )
    .with_document_stats_limits(pg_service::DocumentStatsLimits::disabled())
    .ready();
    assert_eq!(
        stamp_of(
            &serde_json::to_value(limited_ready).unwrap(),
            "ready with disabled documentStats"
        ),
        base
    );
}

#[test]
fn concurrent_check_and_lexicon_replace_always_pairs_answer_with_the_stamp_it_used() {
    let session = default_session();
    let with_lumi = document_with(&["lumi"]);
    let without_lumi = document_with(&[]);

    let stamp_without = stamp_of(&serde_json::to_value(session.ready()).unwrap(), "without");
    let stamp_with = stamp_of(
        &ask(&session, "lexicon", json!({"document": with_lumi})),
        "with",
    );
    assert_ne!(stamp_with, stamp_without);

    let stop = AtomicBool::new(false);
    let barrier = Barrier::new(3);
    let (session_ref, barrier_ref, stop_ref) = (&session, &barrier, &stop);
    let observed = std::thread::scope(|scope| {
        let checkers: Vec<_> = (0..2)
            .map(|tid| {
                scope.spawn(move || {
                    let mut seen = Vec::new();
                    barrier_ref.wait();
                    let mut n = 0usize;
                    loop {
                        n += 1;
                        let id = format!("c-{tid}-{n}");
                        let reply = ask_with_marks_id(
                            session_ref,
                            None,
                            &id,
                            "check",
                            json!({"checks": [{"word": "lumi"}, {"word": "lumi"}]}),
                        );
                        let s0 = reply["results"][0]["status"]
                            .as_str()
                            .unwrap_or_else(|| panic!("bad check reply: {reply}"))
                            .to_string();
                        let s1 = reply["results"][1]["status"]
                            .as_str()
                            .unwrap_or_else(|| panic!("bad check reply: {reply}"))
                            .to_string();
                        let stamp = stamp_of(&reply, "concurrent check");
                        seen.push((s0, s1, stamp));
                        if stop_ref.load(Ordering::Relaxed) {
                            break;
                        }
                    }
                    seen
                })
            })
            .collect();
        barrier.wait();
        let mut seen = Vec::new();
        for round in 0..20 {
            let doc = if round % 2 == 0 {
                &without_lumi
            } else {
                &with_lumi
            };
            let reply = ask_with_marks_id(
                &session,
                None,
                &format!("w-{round}"),
                "lexicon",
                json!({"document": doc}),
            );
            assert_eq!(reply["type"], "result", "{reply}");
            if round == 0 || round == 19 {
                let check_reply = ask_with_marks_id(
                    &session,
                    None,
                    &format!("w-check-{round}"),
                    "check",
                    json!({"checks": [{"word": "lumi"}, {"word": "lumi"}]}),
                );
                let s0 = check_reply["results"][0]["status"]
                    .as_str()
                    .unwrap()
                    .to_string();
                let s1 = check_reply["results"][1]["status"]
                    .as_str()
                    .unwrap()
                    .to_string();
                seen.push((s0, s1, stamp_of(&check_reply, "writer check")));
            }
            std::thread::yield_now();
        }
        stop.store(true, Ordering::Relaxed);
        for h in checkers {
            seen.extend(h.join().unwrap());
        }
        seen
    });

    for (s0, s1, stamp) in &observed {
        // Both checks inside one request must come from the same lexicon snapshot.
        assert_eq!(s0, s1, "mixed snapshot inside one check reply");
        if s0 == "accepted" {
            assert_eq!(stamp, &stamp_with);
        } else {
            assert_eq!(s0, "misspelled");
            assert_eq!(stamp, &stamp_without);
        }
    }
    assert!(observed.iter().any(|(s, _, _)| s == "accepted"));
    assert!(observed.iter().any(|(s, _, _)| s == "misspelled"));
}
