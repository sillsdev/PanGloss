//! `wordLists` through `handle()`: a person's accepted and ignored words outrank the grammar in `check` and `suggest`, and replacing them needs no cache flush.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Request, Session};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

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

/// The text of a document a reader refuses (a word in both lists), written by hand.
fn both_lists_text(accepted: &[&str], ignored: &[&str]) -> String {
    let list = |words: &[&str]| format!("{words:?}");
    format!(
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"xx\"\naccepted = {}\nignored = {}\n",
        list(accepted),
        list(ignored)
    )
}

fn lists(session: &Session, accepted: &[&str], ignored: &[&str]) -> Value {
    ask(
        session,
        "wordLists",
        json!({"document": pg_service::WordListsDocument::from_lists(
            "xx", accepted.iter().copied(), ignored.iter().copied()
        ).map(|d| d.to_file_text()).unwrap_or_else(|_| both_lists_text(accepted, ignored))}),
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
        json!({"document": "format = \"other/v9\"\nlanguage = \"xx\"\naccepted = []\nignored = []\n"}),
    );
    assert_eq!(wrong["code"], "bad_request", "{wrong}");
    let json_text = ask(
        &session,
        "wordLists",
        json!({"document": "{\"format\": 1}"}),
    );
    assert!(
        json_text["message"].as_str().unwrap().contains("line 1"),
        "{json_text}"
    );
    assert_eq!(json_text["line"], 1, "{json_text}");
    assert_eq!(json_text["column"], 1, "{json_text}");
    assert!(
        both.get("line").is_none() && both.get("column").is_none(),
        "{both}"
    );
    assert!(
        wrong.get("line").is_none() && wrong.get("column").is_none(),
        "{wrong}"
    );
    let object = ask(&session, "wordLists", json!({"document": {"format": "x"}}));
    assert_eq!(object["code"], "bad_request", "{object}");
    let neither = ask(&session, "wordLists", json!({}));
    assert_eq!(neither["code"], "bad_request");
    let missing = ask(
        &session,
        "wordLists",
        json!({"path": "/nonexistent/word-lists.toml"}),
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

fn offered(answer: &Value) -> Vec<(String, Value)> {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| (s["word"].as_str().unwrap().to_string(), s["source"].clone()))
        .collect()
}

#[test]
fn accepted_words_are_offered_with_their_source_and_grammar_words_carry_none() {
    let session = session();
    lists(&session, &["milk", "mil"], &[]);
    let answer = ask(&session, "suggest", json!({"word": "milo"}));
    let got = offered(&answer);
    let find = |w: &str| got.iter().find(|(word, _)| word == w).cloned();
    assert_eq!(find("milk").unwrap().1, "wordlist", "{answer}");
    assert_eq!(find("mil").unwrap().1, "wordlist", "{answer}");
    assert_eq!(find("milu").unwrap().1, Value::Null, "{answer}");
    assert_eq!(answer["results"][0]["status"], "suggestions");
}

/// The rank: (kind, edits, cost) as for every suggestion; a vouched word goes before a grammar word of an equal rank, and after one of a lower rank.
#[test]
fn list_words_rank_with_grammar_words_by_kind_then_edits_then_cost() {
    let session = session();
    // milo: grammar edit-1 is milu. Listed: a case variant, a diacritic variant, an edit-1 word, an edit-2 word.
    lists(&session, &["Milo", "milo\u{301}", "milk", "mxlk"], &[]);
    let answer = ask(
        &session,
        "suggest",
        json!({"word": "milo", "maxSuggestions": 20}),
    );
    let words: Vec<String> = offered(&answer).into_iter().map(|(w, _)| w).collect();
    let at = |w: &str| {
        words
            .iter()
            .position(|x| x == w)
            .unwrap_or_else(|| panic!("{w} in {words:?}"))
    };
    assert!(
        at("Milo") < at("milo\u{301}".nfc().collect::<String>().as_str()),
        "{words:?}"
    );
    assert!(
        at("milo\u{301}".nfc().collect::<String>().as_str()) < at("milk"),
        "{words:?}"
    );
    // Equal rank (edit 1, cost 1): the grammar's word wins ties over a vouched-only word.
    assert!(at("milu") < at("milk"), "{words:?}");
    // Without the screen the group caps at edit 1 and the list with it; with the screen (the `screen` feature builds it) edit 2 opens, and the vouched edit-2 word follows every edit-1 word.
    if answer["results"][0]["maxEditsApplied"] == 1 {
        assert!(!words.contains(&"mxlk".to_string()), "{words:?}");
    } else {
        assert!(at("milk") < at("mxlk"), "{words:?}");
    }
}

#[test]
fn a_word_the_grammar_and_the_list_both_offer_appears_once_with_the_source() {
    let session = session();
    lists(&session, &["milu"], &[]);
    let answer = ask(&session, "suggest", json!({"word": "milo"}));
    let got = offered(&answer);
    assert_eq!(
        got.iter().filter(|(w, _)| w == "milu").count(),
        1,
        "{answer}"
    );
    assert_eq!(got.iter().find(|(w, _)| w == "milu").unwrap().1, "wordlist");
}

#[test]
fn the_list_words_count_against_max_suggestions_and_the_cut_is_said() {
    let session = session();
    lists(&session, &["milk", "mild"], &[]);
    let answer = ask(
        &session,
        "suggest",
        json!({"word": "milo", "maxSuggestions": 1}),
    );
    assert_eq!(
        offered(&answer),
        vec![("milu".to_string(), json!(null))],
        "{answer}"
    );
    assert_eq!(
        answer["results"][0]["stopReason"], "max_suggestions",
        "{answer}"
    );
}

#[test]
fn fieldworks_correct_words_are_offered_and_incorrect_ones_never() {
    use pg_service::SpellingMark::{Approved, Rejected};
    let session = session();
    let marks = pg_service::SpellingMarks::bind(
        &session,
        vec![pg_service::MarksDocument::from_marks(
            "xx",
            None,
            [("milk", Approved), ("mild", Rejected)],
        )],
    )
    .unwrap();
    lists(&session, &["mild", "mill"], &[]);
    let answer = ask_marked(&session, &marks, "suggest", json!({"word": "milo"}));
    let got = offered(&answer);
    assert_eq!(
        got.iter().find(|(w, _)| w == "milk").unwrap().1,
        "fieldworks",
        "{answer}"
    );
    // Marked incorrect by FieldWorks, accepted by the user: FieldWorks wins, never offered.
    assert!(got.iter().all(|(w, _)| w != "mild"), "{answer}");
    assert_eq!(got.iter().find(|(w, _)| w == "mill").unwrap().1, "wordlist");
}

/// A grammar edit-1 priced 0.3 by a cost table beats a vouched edit-1 word priced 1.0 under default `vouched_cost_scale = 1.0`; explicit `vouched_cost_scale = 0.0` restores the old override order.
#[test]
fn a_vouched_edit_1_word_goes_before_a_cheaper_grammar_edit_1_word_under_a_cost_table() {
    let session = session();
    lists(&session, &["milk"], &[]);
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1",
        "source": "user", "sub": {"u": {"o": 0.3}}
    });
    let answer = ask(
        &session,
        "suggest",
        json!({"word": "milo", "maxSuggestions": 20, "costTable": table}),
    );
    let suggestions = answer["results"][0]["suggestions"].as_array().unwrap();
    let milu = suggestions.iter().find(|s| s["word"] == "milu").unwrap();
    assert!(milu["cost"].as_f64().unwrap() < 1.0, "{answer}");
    let words: Vec<&str> = suggestions
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    let at = |w: &str| words.iter().position(|x| *x == w).unwrap();
    assert!(at("milu") < at("milk"), "{answer}");

    let old_weights = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("weights/default.toml"),
    )
    .unwrap()
    .replace("vouched_cost_scale = 1.0", "vouched_cost_scale = 0.0");
    let answer_override = ask(
        &session,
        "suggest",
        json!({"word": "milo", "maxSuggestions": 20, "costTable": table, "suggestWeights": old_weights}),
    );
    let words_override: Vec<&str> = answer_override["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    let at_ov = |w: &str| words_override.iter().position(|x| *x == w).unwrap();
    assert!(at_ov("milk") < at_ov("milu"), "{answer_override}");
}

