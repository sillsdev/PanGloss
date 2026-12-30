//! One grammar plus Hunspell packs in one session: one source per language, `source` on every answer, no poisoning.

use pg_analyzer::{DictionaryIdentity, DictionaryPack};
use pg_parse::EngineConfig;
use pg_service::rich_trace::TraceMetadata;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("../../pg-parse/tests/data/trace-family.xml");
const XX_AFF: &str = include_str!("data/dict/xx.aff");
const XX_DIC: &str = include_str!("data/dict/xx.dic");
const YY_DIC: &str = include_str!("data/dict/yy.dic");

fn pack(language: &str, dic: &str) -> DictionaryPack {
    pack_with_sha(language, dic, &"ab".repeat(32))
}

fn pack_with_sha(language: &str, dic: &str, sha: &str) -> DictionaryPack {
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
    .expect("the fixture pack loads")
}

fn open(vernacular: &[&str]) -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport {
            metadata: TraceMetadata {
                vernacular_writing_systems: vernacular.iter().map(|t| (*t).to_string()).collect(),
                ..TraceMetadata::default()
            },
            ..LoadReport::default()
        },
    )
}

fn ask_with(session: &Session, token: &CancelToken, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("c");
    line["op"] = json!("check");
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: token,
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn ask(session: &Session, fields: Value) -> Value {
    ask_with(session, &CancelToken::new(), fields)
}

#[test]
fn a_second_source_for_a_language_is_refused_naming_the_language() {
    // The grammar checks `qaa`: a pack for it is a second source, whatever the case of the tag.
    let refused = open(&["qaa"])
        .with_dictionaries(vec![pack("QAA", XX_DIC)])
        .err()
        .expect("a pack for the grammar's language is refused");
    let refused = serde_json::to_value(pg_service::Response::Error(refused)).unwrap();
    assert_eq!(refused["code"], "bad_request");
    assert_eq!(refused["language"], "QAA");
    assert!(refused["message"].as_str().unwrap().contains("QAA"));
    // Two packs for one language.
    let refused = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC), pack("XX", YY_DIC)])
        .err()
        .expect("a second pack for a language is refused");
    assert_eq!(refused.fields["language"], "XX");
    // Different languages are fine, and the session lists them in load order.
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC), pack("yy", YY_DIC)])
        .expect("two languages, two sources");
    let ready = serde_json::to_value(session.ready()).unwrap();
    assert_eq!(ready["dictionaries"][0]["language"], "xx");
    assert_eq!(ready["dictionaries"][0]["licence"], "CC0-1.0");
    assert_eq!(ready["dictionaries"][1]["language"], "yy");
    assert!(ready["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("dictionaries")));
}

#[test]
fn a_session_with_no_pack_says_nothing_new_in_ready() {
    let ready = serde_json::to_value(open(&[]).ready()).unwrap();
    assert!(ready.get("dictionaries").is_none(), "{ready}");
    assert!(!ready["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("dictionaries")));
}

#[test]
fn each_language_goes_to_its_one_source_and_the_answer_names_it() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let answer = ask(
        &session,
        json!({"checks": [
            {"word": "zzaqs", "languages": ["xx"]},
            {"word": "zzaqz", "languages": ["xx"]},
            {"word": "vem", "languages": ["qaa"]},
            {"word": "zzzz", "languages": ["qaa"]},
            {"word": "zzaqs", "languages": ["qaa"]},
            {"word": "vem", "languages": ["xx"]},
            {"word": "zzaqs", "languages": ["yy"]},
        ]}),
    );
    let rows: Vec<(String, Option<String>, Option<String>)> = answer["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["status"].as_str().unwrap().to_string(),
                r["language"].as_str().map(str::to_string),
                r["source"].as_str().map(str::to_string),
            )
        })
        .collect();
    let row = |status: &str, language: Option<&str>, source: Option<&str>| {
        (
            status.to_string(),
            language.map(str::to_string),
            source.map(str::to_string),
        )
    };
    assert_eq!(
        rows,
        [
            row("accepted", Some("xx"), Some("dictionary")),
            row("misspelled", Some("xx"), Some("dictionary")),
            row("accepted", Some("qaa"), Some("grammar")),
            row("misspelled", Some("qaa"), Some("grammar")),
            // `qaa` has no dictionary: the grammar alone answers, and its orthography cannot hold the word.
            row("incomplete", Some("qaa"), Some("grammar")),
            // `xx` has no grammar: a grammar word is not accepted for it either.
            row("misspelled", Some("xx"), Some("dictionary")),
            row("unknown-language", None, None),
        ],
        "{answer}"
    );
}

