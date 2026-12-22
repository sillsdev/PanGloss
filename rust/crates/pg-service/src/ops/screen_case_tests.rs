//! `screen` with a `casePolicy` against `check` under the same policy (#1526).

use std::sync::Arc;

use pg_conformance_fixtures::{discover_scoped, ConformanceScope};
use pg_lexicon::AddRequest;
use pg_parse::EngineConfig;
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::screen::{ANSWERED, QUERY_RUNS};
use crate::{CallCtx, CancelToken, GrammarSource, LoadReport, Session};

/// Roots `kat` over the letters `a`, `t`, `k`: a capital does not segment, so only the lowercase form can answer it.
const ROOTS: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

fn session_of(grammar: pg_grammar::model::Grammar) -> Session {
    Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_guess(Some(false)),
        LoadReport::default(),
    )
}

fn roots() -> Session {
    session_of(pg_grammar::load(ROOTS).expect("fixture grammar loads"))
}

fn line(session: &Session, request: &Value) -> String {
    let cancel = CancelToken::new();
    let response = crate::handle_line(
        session,
        &request.to_string(),
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    serde_json::to_string(&response).expect("a response serializes")
}

fn ask(session: &Session, request: Value) -> Value {
    let answer: Value = serde_json::from_str(&line(session, &request)).unwrap();
    assert_eq!(answer["type"], "result", "{request}: {answer}");
    answer
}

fn set_policy(session: &Session, body: &str) {
    ask(
        session,
        json!({"op": "textPolicy", "id": "p", "document": format!("format = \"pangloss-text-policy/v1\"\n{body}")}),
    );
}

/// How many wordforms the screen was asked about while answering `request`.
fn screened(session: &Session, request: Value) -> usize {
    ANSWERED.with(|count| count.set(0));
    ask(session, request);
    ANSWERED.with(std::cell::Cell::get)
}

fn screen(words: &[&str]) -> Value {
    json!({"op": "screen", "id": "s", "words": words})
}

fn screen_as(words: &[&str], policy: &str) -> Value {
    json!({"op": "screen", "id": "s", "words": words, "casePolicy": policy})
}

#[test]
fn without_a_case_policy_the_answer_is_what_it_was() {
    let session = roots();
    set_policy(&session, "[non_word_rules]\ndigit_mixed = true\n");
    let answer = ask(&session, screen(&["kat", "Kat", "123"]));
    assert_eq!(answer["counts"], json!({"yes": 1, "no": 2, "undecided": 0}));
    assert_eq!(
        answer["rows"],
        json!([
            {"type": "screen-row", "index": 0, "wordform": "kat", "outcome": "yes"},
            {"type": "screen-row", "index": 1, "wordform": "Kat", "outcome": "no", "reason": "shape.invalid", "unsegmentableAt": {"charIndex": 0, "offset": 0}},
            {"type": "screen-row", "index": 2, "wordform": "123", "outcome": "no", "reason": "shape.invalid", "unsegmentableAt": {"charIndex": 0, "offset": 0}},
        ])
    );
}

#[test]
fn a_case_policy_answers_a_capitalised_word_and_a_non_word_as_check_does() {
    let session = roots();
    let answer = ask(
        &session,
        screen_as(&["Kat", "123", "kat", "Tak"], "written-then-lower"),
    );
    assert_eq!(
        answer["counts"],
        json!({"yes": 2, "no": 1, "undecided": 0, "ignored": 1})
    );
    assert_eq!(
        answer["rows"],
        json!([
            {"type": "screen-row", "index": 0, "wordform": "Kat", "outcome": "yes", "form": "lowercase"},
            {"type": "screen-row", "index": 1, "wordform": "123", "outcome": "ignored", "ruleId": "policy.no-letter"},
            {"type": "screen-row", "index": 2, "wordform": "kat", "outcome": "yes", "form": "written"},
            {"type": "screen-row", "index": 3, "wordform": "Tak", "outcome": "no"},
        ])
    );
    let exact = ask(&session, screen_as(&["Kat"], "exact"));
    assert_eq!(exact["rows"][0]["outcome"], "no", "{exact}");
}

#[test]
fn a_query_match_on_the_lowercase_form_counts_and_says_so() {
    let session = roots();
    let mut request = screen_as(&["Kat", "kat", "Tak", "123"], "written-then-lower");
    request["queries"] = json!([{"name": "q", "objects": [{"kind": "root", "id": "le1"}]}]);
    let answer = ask(&session, request);
    let rows = answer["rows"].as_array().unwrap();
    assert_eq!(rows[0]["affected"], "maybe", "{answer}");
    assert_eq!(rows[0]["uses"], json!(["q"]));
    assert_eq!(rows[0]["form"], "lowercase");
    assert_eq!(rows[1]["form"], "written");
    assert_eq!(rows[2]["affected"], "no");
    assert!(rows[2].get("form").is_none(), "{answer}");
    assert_eq!(rows[3]["affected"], "ignored");
    assert_eq!(
        answer["queries"]["q"]["counts"],
        json!({"maybe": 2, "no": 1, "undecided": 0})
    );
}

#[test]
fn each_form_is_screened_once_and_a_lowercase_word_has_one_form() {
    let session = roots();
    let words = ["kat", "Kat", "tak", "123"];
    assert_eq!(screened(&session, screen(&words)), 4);
    // `Kat` has two forms; `kat` and `tak` one; the non-word is not asked.
    assert_eq!(
        screened(&session, screen_as(&words, "written-then-lower")),
        4
    );
    assert_eq!(screened(&session, screen_as(&words, "exact")), 3);
    assert_eq!(
        screened(&session, screen_as(&["kat"], "written-then-lower")),
        1
    );
}

#[test]
fn the_query_layers_are_built_once_for_both_forms() {
    let session = roots();
    let mut request = screen_as(&["Kat", "kat", "Tak"], "written-then-lower");
    request["queries"] = json!([{"name": "q", "objects": [{"kind": "root", "id": "le1"}]}]);
    QUERY_RUNS.with(|count| count.set(0));
    ask(&session, request);
    assert_eq!(QUERY_RUNS.with(std::cell::Cell::get), 1);
}

fn indexes(answer: &Value) -> Vec<u64> {
    let rows = answer["rows"].as_array().unwrap();
    rows.iter()
        .map(|row| row["index"].as_u64().unwrap())
        .collect()
}

#[test]
fn a_bounded_run_finishes_the_first_word_and_never_half_answers_a_later_one() {
    let session = roots();
    let mut request = screen_as(&["Kat", "kat"], "written-then-lower");
    request["maxWork"] = json!(1);
    request["queries"] = json!([{"name": "q", "objects": [{"kind": "root", "id": "le1"}]}]);
    let answer = ask(&session, request);
    assert_eq!(answer["stopReason"], "work_limit", "{answer}");
    assert_eq!(indexes(&answer), [0], "{answer}");
    assert_eq!(answer["rows"][0]["outcome"], "yes", "{answer}");
    assert_eq!(
        answer["queries"]["q"]["counts"],
        json!({"maybe": 1, "no": 0, "undecided": 0}),
        "{answer}"
    );
    let mut request = screen_as(&["kat", "123", "Kat", "123"], "written-then-lower");
    request["maxWork"] = json!(1);
    let answer = ask(&session, request);
    assert_eq!(indexes(&answer), [0, 1], "{answer}");
}

fn add_stem(session: &Session, stem: &str) -> bool {
    let Ok(lexicon) = session.lexicon() else {
        return false;
    };
    let catalog = lexicon.catalog();
    catalog.signatures().iter().any(|signature| {
        lexicon
            .add(AddRequest {
                stem: stem.into(),
                gloss: String::new(),
                signatures: vec![signature.id.clone()],
                expected_revision: None,
            })
            .is_ok()
    })
}

#[test]
fn with_added_stems_a_case_policy_answers_undecided_instead_of_no() {
    let session = roots();
    assert!(add_stem(&session, "tak"));
    let checked = ask(
        &session,
        json!({"op": "check", "id": "k", "checks": [{"word": "Tak"}]}),
    );
    assert_eq!(checked["results"][0]["status"], "accepted", "{checked}");
    let mut request = screen_as(&["Tak", "Kat", "kkk"], "written-then-lower");
    request["queries"] = json!([{"name": "q", "objects": [{"kind": "root", "id": "le1"}]}]);
    let answer = ask(&session, request);
    assert_eq!(
        answer["counts"],
        json!({"yes": 1, "no": 0, "undecided": 2}),
        "{answer}"
    );
    for row in [0, 2] {
        let row = &answer["rows"][row];
        assert_eq!(row["outcome"], "undecided", "{answer}");
        assert_eq!(row["reason"], "lexicon.supplied-roots");
        assert_eq!(row["affected"], "undecided");
        assert_eq!(row["queryReasons"]["q"], "lexicon.supplied-roots");
        assert!(row.get("unsegmentableAt").is_none(), "{answer}");
    }
    assert_eq!(answer["rows"][1]["affected"], "maybe", "{answer}");
    assert_eq!(
        answer["queries"]["q"]["counts"],
        json!({"maybe": 1, "no": 0, "undecided": 2})
    );
    // Without a case policy the added stem changes nothing.
    let plain = ask(&session, screen(&["tak"]));
    assert_eq!(plain["rows"][0]["outcome"], "no", "{plain}");
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn screen_as_all(words: &[String]) -> Value {
    json!({"op": "screen", "id": "s", "words": words, "casePolicy": "written-then-lower"})
}

/// No public conformance grammar has a word `check` accepts and `screen` rules out under the same policy.
fn sweep(part: usize) {
    const POLICIES: [(&str, &str); 4] = [
        ("", "written-then-lower"),
        ("", "exact"),
        (
            "[normalization]\ncase_policy = \"title-case\"\ncase_locale = \"tr\"\n",
            "written-then-lower",
        ),
        (
            "[non_word_rules]\nall_caps = true\ndigit_mixed = true\n",
            "written-then-lower",
        ),
    ];
    let mut grammars = 0;
    let mut accepted = 0;
    let mut rescued = 0;
    let mut plain_no = 0;
    let (mut stemmed, mut by_stem) = (0, 0);
    let fixtures = discover_scoped(ConformanceScope::All);
    for fixture in fixtures.into_iter().skip(part).step_by(PARTS) {
        let yaml = fixture.load_words_yaml();
        if yaml.expect_crash || yaml.budget_ms.is_some() {
            continue;
        }
        let session = session_of(fixture.load_grammar_with_settings(&yaml.morpher));
        let mut words: Vec<String> = Vec::new();
        for entry in &yaml.words {
            let word = entry.word.clone();
            if word.trim().is_empty() {
                continue;
            }
            let decomposed: String = capitalised(&word).nfd().collect();
            for form in [capitalised(&word), word.to_uppercase(), decomposed, word] {
                if !words.contains(&form) {
                    words.push(form);
                }
            }
        }
        words.push("123".to_string());
        grammars += 1;
        let plain = ask(&session, json!({"op": "screen", "id": "s", "words": words}));
        for (document, policy) in POLICIES {
            ask(
                &session,
                json!({"op": "textPolicy", "id": "c", "mode": "clear"}),
            );
            if !document.is_empty() {
                set_policy(&session, document);
            }
            let checks: Vec<Value> = words.iter().map(|w| json!({"word": w})).collect();
            let checked = ask(
                &session,
                json!({"op": "check", "id": "k", "checks": checks, "casePolicy": policy}),
            );
            let screened = ask(
                &session,
                json!({"op": "screen", "id": "s", "words": words, "casePolicy": policy}),
            );
            let rows = screened["rows"].as_array().unwrap();
            assert_eq!(rows.len(), words.len(), "{}: {screened}", fixture.label());
            for (((word, check), row), plain) in words
                .iter()
                .zip(checked["results"].as_array().unwrap())
                .zip(rows)
                .zip(plain["rows"].as_array().unwrap())
            {
                let at = format!(
                    "{} {policy} {document:?} {word:?}: check {check}, screen {row}",
                    fixture.label()
                );
                assert_eq!(row["wordform"], **word, "{at}");
                assert_eq!(
                    row["outcome"] == "ignored",
                    check["status"] == "ignored" && check["source"] == "policy",
                    "{at}"
                );
                if check["status"] == "accepted" {
                    accepted += 1;
                    rescued += usize::from(check["form"] == "lowercase");
                    plain_no += usize::from(plain["outcome"] == "no");
                    assert!(
                        row["outcome"] == "yes" || row["outcome"] == "undecided",
                        "{at}"
                    );
                }
            }
        }
        // Once more with a word the grammar rejects added as a stem.
        ask(
            &session,
            json!({"op": "textPolicy", "id": "c", "mode": "clear"}),
        );
        let checks: Vec<Value> = words.iter().map(|w| json!({"word": w})).collect();
        let check = json!({"op": "check", "id": "k", "checks": checks});
        let before = ask(&session, check.clone());
        let rejected = words
            .iter()
            .zip(before["results"].as_array().unwrap())
            .filter(|(_, result)| result["status"] == "misspelled");
        if !rejected
            .map(|(word, _)| word)
            .any(|w| add_stem(&session, w))
        {
            continue;
        }
        stemmed += 1;
        let checked = ask(&session, check);
        let screened = ask(&session, screen_as_all(&words));
        assert_eq!(
            screened["counts"]["no"],
            0,
            "{}: {screened}",
            fixture.label()
        );
        for (check, was) in checked["results"]
            .as_array()
            .unwrap()
            .iter()
            .zip(before["results"].as_array().unwrap())
        {
            by_stem += usize::from(check["status"] == "accepted" && was["status"] != "accepted");
        }
    }
    // `plain_no` is what the screen without a policy would have ruled out although `check` accepts it.
    println!("part {part}: {grammars} grammars, {accepted} accepted checks, {rescued} on the lowercase form, {plain_no} ruled out without a policy, {stemmed} grammars given a stem, {by_stem} checks accepted through it");
    assert!(grammars > 0 && accepted > 0 && rescued > 0 && plain_no > 0 && by_stem > 0);
}

/// The fixtures are dealt round into this many tests, so no one of them nears nextest's kill.
const PARTS: usize = 6;

macro_rules! parts {
    ($($name:ident $part:literal),*) => {$(
        #[test]
        fn $name() {
            sweep($part);
        }
    )*};
}

parts!(
    screen_keeps_what_check_accepts_0 0,
    screen_keeps_what_check_accepts_1 1,
    screen_keeps_what_check_accepts_2 2,
    screen_keeps_what_check_accepts_3 3,
    screen_keeps_what_check_accepts_4 4,
    screen_keeps_what_check_accepts_5 5
);