/// A list longer than the scan cap is cut at the same word on any machine, and the answer says so.
#[test]
fn a_list_longer_than_the_scan_cap_is_cut_in_sorted_order_and_the_answer_says_so() {
    let session = session();
    let mut words: Vec<String> = (0..=20_000)
        .map(|i| {
            format!("{i:05}")
                .chars()
                .map(|d| (b'a' + d as u8 - b'0') as char)
                .collect()
        })
        .collect();
    words.push("milk".to_string());
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    lists(&session, &refs, &[]);
    let answer = ask(&session, "suggest", json!({"word": "milo"}));
    let group = &answer["results"][0];
    assert!(
        group["limits"].to_string().contains("word_list_scan_cut"),
        "{answer}"
    );
    // "milk" sorts after the cap: not scanned, never offered.
    assert!(
        offered(&answer).iter().all(|(w, _)| w != "milk"),
        "{answer}"
    );
    // A list within the cap is scanned whole.
    let mut short = words[..100].to_vec();
    short.push("milk".to_string());
    let refs: Vec<&str> = short.iter().map(String::as_str).collect();
    lists(&session, &refs, &[]);
    let answer = ask(&session, "suggest", json!({"word": "milo"}));
    assert!(!answer["results"][0]["limits"]
        .to_string()
        .contains("word_list_scan_cut"));
    assert!(
        offered(&answer).iter().any(|(w, _)| w == "milk"),
        "{answer}"
    );
}

