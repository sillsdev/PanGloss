//! `stems` through `handle()`: proposals, the preview, and that a stem request leaves the session's answers alone.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Op, Request, Session};
use serde_json::{json, Value};

pub(crate) const GUESSING: &str = include_str!("data/stems-guess.xml");
const TWO_STRATA: &str = include_str!("data/stems-two-strata.xml");
const DELETION: &str = include_str!("data/stems-deletion.xml");
const LEVELS: &str = include_str!("data/stems-levels.xml");

pub(crate) fn session(xml: &str) -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("fixture grammar loads"));
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    )
}

fn ask_with(session: &Session, op: &str, fields: Value, cancel: &CancelToken) -> Value {
    let mut line = fields;
    line["id"] = json!("s");
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel,
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

pub(crate) fn ask(session: &Session, op: &str, fields: Value) -> Value {
    ask_with(session, op, fields, &CancelToken::new())
}

/// A request with no reachable deadline, so only work limits can cut it, whatever the load.
pub(crate) fn run_without_deadline(session: &Session, line: Value) -> Value {
    let mut request = Request::from_value(line).expect("a valid request");
    // Set after parsing, which holds callers to 10 s.
    let never = Some(365 * 24 * 60 * 60 * 1_000);
    match &mut request.op {
        Op::Stems(stems) => stems.timeout_ms = never,
        Op::Suggest(suggest) => suggest.timeout_ms = never,
        _ => {}
    }
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    serde_json::to_value(pg_service::handle(session, request, &ctx)).unwrap()
}

fn ask_without_deadline(session: &Session, mut fields: Value) -> Value {
    fields["id"] = json!("s");
    fields["op"] = json!("stems");
    run_without_deadline(session, fields)
}

/// Proposals for one word: the first result of a one-word batch.
fn one(session: &Session, word: &str) -> Value {
    let answer = ask(session, "stems", json!({"words": [word]}));
    assert_eq!(answer["complete"], true, "{answer}");
    assert_eq!(answer["results"].as_array().unwrap().len(), 1, "{answer}");
    answer["results"][0].clone()
}

fn limits(answer: &Value) -> Vec<&str> {
    answer["limits"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// The answer's choices as one row per stem and class (`stem`, `class`, `parse`), the shape a client that writes one class per entry works with; `proposals` is the wire shape.
fn choices(answer: &Value) -> Vec<Value> {
    proposals(answer)
        .iter()
        .flat_map(|choice| {
            choice["classes"]
                .as_array()
                .unwrap_or_else(|| panic!("no classes: {choice}"))
                .iter()
                .map(|class| json!({"stem": choice["stem"], "class": class, "parse": choice["parse"]}))
        })
        .collect()
}

/// The answer's choices as the wire carries them: one per stem, with its ranked `classes`.
pub(crate) fn proposals(answer: &Value) -> &Vec<Value> {
    answer["choices"]
        .as_array()
        .unwrap_or_else(|| panic!("no choices: {answer}"))
}

#[test]
fn an_unknown_word_gets_ranked_stem_choices_in_the_grammars_classes() {
    let session = session(GUESSING);
    let answer = one(&session, "dad");
    assert_eq!(answer["status"], "choices", "{answer}");
    // The whole word once and one suffixed reading make two choices, under the default limit, so the search ends of itself.
    assert_eq!(answer["complete"], true, "{answer}");
    assert!(answer.get("stopReason").is_none(), "{answer}");
    let list = choices(&answer);
    assert!(list.len() <= 3, "{answer}");
    // The whole word as the stem needs no affix, so it comes first.
    assert_eq!(list[0]["stem"], "dad", "{answer}");
    assert_eq!(list[0]["parse"]["morphemes"].as_array().unwrap().len(), 1);
    assert!(
        list.iter().any(|c| c["stem"] == "da"),
        "da plus the suffix is a choice: {answer}"
    );
    for choice in list {
        let id = choice["class"]["id"].as_str().unwrap();
        assert!(id.starts_with("sig_"), "{answer}");
    }
    // Every class of the grammar fits the whole word: one choice, with the noun and the verb class in its list (#1256).
    let whole: Vec<_> = proposals(&answer)
        .iter()
        .filter(|c| c["stem"] == "dad")
        .collect();
    assert_eq!(whole.len(), 1, "{answer}");
    let labels: Vec<_> = whole[0]["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["pos"]["label"].as_str().unwrap().to_string())
        .collect();
    assert!(
        labels.contains(&"N".to_string()) && labels.contains(&"V".to_string()),
        "{answer}"
    );
}

#[test]
fn a_word_the_grammar_accepts_needs_no_stem() {
    let session = session(GUESSING);
    let answer = one(&session, "ga");
    assert_eq!(answer["status"], "accepted", "{answer}");
    assert_eq!(choices(&answer).len(), 0);
}

/// Wildcards cover every class, so a grammar with no authored pattern proposes just the same.
#[test]
fn a_grammar_without_a_lexical_pattern_still_proposes_from_wildcards() {
    let without = GUESSING.replacen("[Any]*", "gg", 1);
    assert_ne!(without, GUESSING, "the fixture edit must apply");
    let with_pattern = one(&session(GUESSING), "dad");
    let no_pattern = one(&session(&without), "dad");
    assert_eq!(no_pattern["status"], "choices", "{no_pattern}");
    assert_eq!(
        stems_and_classes(&with_pattern),
        stems_and_classes(&no_pattern),
        "authored pattern {with_pattern} vs wildcards {no_pattern}"
    );
}

fn stems_and_classes(answer: &Value) -> Vec<(String, String, usize)> {
    let mut out: Vec<_> = choices(answer)
        .iter()
        .map(|c| {
            (
                c["stem"].as_str().unwrap().to_string(),
                c["class"]["id"].as_str().unwrap().to_string(),
                c["parse"]["morphemes"].as_array().unwrap().len(),
            )
        })
        .collect();
    out.sort();
    out
}

/// Each returned choice re-parses the word as a real root in its class, and a class not returned does not.
#[test]
fn every_choice_reparses_in_its_class() {
    let session = session(GUESSING);
    let answer = one(&session, "dad");
    for choice in choices(&answer) {
        let again = ask(
            &session,
            "stems",
            json!({"word": "dad", "stem": choice["stem"], "class": choice["class"]["id"]}),
        );
        assert_eq!(again["status"], "choices", "{choice} {again}");
        assert_eq!(
            choices(&again)[0]["parse"]["morphemes"],
            choice["parse"]["morphemes"]
        );
    }
    // The verb class takes no noun suffix, so "da" in it does not give "dad".
    let verb = choices(&answer)
        .iter()
        .find(|c| c["class"]["pos"]["label"] == "V")
        .expect("a verb choice")["class"]["id"]
        .clone();
    let no = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "da", "class": verb}),
    );
    assert_eq!(no["status"], "none", "{no}");
}

#[test]
fn a_word_that_parses_says_why_nothing_is_offered() {
    let answer = one(&session(GUESSING), "ga");
    assert_eq!(answer["status"], "accepted", "{answer}");
    assert_eq!(answer["reason"], "already_parses", "{answer}");
}

#[test]
fn the_preview_says_whether_the_word_parses_with_one_stem_in_one_class() {
    let session = session(GUESSING);
    let proposal = one(&session, "dad");
    let rows = choices(&proposal);
    let first = rows
        .iter()
        .find(|c| c["class"]["pos"]["label"] == "N")
        .expect("a noun choice");
    let class = first["class"]["id"].clone();
    let yes = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "da", "class": class}),
    );
    assert_eq!(yes["status"], "choices", "{yes}");
    assert_eq!(choices(&yes).len(), 1, "{yes}");
    assert_eq!(choices(&yes)[0]["stem"], "da");
    assert_eq!(choices(&yes)[0]["class"]["id"], class);
    assert_eq!(
        choices(&yes)[0]["parse"]["morphemes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(yes.get("parses").is_none() && yes.get("parse").is_none());
    let no = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "gg", "class": class}),
    );
    assert_eq!(no["status"], "none", "{no}");
    assert!(choices(&no).is_empty(), "{no}");
    let outside = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "xyz", "class": class}),
    );
    assert_eq!(outside["status"], "none", "{outside}");
    assert_eq!(outside["limits"], json!(["invalid_shape"]));
}

#[test]
fn the_preview_refuses_a_class_the_grammar_lacks_and_a_stem_without_a_class() {
    let session = session(GUESSING);
    let unknown = format!("sig_{}", "0".repeat(64));
    let answer = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "da", "class": unknown}),
    );
    assert_eq!(answer["code"], "bad_request", "{answer}");
    let alone = ask(&session, "stems", json!({"word": "dad", "stem": "da"}));
    assert_eq!(alone["code"], "bad_request", "{alone}");
    let other = ask(&session, "stems", json!({"word": "dad", "class": unknown}));
    assert_eq!(other["code"], "bad_request", "{other}");
    let extra = ask(&session, "stems", json!({"words": ["dad"], "max": 3}));
    assert_eq!(extra["code"], "bad_request", "{extra}");
}

#[test]
fn a_single_word_is_a_list_of_one_and_word_alone_is_not_a_request() {
    let session = session(GUESSING);
    let alone = ask(&session, "stems", json!({"word": "dad"}));
    assert_eq!(alone["code"], "bad_request", "{alone}");
    assert!(
        alone["message"].as_str().unwrap().contains("words"),
        "{alone}"
    );
    let mixed = ask(&session, "stems", json!({"words": ["dad"], "word": "dad"}));
    assert_eq!(mixed["code"], "bad_request", "{mixed}");
    let neither = ask(&session, "stems", json!({"timeoutMs": 100}));
    assert_eq!(neither["code"], "bad_request", "{neither}");
    let empty = ask(&session, "stems", json!({"words": []}));
    assert_eq!(empty["code"], "bad_request", "{empty}");
    let blank = ask(&session, "stems", json!({"words": ["dad", ""]}));
    assert_eq!(blank["code"], "bad_request", "{blank}");
    assert!(
        blank["message"].as_str().unwrap().contains("words[1]"),
        "{blank}"
    );
}

/// The cap is the server's, not a request field: 500 are answered, 501 are refused before any parse.
#[test]
fn more_than_five_hundred_words_are_refused() {
    let session = session(GUESSING);
    let refused = ask(&session, "stems", json!({"words": vec!["dad"; 501]}));
    assert_eq!(refused["type"], "error", "{refused}");
    assert_eq!(refused["code"], "bad_request", "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("500"),
        "{refused}"
    );
    let accepted = ask(
        &session,
        "stems",
        json!({"words": vec!["ga"; 500], "timeoutMs": 10000}),
    );
    assert_eq!(
        accepted["results"].as_array().unwrap().len(),
        500,
        "{accepted}"
    );
    assert_eq!(accepted["complete"], true, "{accepted}");
}

#[test]
fn a_batch_answers_every_word_in_input_order() {
    let session = session(GUESSING);
    let answer = ask(&session, "stems", json!({"words": ["ga", "dad", "ga"]}));
    assert_eq!(answer["complete"], true, "{answer}");
    assert!(answer.get("stopReason").is_none() && answer.get("done").is_none());
    let results = answer["results"].as_array().unwrap();
    let words: Vec<&str> = results
        .iter()
        .map(|r| r["word"].as_str().unwrap())
        .collect();
    assert_eq!(words, ["ga", "dad", "ga"]);
    assert_eq!(results[0]["status"], "accepted");
    assert_eq!(results[1]["status"], "choices");
    // A word's answer does not depend on its neighbours.
    assert_eq!(results[1], one(&session, "dad"));
}

#[test]
fn limit_is_optional_and_counts_stems() {
    // `dadd` is the stem `dadd`, `dad` plus `-d` and `da` plus `-dd`: three stems.
    let session = session(&grown(1, 2));
    let all = ask_without_deadline(&session, json!({"words": ["dadd"]}));
    assert_eq!(proposals(&all["results"][0]).len(), 3, "{all}");
    assert!(all["results"][0].get("stopReason").is_none(), "{all}");
    assert_eq!(all["results"][0]["complete"], true, "{all}");
    let five = ask_without_deadline(&session, json!({"words": ["dadd"], "limit": 5}));
    assert_eq!(proposals(&five["results"][0]).len(), 3, "{five}");
    assert!(five["results"][0].get("stopReason").is_none(), "{five}");
    let two = ask_without_deadline(&session, json!({"words": ["dadd"], "limit": 2}));
    assert_eq!(proposals(&two["results"][0]).len(), 2, "{two}");
    assert_eq!(two["results"][0]["stopReason"], "max_choices", "{two}");
    let one = ask_without_deadline(&session, json!({"words": ["dadd"], "limit": 1}));
    assert_eq!(proposals(&one["results"][0]).len(), 1, "{one}");
    assert_eq!(one["results"][0]["stopReason"], "max_choices", "{one}");
    assert_eq!(
        one["complete"], true,
        "a word's cap does not stop the batch: {one}"
    );
    // The limited answers are the head of the unlimited one.
    let stems = |a: &Value| -> Vec<Value> {
        proposals(&a["results"][0])
            .iter()
            .map(|c| c["stem"].clone())
            .collect()
    };
    assert_eq!(stems(&two), stems(&all)[..2].to_vec());
    let refused = ask(&session, "stems", json!({"words": ["dad"], "limit": 0}));
    assert_eq!(refused["code"], "bad_request", "{refused}");
    let preview_limit = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "da", "class": format!("sig_{}", "0".repeat(64)), "limit": 2}),
    );
    assert_eq!(preview_limit["code"], "bad_request", "{preview_limit}");
}