#[test]
fn the_order_and_any_accept_rule_hold_across_different_languages() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let answer = ask(
        &session,
        json!({"languages": ["qaa", "xx"], "checks": [
            {"word": "zzaqs"},
            {"word": "vem"},
            {"word": "zzaqs", "detectedLanguage": "xx"},
            {"word": "zzzz"},
        ]}),
    );
    let results = answer["results"].as_array().unwrap();
    assert_eq!(results[0]["language"], "xx", "{answer}");
    assert_eq!(results[0]["source"], "dictionary");
    assert_eq!(results[1]["language"], "qaa");
    assert_eq!(results[1]["source"], "grammar");
    assert_eq!(results[2]["language"], "xx");
    // Nothing accepts: the first language of the order is the one named.
    assert_eq!(results[3]["status"], "misspelled");
    assert_eq!(results[3]["language"], "qaa");
    assert_eq!(results[3]["source"], "grammar");
}

#[test]
fn other_script_is_the_grammars_judgement_even_when_a_dictionary_answers_first() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let answer = ask(
        &session,
        json!({"languages": ["xx", "qaa"], "checks": [{"word": "\u{3bb}\u{3bf}\u{3b3}\u{3bf}\u{3c2}"}]}),
    );
    let result = &answer["results"][0];
    assert_eq!(result["status"], "other-script", "{answer}");
    assert_eq!(result["language"], "qaa", "{answer}");
    assert_eq!(result["source"], "grammar", "{answer}");
}

#[test]
fn a_dictionary_takes_the_case_policy_and_the_grammar_with_no_writing_systems_keeps_every_other_tag(
) {
    let session = open(&[])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let answer = ask(
        &session,
        json!({"languages": ["xx"], "checks": [{"word": "Word"}, {"word": "WORD"}]}),
    );
    assert_eq!(answer["results"][0]["status"], "accepted", "{answer}");
    let exact = ask(
        &session,
        json!({"languages": ["xx"], "casePolicy": "exact", "checks": [{"word": "word"}, {"word": "wordz"}]}),
    );
    assert_eq!(exact["results"][0]["form"], "written", "{exact}");
    assert_eq!(exact["results"][1]["status"], "misspelled");
    // A tag the pack does not hold still reaches the grammar, which stands for any tag it is given.
    let other = ask(
        &session,
        json!({"languages": ["qaa"], "checks": [{"word": "vem"}]}),
    );
    assert_eq!(other["results"][0]["source"], "grammar", "{other}");
}

#[test]
fn a_cancelled_or_capped_grammar_parse_does_not_poison_the_session() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let words = json!({"languages": ["qaa", "xx"], "casePolicy": "exact", "checks": [
        {"word": "vem"}, {"word": "zzaqs"}, {"word": "zzzz"}
    ]});
    let reference = ask(&session, words.clone());
    let fresh_capped = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    // A cancel before the request runs: nothing is checked, and nothing is kept.
    let token = CancelToken::new();
    token.cancel();
    let cancelled = ask_with(&session, &token, words.clone());
    assert_eq!(cancelled["stopReason"], "cancelled", "{cancelled}");
    // A work cap the grammar cannot meet: the grammar words are incomplete, the dictionary word is still decided.
    let capped = ask(
        &fresh_capped,
        json!({"languages": ["qaa", "xx"], "casePolicy": "exact", "maxWork": 5, "checks": [
            {"word": "vem"}, {"word": "zzaqs"}, {"word": "zzzz"}
        ]}),
    );
    assert_eq!(capped["results"][0]["status"], "incomplete", "{capped}");
    assert_eq!(capped["results"][1]["status"], "accepted");
    assert_eq!(capped["results"][1]["source"], "dictionary");
    // The stopped verdict was not kept: the same session now finishes the word.
    let freed = ask(&fresh_capped, words.clone());
    assert_eq!(freed["results"][0]["status"], "accepted", "{freed}");
    // The session answers as it did before, from a warm cache and from a fresh one.
    assert_eq!(ask(&session, words.clone()), reference);
    let fresh = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    assert_eq!(ask(&fresh, words), reference);
}

