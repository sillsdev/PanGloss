//! `wordLists` through `handle()`: a person's accepted and ignored words outrank the grammar in `check` and `suggest`, and replacing them needs no cache flush.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Request, Session};
use serde_json::{json, Value};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

fn session() -> Session {
    Session::open_hc_xml(TOY_XML, EngineConfig::cli()).expect("the fixture loads")
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("w");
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

fn lists(session: &Session, accepted: &[&str], ignored: &[&str]) -> Value {
    ask(
        session,
        "wordLists",
        json!({"document": {
            "format": "pangloss-word-lists/v1",
            "language": "xx",
            "accepted": accepted,
            "ignored": ignored,
        }}),
    )
}

fn check(session: &Session, word: &str) -> Value {
    let answer = ask(session, "check", json!({"checks": [{"word": word}]}));
    answer["results"][0].clone()
}

#[test]
fn an_accepted_word_passes_and_an_ignored_one_is_silenced_with_the_list_as_source() {
    let session = session();
    assert_ne!(check(&session, "zzqx")["status"], "accepted");
    assert_ne!(check(&session, "qqzz")["status"], "accepted");

    let answer = lists(&session, &["zzqx"], &["qqzz"]);
    assert_eq!(answer["type"], "result", "{answer}");
    assert_eq!(answer["language"], "xx");
    assert_eq!(answer["accepted"], 1);
    assert_eq!(answer["ignored"], 1);
    assert_eq!(answer["changed"], true);
    assert_eq!(answer["sourceSha256"].as_str().unwrap().len(), 64);

    let accepted = check(&session, "zzqx");
    assert_eq!(accepted["status"], "accepted", "{accepted}");
    assert_eq!(accepted["source"], "wordlist");
    let ignored = check(&session, "qqzz");
    assert_eq!(ignored["status"], "ignored", "{ignored}");
    assert_eq!(ignored["source"], "wordlist");
    // A capitalised form is covered by the lowercase entry under the default policy.
    assert_eq!(check(&session, "Zzqx")["status"], "accepted");
}

#[test]
fn an_identical_replacement_changes_nothing_and_an_empty_one_clears() {
    let session = session();
    assert_eq!(lists(&session, &["zzqx"], &[])["changed"], true);
    assert_eq!(lists(&session, &["zzqx"], &[])["changed"], false);
    let cleared = lists(&session, &[], &[]);
    assert_eq!(cleared["changed"], true, "{cleared}");
    assert_ne!(check(&session, "zzqx")["status"], "accepted");
    assert_eq!(lists(&session, &[], &[])["changed"], false);
}

#[test]
fn a_list_word_the_grammar_would_accept_stays_accepted_from_the_grammar() {
    let session = session();
    let word = "pani";
    let before = check(&session, word);
    lists(&session, &["zzqx"], &[]);
    assert_eq!(check(&session, word)["source"], before["source"]);
}

#[test]
fn suggest_answers_accepted_and_ignored_with_nothing_offered() {
    let session = session();
    lists(&session, &["zzqx"], &["qqzz"]);
    for (word, status) in [("zzqx", "accepted"), ("qqzz", "ignored")] {
        let answer = ask(&session, "suggest", json!({"word": word}));
        let group = &answer["results"][0];
        assert_eq!(group["status"], status, "{answer}");
        assert_eq!(group["source"], "wordlist");
        assert_eq!(group["suggestions"], json!([]));
    }
}

#[test]
fn a_hostile_document_is_refused_and_leaves_the_lists_as_they_were() {
    let session = session();
    lists(&session, &["zzqx"], &[]);
    let both = lists(&session, &["same"], &["same"]);
    assert_eq!(both["type"], "error", "{both}");
    assert_eq!(both["code"], "bad_request");
    let wrong = ask(
        &session,
        "wordLists",
        json!({"document": {"format": "other/v9", "language": "xx", "accepted": [], "ignored": []}}),
    );
    assert_eq!(wrong["code"], "bad_request", "{wrong}");
    let neither = ask(&session, "wordLists", json!({}));
    assert_eq!(neither["code"], "bad_request");
    let missing = ask(
        &session,
        "wordLists",
        json!({"path": "/nonexistent/word-lists.json"}),
    );
    assert_eq!(missing["reason"], "unreadable", "{missing}");
    assert_eq!(check(&session, "zzqx")["status"], "accepted");
}

#[test]
fn the_ready_record_lists_the_op() {
    let session = session();
    assert!(session
        .ready()
        .capabilities
        .iter()
        .any(|c| c == "wordLists"));
}

fn ask_marked(
    session: &Session,
    marks: &pg_service::SpellingMarks,
    op: &str,
    fields: Value,
) -> Value {
    let mut line = fields;
    line["id"] = json!("m");
    line["op"] = json!(op);
    let response = pg_service::handle(
        session,
        Request::from_value(line).expect("a valid request"),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: Some(marks),
        },
    );
    serde_json::to_value(response).unwrap()
}