#[test]
fn stem_requests_change_neither_the_config_hash_nor_check_verdicts_nor_the_lexicon() {
    let check = json!({"checks": [{"word": "dad"}, {"word": "ga"}]});
    // The fresh session never saw a stems request; the other asks stems first, so the first check cannot be a cache hit.
    let fresh = session(GUESSING);
    let baseline = ask(&fresh, "check", check.clone());
    let session = session(GUESSING);
    let hash = session.config_hash().to_string();
    let proposal = one(&session, "dad");
    let class = choices(&proposal)[0]["class"]["id"].clone();
    ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "dad", "class": class}),
    );
    let after = ask(&session, "check", check);
    assert_eq!(baseline, after);
    assert_eq!(baseline["results"][0]["status"], "misspelled", "{baseline}");
    assert_eq!(session.config_hash(), hash);
    assert_eq!(after["configHash"], json!(hash));
    let snapshot = session.lexicon().unwrap().snapshot();
    assert!(snapshot.entries().is_empty() && !snapshot.has_roots());
}

#[test]
fn a_cancelled_request_is_an_incomplete_answer_not_an_error() {
    let session = session(GUESSING);
    let cancel = CancelToken::new();
    cancel.cancel();
    let answer = ask_with(&session, "stems", json!({"words": ["dad", "ga"]}), &cancel);
    assert_eq!(answer["complete"], false, "{answer}");
    assert_eq!(answer["stopReason"], "cancelled", "{answer}");
    assert_eq!(
        answer["results"],
        json!([]),
        "nothing finished, so resume at 0: {answer}"
    );
    let fresh = one(&session, "dad");
    assert_eq!(
        fresh["status"], "choices",
        "a stopped answer is not remembered: {fresh}"
    );
}

/// An entry with two parts of speech cannot be given one class signature, so the grammar cannot hold a lexicon.
#[test]
fn a_grammar_that_cannot_hold_a_lexicon_is_a_typed_refusal() {
    let xml = GUESSING.replacen(
        r#"<LexicalEntry id="eGa" partOfSpeech="posN">"#,
        r#"<LexicalEntry id="eGa" partOfSpeech="posN posV">"#,
        1,
    );
    assert_ne!(xml, GUESSING, "the fixture edit must apply");
    let session = session(&xml);
    for fields in [
        json!({"words": ["dad"]}),
        json!({"word": "dad", "stem": "da", "class": format!("sig_{}", "0".repeat(64))}),
    ] {
        let answer = ask(&session, "stems", fields);
        assert_eq!(answer["type"], "error", "{answer}");
        assert_eq!(answer["code"], "lexicon_unavailable", "{answer}");
        let message = answer["message"].as_str().unwrap();
        assert!(
            message.contains("cannot hold added stems") && message.contains("invalid_catalog"),
            "the refusal names the catalog failure it came from: {answer}"
        );
    }
}

fn flagged_session(ids: &[&str]) -> Session {
    let mut grammar = pg_grammar::load(GUESSING).expect("fixture grammar loads");
    grammar
        .syn_features
        .set_proper_noun_pos(ids.iter().map(|id| id.to_string()).collect());
    Session::open(
        std::sync::Arc::new(grammar),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    )
}

/// The class of a choice says `properNoun` only for a POS the grammar flags; the XML grammar carries no flag at all.
#[test]
fn a_choice_class_is_a_proper_noun_only_where_the_grammar_flags_its_part_of_speech() {
    let plain = one(&session(GUESSING), "dad");
    for choice in choices(&plain) {
        assert!(choice["class"].get("properNoun").is_none(), "{plain}");
    }
    let flagged = one(&flagged_session(&["posN"]), "dad");
    let list = choices(&flagged);
    assert!(!list.is_empty(), "{flagged}");
    for choice in list.iter().filter(|c| c["class"]["pos"]["label"] == "N") {
        assert_eq!(choice["class"]["properNoun"], true, "{flagged}");
        // The flag rides beside the class fields, not instead of them.
        assert!(choice["class"]["id"].is_string(), "{flagged}");
    }
    let other = one(&flagged_session(&["posV"]), "dad");
    for choice in choices(&other) {
        let verb = choice["class"]["pos"]["label"] == "V";
        assert_eq!(choice["class"].get("properNoun").is_some(), verb, "{other}");
    }
    // A preview carries it too.
    let first_noun = list
        .iter()
        .find(|c| c["class"]["pos"]["label"] == "N")
        .expect("a noun choice");
    let class = first_noun["class"]["id"].clone();
    let preview = ask(
        &flagged_session(&["posN"]),
        "stems",
        json!({"word": "dad", "stem": "da", "class": class}),
    );
    assert_eq!(
        choices(&preview)[0]["class"]["properNoun"],
        true,
        "{preview}"
    );
}

fn keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

fn listed(describe: &Value, path: &str) -> Vec<String> {
    let mut list: Vec<String> = describe["choice"][path]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    list.sort();
    list
}

/// `--describe` lists the fields an answer carries; a flagged class with `detail: true` shows every one of them.
#[test]
fn the_choice_class_and_parse_keys_equal_what_describe_lists() {
    let describe = pg_service::ops::stems::describe();
    let session = flagged_session(&["posN"]);
    let proposal = ask(&session, "stems", json!({"words": ["dad"], "detail": true}));
    // The flagged class (posN) carries every key, `properNoun` and `detail` included.
    let first = proposals(&proposal["results"][0])
        .iter()
        .find(|choice| choice["classes"][0]["properNoun"] == true)
        .expect("a proper-noun class choice");
    let mut expected_choice_fields = listed(&describe, "fields");
    // ADR 0038 opt-in model-populated fields are omitted until a model emits them.
    expected_choice_fields.retain(|k| k != "suggestedGlosses" && k != "likelyProperNoun");
    assert_eq!(keys(first), expected_choice_fields, "{first}");
    assert_eq!(
        keys(&first["classes"][0]),
        listed(&describe, "class"),
        "{first}"
    );
    assert_eq!(keys(&first["parse"]), listed(&describe, "parse"), "{first}");
    let preview = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "da", "class": first["classes"][0]["id"], "detail": true}),
    );
    let one = &proposals(&preview)[0];
    assert_eq!(keys(one), expected_choice_fields, "{one}");
    assert_eq!(
        keys(&one["classes"][0]),
        listed(&describe, "class"),
        "{one}"
    );
    assert_eq!(keys(&one["parse"]), listed(&describe, "parse"), "{one}");
    assert_eq!(describe["serveOnly"], true);
}

/// The proposed stem is the root of the reading, not some real morpheme's id.
#[test]
fn the_root_of_a_parse_is_the_proposed_stem() {
    let session = session(GUESSING);
    let proposal = one(&session, "dad");
    let list = choices(&proposal);
    assert!(!list.is_empty(), "{proposal}");
    for choice in list {
        let at = choice["parse"]["rootIndex"].as_u64().unwrap() as usize;
        assert_eq!(choice["parse"]["morphemes"][at], choice["stem"], "{choice}");
        let preview = ask(
            &session,
            "stems",
            json!({"word": "dad", "stem": choice["stem"], "class": choice["class"]["id"]}),
        );
        let rows = choices(&preview);
        let one = &rows[0];
        let at = one["parse"]["rootIndex"].as_u64().unwrap() as usize;
        assert_eq!(one["parse"]["morphemes"][at], choice["stem"], "{one}");
    }
}

/// Mode 2 shows the same reading mode 1 does for the same stem and class: the one with the fewest morphemes.
#[test]
fn the_preview_picks_the_same_reading_a_proposal_does() {
    let session = session(GUESSING);
    let proposal = one(&session, "dad");
    for choice in choices(&proposal) {
        let preview = ask(
            &session,
            "stems",
            json!({"word": "dad", "stem": choice["stem"], "class": choice["class"]["id"]}),
        );
        assert_eq!(choices(&preview)[0]["stem"], choice["stem"], "{preview}");
        assert_eq!(choices(&preview)[0]["class"], choice["class"], "{preview}");
    }
}

/// The grammar with `classes` extra noun classes (one per distinct set of MPR features) and `suffixes` suffix rules (`d`, `dd`, ...).
pub(crate) fn grown(classes: usize, suffixes: usize) -> String {
    let mut xml = GUESSING.replacen(
        "</PartsOfSpeech>",
        "</PartsOfSpeech><MorphologicalPhonologicalRuleFeatures>\
         <MorphologicalPhonologicalRuleFeature id=\"m0\">a</MorphologicalPhonologicalRuleFeature>\
         <MorphologicalPhonologicalRuleFeature id=\"m1\">b</MorphologicalPhonologicalRuleFeature>\
         <MorphologicalPhonologicalRuleFeature id=\"m2\">c</MorphologicalPhonologicalRuleFeature>\
         <MorphologicalPhonologicalRuleFeature id=\"m3\">d</MorphologicalPhonologicalRuleFeature>\
         <MorphologicalPhonologicalRuleFeature id=\"m4\">e</MorphologicalPhonologicalRuleFeature>\
         <MorphologicalPhonologicalRuleFeature id=\"m5\">f</MorphologicalPhonologicalRuleFeature>\
         <MorphologicalPhonologicalRuleFeature id=\"m6\">g</MorphologicalPhonologicalRuleFeature>\
         </MorphologicalPhonologicalRuleFeatures>",
        1,
    );
    let entries: String = (1..=classes)
        .map(|k| {
            let rule_features: Vec<String> =
                (0..7).filter(|b| k >> b & 1 == 1).map(|b| format!("m{b}")).collect();
            format!(
                r#"<LexicalEntry id="eC{k}" partOfSpeech="posN" ruleFeatures="{}"><Allomorphs><Allomorph id="aC{k}"><PhoneticShape>g</PhoneticShape></Allomorph></Allomorphs><Gloss>c</Gloss></LexicalEntry>"#,
                rule_features.join(" ")
            )
        })
        .collect();
    xml = xml.replacen(
        "</LexicalEntries>",
        &format!("{entries}</LexicalEntries>"),
        1,
    );
    if suffixes > 0 {
        let start = xml.find("<MorphologicalRule id=\"mrEd\"").unwrap();
        let end = xml[start..].find("</MorphologicalRule>").unwrap()
            + start
            + "</MorphologicalRule>".len();
        let template = xml[start..end].to_string();
        let mut rules = String::new();
        let mut ids = String::from("mrEd");
        for n in 2..2 + suffixes {
            let rule = template
                .replace("mrEd", &format!("mrS{n}"))
                .replace("subEd", &format!("subS{n}"))
                .replace("PAST", &format!("S{n}"))
                .replace(
                    "<PhoneticShape>+d</PhoneticShape>",
                    &format!("<PhoneticShape>+{}</PhoneticShape>", "d".repeat(n)),
                );
            rules.push_str(&rule);
            ids.push_str(&format!(" mrS{n}"));
        }
        xml = xml.replacen(
            "</MorphologicalRule>",
            &format!("</MorphologicalRule>{rules}"),
            1,
        );
        xml = xml.replacen(
            "morphologicalRules=\"mrEd\"",
            &format!("morphologicalRules=\"{ids}\""),
            1,
        );
    }
    xml
}

#[test]
fn more_qualifying_choices_than_the_limit_say_max_choices() {
    let session = session(&grown(2, 0));
    let answer = ask_without_deadline(&session, json!({"words": ["dad"], "limit": 1}));
    let answer = answer["results"][0].clone();
    assert_eq!(proposals(&answer).len(), 1, "{answer}");
    assert_eq!(answer["complete"], false, "{answer}");
    assert_eq!(answer["stopReason"], "max_choices", "{answer}");
}

#[test]
fn the_request_deadline_stops_a_proposal_and_says_so() {
    let session = session(&grown(70, 9));
    let answer = ask(
        &session,
        "stems",
        json!({"words": ["dadddddddddd"], "timeoutMs": 1}),
    );
    assert_eq!(answer["complete"], false, "{answer}");
    assert_eq!(answer["stopReason"], "deadline", "{answer}");
    assert_eq!(answer["results"][0]["stopReason"], "deadline", "{answer}");
}