#[test]
fn the_config_hash_changes_with_the_dictionary_set_and_only_then() {
    let none = open(&["qaa"]);
    let bare = none.config_hash().to_string();
    assert_eq!(open(&["qaa"]).config_hash(), bare);
    let one = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let two = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC), pack("yy", YY_DIC)])
        .unwrap();
    assert_ne!(one.config_hash(), bare);
    assert_ne!(two.config_hash(), one.config_hash());
    assert_ne!(two.config_hash(), bare);
    let again = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC), pack("yy", YY_DIC)])
        .unwrap();
    assert_eq!(again.config_hash(), two.config_hash());
    let ready = serde_json::to_value(two.ready()).unwrap();
    assert_eq!(ready["configHash"], two.config_hash());
}

#[test]
fn the_config_hash_ignores_flag_order_and_follows_each_packs_bytes() {
    let hash = |packs: Vec<DictionaryPack>| {
        open(&["qaa"])
            .with_dictionaries(packs)
            .unwrap()
            .config_hash()
            .to_string()
    };
    let (a, b) = ("a1".repeat(32), "b2".repeat(32));
    let forward = hash(vec![
        pack_with_sha("xx", XX_DIC, &a),
        pack_with_sha("yy", YY_DIC, &b),
    ]);
    let reversed = hash(vec![
        pack_with_sha("yy", YY_DIC, &b),
        pack_with_sha("xx", XX_DIC, &a),
    ]);
    assert_eq!(forward, reversed);
    let changed = hash(vec![
        pack_with_sha("xx", XX_DIC, &b),
        pack_with_sha("yy", YY_DIC, &b),
    ]);
    assert_ne!(forward, changed);
}

#[test]
fn suggest_for_a_language_nothing_holds_is_a_grammar_group_that_keeps_screen() {
    let session = open(&["qaa"]);
    let Ok(request) = Request::from_value(
        json!({"id": "s", "op": "suggest", "word": "vem", "languages": ["nope"]}),
    ) else {
        panic!("a suggest request");
    };
    let answer = serde_json::to_value(pg_service::handle(
        &session,
        request,
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    ))
    .unwrap();
    assert_eq!(
        answer["results"][0]["status"], "unknown-language",
        "{answer}"
    );
    assert_eq!(answer["results"][0]["source"], "grammar", "{answer}");
    assert!(answer.get("screen").is_some(), "{answer}");
    assert_eq!(
        answer["results"][0]["weights"]["language"], "default",
        "{answer}"
    );
    assert_eq!(
        answer["results"][0]["weights"]["sha"]
            .as_str()
            .map(str::len),
        Some(64),
        "{answer}"
    );
}

fn marks_for(
    session: &Session,
    language: &str,
    correct: &[&str],
    incorrect: &[&str],
) -> pg_service::SpellingMarks {
    let both = correct
        .iter()
        .map(|f| (*f, pg_service::SpellingMark::Approved))
        .chain(
            incorrect
                .iter()
                .map(|f| (*f, pg_service::SpellingMark::Rejected)),
        );
    let document = pg_service::MarksDocument::from_marks(language, None, both);
    pg_service::SpellingMarks::bind(session, vec![document]).expect("the language has a source")
}

fn ask_op(session: &Session, marks: &pg_service::SpellingMarks, fields: Value) -> Value {
    let request = Request::from_value(fields).expect("a valid request");
    let response = pg_service::handle(
        session,
        request,
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: Some(marks),
        },
    );
    serde_json::to_value(response).unwrap()
}

#[test]
fn marks_decide_a_dictionary_language_both_ways_and_name_fieldworks() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let marks = marks_for(&session, "xx", &["zzaqz"], &["zzaq"]);
    let answer = ask_op(
        &session,
        &marks,
        json!({"id": "c", "op": "check", "checks": [
            {"word": "zzaqz", "languages": ["xx"]},
            {"word": "zzaq", "languages": ["xx"]},
            {"word": "word", "languages": ["xx"]},
            {"word": "zzaqs", "languages": ["xx"]},
        ]}),
    );
    let rows: Vec<(&str, &str)> = answer["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["status"].as_str().unwrap(), r["source"].as_str().unwrap()))
        .collect();
    assert_eq!(
        rows,
        [
            ("accepted", "fieldworks"),
            ("misspelled", "fieldworks"),
            ("accepted", "dictionary"),
            ("accepted", "dictionary"),
        ],
        "{answer}"
    );
}

