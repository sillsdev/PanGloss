//! Casing follows the grammar's language (#1824), and a suggestion keeps the typed word's capitals (#1825).

use pg_parse::EngineConfig;
use pg_service::rich_trace::TraceMetadata;
use pg_service::{
    CallCtx, CancelToken, GrammarSource, LoadReport, MarksDocument, Request, Session, SpellingMarks,
};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("data/casing.xml");

fn session(tag: &str) -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    let metadata = TraceMetadata {
        vernacular_writing_systems: vec![tag.to_string()],
        ..TraceMetadata::default()
    };
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ef".repeat(32),
            writing_system_digest: Some("cd".repeat(32)),
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata,
            ..LoadReport::default()
        },
    )
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    ask_marked(session, None, op, fields)
}

fn ask_marked(session: &Session, marks: Option<&SpellingMarks>, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("c");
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

fn status(session: &Session, word: &str) -> String {
    let answer = ask(session, "check", json!({"checks": [{"word": word}]}));
    answer["results"][0]["status"]
        .as_str()
        .unwrap_or_else(|| panic!("no status: {answer}"))
        .to_string()
}

#[test]
fn a_turkish_grammar_checks_capital_i_by_the_turkish_rule_without_a_text_policy() {
    for tag in ["tr", "az-Latn"] {
        let session = session(tag);
        assert_eq!(status(&session, "\u{130}mko"), "accepted", "{tag}");
        assert_eq!(status(&session, "Irmo"), "accepted", "{tag}");
        assert_ne!(status(&session, "Imko"), "accepted", "{tag}");
        assert_ne!(status(&session, "Imbakor"), "accepted", "{tag}");
    }
}

#[test]
fn another_language_keeps_the_unicode_casing_rule() {
    let session = session("qaa");
    assert_eq!(status(&session, "Imko"), "accepted");
    assert_eq!(status(&session, "Imbakor"), "accepted");
    assert_ne!(status(&session, "\u{130}mko"), "accepted");
}

fn suggestions(session: &Session, word: &str) -> Vec<String> {
    let answer = ask(
        session,
        "suggest",
        json!({"word": word, "maxEdits": 1, "timeoutMs": 10000}),
    );
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| s["word"].as_str().unwrap().to_string())
        .collect()
}

#[track_caller]
fn offers(tag: &str, typo: &str, intended: &str) {
    let got = suggestions(&session(tag), typo);
    assert!(
        got.iter().any(|w| w.replace("i\u{307}", "i") == intended),
        "{tag}: {typo:?} should offer {intended:?}, got {got:?}"
    );
}

#[test]
fn a_turkish_word_with_a_dotted_capital_gets_the_suggestions_of_its_lowercase() {
    offers("tr", "\u{130}mbkor", "\u{130}mbakor");
    offers("tr", "imbkor", "imbakor");
}

#[test]
fn an_undotted_capital_is_also_read_as_a_dotted_one_typed_on_another_keyboard() {
    offers("tr", "Imbkor", "\u{130}mbakor");
    offers("tr", "Imbakor", "\u{130}mbakor");
    offers("tr", "Imko", "\u{130}mko");
    offers("tr", "Irmoo", "Irmo");
}

#[test]
fn a_text_policy_s_turkish_casing_reaches_suggest_and_is_not_answered_from_the_cache() {
    let session = session("qaa");
    assert!(suggestions(&session, "Imbakor").is_empty());
    let answer = ask(
        &session,
        "textPolicy",
        json!({"document": "format = \"pangloss-text-policy/v1\"\n[normalization]\ncase_locale = \"tr\"\n"}),
    );
    assert_eq!(answer["type"], "result", "{answer}");
    offers_in(&session, "Imbakor", "\u{130}mbakor");
}

#[track_caller]
fn offers_in(session: &Session, typo: &str, intended: &str) {
    let got = suggestions(session, typo);
    assert!(got.iter().any(|w| w == intended), "{typo:?}: {got:?}");
}

#[test]
fn a_capitalised_word_gets_capitalised_suggestions_and_an_all_capitals_one_all_capitals() {
    let turkish = session("tr");
    let session = session("qaa");
    assert_eq!(suggestions(&session, "zonac")[..2], ["zonad", "zonat"]);
    assert_eq!(suggestions(&session, "Zonac")[..2], ["Zonad", "Zonat"]);
    assert_eq!(suggestions(&session, "ZONAC")[..2], ["ZONAD", "ZONAT"]);
    assert_eq!(
        suggestions(&session, "zOnac"),
        suggestions(&session, "zonac")
    );
    assert_eq!(suggestions(&turkish, "\u{130}MBKOR")[0], "\u{130}MBAKOR");
    assert_eq!(suggestions(&turkish, "IRMOO")[0], "IRMO");
}