/// A deadline always reports word 0, so resuming at `results.len()` makes progress; later words in flight are dropped.
#[test]
fn a_deadline_reports_the_first_word_incomplete_and_drops_the_rest() {
    let session = session(&grown(70, 9));
    let words = ["dadddddddddd", "dad", "ga"];
    let stopped = ask(&session, "stems", json!({"words": words, "timeoutMs": 1}));
    assert_eq!(stopped["complete"], false, "{stopped}");
    assert_eq!(stopped["stopReason"], "deadline", "{stopped}");
    let done = stopped["results"].as_array().unwrap();
    assert_eq!(done.len(), 1, "{stopped}");
    assert_eq!(done[0]["word"], words[0], "{stopped}");
    assert_eq!(done[0]["complete"], false, "{stopped}");
    assert_eq!(done[0]["stopReason"], "deadline", "{stopped}");
}

/// Resuming at `results.len()` covers the input in order, and a stopped answer was not remembered.
#[test]
fn resuming_at_the_prefix_length_covers_the_input_in_order() {
    let session = session(&grown(70, 9));
    let words: Vec<&str> = ["dadddddddddd", "ga", "dad"].repeat(3);
    let mut seen: Vec<String> = Vec::new();
    let mut calls = 0;
    while seen.len() < words.len() {
        // The first call is cut at once; the resumes have the time to finish.
        let timeout = if calls == 0 { 1 } else { 10000 };
        let answer = ask(
            &session,
            "stems",
            json!({"words": &words[seen.len()..], "timeoutMs": timeout}),
        );
        let results = answer["results"].as_array().unwrap();
        assert!(
            !results.is_empty(),
            "a deadline always makes progress: {answer}"
        );
        seen.extend(
            results
                .iter()
                .map(|r| r["word"].as_str().unwrap().to_string()),
        );
        calls += 1;
        assert!(calls <= words.len() + 1, "no progress: {answer}");
    }
    assert_eq!(seen, words);
    // The word the first call cut at the deadline is not stuck with that stop when asked again.
    let again = ask_without_deadline(&session, json!({"words": ["dadddddddddd"]}));
    assert_eq!(again["complete"], true, "{again}");
    assert_eq!(again["results"].as_array().unwrap().len(), 1, "{again}");
    assert_ne!(again["results"][0]["stopReason"], "deadline", "{again}");
}

#[test]
fn a_work_or_memory_bound_stops_a_proposal_with_its_own_reason() {
    let work = ask_without_deadline(&session(GUESSING), json!({"words": ["dad"], "maxWork": 1}));
    assert_eq!(
        work["complete"], true,
        "a word's bound is not the request's: {work}"
    );
    let work = &work["results"][0];
    assert_eq!(work["complete"], false, "{work}");
    assert_eq!(work["stopReason"], "work_limit", "{work}");
    assert!(choices(work).is_empty(), "{work}");
    let grammar = std::sync::Arc::new(pg_grammar::load(GUESSING).unwrap());
    let tight = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli()
            .with_work_cap(5_000_000)
            .with_word_mem_cap(Some(1)),
        LoadReport::default(),
    );
    let memory = ask_without_deadline(&tight, json!({"words": ["dad"]}));
    assert_eq!(memory["complete"], true, "{memory}");
    assert_eq!(memory["results"].as_array().unwrap().len(), 1, "{memory}");
    let memory = &memory["results"][0];
    assert_eq!(memory["complete"], false, "{memory}");
    assert_eq!(memory["stopReason"], "memory_limit", "{memory}");
}