#[test]
fn marks_on_a_dictionary_language_steer_suggest() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let marks = marks_for(&session, "xx", &["zzaqz"], &["zzaq"]);
    let suggest = |word: &str| {
        ask_op(
            &session,
            &marks,
            json!({"id": "s", "op": "suggest", "word": word, "languages": ["xx"]}),
        )
    };
    let approved = suggest("zzaqz");
    assert_eq!(approved["results"][0]["status"], "accepted", "{approved}");
    assert_eq!(approved["results"][0]["source"], "fieldworks");
    // The pack accepts `zzaq`, a person rejected it: it gets corrections, and never itself.
    let rejected = suggest("zzaq");
    let group = &rejected["results"][0];
    assert_eq!(group["status"], "suggestions", "{rejected}");
    let words: Vec<&str> = group["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    assert!(!words.contains(&"zzaq"), "{words:?}");
    // The same pack with no marks calls `zzaq` correct.
    let plain = ask_op(
        &session,
        &pg_service::SpellingMarks::default(),
        json!({"id": "s", "op": "suggest", "word": "zzaq", "languages": ["xx"]}),
    );
    assert_eq!(plain["results"][0]["status"], "accepted", "{plain}");
}

#[test]
fn marks_are_no_part_of_the_identity_and_ready_lists_them() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let marks = marks_for(&session, "xx", &["zzaqz"], &["zzaq"]);
    let without = serde_json::to_value(session.ready()).unwrap();
    let with = serde_json::to_value(session.ready().with_spelling_marks(&marks)).unwrap();
    assert_eq!(without["grammarId"], with["grammarId"]);
    assert_eq!(without["configHash"], with["configHash"]);
    assert!(without.get("spellingMarks").is_none(), "{without}");
    assert!(with["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("spellingMarks")));
    let entry = &with["spellingMarks"][0];
    assert_eq!(entry["language"], "xx");
    assert_eq!(
        (entry["correct"].as_u64(), entry["incorrect"].as_u64()),
        (Some(1), Some(1))
    );
    assert_eq!(entry["sourceSha256"].as_str().unwrap().len(), 64);
    // The answers carry the same identity with and without marks.
    let id = |marks: &pg_service::SpellingMarks| {
        let answer = ask_op(
            &session,
            marks,
            json!({"id": "c", "op": "check", "checks": [{"word": "zzaq", "languages": ["xx"]}]}),
        );
        (answer["grammarId"].clone(), answer["configHash"].clone())
    };
    assert_eq!(id(&marks), id(&pg_service::SpellingMarks::default()));
}

#[test]
fn marks_for_a_language_with_no_source_are_refused_naming_it() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let document = pg_service::MarksDocument::from_marks("yy", None, []);
    let refused = pg_service::SpellingMarks::bind(&session, vec![document]).unwrap_err();
    assert_eq!(refused.fields["language"], "yy");
    // A grammar that checks `qaa` takes marks for `qaa`, and a dictionary takes marks for its own language only.
    let grammar_marks = pg_service::MarksDocument::from_marks("QAA", None, []);
    assert!(pg_service::SpellingMarks::bind(&session, vec![grammar_marks]).is_ok());
}

fn lists_for(session: &Session, accepted: &[&str]) {
    let answer = ask_op(
        session,
        &pg_service::SpellingMarks::default(),
        json!({"id": "l", "op": "wordLists", "document": pg_service::WordListsDocument::from_lists(
            "xx", accepted.iter().copied(), []
        ).unwrap().to_file_text()}),
    );
    assert_eq!(answer["type"], "result", "{answer}");
}

#[test]
fn a_dictionary_group_offers_vouched_edit_1_then_edit_2_words_before_the_pack_and_says_a_cut() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let suggest = |word: &str| {
        ask_op(
            &session,
            &pg_service::SpellingMarks::default(),
            json!({"id": "s", "op": "suggest", "word": word, "languages": ["xx"], "maxEdits": 2, "maxSuggestions": 20}),
        )
    };
    // wxyd: wxrd is one edit away, wqqd two; the pack's own words come after both.
    lists_for(&session, &["wqqd", "wxrd"]);
    let answer = suggest("wxyd");
    let group = &answer["results"][0];
    let words: Vec<&str> = group["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    assert_eq!(&words[..2], ["wxrd", "wqqd"], "{answer}");
    assert_eq!(group["suggestions"][0]["source"], "wordlist");
    assert!(
        !group["limits"].to_string().contains("word_list_scan_cut"),
        "{answer}"
    );
    // A list over the cap says so on the dictionary group too.
    let mut long: Vec<String> = (0..=20_000)
        .map(|i| {
            format!("{i:05}")
                .chars()
                .map(|d| (b'a' + d as u8 - b'0') as char)
                .collect()
        })
        .collect();
    long.push("wxrd".to_string());
    let refs: Vec<&str> = long.iter().map(String::as_str).collect();
    lists_for(&session, &refs);
    let answer = suggest("wxyd");
    let group = &answer["results"][0];
    assert!(
        group["limits"].to_string().contains("word_list_scan_cut"),
        "{answer}"
    );
    assert!(
        !group["suggestions"].to_string().contains("wxrd"),
        "{answer}"
    );
}