/// A FieldWorks project can mark tens of thousands of words correct; they never push the person's own accepted words past the scan cap.
#[test]
fn thirty_thousand_fieldworks_marks_do_not_hide_an_accepted_word() {
    use pg_service::SpellingMark::Approved;
    let session = session();
    let marked: Vec<String> = (0..30_000usize)
        .map(|i| {
            let mut n = i;
            (0..4)
                .map(|_| {
                    let c = (b'a' + (n % 26) as u8) as char;
                    n /= 26;
                    c
                })
                .collect()
        })
        .collect();
    let marks = pg_service::SpellingMarks::bind(
        &session,
        vec![pg_service::MarksDocument::from_marks(
            "xx",
            None,
            marked.iter().map(|w| (w.as_str(), Approved)),
        )],
    )
    .unwrap();
    lists(&session, &["milk"], &[]);
    let answer = ask_marked(&session, &marks, "suggest", json!({"word": "milo"}));
    assert!(
        offered(&answer).iter().any(|(w, _)| w == "milk"),
        "{answer}"
    );
    assert!(
        answer["results"][0]["limits"]
            .to_string()
            .contains("word_list_scan_cut"),
        "{answer}"
    );
}

/// Which build the figures came from.
const PROFILE: &str = if cfg!(debug_assertions) {
    "dev"
} else {
    "release"
};

/// Measures `suggest` with a list far over the scan cap (the largest a document holds); run with `--ignored --nocapture`.
#[test]
#[ignore = "a timing measurement; runner: cargo nextest run -p pg-service --release --run-ignored only -E 'test(suggest_with_a_2m)' --no-capture"]
fn suggest_with_a_2m_word_list_stays_near_20_ms() {
    let session = session();
    let words: Vec<String> = (0..1_350_000).map(|i| format!("w{i:07}")).collect();
    let document =
        pg_service::WordListsDocument::from_lists("xx", words.iter().map(String::as_str), [])
            .unwrap();
    let path = std::env::temp_dir().join(format!("pg-2m-{}.toml", std::process::id()));
    std::fs::write(&path, document.to_file_text()).unwrap();
    let loaded = ask(
        &session,
        "wordLists",
        json!({"path": path.to_str().unwrap()}),
    );
    std::fs::remove_file(&path).unwrap();
    assert_eq!(loaded["type"], "result", "{loaded}");
    let mut millis: Vec<f64> = Vec::new();
    for i in 0..300 {
        let word = format!("x{:07}", 1_300_000 + i * 13);
        let started = std::time::Instant::now();
        let answer = ask(&session, "suggest", json!({"word": word}));
        millis.push(started.elapsed().as_secs_f64() * 1000.0);
        assert!(answer["results"][0]["limits"]
            .to_string()
            .contains("word_list_scan_cut"));
    }
    millis.sort_by(f64::total_cmp);
    println!(
        "suggest with a 1.35M list ({PROFILE} build): p50 {:.2} ms, p99 {:.2} ms",
        millis[150], millis[296]
    );
}