/// Every class gets a wildcard, so a grammar's ProperNoun class is proposed and flagged.
#[test]
fn the_proper_noun_class_is_proposed_and_flagged() {
    let xml = GUESSING
        .replacen(
            "</PartsOfSpeech>",
            "<PartOfSpeech id=\"posP\"><Name>P</Name></PartOfSpeech></PartsOfSpeech>",
            1,
        )
        .replacen(
            "</LexicalEntries>",
            r#"<LexicalEntry id="eName" partOfSpeech="posP"><Allomorphs><Allomorph id="aName"><PhoneticShape>gg</PhoneticShape></Allomorph></Allomorphs><Gloss>n</Gloss></LexicalEntry></LexicalEntries>"#,
            1,
        );
    let mut grammar = pg_grammar::load(&xml).expect("fixture grammar loads");
    grammar
        .syn_features
        .set_proper_noun_pos(vec!["posP".to_string()]);
    let session = Session::open(
        std::sync::Arc::new(grammar),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    let answer = one(&session, "dad");
    let list = choices(&answer);
    assert!(!list.is_empty(), "{answer}");
    let proper: Vec<&Value> = list
        .iter()
        .filter(|choice| choice["class"]["pos"]["label"] == "P")
        .collect();
    assert!(!proper.is_empty(), "{answer}");
    for choice in list {
        let is_proper = choice["class"]["pos"]["label"] == "P";
        assert_eq!(
            choice["class"].get("properNoun").is_some_and(|v| v == true),
            is_proper,
            "{answer}"
        );
    }
}

/// A stem that needs affixes from both strata: the class of the lower stratum takes the stem, and every choice re-parses.
#[test]
fn wildcards_respect_strata_and_every_choice_reparses() {
    let session = session(TWO_STRATA);
    let answer = one(&session, "tuzt");
    assert_eq!(answer["status"], "choices", "{answer}");
    for choice in choices(&answer) {
        let again = ask(
            &session,
            "stems",
            json!({"word": "tuzt", "stem": choice["stem"], "class": choice["class"]["id"]}),
        );
        assert_eq!(again["status"], "choices", "{choice} {again}");
    }
    // The lower stratum's verb class takes "mu" through both affixes; the upper stratum's noun class cannot.
    let verb = choices(&answer)
        .iter()
        .find(|c| c["class"]["pos"]["label"] == "V")
        .expect("a verb class")["class"]["id"]
        .clone();
    let both = ask(
        &session,
        "stems",
        json!({"word": "tuzt", "stem": "tu", "class": verb}),
    );
    assert_eq!(both["status"], "choices", "{both}");
    assert_eq!(
        choices(&both)[0]["parse"]["morphemes"]
            .as_array()
            .unwrap()
            .len(),
        3,
        "{both}"
    );
}

fn many_classes(count: usize) -> String {
    let features: String = (0..count)
        .map(|i| format!(r#"<MorphologicalPhonologicalRuleFeature id="m{i}">M{i}</MorphologicalPhonologicalRuleFeature>"#))
        .collect();
    let entries: String = (0..count)
        .map(|i| {
            format!(
                r#"<LexicalEntry id="e{i}" partOfSpeech="posN" ruleFeatures="m{i}"><Allomorphs><Allomorph id="a{i}"><PhoneticShape>ga</PhoneticShape></Allomorph></Allomorphs><Gloss>g{i}</Gloss></LexicalEntry>"#
            )
        })
        .collect();
    GUESSING
        .replacen(
            "<CharacterDefinitionTable",
            &format!("<MorphologicalPhonologicalRuleFeatures>{features}</MorphologicalPhonologicalRuleFeatures><CharacterDefinitionTable"),
            1,
        )
        .replacen("<LexicalEntries>", &format!("<LexicalEntries>{entries}"), 1)
}

#[test]
fn more_classes_than_the_cap_gives_an_incomplete_answer_with_a_count_and_never_hangs() {
    let session = session(&many_classes(600));
    let classes = stem_classes(&ask(&session, "inventory", json!({}))).len();
    assert!(classes > 512, "{classes}");
    let answer = ask_without_deadline(&session, json!({"words": ["dad"]}));
    assert_eq!(answer["complete"], true, "{answer}");
    assert_eq!(answer["results"].as_array().unwrap().len(), 1, "{answer}");
    let answer = answer["results"][0].clone();
    // The wire result: the cap is the stop, with the count left untried and the code in `limits`.
    assert_eq!(answer["status"], "choices", "{answer}");
    assert_eq!(answer["complete"], false, "{answer}");
    assert_eq!(answer["stopReason"], "classes_capped", "{answer}");
    assert!(limits(&answer).contains(&"classes_capped"), "{answer}");
    // Each analysis word meets the classes it can unify with: what was tried (512) and what was not cover more than one word's classes.
    let not_tried = answer["classesNotTried"].as_u64().unwrap() as usize;
    assert!(512 + not_tried > classes, "{answer}");
    // The whole word meets every class the cap lets through and is one choice (#1256), so nothing else was reached; the cap wins over `max_choices`: one stopReason per word.
    assert_eq!(proposals(&answer).len(), 1, "{answer}");
    assert!(choices(&answer).len() > 100, "{answer}");
}

/// A shape-constrained authored pattern guesses alongside the wildcards, and its (stem, class) is not offered twice.
#[test]
fn an_authored_pattern_and_the_wildcards_give_one_choice_per_stem_and_class() {
    let constrained = GUESSING.replacen(
        r#"<Allomorph id="aPattern"><PhoneticShape>[Any]*</PhoneticShape></Allomorph>"#,
        r#"<Allomorph id="aPattern"><PhoneticShape>d[Any]*</PhoneticShape></Allomorph><Allomorph id="aPlain"><PhoneticShape>gg</PhoneticShape></Allomorph>"#,
        1,
    );
    assert_ne!(constrained, GUESSING, "the fixture edit must apply");
    let session = session(&constrained);
    let answer = one(&session, "dad");
    assert_eq!(answer["status"], "choices", "{answer}");
    let mut seen = std::collections::BTreeSet::new();
    for choice in choices(&answer) {
        assert!(
            seen.insert((
                choice["stem"].clone().to_string(),
                choice["class"]["id"].clone().to_string()
            )),
            "offered twice: {answer}"
        );
    }
    let plain = one(&self::session(GUESSING), "dad");
    assert_eq!(stems_and_classes(&answer), stems_and_classes(&plain));
}

/// An unknown word comes back as its own stem, without segments a deletion rule may have hidden.
#[test]
fn a_surface_deleted_segment_is_not_part_of_the_proposed_stem() {
    let session = session(DELETION);
    let answer = one(&session, "tip");
    let list = choices(&answer);
    assert!(!list.is_empty(), "{answer}");
    // The answer says a stem holding a surface-deleted segment was not looked for.
    assert!(
        limits(&answer).contains(&"hidden_segments_left_out"),
        "{answer}"
    );
    for choice in list {
        assert_eq!(choice["stem"], "tip", "{answer}");
        assert_eq!(
            choice["parse"]["morphemes"].as_array().unwrap().len(),
            1,
            "{answer}"
        );
    }
}

/// A root that holds a segment the surface deletes is offered when the grammar's own roots commonly end in the segment kept.
#[test]
fn a_stem_keeping_a_hidden_segment_is_offered_when_roots_end_like_it() {
    let more = DELETION.replacen(
        "</LexicalEntries>",
        r#"<LexicalEntry id="e3" partOfSpeech="n"><Allomorphs><Allomorph id="a3"><PhoneticShape>pp</PhoneticShape></Allomorph></Allomorphs><MorphemeId>RPP</MorphemeId></LexicalEntry><LexicalEntry id="e4" partOfSpeech="n"><Allomorphs><Allomorph id="a4"><PhoneticShape>tp</PhoneticShape></Allomorph></Allomorphs><MorphemeId>RTP</MorphemeId></LexicalEntry></LexicalEntries>"#,
        1,
    );
    assert_ne!(more, DELETION, "the fixture edit must apply");
    let answer = one(&session(&more), "tip");
    let stems: Vec<&str> = proposals(&answer)
        .iter()
        .map(|c| c["stem"].as_str().unwrap())
        .collect();
    assert!(stems.contains(&"taip"), "{answer}");
    assert!(stems.contains(&"tip"), "{answer}");
}

/// A stem that keeps a hidden segment is a choice like any other: sent back as a preview with its class it gives the same parse.
#[test]
fn a_stem_keeping_a_hidden_segment_previews_back_to_the_word() {
    let more = DELETION.replacen(
        "</LexicalEntries>",
        r#"<LexicalEntry id="e3" partOfSpeech="n"><Allomorphs><Allomorph id="a3"><PhoneticShape>pp</PhoneticShape></Allomorph></Allomorphs><MorphemeId>RPP</MorphemeId></LexicalEntry><LexicalEntry id="e4" partOfSpeech="n"><Allomorphs><Allomorph id="a4"><PhoneticShape>tp</PhoneticShape></Allomorph></Allomorphs><MorphemeId>RTP</MorphemeId></LexicalEntry></LexicalEntries>"#,
        1,
    );
    let session = session(&more);
    let answer = one(&session, "tip");
    let kept = choices(&answer)
        .into_iter()
        .find(|choice| choice["stem"] == "taip")
        .unwrap_or_else(|| panic!("no stem keeping the hidden segment: {answer}"));
    let preview = ask(
        &session,
        "stems",
        json!({"word": "tip", "stem": kept["stem"], "class": kept["class"]["id"]}),
    );
    assert_eq!(choices(&preview).len(), 1, "{preview}");
}

/// Where a segment has two spellings the stem is written the way the word was typed, and the stem previews back to it.
#[test]
fn a_proposed_stem_keeps_the_spelling_the_word_was_typed_in() {
    let session = session(DELETION);
    let answer = one(&session, "tib");
    let list = choices(&answer);
    assert!(!list.is_empty(), "{answer}");
    for choice in list {
        assert_eq!(choice["stem"], "tib", "{answer}");
        let preview = ask(
            &session,
            "stems",
            json!({"word": "tib", "stem": choice["stem"], "class": choice["class"]["id"]}),
        );
        assert_eq!(choices(&preview).len(), 1, "{preview}");
    }
}

fn stem_classes(answer: &Value) -> &Vec<Value> {
    answer["stemClasses"]
        .as_array()
        .unwrap_or_else(|| panic!("no stemClasses: {answer}"))
}

/// Every class a `stems` proposal or preview names is listed by `inventory`, with the same fields, because both read one catalog.
#[test]
fn every_stems_choice_class_is_in_the_inventory_stem_classes() {
    for session in [session(GUESSING), flagged_session(&["posN"])] {
        let inventory = ask(&session, "inventory", json!({}));
        // A choice's class has no `info`: the inventory item minus `info` is the class.
        let listed: Vec<Value> = stem_classes(&inventory)
            .iter()
            .map(|class| {
                let mut class = class.clone();
                class.as_object_mut().unwrap().remove("info");
                class
            })
            .collect();
        assert!(!listed.is_empty(), "{inventory}");
        let proposal = one(&session, "dad");
        assert!(!choices(&proposal).is_empty(), "{proposal}");
        for choice in choices(&proposal) {
            assert!(
                listed.contains(&choice["class"]),
                "choice class {} is not in {inventory}",
                choice["class"]
            );
        }
        let preview = ask(
            &session,
            "stems",
            json!({"word": "dad", "stem": choices(&proposal)[0]["stem"], "class": choices(&proposal)[0]["class"]["id"]}),
        );
        assert!(listed.contains(&choices(&preview)[0]["class"]), "{preview}");
    }
}

/// `properNoun` follows the catalog flag only; absent means unknown or not a proper noun.
#[test]
fn inventory_stem_classes_flag_proper_nouns_only_from_the_catalog() {
    let plain = ask(&session(GUESSING), "inventory", json!({}));
    for class in stem_classes(&plain) {
        assert!(class.get("properNoun").is_none(), "{plain}");
    }
    let flagged = ask(&flagged_session(&["posN"]), "inventory", json!({}));
    assert!(stem_classes(&flagged)
        .iter()
        .any(|class| class["pos"]["id"] == "posN" && class["properNoun"] == true));
    for class in stem_classes(&flagged) {
        if class["pos"]["id"] != "posN" {
            assert!(class.get("properNoun").is_none(), "{flagged}");
        }
    }
}

/// A grammar that cannot hold added stems omits the field rather than listing nothing, and the rest of the answer stands.
#[test]
fn inventory_omits_stem_classes_for_a_grammar_without_a_lexicon() {
    let xml = GUESSING.replacen(
        r#"<LexicalEntry id="eGa" partOfSpeech="posN">"#,
        r#"<LexicalEntry id="eGa" partOfSpeech="posN posV">"#,
        1,
    );
    let answer = ask(&session(&xml), "inventory", json!({}));
    assert_eq!(answer["type"], "result", "{answer}");
    assert!(answer.get("stemClasses").is_none(), "{answer}");
    assert_eq!(answer["complete"], true, "{answer}");
}

/// `--describe` names every field of an `inventory` answer and of a stem class.
#[test]
fn inventory_describe_lists_the_answer_and_stem_class_keys() {
    let describe = pg_service::ops::inventory::describe();
    let sorted = |path: &str| {
        let mut list: Vec<String> = describe[path]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        list.sort();
        list
    };
    let inventory = ask(
        &flagged_session(&["posN"]),
        "inventory",
        json!({"includeRootClasses": true}),
    );
    let mut answer_keys = keys(&inventory);
    answer_keys.retain(|k| !["id", "op", "type", "configHash", "grammarId"].contains(&k.as_str()));
    assert_eq!(answer_keys, sorted("answer"), "{inventory}");
    let proper = stem_classes(&inventory)
        .iter()
        .find(|class| class.get("properNoun").is_some())
        .expect("a flagged class");
    assert_eq!(keys(proper), sorted("stemClassFields"));
}

/// A work bound that ends inside the stem classes says so instead of listing a short set as complete.
#[test]
fn a_work_bound_inside_the_stem_classes_is_an_incomplete_answer() {
    let session = session(&grown(5, 0));
    let full = ask(&session, "inventory", json!({}));
    let total = stem_classes(&full).len();
    assert!(total > 1, "{full}");
    let spent = full["classes"].as_array().unwrap().len()
        + full["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| 1 + f["values"].as_array().unwrap().len())
            .sum::<usize>();
    let cut = ask(&session, "inventory", json!({"maxWork": spent + 1}));
    assert_eq!(cut["complete"], false, "{cut}");
    assert_eq!(cut["stopReason"], "work_limit", "{cut}");
    assert_eq!(stem_classes(&cut).len(), 1, "{cut}");
}

#[test]
fn inventory_feature_abbreviations_map_standard_and_warn_undefined() {
    let empty_reply = ask(&session(GUESSING), "inventory", json!({}));
    let empty_abbr = &empty_reply["featureAbbreviations"];
    assert!(
        !empty_abbr["standard"].as_array().unwrap().is_empty(),
        "{empty_reply}"
    );
    assert_eq!(empty_abbr["grammar"], json!([]), "{empty_reply}");
    assert_eq!(empty_abbr["undefined"], json!([]), "{empty_reply}");

    let with_features = GUESSING.replacen(
        "</PartsOfSpeech>",
        concat!(
            "</PartsOfSpeech>",
            "<HeadFeatures>",
            "<SymbolicFeature id=\"fNum\"><Name>num</Name><Symbols>",
            "<Symbol id=\"sSg\">sg</Symbol>",
            "<Symbol id=\"s1Sg\">1SG</Symbol>",
            "<Symbol id=\"sPl\"> pl </Symbol>",
            "<Symbol id=\"sCustom\">customX</Symbol>",
            "</Symbols></SymbolicFeature>",
            "</HeadFeatures>",
            "<FootFeatures>",
            "<SymbolicFeature id=\"fTense\"><Name>tense</Name><Symbols>",
            "<Symbol id=\"sSgDup\">sg</Symbol>",
            "<Symbol id=\"sPstPfv\">PST.PFV</Symbol>",
            "<Symbol id=\"sWeird\">weirdFeat</Symbol>",
            "</Symbols></SymbolicFeature>",
            "</FootFeatures>",
        ),
        1,
    );
    let reply = ask(&session(&with_features), "inventory", json!({}));
    let abbr = &reply["featureAbbreviations"];
    assert_eq!(
        abbr["grammar"],
        json!([
            {"abbreviation": "1SG", "fullForm": "first person singular", "standard": true},
            {"abbreviation": "customX", "standard": false},
            {"abbreviation": "pl", "fullForm": "plural", "standard": true},
            {"abbreviation": "PST.PFV", "fullForm": "past perfective", "standard": true},
            {"abbreviation": "sg", "fullForm": "singular", "standard": true},
            {"abbreviation": "weirdFeat", "standard": false},
        ]),
        "{reply}"
    );
    assert_eq!(
        abbr["undefined"],
        json!(["customX", "weirdFeat"]),
        "{reply}"
    );
}

/// Where one character definition has an independent and a dependent spelling, the stem is spelled as the word was typed.
#[test]
fn a_proposed_stem_uses_the_vowel_sign_the_word_was_typed_with() {
    let tamil = GUESSING.replacen(
        "<Representation>d</Representation>",
        "<Representation>\u{0B90}</Representation><Representation>\u{0BC8}</Representation>",
        1,
    );
    assert_ne!(tamil, GUESSING, "the fixture edit must apply");
    let session = session(&tamil);
    let word = "\u{0BC8}a\u{0BC8}";
    let answer = one(&session, word);
    assert_eq!(answer["status"], "choices", "{answer}");
    for choice in choices(&answer) {
        let stem = choice["stem"].as_str().unwrap();
        assert!(
            !stem.contains('\u{0B90}'),
            "independent vowel offered: {answer}"
        );
        assert!(stem.contains('\u{0BC8}'), "{answer}");
    }
}

pub(crate) fn stems_of(answer: &Value) -> Vec<&str> {
    proposals(&answer["results"][0])
        .iter()
        .map(|c| c["stem"].as_str().unwrap())
        .collect()
}

/// `xcccb` is `x` + `-c` up to three times + `-b`. `-c` is one morpheme however often it applies, so `xcc`, `xc` and `x` all have three morphemes and the stem breaks the tie: with two choices wanted the answer is `xccc` then `x`, the same as when no early stop is possible. Stopping at the first word with more rule applications offered `xcc`.
#[test]
fn the_early_stop_ranks_by_morphemes_not_by_rule_applications() {
    let session = session(LEVELS);
    let unbounded = ask_without_deadline(&session, json!({"words": ["xcccb"], "limit": 5}));
    assert_eq!(
        stems_of(&unbounded),
        ["xccc", "x", "xc", "xcc"],
        "{unbounded}"
    );
    let two = ask_without_deadline(&session, json!({"words": ["xcccb"], "limit": 2}));
    assert_eq!(stems_of(&two), ["xccc", "x"], "{two}");
    assert_eq!(two["results"][0]["stopReason"], "max_choices", "{two}");
}

/// A realizational rule and a compounding rule each add a morpheme at the level the early stop keys on, so the top choices match an unbounded search at every limit.
#[test]
fn realizational_and_compounding_words_keep_their_top_choices_at_every_limit() {
    let session = session(LEVELS);
    for word in ["xsb", "xscb", "xcsb", "xnb", "xnsb", "xncb"] {
        let unbounded = ask(&session, "stems", json!({"words": [word], "limit": 5}));
        let all = stems_of(&unbounded);
        for limit in 1..=5 {
            let bounded = ask(&session, "stems", json!({"words": [word], "limit": limit}));
            let want: Vec<&str> = all.iter().take(limit).copied().collect();
            assert_eq!(stems_of(&bounded), want, "{word} limit {limit}: {bounded}");
        }
    }
}

/// #1256: a word that five classes parse whole is one choice with the five classes ranked, and the choices that strip an affix follow it, whatever the limit.
#[test]
fn a_stem_parsed_whole_in_five_classes_is_one_choice_with_five_ranked_classes() {
    let session = session(&grown(4, 0));
    let answer = ask(&session, "stems", json!({"words": ["dad"]}));
    let result = &answer["results"][0];
    let list = proposals(result);
    let whole: Vec<_> = list.iter().filter(|c| c["stem"] == "dad").collect();
    assert_eq!(whole.len(), 1, "one choice for the whole word: {result}");
    let classes = whole[0]["classes"].as_array().unwrap();
    assert!(classes.len() >= 5, "its classes: {result}");
    let counts: Vec<u64> = classes
        .iter()
        .map(|c| c["entryCount"].as_u64().unwrap())
        .collect();
    assert!(
        counts.windows(2).all(|w| w[0] >= w[1]),
        "best class first: {counts:?}"
    );
    assert_eq!(
        list[0]["stem"], "dad",
        "no affix, fewest morphemes, first: {result}"
    );
    let segmenting: Vec<_> = list.iter().filter(|c| c["stem"] == "da").collect();
    assert_eq!(
        segmenting.len(),
        1,
        "the suffixed reading follows: {result}"
    );
    assert!(
        segmenting[0]["parse"]["morphemes"]
            .as_array()
            .unwrap()
            .len()
            > 1
    );
    // With a limit of two the same two stems are within it.
    let two = ask(&session, "stems", json!({"words": ["dad"], "limit": 2}));
    assert_eq!(proposals(&two["results"][0]).len(), 2, "{two}");
}

/// A request with no limit that runs out of time is cut and says so: `complete` false with a deadline, never a silent short list.
#[test]
fn an_unlimited_request_that_runs_out_of_time_is_incomplete() {
    let session = session(&grown(4, 0));
    let words: Vec<String> = (0..200)
        .map(|n| format!("d{}", "ad".repeat(1 + n % 6)))
        .collect();
    let answer = ask(&session, "stems", json!({"words": words, "timeoutMs": 1}));
    assert_eq!(answer["complete"], false, "{answer}");
    assert_eq!(answer["stopReason"], "deadline", "{answer}");
    assert!(
        !answer["results"].as_array().unwrap().is_empty(),
        "word 0 always answers: {answer}"
    );
}

/// The wildcard parser is a compiled artifact held per lexicon revision: many requests, words and limits build it once.
#[test]
fn the_wildcard_parser_is_built_once_across_requests() {
    let session = session(&grown(2, 0));
    let lexicon = session.lexicon().unwrap();
    assert_eq!(lexicon.wildcard_builds(), 0);
    for (word, limit) in [("dad", 1), ("dad", 3), ("did", 5), ("dod", 2), ("dad", 4)] {
        let answer = ask(&session, "stems", json!({"words": [word], "limit": limit}));
        assert_eq!(answer["type"], "result", "{answer}");
    }
    assert_eq!(lexicon.wildcard_builds(), 1);
}

/// A lexicon revision change replaces the parser (a stem added now parses, so the wildcard parser must see it).
#[test]
fn a_lexicon_revision_change_rebuilds_the_wildcard_parser() {
    let session = session(&grown(2, 0));
    let lexicon = session.lexicon().unwrap();
    let before = one(&session, "dad");
    assert_eq!(before["status"], "choices", "{before}");
    assert_eq!(lexicon.wildcard_builds(), 1);
    one(&session, "dod");
    assert_eq!(lexicon.wildcard_builds(), 1, "same revision, same parser");
    let class = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(pg_lexicon::AddRequest {
            stem: "dad".into(),
            gloss: String::new(),
            signatures: vec![class],
            expected_revision: None,
        })
        .unwrap();
    let after = one(&session, "dad");
    assert_eq!(after["status"], "accepted", "{after}");
    assert_eq!(lexicon.wildcard_builds(), 2, "the revision moved");
}

/// Every class carries static `info`, the same on `inventory` and on every `stems` choice; `sampleRoots` hold at most three citation forms.
#[test]
fn class_info_is_on_every_class_and_the_same_in_inventory_and_stems() {
    let session = session(GUESSING);
    let inventory = ask(&session, "inventory", json!({}));
    let listed = stem_classes(&inventory);
    assert!(!listed.is_empty(), "{inventory}");
    for class in listed {
        let info = &class["info"];
        assert!(
            info["name"].as_str().is_some_and(|name| !name.is_empty()),
            "{class}"
        );
        assert!(
            info["parts"].as_array().is_some_and(|p| !p.is_empty()),
            "{class}"
        );
        let roots = info["sampleRoots"].as_array().unwrap();
        assert!(roots.len() <= 3, "{class}");
        let distinct: std::collections::BTreeSet<&str> =
            roots.iter().filter_map(Value::as_str).collect();
        assert_eq!(distinct.len(), roots.len(), "{class}");
    }
    // A `stems` reply names each class once in `classInfo`, equal to the inventory's, and its choices carry no `info`.
    let reply = ask(&session, "stems", json!({"words": ["dad"]}));
    let proposal = &reply["results"][0];
    assert!(!proposals(proposal).is_empty(), "{reply}");
    let by_id = |id: &Value| {
        listed
            .iter()
            .find(|class| &class["id"] == id)
            .unwrap_or_else(|| panic!("{id} is not in {inventory}"))
    };
    for choice in proposals(proposal) {
        for class in choice["classes"].as_array().unwrap() {
            assert!(class.get("info").is_none(), "{class}");
            assert_eq!(
                reply["classInfo"][class["id"].as_str().unwrap()],
                by_id(&class["id"])["info"],
                "{reply}"
            );
        }
    }
}

/// A reply whose choices share classes carries each class's info once, however many choices and words name it.
#[test]
fn a_stems_reply_carries_each_classes_info_once() {
    let session = session(&grown(4, 0));
    let reply = ask(
        &session,
        "stems",
        json!({"words": ["dad", "did", "dod", "dadad"]}),
    );
    let mut named = Vec::new();
    for result in reply["results"].as_array().unwrap() {
        for choice in proposals(result) {
            for class in choice["classes"].as_array().unwrap() {
                named.push(class["id"].as_str().unwrap().to_string());
            }
        }
    }
    let distinct: std::collections::BTreeSet<&String> = named.iter().collect();
    assert!(
        named.len() > distinct.len(),
        "the fixture must name a class more than once: {reply}"
    );
    let info = reply["classInfo"].as_object().unwrap();
    assert_eq!(
        info.len(),
        distinct.len(),
        "one entry per distinct class: {reply}"
    );
    for id in &distinct {
        assert!(info.contains_key(id.as_str()), "{id} has no info: {reply}");
    }
    assert!(!reply
        .to_string()
        .replace(&reply["classInfo"].to_string(), "")
        .contains("\"sampleRoots\""));
}

/// A preview carries `classInfo` for the class of its one choice, keyed by that class's id; a reply without choices carries `{}`.
#[test]
fn a_preview_carries_class_info_and_a_reply_without_choices_carries_an_empty_map() {
    let session = session(GUESSING);
    let proposal = one(&session, "dad");
    let class = choices(&proposal)
        .iter()
        .find(|c| c["class"]["pos"]["label"] == "N")
        .expect("a noun choice")["class"]["id"]
        .clone();
    let yes = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "da", "class": class}),
    );
    let info = yes["classInfo"].as_object().expect("classInfo is present");
    let key = class.as_str().unwrap();
    assert!(info.contains_key(key), "{yes}");
    assert_eq!(info.len(), 1, "{yes}");
    assert!(info[key]["name"].is_string() && info[key]["sampleRoots"].is_array());

    let none = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "gg", "class": class}),
    );
    assert_eq!(none["classInfo"], json!({}), "{none}");
    let accepted = ask(&session, "stems", json!({"words": ["ga"]}));
    assert!(choices(&accepted["results"][0]).is_empty(), "{accepted}");
    assert_eq!(accepted["classInfo"], json!({}), "{accepted}");
}