#[test]
fn dictionary_only_checks_report_other_script_when_all_tags_name_scripts() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![
            pack("en-Latn", XX_DIC),
            pack("ru-Cyrl", YY_DIC),
            pack("ja-Jpan", XX_DIC),
            pack("xx", XX_DIC),
        ])
        .unwrap();
    let answer = ask(
        &session,
        json!({"checks": [
            // Greek against Latin dictionary -> other-script with foreignLetters.
            {"word": "\u{3b1}\u{3b2}\u{3b3}\u{3b4}\u{3b5}", "languages": ["en-Latn"]},
            // Mixed Latin+Greek stays misspelled.
            {"word": "a\u{3bb}", "languages": ["en-Latn"]},
            // A bare tag takes its scripts from the pack's own words, which are Latin here.
            {"word": "\u{3b1}\u{3b2}\u{3b3}\u{3b4}\u{3b5}", "languages": ["xx"]},
            // Multi-dict check where all dicts have known scripts: Greek is outside {Latn, Cyrl}.
            {"word": "\u{3b1}\u{3b2}\u{3b3}", "languages": ["en-Latn", "ru-Cyrl"]},
            // Multi-dict check where Cyrillic matches one dict's script stays misspelled.
            {"word": "\u{431}\u{433}\u{434}", "languages": ["en-Latn", "ru-Cyrl"]},
            // A bare-tag Latin pack adds Latin, so Greek is outside both.
            {"word": "\u{3b1}\u{3b2}\u{3b3}", "languages": ["en-Latn", "xx"]},
            // Composite Jpan includes Han/Hiragana/Katakana (misspelled), excludes Hangul (other-script).
            {"word": "\u{4e02}\u{4e04}", "languages": ["ja-Jpan"]},
            {"word": "\u{ac01}\u{ac02}", "languages": ["ja-Jpan"]},
            // Punctuation-only (no letter) is ignored by the default no_letter rule.
            {"word": "---", "languages": ["en-Latn"]},
        ]}),
    );
    let results = answer["results"].as_array().unwrap();
    assert_eq!(results[0]["status"], "other-script", "{answer}");
    assert_eq!(results[0]["language"], "en-Latn");
    assert_eq!(results[0]["source"], "dictionary");
    assert_eq!(
        results[0]["foreignLetters"].as_array().unwrap().len(),
        5,
        "{answer}"
    );
    assert!(results[0].get("limits").is_none());
    assert!(results[0].get("outOfInventoryLetters").is_none());

    assert_eq!(results[1]["status"], "misspelled", "{answer}");
    assert!(results[1].get("foreignLetters").is_none());

    assert_eq!(results[2]["status"], "other-script", "{answer}");
    assert_eq!(results[3]["status"], "other-script", "{answer}");
    assert_eq!(results[4]["status"], "misspelled", "{answer}");
    assert_eq!(results[5]["status"], "other-script", "{answer}");
    assert_eq!(results[6]["status"], "misspelled", "{answer}");
    assert_eq!(results[7]["status"], "other-script", "{answer}");
    // The default no_letter rule (#1528) ignores it before any dictionary is asked.
    assert_eq!(results[8]["status"], "ignored", "{answer}");
    assert_eq!(results[8]["ruleId"], "policy.no-letter", "{answer}");
}

