//! `lexicon` through `handle()`: the session's added stems are replaced whole, and `check` follows at once.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Barrier;

use pg_lexicon::{AddRequest, LexiconDocument};
use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Request, Session, Status};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

fn session() -> Session {
    Session::open_hc_xml(TOY_XML, EngineConfig::cli()).expect("the fixture loads")
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("l");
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

fn status(session: &Session, word: &str) -> String {
    let answer = ask(session, "check", json!({"checks": [{"word": word}]}));
    answer["results"][0]["status"]
        .as_str()
        .unwrap_or_else(|| panic!("no status: {answer}"))
        .to_string()
}

/// A document that holds `stems`, written by a scratch session of the same grammar: what a client's roots file is.
fn document_with(stems: &[&str]) -> LexiconDocument {
    let scratch = session();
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

fn replace(session: &Session, document: &LexiconDocument) -> Value {
    ask(session, "lexicon", json!({"document": document}))
}

#[test]
fn a_replaced_lexicon_flips_check_both_ways_with_no_stale_verdict() {
    let session = session();
    assert_eq!(status(&session, "lumi"), "misspelled");

    let added = replace(&session, &document_with(&["lumi"]));
    assert_eq!(added["type"], "result", "{added}");
    assert_eq!(added["op"], "lexicon");
    assert_eq!(added["changed"], true);
    assert_eq!(added["entryCount"], 1);
    assert_eq!(added["inactiveEntries"], json!([]));
    assert_eq!(added["exactMatch"], true);
    assert_eq!(status(&session, "lumi"), "accepted");

    let other = replace(&session, &document_with(&["pani"]));
    assert_eq!(other["entryCount"], 1, "{other}");
    assert_ne!(other["revision"], added["revision"]);
    assert_eq!(status(&session, "lumi"), "misspelled");
    assert_eq!(status(&session, "pani"), "accepted");

    let emptied = replace(&session, &document_with(&[]));
    assert_eq!(emptied["entryCount"], 0, "{emptied}");
    assert_eq!(status(&session, "pani"), "misspelled");
}

#[test]
fn an_identical_document_leaves_the_revision_and_says_nothing_changed() {
    let session = session();
    let document = document_with(&["lumi"]);
    let first = replace(&session, &document);
    let second = replace(&session, &document);
    assert_eq!(second["changed"], false, "{second}");
    assert_eq!(second["revision"], first["revision"]);
    assert_eq!(status(&session, "lumi"), "accepted");
}

#[test]
fn a_document_from_a_path_is_the_same_as_one_inline() {
    let session = session();
    let path = std::env::temp_dir().join(format!("pg-lexicon-op-{}.json", std::process::id()));
    std::fs::write(
        &path,
        serde_json::to_string(&document_with(&["lumi"])).unwrap(),
    )
    .unwrap();
    let answer = ask(&session, "lexicon", json!({"path": path}));
    std::fs::remove_file(&path).unwrap();
    assert_eq!(answer["type"], "result", "{answer}");
    assert_eq!(answer["entryCount"], 1);
    assert_eq!(status(&session, "lumi"), "accepted");
}

#[test]
fn stems_after_a_replace_sees_the_new_root() {
    let session = session();
    let before = ask(&session, "stems", json!({"words": ["lumi"]}))["results"][0].clone();
    assert_ne!(before["status"], "accepted", "{before}");
    replace(&session, &document_with(&["lumi"]));
    let after = ask(&session, "stems", json!({"words": ["lumi"]}))["results"][0].clone();
    assert_eq!(after["status"], "accepted", "{after}");
}

#[test]
fn an_entry_the_grammar_cannot_use_is_reported_inactive_and_adds_no_root() {
    let session = session();
    let mut document = document_with(&["lumi"]);
    document.entries[0].stem = "qqq".into();
    let answer = replace(&session, &document);
    assert_eq!(answer["type"], "result", "{answer}");
    assert_eq!(answer["entryCount"], 1);
    assert_eq!(answer["inactiveEntries"].as_array().unwrap().len(), 1);
    assert_eq!(answer["inactive"][0]["stem"], "qqq");
    assert_eq!(
        answer["inactive"][0]["diagnostics"],
        json!(["invalidShape"])
    );
    assert!(answer.get("truncated").is_none());
    assert_eq!(status(&session, "qqq"), "incomplete");
}

#[test]
fn refusals_are_typed_and_leave_the_lexicon_alone() {
    let session = session();
    replace(&session, &document_with(&["lumi"]));
    let revision = session.lexicon().unwrap().snapshot().revision().clone();
    let good = serde_json::to_value(document_with(&["pani"])).unwrap();

    let mut v1 = good.clone();
    v1["schemaVersion"] = json!(1);
    let mut no_version = good.clone();
    no_version.as_object_mut().unwrap().remove("schemaVersion");
    let mut other_grammar = good.clone();
    other_grammar["grammarName"] = json!("Another");
    let mut extra = good.clone();
    extra["extra"] = json!(true);
    let mut nested = good.clone();
    nested["entries"][0]["extra"] = json!(1);
    let mut missing = good.clone();
    missing.as_object_mut().unwrap().remove("entries");
    let mut bad_entry = good.clone();
    bad_entry["entries"][0]["signatures"] = json!(["sig_missing"]);
    let mut duplicate = good.clone();
    let entry = duplicate["entries"][0].clone();
    duplicate["entries"].as_array_mut().unwrap().push(entry);

    let cases = [
        (v1, "lexicon_schema_unsupported", None),
        (no_version, "lexicon_schema_unsupported", None),
        (
            other_grammar,
            "lexicon_grammar_mismatch",
            Some("grammar_name"),
        ),
        (extra, "lexicon_invalid", Some("malformed_document")),
        (nested, "lexicon_invalid", Some("malformed_document")),
        (missing, "lexicon_invalid", Some("malformed_document")),
        (bad_entry, "lexicon_invalid", Some("malformed_document")),
        (duplicate, "lexicon_invalid", Some("duplicate_entry_id")),
    ];
    for (document, code, reason) in cases {
        let answer = ask(&session, "lexicon", json!({"document": document}));
        assert_eq!(answer["type"], "error", "{answer}");
        assert_eq!(answer["code"], code, "{answer}");
        if let Some(reason) = reason {
            assert_eq!(answer["reason"], reason, "{answer}");
        }
    }
    assert_eq!(session.lexicon().unwrap().snapshot().revision(), &revision);
    assert_eq!(status(&session, "lumi"), "accepted");
}

#[test]
fn a_request_names_exactly_one_source_and_no_unknown_field() {
    let session = session();
    let document = serde_json::to_value(document_with(&[])).unwrap();
    for fields in [
        json!({}),
        json!({"document": document, "path": "x.json"}),
        json!({"document": "not an object"}),
        json!({"path": ""}),
        json!({"document": document, "merge": true}),
    ] {
        let answer = ask(&session, "lexicon", fields);
        assert_eq!(answer["code"], "bad_request", "{answer}");
    }
    let unreadable = ask(
        &session,
        "lexicon",
        json!({"path": "/no/such/lexicon.json"}),
    );
    assert_eq!(unreadable["code"], "lexicon_unreadable", "{unreadable}");
    let path = std::env::temp_dir().join(format!("pg-lexicon-op-bad-{}.json", std::process::id()));
    std::fs::write(&path, "not json").unwrap();
    let garbled = ask(&session, "lexicon", json!({"path": path}));
    std::fs::remove_file(&path).unwrap();
    assert_eq!(garbled["code"], "lexicon_invalid", "{garbled}");
    assert_eq!(garbled["reason"], "invalid_json");
}

#[test]
fn a_check_during_a_replace_sees_the_old_lexicon_or_the_new_one_never_a_mix() {
    let session = session();
    let with = document_with(&["lumi"]);
    let without = document_with(&[]);
    let stop = AtomicBool::new(false);
    let barrier = Barrier::new(4);
    let observed: Vec<(String, Status)> = std::thread::scope(|scope| {
        let checkers: Vec<_> = (0..3)
            .map(|_| {
                scope.spawn(|| {
                    let mut seen = Vec::new();
                    barrier.wait();
                    // At least one check runs after the start, however the machine is loaded.
                    loop {
                        let verdict = session.check_word(
                            "lumi",
                            &CallCtx {
                                cancel: &CancelToken::new(),
                                marks: None,
                            },
                        );
                        seen.push((format!("{:?}", verdict.revision), verdict.status));
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                    }
                    seen
                })
            })
            .collect();
        barrier.wait();
        let mut seen = Vec::new();
        for round in 0..200 {
            let document = if round % 2 == 0 { &with } else { &without };
            let answer = replace(&session, document);
            assert_eq!(answer["type"], "result", "{answer}");
            if round == 0 || round == 199 {
                let verdict = session.check_word(
                    "lumi",
                    &CallCtx {
                        cancel: &CancelToken::new(),
                        marks: None,
                    },
                );
                seen.push((format!("{:?}", verdict.revision), verdict.status));
            }
        }
        stop.store(true, Ordering::Relaxed);
        for checker in checkers {
            seen.extend(checker.join().unwrap());
        }
        seen
    });
    // One revision is one lexicon: it has one answer for the word, whichever thread asked and whenever.
    let mut by_revision: BTreeMap<String, Status> = BTreeMap::new();
    for (revision, status) in &observed {
        assert!(matches!(status, Status::Accepted | Status::Misspelled));
        assert_eq!(
            by_revision.entry(revision.clone()).or_insert(*status),
            status
        );
    }
    assert!(
        by_revision.values().any(|s| matches!(s, Status::Accepted))
            && by_revision
                .values()
                .any(|s| matches!(s, Status::Misspelled)),
        "both lexicons must have been observed: {by_revision:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_fifo_path_is_refused_without_blocking_on_a_writer() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("lexicon.fifo");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    let (tx, rx) = std::sync::mpsc::channel();
    let path = fifo.clone();
    std::thread::spawn(move || {
        let session = session();
        let _ = tx.send(ask(&session, "lexicon", json!({"path": path})));
    });
    let answer = rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the request hung on the FIFO");
    assert_eq!(answer["code"], "lexicon_unreadable", "{answer}");
}

#[test]
fn a_path_that_is_not_a_regular_file_is_refused_before_it_is_read() {
    let session = session();
    let answer = ask(&session, "lexicon", json!({"path": std::env::temp_dir()}));
    assert_eq!(answer["code"], "lexicon_unreadable", "{answer}");
}

#[test]
fn a_changed_fingerprint_is_reconciled_by_the_op_exactly_as_by_import_document() {
    // An entry the older grammar held that the current one cannot use, in a document written for another version.
    let mut document = document_with(&["lumi", "pani"]);
    document.source_grammar_fingerprint = "sha256_previous_build".into();
    document
        .entries
        .iter_mut()
        .find(|entry| entry.stem == "lumi")
        .unwrap()
        .stem = "qqq".into();
    let json = serde_json::to_string(&document).unwrap();

    let by_op = session();
    let answer = replace(&by_op, &document);
    assert_eq!(answer["type"], "result", "{answer}");
    assert_eq!(answer["exactMatch"], false);
    assert_eq!(answer["inactive"][0]["stem"], "qqq");

    let by_import = session();
    let report = by_import
        .lexicon()
        .unwrap()
        .import_document(serde_json::from_str(&json).unwrap())
        .unwrap();
    let mut expected = serde_json::to_value(&report).unwrap();
    expected["entryCount"] = answer["entryCount"].clone();
    expected["inactive"] = answer["inactive"].clone();
    assert_eq!(answer["type"], "result");
    for key in [
        "revision",
        "changed",
        "exactMatch",
        "compatibleMigration",
        "inactiveEntries",
        "supersededEntries",
    ] {
        assert_eq!(
            answer[key], expected[key],
            "{key}: {answer} against {expected}"
        );
    }
    assert_eq!(answer["inactiveEntries"].as_array().unwrap().len(), 1);
    // The usable entry still answers; nothing was wiped.
    assert_eq!(status(&by_op, "pani"), "accepted");
    assert_eq!(status(&by_import, "pani"), "accepted");

    // With every entry still valid, a changed fingerprint is a compatible migration and nothing is dropped.
    let mut clean = document_with(&["lumi"]);
    clean.source_grammar_fingerprint = "sha256_previous_build".into();
    let migrated = replace(&session(), &clean);
    assert_eq!(migrated["compatibleMigration"], true, "{migrated}");
    assert_eq!(migrated["inactiveEntries"], json!([]));
}

#[test]
fn a_document_written_with_the_answered_fingerprint_loads_back_exact() {
    let session = session();
    let first = replace(&session, &document_with(&["lumi"]));
    let fingerprint = first["grammarFingerprint"].as_str().expect("answered");
    assert!(fingerprint.starts_with("sha256_"), "{first}");
    let hex = &fingerprint["sha256_".len()..];
    assert_eq!(fingerprint.len(), 7 + 64, "{first}");
    assert!(hex.bytes().all(|b| b.is_ascii_hexdigit()), "{first}");

    let mut document = document_with(&["lumi"]);
    document.source_grammar_fingerprint = fingerprint.into();
    let again = replace(&session, &document);
    assert_eq!(again["type"], "result", "{again}");
    assert_eq!(again["exactMatch"], true, "{again}");
    assert_eq!(again["compatibleMigration"], false, "{again}");
    assert_eq!(again["grammarFingerprint"], first["grammarFingerprint"]);
}