/// A FieldWorks project opened as `serve` opens it; its morphemes carry no `<MorphemeId>`, only the MSA GUID.
fn fieldworks_session() -> Session {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/check-spelling.fwdata");
    let loaded = pg_load::load(
        pg_load::Source::Path(&path),
        &pg_load::LoadOptions::default(),
    )
    .expect("the FieldWorks fixture loads");
    Session::open(
        loaded.grammar,
        GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

/// #1393: every affix of a FieldWorks reading is named by its authored key, never by an empty string.
#[test]
fn a_fieldworks_reading_names_every_affix_by_its_authored_key() {
    let session = fieldworks_session();
    let answer = ask(
        &session,
        "stems",
        json!({"words": ["tatét", "tadét", "tatéd", "tadéd", "tattd", "tadd"]}),
    );
    let mut affixed = 0;
    for result in answer["results"].as_array().unwrap() {
        for choice in result["choices"].as_array().unwrap_or(&Vec::new()) {
            let parse = &choice["parse"];
            let root = parse["rootIndex"].as_u64().map(|i| i as usize);
            for (at, morpheme) in parse["morphemes"].as_array().unwrap().iter().enumerate() {
                if Some(at) == root {
                    continue;
                }
                affixed += 1;
                let key = morpheme.as_str().unwrap();
                assert!(
                    key.len() == 36 && key.matches('-').count() == 4,
                    "an affix key is the MSA GUID, got {key:?}: {result}"
                );
            }
        }
    }
    assert!(
        affixed > 0,
        "the fixture must yield an affixed reading: {answer}"
    );
}

#[test]
fn morpheme_info_describes_affixes_and_omits_roots_in_proposals_and_preview() {
    let session_no_gloss = session(GUESSING);
    let reply = ask(&session_no_gloss, "stems", json!({"words": ["dad"]}));
    let proposal = &reply["results"][0];
    let suffixed = proposals(proposal)
        .iter()
        .find(|c| c["stem"] == "da")
        .expect("da choice");
    assert_eq!(suffixed["parse"]["morphemes"], json!(["da", "mrEd"]));
    assert_eq!(suffixed["parse"]["rootIndex"], json!(0));
    assert_eq!(
        reply["morphemeInfo"],
        json!({
            "mrEd": {
                "form": "-d",
                "kind": "suffix"
            }
        }),
        "{reply}"
    );
    assert!(reply["morphemeInfo"].get("da").is_none(), "{reply}");
    assert!(reply["morphemeInfo"].get("dad").is_none(), "{reply}");

    // When limit drops the affixed choice, its affix is absent from morphemeInfo.
    let limited = ask(
        &session_no_gloss,
        "stems",
        json!({"words": ["dad"], "limit": 1}),
    );
    assert_eq!(proposals(&limited["results"][0])[0]["stem"], "dad");
    assert_eq!(limited["morphemeInfo"], json!({}), "{limited}");

    // Empty choices and already-accepted words return {}.
    let accepted = ask(&session_no_gloss, "stems", json!({"words": ["ga"]}));
    assert_eq!(accepted["morphemeInfo"], json!({}), "{accepted}");

    // Preview carries morphemeInfo for its choice, or {} when none or root-only.
    let noun_class = choices(proposal)
        .iter()
        .find(|c| c["class"]["pos"]["label"] == "N")
        .expect("noun class")["class"]["id"]
        .clone();
    let preview_yes = ask(
        &session_no_gloss,
        "stems",
        json!({"word": "dad", "stem": "da", "class": noun_class}),
    );
    assert_eq!(
        preview_yes["morphemeInfo"],
        json!({
            "mrEd": {
                "form": "-d",
                "kind": "suffix"
            }
        }),
        "{preview_yes}"
    );
    let preview_root_only = ask(
        &session_no_gloss,
        "stems",
        json!({"word": "dad", "stem": "dad", "class": noun_class}),
    );
    assert_eq!(
        preview_root_only["morphemeInfo"],
        json!({}),
        "{preview_root_only}"
    );
    let preview_none = ask(
        &session_no_gloss,
        "stems",
        json!({"word": "dad", "stem": "gg", "class": noun_class}),
    );
    assert_eq!(preview_none["morphemeInfo"], json!({}), "{preview_none}");

    // When an affix carries <Gloss>, gloss is included.
    let with_gloss_xml = GUESSING.replace(
        "<MorphemeId>PAST</MorphemeId>",
        "<MorphemeId>PAST</MorphemeId><Gloss>past</Gloss>",
    );
    let session_with_gloss = session(&with_gloss_xml);
    let reply_gloss = ask(&session_with_gloss, "stems", json!({"words": ["dad"]}));
    assert_eq!(
        reply_gloss["morphemeInfo"],
        json!({
            "mrEd": {
                "form": "-d",
                "gloss": "past",
                "kind": "suffix"
            }
        }),
        "{reply_gloss}"
    );
}

#[test]
fn morpheme_info_resolves_fieldworks_affix_and_deduplicates() {
    let session = fieldworks_session();
    let reply = ask(&session, "stems", json!({"words": ["tadét", "tadéd"]}));
    let mut affix_hits = 0;
    let mut sample_choice: Option<(String, String, String)> = None;
    for result in reply["results"].as_array().unwrap() {
        let word = result["word"].as_str().unwrap().to_string();
        for choice in proposals(result) {
            let parse = &choice["parse"];
            let root = parse["rootIndex"].as_u64().map(|i| i as usize);
            for (at, morpheme) in parse["morphemes"].as_array().unwrap().iter().enumerate() {
                if Some(at) == root {
                    continue;
                }
                let key = morpheme.as_str().unwrap();
                assert!(
                    key.len() == 36 && key.matches('-').count() == 4,
                    "parse.morphemes keeps authored MSA GUID, got {key:?}"
                );
                if key == "00000000-0000-0000-0000-000000000202" {
                    affix_hits += 1;
                    if sample_choice.is_none() && parse["morphemes"].as_array().unwrap().len() == 2
                    {
                        let stem = choice["stem"].as_str().unwrap().to_string();
                        let class_id = choice["classes"][0]["id"].as_str().unwrap().to_string();
                        sample_choice = Some((word.clone(), stem, class_id));
                    }
                }
            }
        }
    }
    assert!(
        affix_hits >= 2,
        "expected multiple shared affix hits across choices/words: {reply}"
    );
    assert_eq!(
        reply["morphemeInfo"]["00000000-0000-0000-0000-000000000202"],
        json!({
            "form": "ta-",
            "gloss": "PA",
            "kind": "prefix"
        }),
        "{reply}"
    );
    // Compounded non-root entry carries form + gloss without an affix kind.
    assert_eq!(
        reply["morphemeInfo"]["00000000-0000-0000-0000-000000000102"],
        json!({
            "form": "dé",
            "gloss": "run"
        }),
        "{reply}"
    );

    let (word, stem, class_id) = sample_choice.expect("at least one 2-morpheme affixed choice");
    let preview = ask(
        &session,
        "stems",
        json!({"word": word, "stem": stem, "class": class_id}),
    );
    assert_eq!(
        preview["morphemeInfo"],
        json!({
            "00000000-0000-0000-0000-000000000202": {
                "form": "ta-",
                "gloss": "PA",
                "kind": "prefix"
            }
        }),
        "{preview}"
    );
}

#[test]
fn morpheme_info_handles_multiple_allomorphs_infix_circumfix_and_fallback() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>AffixKinds</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cG"><Representations><Representation>g</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
      <SegmentNaturalClass id="ncG"><Name>G</Name><Segment segment="cG" /></SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrMulti mrInfix mrCircum mrRedup">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrMulti" requiredPartsOfSpeech="posN">
            <Name>multi_suffix</Name>
            <Gloss>PL</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="sub1">
                <MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+a</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
              <MorphologicalSubrule id="sub2">
                <MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+d</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrInfix" requiredPartsOfSpeech="posN">
            <Name>um_infix</Name>
            <Gloss>ACT</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subInf">
                <MorphologicalInput>
                  <PhoneticSequence id="head"><SimpleContext naturalClass="ncG" /></PhoneticSequence>
                  <PhoneticSequence id="tail"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="head" /><InsertSegments><PhoneticShape>um</PhoneticShape></InsertSegments><CopyFromInput index="tail" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrCircum" requiredPartsOfSpeech="posN">
            <Name>ka_an_circum</Name>
            <Gloss>NOM</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subCirc">
                <MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>ka+</PhoneticShape></InsertSegments><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+an</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrRedup" requiredPartsOfSpeech="posN">
            <Name>dup_affix</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subRedup">
                <MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stem" /><CopyFromInput index="stem" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eSeed" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aSeed"><PhoneticShape>ga</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>ga</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = session(xml);
    let reply = ask(
        &session,
        "stems",
        json!({"words": ["gadd", "gumak", "kaddan", "dada"]}),
    );
    let info = reply["morphemeInfo"]
        .as_object()
        .expect("morphemeInfo object");
    assert_eq!(
        info.get("mrMulti"),
        Some(&json!({"form": "-a", "gloss": "PL", "kind": "suffix"})),
        "first allomorph wins deterministically: {reply}"
    );
    assert_eq!(
        info.get("mrInfix"),
        Some(&json!({"form": "-um-", "gloss": "ACT", "kind": "infix"})),
        "{reply}"
    );
    assert_eq!(
        info.get("mrCircum"),
        Some(&json!({"form": "ka- ... -an", "gloss": "NOM", "kind": "circumfix"})),
        "{reply}"
    );
    assert_eq!(
        info.get("mrRedup"),
        Some(&json!({"form": "dup_affix", "kind": "affix"})),
        "{reply}"
    );

    // Blank/whitespace rule <Name> with no InsertSegments falls back cleanly to key/MorphemeId (never whitespace).
    let blank_name_xml = xml.replace("<Name>dup_affix</Name>", "<Name>   </Name>");
    let blank_session = self::session(&blank_name_xml);
    let blank_reply = ask(&blank_session, "stems", json!({"words": ["dada"]}));
    assert_eq!(
        blank_reply["morphemeInfo"].get("mrRedup"),
        Some(&json!({"form": "mrRedup", "kind": "affix"})),
        "{blank_reply}"
    );
}

/// #1262: opt-in `detail: true` generates distinguishing forms across candidate classes, ignores rules where all classes agree, and gives up to 3 representative inflected forms for a 1-class choice.
#[test]
fn stems_detail_returns_differing_forms_across_candidate_classes() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>TwoClassDetail</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech><PartOfSpeech id="posP"><Name>P</Name></PartOfSpeech></PartsOfSpeech>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="clsA">ClassA</MorphologicalPhonologicalRuleFeature>
      <MorphologicalPhonologicalRuleFeature id="clsB">ClassB</MorphologicalPhonologicalRuleFeature>
      <MorphologicalPhonologicalRuleFeatureGroup matchType="any" features="clsA clsB"><Name>inflClasses</Name></MorphologicalPhonologicalRuleFeatureGroup>
    </MorphologicalPhonologicalRuleFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrNeutral mrContrast mrOnlyA mrOnlyB">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrNeutral" requiredPartsOfSpeech="posN">
            <Name>neutral_n</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subNeutral">
                <MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+n</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrContrast" requiredPartsOfSpeech="posN">
            <Name>contrast_k</Name>
            <Gloss>PL</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subContrastA">
                <MorphologicalInput requiredMPRFeatures="clsA"><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+ka</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
              <MorphologicalSubrule id="subContrastB">
                <MorphologicalInput requiredMPRFeatures="clsB"><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+ku</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrOnlyA" requiredPartsOfSpeech="posN">
            <Name>only_a</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subOnlyA">
                <MorphologicalInput requiredMPRFeatures="clsA"><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+a</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrOnlyB" requiredPartsOfSpeech="posN">
            <Name>only_b</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subOnlyB">
                <MorphologicalInput requiredMPRFeatures="clsB"><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+b</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eA" partOfSpeech="posN" ruleFeatures="clsA">
            <Allomorphs><Allomorph id="aA"><PhoneticShape>da</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>a</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eB" partOfSpeech="posN" ruleFeatures="clsB">
            <Allomorphs><Allomorph id="aB"><PhoneticShape>db</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>b</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eP" partOfSpeech="posP">
            <Allomorphs><Allomorph id="aP"><PhoneticShape>du</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>p</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = session(xml);

    // `dd` parses whole in all 3 classes (clsA, clsB, posP); `dda` parses as `dd` + `mrOnlyA` in clsA only (1 class).
    let plain = ask(&session, "stems", json!({"words": ["dd", "dda"]}));
    for result in plain["results"].as_array().unwrap() {
        for choice in proposals(result) {
            assert!(
                choice.get("detail").is_none(),
                "detail must be omitted by default: {choice}"
            );
        }
    }

    let detailed = ask(
        &session,
        "stems",
        json!({"words": ["dd", "dda"], "detail": true}),
    );
    let dd_choice = proposals(&detailed["results"][0])
        .iter()
        .find(|c| c["stem"] == "dd")
        .expect("dd choice");
    let detail = &dd_choice["detail"];
    assert_eq!(detail["complete"], true, "{detail}");
    let by_class = detail["byClass"].as_object().expect("byClass map");
    assert_eq!(by_class.len(), 3, "all three candidate classes: {detail}");

    let class_id = |pred: &dyn Fn(&Value) -> bool| -> String {
        dd_choice["classes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| pred(c))
            .expect("matching class")["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let cls_a = class_id(&|c| {
        c["mpr"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "clsA")
    });
    let cls_b = class_id(&|c| {
        c["mpr"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "clsB")
    });
    let cls_p = class_id(&|c| c["pos"]["id"] == "posP");

    let forms_a = by_class[&cls_a].as_array().unwrap();
    let forms_b = by_class[&cls_b].as_array().unwrap();
    let forms_p = by_class[&cls_p].as_array().unwrap();
    assert!(
        forms_p.is_empty(),
        "particle class has no inflections: {detail}"
    );
    // Shared `mrContrast` produces differing surfaces ("ddka" vs "ddku"); neutral `mrNeutral` (identical "ddn" for clsA and clsB) differs only vs posP.
    assert!(
        forms_a
            .iter()
            .any(|f| f["morphemes"] == json!(["mrContrast"]) && f["surface"] == "ddka"),
        "clsA should show ddka for mrContrast: {detail}"
    );
    assert!(
        forms_b
            .iter()
            .any(|f| f["morphemes"] == json!(["mrContrast"]) && f["surface"] == "ddku"),
        "clsB should show ddku for mrContrast: {detail}"
    );
    assert!(
        forms_a
            .iter()
            .any(|f| f["morphemes"] == json!(["mrOnlyA"]) && f["surface"] == "dda"),
        "clsA should show dda for mrOnlyA: {detail}"
    );
    assert!(
        forms_b
            .iter()
            .any(|f| f["morphemes"] == json!(["mrOnlyB"]) && f["surface"] == "ddb"),
        "clsB should show ddb for mrOnlyB: {detail}"
    );
    // `morphemeInfo` includes metadata for affixes surfaced in `detail`.
    assert_eq!(
        detailed["morphemeInfo"]["mrContrast"],
        json!({"form": "-ka", "gloss": "PL", "kind": "suffix"}),
        "{detailed}"
    );

    // 1-class choice (`dda` -> stem `dd` in clsA only): up to 3 representative inflected forms.
    let dda_choice = proposals(&detailed["results"][1])
        .iter()
        .find(|c| c["stem"] == "dd")
        .expect("dd choice for dda");
    assert_eq!(dda_choice["classes"].as_array().unwrap().len(), 1);
    let one_forms = dda_choice["detail"]["byClass"][&cls_a].as_array().unwrap();
    assert!(
        !one_forms.is_empty() && one_forms.len() <= 3,
        "{dda_choice}"
    );
    assert!(
        one_forms
            .iter()
            .all(|f| !f["morphemes"].as_array().unwrap().is_empty()),
        "1-class representative forms are inflected: {dda_choice}"
    );

    // 1-class choice with no inflections (posP) yields empty forms list.
    let preview_p = ask(
        &session,
        "stems",
        json!({"word": "dd", "stem": "dd", "class": cls_p, "detail": true}),
    );
    let p_forms = proposals(&preview_p)[0]["detail"]["byClass"][&cls_p]
        .as_array()
        .unwrap();
    assert!(p_forms.is_empty(), "{preview_p}");
}

/// #1262: `detail: true` covers only the top 5 choices by default; `detailStems` fetches detail for named follow-up choices; `detail: false`/absent leaves output untouched; tight bounds stop cleanly.
#[test]
fn stems_detail_is_scoped_to_top_five_and_follow_up_detail_stems() {
    let wide_levels = LEVELS.replace("multipleApplication=\"3\"", "multipleApplication=\"6\"");
    let session = session(&wide_levels);
    // `xccccccb` produces >= 7 choices (`xcccccc`, `xccccc`, ..., `x`).
    let plain = ask(&session, "stems", json!({"words": ["xccccccb"]}));
    let plain_choices = proposals(&plain["results"][0]);
    assert!(
        plain_choices.len() >= 6,
        "fixture must yield >= 6 choices: {plain}"
    );
    let plain_false = ask(
        &session,
        "stems",
        json!({"words": ["xccccccb"], "detail": false}),
    );
    assert_eq!(
        plain, plain_false,
        "detail:false must match omitted byte for byte"
    );

    let top5 = ask(
        &session,
        "stems",
        json!({"words": ["xccccccb"], "detail": true}),
    );
    let top5_choices = proposals(&top5["results"][0]);
    assert_eq!(top5_choices.len(), plain_choices.len());
    for (idx, choice) in top5_choices.iter().enumerate() {
        if idx < 5 {
            assert!(
                choice.get("detail").is_some(),
                "choice {idx} must have detail: {choice}"
            );
        } else {
            assert!(
                choice.get("detail").is_none(),
                "choice {idx} beyond top 5 must omit detail: {choice}"
            );
        }
    }

    // Follow-up request names choice[5] via `detailStems`.
    let sixth = top5_choices[5]["stem"].as_str().unwrap().to_string();
    let followup = ask(
        &session,
        "stems",
        json!({"words": ["xccccccb"], "detail": true, "detailStems": [sixth]}),
    );
    for choice in proposals(&followup["results"][0]) {
        if choice["stem"] == sixth {
            assert!(choice.get("detail").is_some(), "{choice}");
        } else {
            assert!(choice.get("detail").is_none(), "{choice}");
        }
    }

    // Custom `detailLimit: 2`.
    let top2 = ask(
        &session,
        "stems",
        json!({"words": ["xccccccb"], "detail": true, "detailLimit": 2}),
    );
    for (idx, choice) in proposals(&top2["results"][0]).iter().enumerate() {
        assert_eq!(choice.get("detail").is_some(), idx < 2, "{choice}");
    }

    // Tight `maxWork` bound stops detail cleanly with `complete: false` rather than hanging or panicking.
    let bounded = ask_without_deadline(
        &session,
        json!({"words": ["xccccccb"], "detail": true, "detailLimit": 1, "maxWork": 1}),
    );
    if let Some(first) = proposals(&bounded["results"][0]).first() {
        if let Some(detail) = first.get("detail") {
            assert_eq!(detail["complete"], false, "{detail}");
            assert_eq!(detail["stopReason"], "work_limit", "{detail}");
        }
    }

    // Validation refusals for invalid `detail*` combinations.
    for bad in [
        json!({"words": ["xccccccb"], "detailStems": ["x"]}),
        json!({"words": ["xccccccb"], "detailLimit": 2}),
        json!({"words": ["xccccccb"], "detail": true, "detailLimit": 0}),
        json!({"words": ["xccccccb"], "detail": true, "detailStems": []}),
        json!({"words": ["xccccccb"], "detail": true, "detailLimit": 2, "detailStems": ["x"]}),
        json!({"word": "xccccccb", "stem": "x", "class": plain_choices[0]["classes"][0]["id"], "detail": true, "detailStems": ["x"]}),
    ] {
        let err = ask(&session, "stems", bad.clone());
        assert_eq!(err["type"], "error", "{bad}: {err}");
        assert_eq!(err["code"], "bad_request", "{bad}: {err}");
    }
}

/// #1262: word-level bounds (`classes_capped`) do not abort `detail`, server `work_cap` constrains `SynthesisBudget` independently of `propose`, and mid-probe truncation drops incomplete partial rows.
#[test]
fn stems_detail_runs_after_word_bound_and_enforces_server_work_cap() {
    let mprs: String = (0..32)
        .map(|i| format!(r#"<MorphologicalPhonologicalRuleFeature id="m{i:02}">M{i:02}</MorphologicalPhonologicalRuleFeature>"#))
        .collect();
    let entries: String = (0..32)
        .map(|i| format!(r#"<LexicalEntry id="e{i:02}" partOfSpeech="posN" ruleFeatures="m{i:02}"><Allomorphs><Allomorph id="a{i:02}"><PhoneticShape>b</PhoneticShape></Allomorph></Allomorphs><Gloss>g{i:02}</Gloss></LexicalEntry>"#))
        .collect();
    let cap_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>Cap</Name>
  <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
  <MorphologicalPhonologicalRuleFeatures>{mprs}<MorphologicalPhonologicalRuleFeatureGroup matchType="any" features="{grp}"><Name>inflClasses</Name></MorphologicalPhonologicalRuleFeatureGroup></MorphologicalPhonologicalRuleFeatures>
  <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
    <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cC"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
  <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
  <Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrC"><Name>Main</Name>
    <MorphologicalRuleDefinitions>
      <MorphologicalRule id="mrC" requiredPartsOfSpeech="posN" multipleApplication="20"><Name>c</Name><MorphologicalSubrules><MorphologicalSubrule id="subC">
        <MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
        <MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+c</PhoneticShape></InsertSegments></MorphologicalOutput>
      </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
    </MorphologicalRuleDefinitions>
    <LexicalEntries>{entries}</LexicalEntries>
  </Stratum></Strata>
</Language></HermitCrabInput>"#,
        grp = (0..32)
            .map(|i| format!("m{i:02}"))
            .collect::<Vec<_>>()
            .join(" "),
    );
    let cap_session = session(&cap_xml);
    let capped = ask_without_deadline(
        &cap_session,
        json!({"words": [format!("a{}", "c".repeat(18))], "detail": true, "detailLimit": 1}),
    );
    assert_eq!(
        capped["results"][0]["stopReason"], "classes_capped",
        "{capped}"
    );
    let cap_detail = &capped["results"][0]["choices"][0]["detail"];
    assert!(
        cap_detail.is_object(),
        "word-level stop must not abort detail: {capped}"
    );
    assert!(
        !cap_detail["byClass"].as_object().unwrap().is_empty(),
        "{cap_detail}"
    );

    // Server `work_cap` enforces `SynthesisBudget` independently of `propose`, and mid-probe truncation drops incomplete rows.
    let many_rules: String = (0..40)
        .map(|i| {
            format!(
                r#"<MorphologicalRule id="mr{i:02}" requiredPartsOfSpeech="posN"><Name>r{i:02}</Name><MorphologicalSubrules><MorphologicalSubrule id="sub{i:02}"><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+a</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
            )
        })
        .collect();
    let many_rule_ids: String = (0..40)
        .map(|i| format!("mr{i:02}"))
        .collect::<Vec<_>>()
        .join(" ");
    let budget_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>BudgetDetail</Name>
  <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
  <MorphologicalPhonologicalRuleFeatures>
    <MorphologicalPhonologicalRuleFeature id="clsA">A</MorphologicalPhonologicalRuleFeature>
    <MorphologicalPhonologicalRuleFeature id="clsB">B</MorphologicalPhonologicalRuleFeature>
    <MorphologicalPhonologicalRuleFeatureGroup matchType="any" features="clsA clsB"><Name>inflClasses</Name></MorphologicalPhonologicalRuleFeatureGroup>
  </MorphologicalPhonologicalRuleFeatures>
  <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
    <SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
  <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
  <Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="{many_rule_ids}"><Name>Main</Name>
    <MorphologicalRuleDefinitions>{many_rules}</MorphologicalRuleDefinitions>
    <LexicalEntries>
      <LexicalEntry id="eA" partOfSpeech="posN" ruleFeatures="clsA"><Allomorphs><Allomorph id="aA"><PhoneticShape>b</PhoneticShape></Allomorph></Allomorphs><Gloss>a</Gloss></LexicalEntry>
      <LexicalEntry id="eB" partOfSpeech="posN" ruleFeatures="clsB"><Allomorphs><Allomorph id="aB"><PhoneticShape>b</PhoneticShape></Allomorph></Allomorphs><Gloss>b</Gloss></LexicalEntry>
    </LexicalEntries>
  </Stratum></Strata>
</Language></HermitCrabInput>"#
    );
    let small_server = Session::open(
        std::sync::Arc::new(pg_grammar::load(&budget_xml).expect("budget_xml loads")),
        GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(400),
        LoadReport::default(),
    );
    let srv_bounded = ask_without_deadline(
        &small_server,
        json!({"words": ["dd"], "detail": true, "detailLimit": 1}),
    );
    assert_eq!(
        srv_bounded["results"][0]["status"], "choices",
        "{srv_bounded}"
    );
    assert!(
        srv_bounded["results"][0].get("stopReason").is_none(),
        "propose succeeds under cap 400: {srv_bounded}"
    );
    let srv_detail = &proposals(&srv_bounded["results"][0])[0]["detail"];
    assert_eq!(srv_detail["complete"], false, "{srv_detail}");
    assert_eq!(srv_detail["stopReason"], "work_limit", "{srv_detail}");

    // Two-class grammar with only shared rules and low `work_cap`: a probe cut off mid-classes never emits a bogus one-sided partial row.
    let same_rules: String = (0..10)
        .map(|i| {
            format!(
                r#"<MorphologicalRule id="mrSame{i}" requiredPartsOfSpeech="posN"><Name>same{i}</Name><MorphologicalSubrules><MorphologicalSubrule id="subSame{i}"><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+a</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
            )
        })
        .collect();
    let same_rule_ids: String = (0..10)
        .map(|i| format!("mrSame{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mid_probe_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>MidProbe</Name>
  <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
  <MorphologicalPhonologicalRuleFeatures>
    <MorphologicalPhonologicalRuleFeature id="clsA">A</MorphologicalPhonologicalRuleFeature>
    <MorphologicalPhonologicalRuleFeature id="clsB">B</MorphologicalPhonologicalRuleFeature>
    <MorphologicalPhonologicalRuleFeatureGroup matchType="any" features="clsA clsB"><Name>inflClasses</Name></MorphologicalPhonologicalRuleFeatureGroup>
  </MorphologicalPhonologicalRuleFeatures>
  <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
    <SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
  <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
  <Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="{same_rule_ids}"><Name>Main</Name>
    <MorphologicalRuleDefinitions>{same_rules}</MorphologicalRuleDefinitions>
    <LexicalEntries>
      <LexicalEntry id="eA" partOfSpeech="posN" ruleFeatures="clsA"><Allomorphs><Allomorph id="aA"><PhoneticShape>b</PhoneticShape></Allomorph></Allomorphs><Gloss>a</Gloss></LexicalEntry>
      <LexicalEntry id="eB" partOfSpeech="posN" ruleFeatures="clsB"><Allomorphs><Allomorph id="aB"><PhoneticShape>b</PhoneticShape></Allomorph></Allomorphs><Gloss>b</Gloss></LexicalEntry>
    </LexicalEntries>
  </Stratum></Strata>
</Language></HermitCrabInput>"#
    );
    let tiny_two = Session::open(
        std::sync::Arc::new(pg_grammar::load(&mid_probe_xml).unwrap()),
        GrammarSource {
            semantic_hash: "ef".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(80),
        LoadReport::default(),
    );
    let mid_res = ask_without_deadline(&tiny_two, json!({"words": ["dd"], "detail": true}));
    let mid_choice = &proposals(&mid_res["results"][0])[0];
    assert_eq!(
        mid_choice["classes"].as_array().unwrap().len(),
        2,
        "propose must include both classes so distinguishing logic runs: {mid_res}"
    );
    let mid_detail = &mid_choice["detail"];
    assert_eq!(mid_detail["complete"], false, "{mid_detail}");
    assert_eq!(mid_detail["stopReason"], "work_limit", "{mid_detail}");
    for (_, forms) in mid_detail["byClass"].as_object().unwrap() {
        assert!(
            forms.as_array().unwrap().is_empty(),
            "incomplete probe must not emit partial forms: {mid_detail}"
        );
    }
}

/// #1262: stratum >= 1 obligatory template probes are not skipped when stratum 0 precedes them.
#[test]
fn stems_detail_probes_stratum_above_zero_templates() {
    let stratum_tmpl_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>Stratum1Tmpl</Name>
  <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
  <MorphologicalPhonologicalRuleFeatures>
    <MorphologicalPhonologicalRuleFeature id="clsA">A</MorphologicalPhonologicalRuleFeature>
    <MorphologicalPhonologicalRuleFeature id="clsB">B</MorphologicalPhonologicalRuleFeature>
    <MorphologicalPhonologicalRuleFeatureGroup matchType="any" features="clsA clsB"><Name>inflClasses</Name></MorphologicalPhonologicalRuleFeatureGroup>
  </MorphologicalPhonologicalRuleFeatures>
  <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
    <SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
    <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
  </SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
  <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
  <Strata>
    <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered"><Name>S0</Name></Stratum>
    <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="">
      <Name>S1</Name>
      <MorphologicalRuleDefinitions>
        <MorphologicalRule id="mrSlot1" requiredPartsOfSpeech="posN"><Name>s1</Name><MorphologicalSubrules>
          <MorphologicalSubrule id="sub1"><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+p</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>
        </MorphologicalSubrules></MorphologicalRule>
        <MorphologicalRule id="mrSlot2" requiredPartsOfSpeech="posN"><Name>s2</Name><MorphologicalSubrules>
          <MorphologicalSubrule id="sub2"><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+k</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>
        </MorphologicalSubrules></MorphologicalRule>
        <MorphologicalRule id="mrSlot3" requiredPartsOfSpeech="posN"><Name>s3</Name><MorphologicalSubrules>
          <MorphologicalSubrule id="sub3A"><MorphologicalInput requiredMPRFeatures="clsA"><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+ka</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>
          <MorphologicalSubrule id="sub3B"><MorphologicalInput requiredMPRFeatures="clsB"><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>+ku</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>
        </MorphologicalSubrules></MorphologicalRule>
      </MorphologicalRuleDefinitions>
      <AffixTemplates>
        <AffixTemplate id="tmplShared" requiredPartsOfSpeech="posN" final="true"><Name>TmplShared</Name>
          <Slot id="sl1" optional="false" morphologicalRules="mrSlot1"><Name>Sl1</Name></Slot>
          <Slot id="sl2" optional="false" morphologicalRules="mrSlot2"><Name>Sl2</Name></Slot>
        </AffixTemplate>
        <AffixTemplate id="tmplDiff" requiredPartsOfSpeech="posN" final="true"><Name>TmplDiff</Name>
          <Slot id="sl3" optional="false" morphologicalRules="mrSlot1"><Name>Sl3</Name></Slot>
          <Slot id="sl4" optional="false" morphologicalRules="mrSlot3"><Name>Sl4</Name></Slot>
        </AffixTemplate>
      </AffixTemplates>
      <LexicalEntries>
        <LexicalEntry id="eA" partOfSpeech="posN" ruleFeatures="clsA"><Allomorphs><Allomorph id="aA"><PhoneticShape>b</PhoneticShape></Allomorph></Allomorphs><Gloss>a</Gloss></LexicalEntry>
        <LexicalEntry id="eB" partOfSpeech="posN" ruleFeatures="clsB"><Allomorphs><Allomorph id="aB"><PhoneticShape>b</PhoneticShape></Allomorph></Allomorphs><Gloss>b</Gloss></LexicalEntry>
      </LexicalEntries>
    </Stratum>
  </Strata>
</Language></HermitCrabInput>"#;
    let s1_res = ask(
        &session(stratum_tmpl_xml),
        "stems",
        json!({"words": ["ddpk"], "detail": true}),
    );
    let s1_detail = &proposals(&s1_res["results"][0])
        .iter()
        .find(|c| c["stem"] == "dd")
        .expect("dd choice via tmplShared")["detail"];
    let mut s1_surfaces: Vec<String> = s1_detail["byClass"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|v| {
            v.as_array()
                .unwrap()
                .iter()
                .map(|f| f["surface"].as_str().unwrap().to_string())
        })
        .collect();
    s1_surfaces.sort();
    assert!(
        s1_surfaces.contains(&"ddpka".to_string()) && s1_surfaces.contains(&"ddpku".to_string()),
        "stratum >= 1 template probe must surface differing template forms: {s1_detail}"
    );
}

/// #1262: FieldWorks `PartOfSpeech` / `MoInflClass` abbreviation and description flow into `inventory.stemClasses` and `stems.classInfo` without altering `grammarId`.
#[test]
fn class_info_carries_fwdata_abbreviation_and_description_without_moving_grammar_id() {
    let dir = tempfile::tempdir().unwrap();
    let base_fwdata = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/check-spelling.fwdata"),
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("base")).unwrap();
    std::fs::create_dir_all(dir.path().join("described")).unwrap();
    let base_path = dir.path().join("base/proj.fwdata");
    std::fs::write(&base_path, &base_fwdata).unwrap();
    let described_fwdata = base_fwdata.replace(
        "<Name>\n<AUni ws=\"en\">Noun</AUni>\n</Name>",
        "<Description>\n<AStr ws=\"en\"><Run ws=\"en\">Common noun class</Run></AStr>\n</Description>\n<Name>\n<AUni ws=\"en\">Noun</AUni>\n</Name>",
    );
    assert_ne!(base_fwdata, described_fwdata);
    let described_path = dir.path().join("described/proj.fwdata");
    std::fs::write(&described_path, &described_fwdata).unwrap();

    let load_fw = |path: &std::path::Path| {
        let loaded = pg_load::load(
            pg_load::Source::Path(path),
            &pg_load::LoadOptions::default(),
        )
        .expect("fwdata loads");
        let semantic_hash = loaded
            .snapshot
            .as_ref()
            .expect("fwdata produces snapshot")
            .grammar_hash();
        let session = Session::open(
            loaded.grammar,
            GrammarSource {
                semantic_hash: semantic_hash.clone(),
                writing_system_digest: None,
            },
            EngineConfig::cli(),
            LoadReport::default(),
        );
        (semantic_hash, session)
    };
    let (base_hash, base_session) = load_fw(&base_path);
    let (desc_hash, desc_session) = load_fw(&described_path);
    assert_eq!(
        base_hash, desc_hash,
        "grammarId semantic hash must not move when Description is added"
    );

    let base_inv = ask(&base_session, "inventory", json!({}));
    let base_noun = stem_classes(&base_inv)
        .iter()
        .find(|c| c["pos"]["label"] == "n")
        .expect("noun class");
    assert_eq!(base_noun["info"]["abbreviation"], "n");
    assert!(
        base_noun["info"].get("description").is_none(),
        "{base_noun}"
    );

    let desc_inv = ask(&desc_session, "inventory", json!({}));
    let desc_noun = stem_classes(&desc_inv)
        .iter()
        .find(|c| c["pos"]["label"] == "n")
        .expect("noun class");
    assert_eq!(desc_noun["info"]["abbreviation"], "n");
    assert_eq!(desc_noun["info"]["description"], "Common noun class");

    let stems_reply = ask(&desc_session, "stems", json!({"words": ["tadét"]}));
    let noun_id = desc_noun["id"].as_str().unwrap();
    if let Some(info) = stems_reply["classInfo"].get(noun_id) {
        assert_eq!(info, &desc_noun["info"]);
    }
}

#[test]
fn group_by_stem_omitted_or_false_leaves_candidates_absent() {
    let session = session(GUESSING);
    let omitted = ask(&session, "stems", json!({"words": ["dad", "da"]}));
    assert_eq!(omitted["type"], "result", "{omitted}");
    assert!(omitted.get("candidates").is_none(), "{omitted}");

    let disabled = ask(
        &session,
        "stems",
        json!({"words": ["dad", "da"], "groupByStem": false}),
    );
    assert_eq!(disabled["type"], "result", "{disabled}");
    assert!(disabled.get("candidates").is_none(), "{disabled}");
}

#[test]
fn group_by_stem_and_word_counts_validation_rejects_bad_requests() {
    let session = session(GUESSING);
    let without_flag = ask(
        &session,
        "stems",
        json!({"words": ["dad"], "wordCounts": {"dad": 3}}),
    );
    assert_eq!(without_flag["type"], "error", "{without_flag}");
    assert_eq!(without_flag["code"], "bad_request", "{without_flag}");

    let preview_flag = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "dad", "class": "sig_".to_string() + &"0".repeat(64), "groupByStem": true}),
    );
    assert_eq!(preview_flag["type"], "error", "{preview_flag}");
    assert_eq!(preview_flag["code"], "bad_request", "{preview_flag}");

    let negative_count = ask(
        &session,
        "stems",
        json!({"words": ["dad"], "groupByStem": true, "wordCounts": {"dad": -1}}),
    );
    assert_eq!(negative_count["type"], "error", "{negative_count}");
    assert_eq!(negative_count["code"], "bad_request", "{negative_count}");

    let float_count = ask(
        &session,
        "stems",
        json!({"words": ["dad"], "groupByStem": true, "wordCounts": {"dad": 1.5}}),
    );
    assert_eq!(float_count["type"], "error", "{float_count}");
    assert_eq!(float_count["code"], "bad_request", "{float_count}");
}

#[test]
fn group_by_stem_groups_across_words_with_counts_dedup_and_morpheme_info() {
    let session = session(GUESSING);
    let reply = ask(
        &session,
        "stems",
        json!({
            "words": ["dad", "da", "da"],
            "groupByStem": true,
            "wordCounts": {"dad": 10, "da": 3}
        }),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    assert_eq!(reply["complete"], true, "{reply}");
    let candidates = reply["candidates"].as_array().expect("candidates array");
    assert_eq!(candidates.len(), 2, "{reply}");

    let first = &candidates[0];
    assert_eq!(first["stem"], "da", "{first}");
    assert_eq!(first["wordCount"], 2, "{first}");
    assert_eq!(first["tokens"], 13, "{first}");
    let words = first["words"].as_array().expect("words array");
    assert_eq!(words.len(), 2, "{first}");
    assert_eq!(words[0]["word"], "dad", "{words:?}");
    assert_eq!(words[0]["count"], 10, "{words:?}");
    assert_eq!(words[0]["parse"]["morphemes"], json!(["da", "mrEd"]));
    assert_eq!(
        words[0]["morphemeInfo"]["mrEd"],
        reply["morphemeInfo"]["mrEd"]
    );
    assert_eq!(words[1]["word"], "da", "{words:?}");
    assert_eq!(words[1]["count"], 3, "{words:?}");
    assert!(words[1].get("morphemeInfo").is_none(), "{words:?}");

    for cls in first["classes"].as_array().unwrap() {
        let id = cls["id"].as_str().unwrap();
        assert!(
            reply["classInfo"].get(id).is_some(),
            "missing classInfo for {id}"
        );
    }

    let second = &candidates[1];
    assert_eq!(second["stem"], "dad", "{second}");
    assert_eq!(second["wordCount"], 1, "{second}");
    assert_eq!(second["tokens"], 10, "{second}");

    // Default count is 1 for words omitted from wordCounts.
    let defaults = ask(
        &session,
        "stems",
        json!({"words": ["dad", "da"], "groupByStem": true}),
    );
    let def_first = &defaults["candidates"][0];
    assert_eq!(def_first["stem"], "da", "{defaults}");
    assert_eq!(def_first["wordCount"], 2, "{defaults}");
    assert_eq!(def_first["tokens"], 2, "{defaults}");
}

#[test]
fn group_by_stem_returns_empty_array_when_no_stems_proposed() {
    let session = session(GUESSING);
    let reply = ask(
        &session,
        "stems",
        json!({"words": ["ga", "zzz"], "groupByStem": true}),
    );
    assert_eq!(reply["type"], "result", "{reply}");
    assert_eq!(reply["complete"], true, "{reply}");
    assert_eq!(reply["candidates"], json!([]), "{reply}");
}

#[test]
fn preview_stops_when_cancelled_or_deadline_passed() {
    let sess = session(GUESSING);
    let class = sess.lexicon().unwrap().catalog().signatures()[0]
        .id
        .as_str()
        .to_string();
    let cancel = CancelToken::new();
    cancel.cancel();
    let cancelled = ask_with(
        &sess,
        "stems",
        json!({"word": "dad", "stem": "da", "class": class}),
        &cancel,
    );
    assert_eq!(cancelled["complete"], false, "{cancelled}");
    assert_eq!(cancelled["stopReason"], "cancelled", "{cancelled}");
    assert_eq!(cancelled["status"], "none", "{cancelled}");

    let mut request = Request::from_value(json!({
        "id": "s",
        "op": "stems",
        "word": "dad",
        "stem": "da",
        "class": class,
    }))
    .expect("a valid request");
    // Set after parsing, which requires 1..=10000 ms, so the deadline is already passed.
    if let Op::Stems(stems) = &mut request.op {
        stems.timeout_ms = Some(0);
    }
    let cancel = CancelToken::new();
    let timed_out = serde_json::to_value(pg_service::handle(
        &sess,
        request,
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    ))
    .unwrap();
    assert_eq!(timed_out["complete"], false, "{timed_out}");
    assert_eq!(timed_out["stopReason"], "deadline", "{timed_out}");
    assert_eq!(timed_out["status"], "none", "{timed_out}");
}

#[test]
fn preview_respects_session_overrides_and_added_roots() {
    let override_id = pg_lexicon::EntryId::from_bytes([2; 16]);
    let official_guid = override_id.to_dotnet_guid_string().unwrap();
    let xml = GUESSING.replace(r#"id="eGa""#, &format!(r#"id="{official_guid}""#));
    assert_ne!(xml, GUESSING);
    let sess = session(&xml);
    let lexicon = sess.lexicon().unwrap();
    let noun = lexicon
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.pos.as_ref().is_some_and(|p| p.label == "N"))
        .unwrap()
        .clone();
    let date = pg_lexicon::LexicalDate::parse("2026-07-22 12:00:00.000").unwrap();
    let doc = pg_lexicon::LexiconDocument {
        schema_version: pg_lexicon::LEXICON_SCHEMA_VERSION,
        grammar_name: "StemsGuess".into(),
        source_grammar_fingerprint: lexicon.source_fingerprint().into(),
        gloss_language: None,
        signatures: vec![noun.clone()],
        entries: vec![
            pg_lexicon::SuppliedEntry {
                id: pg_lexicon::EntryId::from_bytes([1; 16]),
                stem: "aa".into(),
                gloss: String::new(),
                signatures: vec![noun.id.clone()],
                date_created: date.clone(),
                date_modified: date.clone(),
                authority: pg_lexicon::EntryAuthority::Supplied,
                state: pg_lexicon::ValidationState::Active,
            },
            pg_lexicon::SuppliedEntry {
                id: override_id,
                stem: "ga".into(),
                gloss: String::new(),
                signatures: vec![noun.id.clone()],
                date_created: date.clone(),
                date_modified: date,
                authority: pg_lexicon::EntryAuthority::SuppliedOverride {
                    official_entry_id: official_guid.clone(),
                    note: None,
                },
                state: pg_lexicon::ValidationState::Active,
            },
        ],
    };
    lexicon.import_document(doc).unwrap();
    let candidate = pg_lexicon::PreviewCandidate {
        stem: "da",
        signatures: std::slice::from_ref(&noun.id),
    };
    let preview = lexicon.preview_morpher(&[candidate]).unwrap();
    let added = preview.parse_word("aa");
    assert!(
        !added.structured.is_empty(),
        "added root must remain visible"
    );
    let overridden = preview.parse_word("ga");
    assert!(
        overridden
            .structured
            .iter()
            .all(|a| a.provenance != pg_parse::AnalysisProvenance::Grammar),
        "override must keep official entry suppressed: {:?}",
        overridden.structured
    );
    assert!(
        overridden.structured.iter().any(|a| matches!(
            &a.provenance,
            pg_parse::AnalysisProvenance::SuppliedOverride {
                overridden_grammar_entry_id,
                ..
            } if overridden_grammar_entry_id == &official_guid
        )),
        "override root must remain visible: {:?}",
        overridden.structured
    );
    let reply = ask(
        &sess,
        "stems",
        json!({"word": "dad", "stem": "da", "class": noun.id.as_str()}),
    );
    assert_eq!(reply["status"], "choices", "{reply}");
    assert_eq!(choices(&reply)[0]["stem"], "da", "{reply}");
}