#[test]
fn analyze_text_with_joiners_case_policy_and_nfd_agrees_with_serve_segment_and_check() {
    use pg_analyzer::{
        analyze_text, AnalyzeOptions, CasePolicy, CheckStatus, Joining, LanguagePack, ProfileInput,
        TextInput, TextRequest,
    };

    let accented_grammar = GRAMMAR
        .replace(
            "<SegmentDefinitions>",
            "<SegmentDefinitions><SegmentDefinition id=\"ceAcute\"><Representations><Representation>\u{00e9}</Representation></Representations></SegmentDefinition>",
        )
        .replace(
            "</LexicalEntries>",
            "<LexicalEntry id=\"eTek\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"aTek\"><PhoneticShape>t\u{00e9}k</PhoneticShape></Allomorph></Allomorphs><MorphemeId>TEK</MorphemeId></LexicalEntry></LexicalEntries>",
        );
    let grammar = std::sync::Arc::new(pg_grammar::load(&accented_grammar).unwrap());
    let dict_dic = "3\nzzaq/S\nk\u{00e9}z\nbep\n";
    let dict_pack = pack("xx", dict_dic);
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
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
    .with_dictionaries(vec![pack("xx", dict_dic)])
    .unwrap();

    let text = "kibes Kibes VEM t\u{00e9}k te\u{0301}k T\u{00e9}k Te\u{0301}k Zzaqs zZaQs k\u{00e9}z Ke\u{0301}z k\u{00c9}z kE\u{0301}z kib'vem kib-vem Zzzz zzaqz";
    let segmented = serde_json::to_value(pg_service::handle(
        &session,
        Request::from_value(json!({
            "id": "seg",
            "op": "segment",
            "mode": "words",
            "text": text,
        }))
        .unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    ))
    .unwrap();
    let serve_words: Vec<(usize, usize, String)> = segmented["words"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            (
                w["start"].as_u64().unwrap() as usize,
                w["end"].as_u64().unwrap() as usize,
                w["text"].as_str().unwrap().to_string(),
            )
        })
        .collect();

    let analysis = analyze_text(&TextRequest {
        profile: ProfileInput::Ldml {
            identity: "qaa.ldml",
            xml: "<ldml/>",
        },
        packs: &[LanguagePack {
            language: "qaa".into(),
            source_id: "qaa.xml".into(),
            source_sha256: "ab".repeat(32),
            checker: &session,
        }],
        dictionaries: &[dict_pack],
        texts: &[TextInput {
            id: "t".into(),
            text,
            styles: &[],
        }],
        options: AnalyzeOptions {
            joining: Joining::Joiners,
            case_policy: CasePolicy::WrittenThenLower,
            normalize_nfd: true,
            ..AnalyzeOptions::default()
        },
    })
    .unwrap();

    let occurrences = &analysis.texts[0].occurrences;
    let analyzer_words: Vec<(usize, usize, String)> = occurrences
        .iter()
        .map(|o| (o.span.utf16[0], o.span.utf16[1], o.wordform.clone()))
        .collect();
    assert_eq!(analyzer_words, serve_words);

    for occ in occurrences {
        for (lang, check) in [("qaa", &occ.checks[0]), ("xx", &occ.checks[1])] {
            let answer = ask(
                &session,
                json!({
                    "languages": [lang],
                    "casePolicy": "written-then-lower",
                    "checks": [{"word": occ.wordform}],
                }),
            );
            let serve_status = answer["results"][0]["status"].as_str().unwrap();
            let expected = match check.status {
                CheckStatus::Valid => "accepted",
                CheckStatus::Incomplete => "incomplete",
                CheckStatus::NoAnalysis | CheckStatus::Misspelled => "misspelled",
                CheckStatus::Unattempted => "skipped",
            };
            assert_eq!(
                expected, serve_status,
                "parity mismatch for word {:?} in {lang}: analyzer={:?}, serve={answer}",
                occ.wordform, check
            );
        }
    }
}

/// The statuses `check` gives `words` against `packs`; `text` mode runs sentence language detection.
fn statuses_in(packs: Vec<DictionaryPack>, words: &[&str], text: bool) -> Vec<String> {
    let languages: Vec<String> = packs
        .iter()
        .map(|p| p.identity().language.clone())
        .collect();
    let session = open(&["zz"]).with_dictionaries(packs).unwrap();
    let mut request = json!({"languages": languages});
    if text {
        request["text"] = json!(words.join(" "));
        request["detectLanguages"] = json!(true);
    } else {
        request["checks"] = words.iter().map(|w| json!({"word": w})).collect();
    }
    let answer = ask(&session, request);
    let results = answer["results"].as_array().expect("results");
    assert_eq!(results.len(), words.len(), "{answer}");
    results
        .iter()
        .map(|r| r["status"].as_str().unwrap().to_string())
        .collect()
}

/// Both accumulation paths, which must agree.
fn statuses(packs: impl Fn() -> Vec<DictionaryPack>, words: &[&str]) -> Vec<String> {
    let listed = statuses_in(packs(), words, false);
    assert_eq!(listed, statuses_in(packs(), words, true), "{words:?}");
    listed
}

/// `count` distinct made-up Greek words as `.dic` lines.
fn greek_lines(count: usize) -> String {
    let letters: Vec<char> = ('\u{3b1}'..='\u{3c1}').collect();
    (0..count)
        .map(|i| {
            let (a, b) = (letters[i / letters.len()], letters[i % letters.len()]);
            format!("{a}{b}\u{3b2}\n")
        })
        .collect()
}