/// Every conflict pair of the precedence, with real FieldWorks marks loaded, asked through `check` and `suggest`.
#[test]
fn each_conflict_pair_of_the_precedence_is_decided_as_the_design_says() {
    use pg_service::SpellingMark::{Approved, Rejected};
    let session = session();
    let marks = pg_service::SpellingMarks::bind(
        &session,
        vec![pg_service::MarksDocument::from_marks(
            "xx",
            None,
            [
                ("wrongacc", Rejected),
                ("rightacc", Approved),
                ("wrongign", Rejected),
                ("rightign", Approved),
            ],
        )],
    )
    .expect("the language has a source");
    let answer = lists(
        &session,
        &["wrongacc", "rightacc", "Mixedcase"],
        &["wrongign", "rightign", "mixedcase"],
    );
    assert_eq!(answer["type"], "result", "{answer}");
    // (word, status, source)
    let expected = [
        // FieldWorks incorrect beats the user's accepted.
        ("wrongacc", "misspelled", "fieldworks"),
        // The two agree; the FieldWorks mark is the one named.
        ("rightacc", "accepted", "fieldworks"),
        // The user's ignored beats FieldWorks incorrect and FieldWorks correct.
        ("wrongign", "ignored", "wordlist"),
        ("rightign", "ignored", "wordlist"),
        // The written form accepted, the lowercase form ignored: ignored wins.
        ("Mixedcase", "ignored", "wordlist"),
    ];
    for (word, status, source) in expected {
        let checked = ask_marked(
            &session,
            &marks,
            "check",
            json!({"checks": [{"word": word}]}),
        );
        assert_eq!(checked["results"][0]["status"], status, "{word}: {checked}");
        assert_eq!(checked["results"][0]["source"], source, "{word}: {checked}");
        let suggested = ask_marked(&session, &marks, "suggest", json!({"word": word}));
        let group = &suggested["results"][0];
        if status == "misspelled" {
            assert_ne!(group["status"], "accepted", "{word}: {suggested}");
            assert_ne!(group["status"], "ignored", "{word}: {suggested}");
        } else {
            assert_eq!(group["status"], status, "{word}: {suggested}");
            assert_eq!(group["source"], source, "{word}: {suggested}");
            assert_eq!(group["suggestions"], json!([]), "{word}: {suggested}");
        }
    }
}

#[test]
fn replacing_a_list_changes_a_cached_suggest_answer() {
    let session = session();
    let status =
        |s: &Session| ask(s, "suggest", json!({"word": "zzqx"}))["results"][0]["status"].clone();
    let before = status(&session);
    assert_ne!(before, "accepted");
    // The answer is now cached; a changed list is a different key.
    assert_eq!(status(&session), before);
    lists(&session, &["zzqx"], &[]);
    assert_eq!(status(&session), "accepted");
    lists(&session, &[], &["zzqx"]);
    assert_eq!(status(&session), "ignored");
    lists(&session, &[], &[]);
    assert_eq!(status(&session), before);
}

#[test]
fn an_ignored_word_is_never_offered_as_a_suggestion() {
    let session = session();
    let offered = |s: &Session| -> Vec<String> {
        ask(s, "suggest", json!({"word": "milo"}))["results"][0]["suggestions"]
            .as_array()
            .expect("suggestions")
            .iter()
            .map(|x| x["word"].as_str().unwrap().to_string())
            .collect()
    };
    assert!(
        offered(&session).contains(&"milu".to_string()),
        "{:?}",
        offered(&session)
    );
    lists(&session, &[], &["milu"]);
    assert!(!offered(&session).contains(&"milu".to_string()));
}