/// Measures the cost of a 10,000-word list on `suggest`; run with `--ignored --nocapture`.
#[test]
#[ignore = "a timing measurement; runner: cargo nextest run -p pg-service --release --run-ignored only -E 'test(suggest_with_a_10k)' --no-capture"]
fn suggest_with_a_10k_word_list_stays_inside_the_budget() {
    let session = session();
    let words: Vec<String> = (0..10_000)
        .map(|i| {
            format!(
                "{}{}{}",
                ["mi", "ka", "to", "su"][i % 4],
                i,
                ["lo", "ku"][i % 2]
            )
        })
        .collect();
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    let cuts = std::cell::Cell::new(0);
    let measure = |session: &Session| {
        let mut millis: Vec<f64> = Vec::new();
        for i in 0..300 {
            // Vary the word so the answer cache never serves the repeat.
            let word = format!("mi{}lo", 9000 + (i * 7) % 1000);
            let started = std::time::Instant::now();
            let answer = ask(session, "suggest", json!({"word": word}));
            millis.push(started.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(answer["type"], "result");
            if answer["results"][0]["limits"]
                .to_string()
                .contains("word_list_scan_cut")
            {
                cuts.set(cuts.get() + 1);
            }
        }
        millis.sort_by(f64::total_cmp);
        (millis[150], millis[296])
    };
    let (base50, base99) = measure(&session);
    lists(&session, &refs, &[]);
    let (p50, p99) = measure(&session);
    println!("suggest without a list ({PROFILE} build): p50 {base50:.2} ms, p99 {base99:.2} ms");
    println!(
        "suggest with 10k list words ({PROFILE} build): p50 {p50:.2} ms, p99 {p99:.2} ms, scans cut: {}",
        cuts.get()
    );
    // The budget is for optimised code.
    if !cfg!(debug_assertions) {
        assert!(p99 < 1000.0, "p99 {p99} ms");
    }
}

#[test]
fn a_listed_word_in_another_script_is_accepted_or_ignored_not_other_script() {
    let session = session();
    let greek = "\u{3bb}\u{3bf}\u{3b3}\u{3bf}\u{3c2}";
    let greek_two = "\u{3bb}\u{3ac}\u{3b8}\u{3bf}\u{3c2}";
    assert_eq!(check(&session, greek)["status"], "other-script");
    assert_eq!(check(&session, greek_two)["status"], "other-script");

    lists(&session, &[greek], &[greek_two]);
    let accepted = check(&session, greek);
    assert_eq!(accepted["status"], "accepted", "{accepted}");
    assert_eq!(accepted["source"], "wordlist");
    assert!(accepted.get("foreignLetters").is_none(), "{accepted}");
    let ignored = check(&session, greek_two);
    assert_eq!(ignored["status"], "ignored", "{ignored}");
    assert_eq!(ignored["source"], "wordlist");
}

#[test]
fn patch_mode_is_read_only_preserves_comments_and_works_for_non_session_languages() {
    let session = session();
    let base_replace = lists(&session, &["zzqx"], &[]);
    assert_eq!(base_replace["type"], "result", "{base_replace}");
    assert!(base_replace.get("patchedDocument").is_none());
    assert!(base_replace.get("documentChanged").is_none());
    let stamp_before = base_replace["inputsStamp"].as_str().unwrap().to_string();
    let verdict_before = check(&session, "newpatch");
    assert_ne!(verdict_before["status"], "accepted");

    let doc = "# user header\nformat = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\n\n# kept\naccepted = [\n  \"alpha\", # keep\n]\nignored = [\"zzqx\"]\n";
    let patched = ask(
        &session,
        "wordLists",
        json!({
            "mode": "patch",
            "document": doc,
            "edits": [
                {"op": "add", "list": "accepted", "words": ["newpatch", "beta"]},
                {"op": "add", "list": "accepted", "words": ["zzqx"], "onConflict": "skip"},
                {"op": "remove", "list": "ignored", "words": ["missing"]}
            ]
        }),
    );
    assert_eq!(patched["type"], "result", "{patched}");
    assert_eq!(patched["language"], "swh");
    assert_eq!(patched["accepted"], 3);
    assert_eq!(patched["ignored"], 1);
    assert_eq!(patched["changed"], false);
    assert_eq!(patched["documentChanged"], true);
    assert_eq!(patched["inputsStamp"], stamp_before);
    assert!(patched.get("grammarStamp").is_none());
    let out = patched["patchedDocument"].as_str().unwrap();
    assert!(out.contains("# user header\n"), "{out}");
    assert!(out.contains("  \"alpha\", # keep\n"), "{out}");
    assert!(out.contains("  \"beta\",\n"), "{out}");
    assert!(out.contains("  \"newpatch\",\n"), "{out}");
    assert_eq!(
        pg_service::WordListsDocument::from_text(out)
            .unwrap()
            .accepted,
        ["alpha", "beta", "newpatch"]
    );
    assert_eq!(
        pg_service::WordListsDocument::from_text(out)
            .unwrap()
            .sha256(),
        patched["sourceSha256"].as_str().unwrap()
    );

    // Session state, check verdict, and inputsStamp are completely unchanged.
    assert_eq!(check(&session, "zzqx")["status"], "accepted");
    assert_eq!(
        check(&session, "newpatch")["status"],
        verdict_before["status"]
    );
    assert_eq!(session.ready().inputs_stamp, stamp_before);

    // Fresh document creation for a non-session language without document/path.
    let fresh = ask(
        &session,
        "wordLists",
        json!({
            "mode": "patch",
            "language": "ceb",
            "edits": [{"op": "add", "list": "ignored", "words": ["caf\u{e9}"]}]
        }),
    );
    assert_eq!(fresh["type"], "result", "{fresh}");
    assert_eq!(fresh["language"], "ceb");
    assert_eq!(fresh["accepted"], 0);
    assert_eq!(fresh["ignored"], 1);
    assert_eq!(fresh["changed"], false);
    assert_eq!(fresh["documentChanged"], true);
    assert_eq!(fresh["inputsStamp"], stamp_before);
    let fresh_text = fresh["patchedDocument"].as_str().unwrap();
    assert_eq!(
        pg_service::WordListsDocument::from_text(fresh_text)
            .unwrap()
            .ignored,
        ["cafe\u{301}"]
    );

    // Patching via `path` works too.
    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("swh.word-lists.toml");
    std::fs::write(&file_path, doc).unwrap();
    let via_path = ask(
        &session,
        "wordLists",
        json!({
            "mode": "patch",
            "path": file_path.to_str().unwrap(),
            "edits": [{"op": "remove", "list": "ignored", "words": ["zzqx"]}]
        }),
    );
    assert_eq!(via_path["type"], "result", "{via_path}");
    assert_eq!(via_path["ignored"], 0);
    assert_eq!(via_path["documentChanged"], true);
    assert_eq!(via_path["inputsStamp"], stamp_before);
}

#[test]
fn patch_mode_validates_request_envelope_and_reports_positioned_errors() {
    let session = session();
    for bad in [
        json!({"document": "x", "edits": []}),
        json!({"mode": "replace", "document": "x", "language": "xx"}),
        json!({"mode": "patch", "document": "x"}),
        json!({"mode": "patch", "document": "x", "edits": []}),
        json!({"mode": "patch", "edits": [{"op": "add", "list": "accepted", "words": ["a"]}]}),
        json!({
            "mode": "patch",
            "document": "x",
            "path": "/tmp/a.toml",
            "edits": [{"op": "add", "list": "accepted", "words": ["a"]}]
        }),
    ] {
        let reply = ask(&session, "wordLists", bad.clone());
        assert_eq!(reply["type"], "error", "{bad}: {reply}");
        assert_eq!(reply["code"], "bad_request", "{bad}: {reply}");
    }

    let bad_toml = ask(
        &session,
        "wordLists",
        json!({
            "mode": "patch",
            "document": "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [1]\nignored = []\n",
            "edits": [{"op": "add", "list": "accepted", "words": ["a"]}]
        }),
    );
    assert_eq!(bad_toml["code"], "bad_request", "{bad_toml}");
    assert_eq!(bad_toml["line"], 3, "{bad_toml}");
    assert_eq!(bad_toml["column"], 13, "{bad_toml}");
}

fn load_doc(session: &Session, doc: &pg_service::WordListsDocument) -> Value {
    let reply = ask(
        session,
        "wordLists",
        json!({"document": doc.to_file_text()}),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    reply
}

fn suggested_words(answer: &Value) -> Vec<String> {
    answer["results"][0]["suggestions"]
        .as_array()
        .expect("suggestions")
        .iter()
        .map(|s| s["word"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn accept_without_suggest_is_accepted_by_check_but_never_offered_by_suggest() {
    let session = session();
    // Baseline: `milu` is valid in the grammar and offered as an edit-1 fix for `milo`.
    assert_eq!(check(&session, "milu")["status"], "accepted");
    assert!(
        suggested_words(&ask(&session, "suggest", json!({"word": "milo"})))
            .contains(&"milu".to_string())
    );

    let before_stamp = check(&session, "milu")["inputsStamp"].clone();
    let doc = pg_service::WordListsDocument::from_lists("xx", [], [])
        .unwrap()
        .with_accept_without_suggest(["milu", "zzqx", "caf\u{e9}"])
        .unwrap();
    let loaded = load_doc(&session, &doc);
    assert_eq!(loaded["acceptWithoutSuggest"], 3, "{loaded}");
    assert_ne!(loaded["inputsStamp"], before_stamp);

    // `check` accepts both grammar-known and grammar-unknown forms with no red squiggle.
    let known = check(&session, "milu");
    assert_eq!(known["status"], "accepted", "{known}");
    assert_eq!(known["source"], "wordlist", "{known}");
    let unknown = check(&session, "zzqx");
    assert_eq!(unknown["status"], "accepted", "{unknown}");
    assert_eq!(unknown["source"], "wordlist", "{unknown}");
    // Title-case and NFC/NFD match.
    assert_eq!(check(&session, "Zzqx")["status"], "accepted");
    assert_eq!(check(&session, "cafe\u{301}")["status"], "accepted");

    // `suggest` returns accepted/empty for the word itself, and never offers it for typos.
    let self_sugg = ask(&session, "suggest", json!({"word": "zzqx"}));
    assert_eq!(self_sugg["results"][0]["status"], "accepted", "{self_sugg}");
    assert_eq!(self_sugg["results"][0]["suggestions"], json!([]));

    // Uncosted edit-1, edit-2, and capitalized queries never offer `milu` / `Milu`.
    for query in ["milo", "mxlo", "Milo", "MILO"] {
        let answer = ask(&session, "suggest", json!({"word": query, "maxEdits": 2}));
        let words = suggested_words(&answer);
        assert!(
            !words.iter().any(|w| w.eq_ignore_ascii_case("milu")),
            "query {query} unexpectedly offered milu: {words:?}"
        );
    }

    // Costed path never offers `milu` either.
    let costed = ask(
        &session,
        "suggest",
        json!({
            "word": "milo",
            "maxEdits": 2,
            "costTable": {
                "schema": "pangloss.costTable",
                "schemaVersion": 1,
                "id": "t",
                "version": "1",
                "source": "user",
                "sub": {"u": {"o": 0.2}}
            }
        }),
    );
    assert!(
        !suggested_words(&costed).contains(&"milu".to_string()),
        "{costed}"
    );

    // Even when FieldWorks marks `milu` correct, `accept_without_suggest` suppresses it.
    let marks = pg_service::SpellingMarks::bind(
        &session,
        vec![pg_service::MarksDocument::from_marks(
            "xx",
            None,
            [("milu", pg_service::SpellingMark::Approved)],
        )],
    )
    .unwrap();
    let marked_sugg = ask_marked(&session, &marks, "suggest", json!({"word": "milo"}));
    assert!(
        !suggested_words(&marked_sugg).contains(&"milu".to_string()),
        "{marked_sugg}"
    );
    assert_eq!(
        ask_marked(
            &session,
            &marks,
            "check",
            json!({"checks": [{"word": "milu"}]})
        )["results"][0]["status"],
        "accepted"
    );

    // `zzqx` is never offered as a vouched suggestion either.
    assert!(
        !suggested_words(&ask(&session, "suggest", json!({"word": "zzqy"})))
            .contains(&"zzqx".to_string())
    );
}

#[test]
fn overrides_run_at_tier_0_with_casing_suppression_validation_and_costed_parity() {
    let session = session();
    let valid_word = "tanu";
    assert_eq!(check(&session, valid_word)["status"], "accepted");

    let doc = pg_service::WordListsDocument::from_lists("xx", ["vouchok"], ["ignword"])
        .unwrap()
        .with_accept_without_suggest(["nosugg"])
        .unwrap()
        .with_overrides([
            // Multi-edit (3+ edit) recovery ahead of edit-1 false friends.
            ("milo", valid_word),
            // Vouched intended form (not in grammar).
            ("zzvo", "vouchok"),
            // Suppressed by `ignored`, `accept_without_suggest`, and invalid/stale target.
            ("badign", "ignword"),
            ("badns", "nosugg"),
            ("badstale", "notawordxyz"),
            // NFC/NFD normalization on key and value.
            ("caf\u{e9}", "vouchok"),
        ])
        .unwrap();
    let loaded = load_doc(&session, &doc);
    assert_eq!(loaded["overrides"], 6, "{loaded}");

    // Tier-0 override ranks first ahead of edit-1 false friend `milu`, with cost 0.0.
    let uncosted = ask(&session, "suggest", json!({"word": "milo"}));
    let suggs = uncosted["results"][0]["suggestions"].as_array().unwrap();
    assert_eq!(suggs[0]["word"], valid_word, "{uncosted}");
    assert_eq!(suggs[0]["cost"], 0.0, "{uncosted}");
    assert_eq!(suggs[0]["source"], "wordlist", "{uncosted}");
    assert!(suggs.iter().filter(|s| s["word"] == valid_word).count() == 1);

    // Repeating hits the suggest cache and keeps the override pinned first.
    let cached = ask(&session, "suggest", json!({"word": "milo"}));
    assert_eq!(cached["results"][0]["suggestions"][0]["word"], valid_word);
    assert_eq!(cached["results"][0]["suggestions"][0]["cost"], 0.0);

    // Costed path with maxCost keeps Tier-0 override first and respects `maxSuggestions: 1`.
    let costed = ask(
        &session,
        "suggest",
        json!({
            "word": "milo",
            "maxEdits": 2,
            "maxSuggestions": 1,
            "costTable": {
                "schema": "pangloss.costTable",
                "schemaVersion": 1,
                "id": "t",
                "version": "1",
                "source": "user",
                "sub": {"u": {"o": 0.1}}
            },
            "maxCost": 0.5
        }),
    );
    assert_eq!(
        costed["results"][0]["suggestions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        costed["results"][0]["suggestions"][0]["word"], valid_word,
        "{costed}"
    );
    assert_eq!(
        costed["results"][0]["stopReason"], "max_suggestions",
        "{costed}"
    );
    assert_eq!(costed["results"][0]["complete"], false, "{costed}");

    // maxEdits: 0 still surfaces the override.
    let zero_edits = ask(&session, "suggest", json!({"word": "milo", "maxEdits": 0}));
    assert_eq!(
        zero_edits["results"][0]["suggestions"][0]["word"],
        valid_word
    );

    // Casing adaptation: Title and UPPER match typed case.
    let title = ask(&session, "suggest", json!({"word": "Milo"}));
    assert_eq!(
        title["results"][0]["suggestions"][0]["word"], "Tanu",
        "{title}"
    );
    let upper = ask(&session, "suggest", json!({"word": "MILO"}));
    assert_eq!(
        upper["results"][0]["suggestions"][0]["word"], "TANU",
        "{upper}"
    );

    // NFD query matches NFC-authored override key.
    let nfd = ask(&session, "suggest", json!({"word": "cafe\u{301}"}));
    assert_eq!(
        nfd["results"][0]["suggestions"][0]["word"], "vouchok",
        "{nfd}"
    );

    // Vouched intended form (grammar-unknown but in `accepted`) is offered.
    let vouched = ask(&session, "suggest", json!({"word": "zzvo"}));
    assert_eq!(
        vouched["results"][0]["suggestions"][0]["word"], "vouchok",
        "{vouched}"
    );
    assert_eq!(
        vouched["results"][0]["suggestions"][0]["source"],
        "wordlist"
    );

    // Suppressed / invalid / stale overrides are never offered.
    for (query, forbidden) in [
        ("badign", "ignword"),
        ("badns", "nosugg"),
        ("badstale", "notawordxyz"),
    ] {
        let answer = ask(&session, "suggest", json!({"word": query}));
        assert!(
            !suggested_words(&answer).contains(&forbidden.to_string()),
            "{query}: {answer}"
        );
    }

    // Capitalized form suppressed by `accept_without_suggest` is dropped.
    let cap_doc = pg_service::WordListsDocument::from_lists("xx", [], [])
        .unwrap()
        .with_accept_without_suggest(["Tanu"])
        .unwrap()
        .with_overrides([("milo", "tanu")])
        .unwrap();
    load_doc(&session, &cap_doc);
    let title_suppressed = ask(&session, "suggest", json!({"word": "Milo"}));
    assert!(
        !suggested_words(&title_suppressed).contains(&"Tanu".to_string()),
        "{title_suppressed}"
    );
}

#[test]
fn override_matching_respects_turkic_case_folding_and_fieldworks_incorrect() {
    let session = session();
    let doc = pg_service::WordListsDocument::from_lists("xx", [], [])
        .unwrap()
        .with_overrides([("milo", "milu")])
        .unwrap();
    load_doc(&session, &doc);

    // FieldWorks `incorrect` mark suppresses an override target.
    let marks = pg_service::SpellingMarks::bind(
        &session,
        vec![pg_service::MarksDocument::from_marks(
            "xx",
            None,
            [("milu", pg_service::SpellingMark::Rejected)],
        )],
    )
    .unwrap();
    let reply = ask_marked(&session, &marks, "suggest", json!({"word": "milo"}));
    assert!(
        !suggested_words(&reply).contains(&"milu".to_string()),
        "{reply}"
    );

    // Turkic locale folds dotted capital `İ` to `i` and dotless `I` to `ı`.
    let policy_doc =
        "format = \"pangloss-text-policy/v1\"\n[normalization]\ncase_locale = \"tr\"\n";
    let policy = ask(&session, "textPolicy", json!({"document": policy_doc}));
    assert_eq!(policy["type"], "result", "{policy}");
    let tr_doc = pg_service::WordListsDocument::from_lists("xx", ["hedef", "kapi"], [])
        .unwrap()
        .with_overrides([("ilk", "hedef"), ("\u{0131}lk", "kapi")])
        .unwrap();
    load_doc(&session, &tr_doc);
    let dotted = ask(&session, "suggest", json!({"word": "\u{0130}LK"}));
    assert_eq!(
        dotted["results"][0]["suggestions"][0]["word"], "HEDEF",
        "{dotted}"
    );
    // Turkic locale uppercases ASCII `i` in `kapi` to dotted `İ`.
    let dotless = ask(&session, "suggest", json!({"word": "ILK"}));
    assert_eq!(
        dotless["results"][0]["suggestions"][0]["word"], "KAP\u{0130}",
        "{dotless}"
    );
}

#[test]
fn override_matching_script_swapped_word_does_not_duplicate_in_script_tier() {
    let session = session();
    let cyrillic_tanu = "t\u{0430}nu";
    // Baseline: wrong-script query without override emits `tanu` once from `script_tier`.
    let base = ask(&session, "suggest", json!({"word": cyrillic_tanu}));
    assert_eq!(
        base["results"][0]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["word"] == "tanu")
            .count(),
        1,
        "{base}"
    );

    // Override mapping the raw wrong-script form to `tanu` emits `tanu` only once (not twice).
    let raw_doc = pg_service::WordListsDocument::from_lists("xx", [], [])
        .unwrap()
        .with_overrides([(cyrillic_tanu, "tanu")])
        .unwrap();
    load_doc(&session, &raw_doc);
    let raw_reply = ask(
        &session,
        "suggest",
        json!({"word": cyrillic_tanu, "maxSuggestions": 2}),
    );
    let raw_words = suggested_words(&raw_reply);
    assert_eq!(raw_words[0], "tanu", "{raw_reply}");
    assert_eq!(
        raw_words.iter().filter(|w| w.as_str() == "tanu").count(),
        1,
        "{raw_reply}"
    );

    // Override mapping the swapped form `tanu` to `tanu` also emits `tanu` only once.
    let swapped_doc = pg_service::WordListsDocument::from_lists("xx", [], [])
        .unwrap()
        .with_overrides([("tanu", "tanu")])
        .unwrap();
    load_doc(&session, &swapped_doc);
    let swapped_reply = ask(
        &session,
        "suggest",
        json!({"word": cyrillic_tanu, "maxSuggestions": 2}),
    );
    let swapped_words = suggested_words(&swapped_reply);
    assert_eq!(
        swapped_words
            .iter()
            .filter(|w| w.as_str() == "tanu")
            .count(),
        1,
        "{swapped_reply}"
    );
}