/// `.dic` entry lines under the count line Hunspell data starts with.
fn counted(lines: &str) -> String {
    format!("{}\n{lines}", lines.lines().count())
}

const LATIN_DIC: &str = "2\nword\nlist\n";
const CYRILLIC_DIC: &str = "2\n\u{431}\u{433}\u{434}\n\u{432}\u{433}\u{434}\u{435}\n";
const DEVANAGARI_DIC: &str = "2\n\u{915}\u{924}\u{92a}\n\u{92e}\u{928}\u{932}\n";
const ARABIC_DIC: &str = "2\n\u{628}\u{64e}\u{62a}\u{646}\n\u{643}\u{64f}\u{644}\u{645}\n";
const LATIN_TYPO: &str = "wrod";
const CYRILLIC_TYPO: &str = "\u{434}\u{433}\u{431}";
const DEVANAGARI_TYPO: &str = "\u{92a}\u{924}\u{915}";
const ARABIC_TYPO: &str = "\u{646}\u{62a}\u{628}";
const GREEK_WORD: &str = "\u{3bb}\u{3bf}\u{3b3}";

#[test]
fn bare_tag_dictionary_never_calls_its_own_script_other() {
    for tag in ["xx", "qaa", "x-abc", "pa"] {
        for (dic, typo) in [
            (LATIN_DIC, LATIN_TYPO),
            (CYRILLIC_DIC, CYRILLIC_TYPO),
            (DEVANAGARI_DIC, DEVANAGARI_TYPO),
        ] {
            assert_eq!(
                statuses(|| vec![pack(tag, dic)], &[typo, GREEK_WORD]),
                ["misspelled", "other-script"],
                "{tag} {typo}"
            );
        }
    }
}

#[test]
fn dictionary_written_in_an_unlikely_script_keeps_it() {
    assert_eq!(
        statuses(
            || vec![pack("pa", ARABIC_DIC)],
            &[ARABIC_TYPO, "\u{a15}\u{a24}"]
        ),
        ["misspelled", "other-script"]
    );
}

#[test]
fn two_script_dictionary_keeps_both_scripts() {
    let words = [LATIN_TYPO, CYRILLIC_TYPO, GREEK_WORD];
    let want = ["misspelled", "misspelled", "other-script"];
    let both = "2\nword\n\u{431}\u{433}\u{434}\n";
    assert_eq!(statuses(|| vec![pack("xx", both)], &words), want);
    // The second script comes only from the word list.
    let listed = || vec![pack("xx", LATIN_DIC).with_word_list(["\u{432}\u{433}\u{434}"])];
    assert_eq!(statuses(listed, &words), want);
}

#[test]
fn homoglyph_typo_below_one_percent_does_not_add_a_script() {
    let words = ["qrs"];
    let rare = counted(&format!("{}vvv\n", greek_lines(100)));
    assert_eq!(
        statuses(|| vec![pack("xx", &rare)], &words),
        ["other-script"]
    );
    // One entry in a hundred is enough, and entries with no letter are not counted.
    let digits: String = (0..500).map(|i| format!("{i}\n")).collect();
    let enough = counted(&format!("{}vvv\n{digits}", greek_lines(99)));
    assert_eq!(
        statuses(|| vec![pack("xx", &enough)], &words),
        ["misspelled"]
    );
}

#[test]
fn small_dictionary_with_one_foreign_entry_keeps_it() {
    let dic = counted(&format!("{}vvv\n", greek_lines(3)));
    assert_eq!(
        statuses(|| vec![pack("xx", &dic)], &["qrs"]),
        ["misspelled"]
    );
}

#[test]
fn shared_letters_and_marks_add_no_script() {
    // U+02BC is a letter of several scripts, Cyrillic among them; Arabic vowel marks are shared with Syriac.
    let apostrophe = "2\nwo\u{2bc}rd\nlist\n";
    assert_eq!(
        statuses(|| vec![pack("xx", apostrophe)], &[CYRILLIC_TYPO]),
        ["other-script"]
    );
    assert_eq!(
        statuses(|| vec![pack("xx", ARABIC_DIC)], &["\u{710}\u{712}"]),
        ["other-script"]
    );
}

#[test]
fn explicit_subtag_decides_without_the_words() {
    assert_eq!(
        statuses(
            || vec![pack("ru-Latn", CYRILLIC_DIC).with_word_list(["\u{3b1}\u{3b2}"])],
            &[LATIN_TYPO, CYRILLIC_TYPO, GREEK_WORD]
        ),
        ["misspelled", "other-script", "other-script"]
    );
}

