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
    assert_eq!(check(&session, "zzqx")["status"], "misspelled");
    assert_eq!(check(&session, "qqzz")["status"], "misspelled");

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
    assert_eq!(check(&session, "zzqx")["status"], "misspelled");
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
        let group = &answer["groups"][0];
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
    assert_eq!(both["error"]["code"], "bad_request");
    let wrong = ask(
        &session,
        "wordLists",
        json!({"document": {"format": "other/v9", "language": "xx", "accepted": [], "ignored": []}}),
    );
    assert_eq!(wrong["error"]["code"], "bad_request", "{wrong}");
    let neither = ask(&session, "wordLists", json!({}));
    assert_eq!(neither["error"]["code"], "bad_request");
    let missing = ask(
        &session,
        "wordLists",
        json!({"path": "/nonexistent/word-lists.json"}),
    );
    assert_eq!(missing["error"]["reason"], "unreadable", "{missing}");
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