#[test]
fn a_suggestion_with_its_own_capitals_keeps_them_and_two_that_become_one_are_merged() {
    let session = session("qaa");
    let update = ask(
        &session,
        "wordLists",
        json!({"document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"qaa\"\naccepted = [\"zoNax\", \"Zonad\"]\nignored = []\n"}),
    );
    assert_eq!(update["type"], "result", "{update}");
    let title = suggestions(&session, "Zonac");
    assert!(title.contains(&"zoNax".to_string()), "{title:?}");
    assert_eq!(
        title.iter().filter(|w| *w == "Zonad").count(),
        1,
        "{title:?}"
    );
}

#[test]
fn a_capitalised_form_a_person_rejected_is_not_offered() {
    let marks = MarksDocument::from_json(
        r#"{"format":"pangloss-spelling-marks/v1","language":"qaa","correct":[],"incorrect":["Zonad"]}"#,
    )
    .expect("marks document");
    let session = session("qaa");
    let marks = SpellingMarks::bind(&session, vec![marks]).expect("marks bind");
    let answer = ask_marked(
        &session,
        Some(&marks),
        "suggest",
        json!({"word": "Zonac", "maxEdits": 1, "timeoutMs": 10000}),
    );
    let offered: Vec<&str> = answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .filter_map(|s| s["word"].as_str())
        .collect();
    assert!(offered.contains(&"Zonat"), "{offered:?}");
    assert!(!offered.contains(&"Zonad"), "{offered:?}");
}

#[test]
fn a_lexicon_search_folds_the_forms_by_the_language_s_casing() {
    let session = session("tr");
    for (query, form) in [("IRMO", "\u{131}rmo"), ("\u{130}MKO", "imko")] {
        let answer = ask(&session, "lexiconSearch", json!({"query": query}));
        let first = &answer["rows"][0];
        assert_eq!(first["form"], form, "{answer}");
        assert_ne!(first["matchKind"], "fuzzy", "{answer}");
    }
}

#[test]
fn corpus_counts_and_stems_lowercase_a_word_by_the_language_s_casing() {
    let session = session("tr");
    let texts = ["\u{130}mko Irmo".as_bytes()];
    let counted =
        serde_json::to_value(pg_service::morpheme_stats::count_texts(&session, texts, 1).unwrap())
            .unwrap();
    assert_eq!(counted["totals"]["parsedTypes"], 2, "{counted}");
    let stems = |word: &str| {
        let mut answer = ask(&session, "stems", json!({"words": [word]}));
        assert_eq!(answer["type"], "result", "{answer}");
        answer["results"][0]["stems"].take()
    };
    assert_eq!(stems("\u{130}mbakoran"), stems("imbakoran"));
}

#[test]
fn a_circumflexed_capital_i_is_the_capital_of_the_circumflexed_dotted_i() {
    use unicode_normalization::UnicodeNormalization;
    let session = session("tr");
    let nfc = |s: &str| s.nfc().collect::<String>();
    // (typed, what suggest gives for it with its last letter but one dropped)
    for word in [
        "RESM\u{ce}",
        "Resm\u{ee}",
        "\u{ce}man",
        "\u{ce}MAN",
        "M\u{130}LL\u{ce}",
        "Mill\u{ee}",
    ] {
        for typed in [nfc(word), word.nfd().collect()] {
            let answer = ask(
                &session,
                "check",
                json!({"checks": [{"word": typed}], "casePolicy": "written-then-lower"}),
            );
            assert_eq!(
                answer["results"][0]["status"], "accepted",
                "{typed:?} {answer}"
            );
        }
    }
    for (typo, intended) in [
        ("RESN\u{ce}", "RESM\u{ce}"),
        ("Resn\u{ee}", "Resm\u{ee}"),
        ("\u{ce}nan", "\u{ce}man"),
        ("\u{ce}NAN", "\u{ce}MAN"),
        ("M\u{130}LN\u{ce}", "M\u{130}LL\u{ce}"),
        ("Miln\u{ee}", "Mill\u{ee}"),
    ] {
        for typed in [nfc(typo), typo.nfd().collect()] {
            let got: Vec<String> = suggestions(&session, &typed)
                .iter()
                .map(|w| nfc(w))
                .collect();
            assert!(got.contains(&nfc(intended)), "{typed:?} got {got:?}");
        }
    }
    // Typed lowercase, the capital the search tries is the circumflexed one.
    assert!(suggestions(&session, "i\u{302}man").is_empty());
}

#[test]
fn a_text_policy_that_turns_turkish_casing_off_is_not_answered_from_the_cache() {
    let session = session("tr");
    let status = || {
        let answer = ask(
            &session,
            "suggest",
            json!({"word": "Imko", "maxEdits": 1, "timeoutMs": 10000}),
        );
        answer["results"][0]["status"].clone()
    };
    assert_eq!(status(), "suggestions");
    let update = ask(
        &session,
        "textPolicy",
        json!({"document": "format = \"pangloss-text-policy/v1\"\n[normalization]\ncase_locale = \"en\"\n"}),
    );
    assert_eq!(update["type"], "result", "{update}");
    assert_eq!(status(), "accepted");
}