#[test]
fn unknown_script_subtag_leaves_the_words_to_decide() {
    for tag in ["sr-Cyrs", "ur-Aran", "de-Latf"] {
        assert_eq!(
            statuses(
                || vec![pack(tag, CYRILLIC_DIC)],
                &[CYRILLIC_TYPO, GREEK_WORD]
            ),
            ["misspelled", "other-script"],
            "{tag}"
        );
    }
}

#[test]
fn dictionary_without_letters_says_misspelled() {
    let empty = "1\n123\n";
    assert_eq!(
        statuses(|| vec![pack("xx", empty)], &[GREEK_WORD]),
        ["misspelled"]
    );
    assert_eq!(
        statuses(
            || vec![pack("yy", CYRILLIC_DIC), pack("xx", empty)],
            &[GREEK_WORD]
        ),
        ["misspelled"]
    );
}

#[test]
fn mixed_script_and_letterless_words_are_not_other_script() {
    assert_eq!(
        statuses(
            || vec![pack("xx", CYRILLIC_DIC)],
            &["\u{431}\u{3bb}", "123"]
        ),
        ["misspelled", "ignored"]
    );
}

#[test]
fn listed_or_fieldworks_word_in_another_script_keeps_its_decision() {
    let session = open(&["zz"])
        .with_dictionaries(vec![pack("xx", LATIN_DIC)])
        .unwrap();
    let (listed, approved, rejected) = ("\u{3b1}\u{3b2}", "\u{3b3}\u{3b4}", "\u{3b5}\u{3b6}");
    lists_for(&session, &[listed]);
    let marks = marks_for(&session, "xx", &[approved], &[rejected]);
    let answer = ask_op(
        &session,
        &marks,
        json!({"id": "c", "op": "check", "languages": ["xx"], "checks": [
            {"word": listed}, {"word": approved}, {"word": rejected},
        ]}),
    );
    let rows: Vec<(&str, &str)> = answer["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["status"].as_str().unwrap(), r["source"].as_str().unwrap()))
        .collect();
    assert_eq!(
        rows,
        [
            ("accepted", "wordlist"),
            ("accepted", "fieldworks"),
            ("misspelled", "fieldworks"),
        ],
        "{answer}"
    );
}

#[test]
fn dictionary_respects_accept_without_suggest_and_tier0_overrides() {
    let session = open(&["qaa"])
        .with_dictionaries(vec![pack("xx", XX_DIC)])
        .unwrap();
    let doc = pg_service::WordListsDocument::from_lists("xx", [], [])
        .unwrap()
        .with_accept_without_suggest(["word", "customok"])
        .unwrap()
        .with_overrides([("zzzzq", "list"), ("badxx", "notindict"), ("wqqq", "word")])
        .unwrap();
    let loaded = ask_op(
        &session,
        &pg_service::SpellingMarks::default(),
        json!({"id": "l", "op": "wordLists", "document": doc.to_file_text()}),
    );
    assert_eq!(loaded["type"], "result", "{loaded}");

    let check = |w: &str| {
        ask_op(
            &session,
            &pg_service::SpellingMarks::default(),
            json!({"id": "c", "op": "check", "languages": ["xx"], "checks": [{"word": w}]}),
        )["results"][0]["status"]
            .clone()
    };
    assert_eq!(check("word"), "accepted");
    assert_eq!(check("customok"), "accepted");

    let suggest = |w: &str| {
        ask_op(
            &session,
            &pg_service::SpellingMarks::default(),
            json!({"id": "s", "op": "suggest", "word": w, "languages": ["xx"], "maxEdits": 2, "maxSuggestions": 10}),
        )
    };
    let words_of = |answer: &Value| -> Vec<String> {
        answer["results"][0]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["word"].as_str().unwrap().to_string())
            .collect()
    };

    // `word` is accepted by check, excluded from suggest even via override.
    assert!(!words_of(&suggest("wqqq")).contains(&"word".to_string()));
    // Multi-edit override to valid dictionary word `list` ranks first at cost 0.0.
    let ov = suggest("zzzzq");
    assert_eq!(ov["results"][0]["suggestions"][0]["word"], "list", "{ov}");
    assert_eq!(ov["results"][0]["suggestions"][0]["cost"], 0.0, "{ov}");
    // Invalid override target is skipped.
    assert!(!words_of(&suggest("badxx")).contains(&"notindict".to_string()));
}
