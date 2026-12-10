//! `stems` through `handle()`: proposals, the preview, and that a stem request leaves the session's answers alone.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GUESSING: &str = include_str!("data/stems-guess.xml");
const NON_GUESSING: &str = include_str!("data/suggest-diacritic.xml");

fn session(xml: &str) -> Session {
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
        Ok(request) => pg_service::handle(session, request, &CallCtx { cancel }),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    ask_with(session, op, fields, &CancelToken::new())
}

fn choices(answer: &Value) -> &Vec<Value> {
    answer["choices"]
        .as_array()
        .unwrap_or_else(|| panic!("no choices: {answer}"))
}

#[test]
fn an_unknown_word_gets_ranked_stem_choices_in_the_grammars_classes() {
    let session = session(GUESSING);
    let answer = ask(&session, "stems", json!({"word": "dad"}));
    assert_eq!(answer["status"], "choices", "{answer}");
    assert_eq!(answer["complete"], true, "{answer}");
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
        assert_eq!(choice["class"]["pos"]["label"], "N", "{answer}");
    }
}

#[test]
fn a_word_the_grammar_accepts_needs_no_stem() {
    let session = session(GUESSING);
    let answer = ask(&session, "stems", json!({"word": "ga"}));
    assert_eq!(answer["status"], "accepted", "{answer}");
    assert_eq!(choices(&answer).len(), 0);
}

#[test]
fn a_grammar_without_a_lexical_pattern_cannot_propose() {
    let session = session(NON_GUESSING);
    let answer = ask(&session, "stems", json!({"word": "zzzq"}));
    assert_eq!(answer["status"], "unavailable", "{answer}");
}

#[test]
fn the_preview_says_whether_the_word_parses_with_one_stem_in_one_class() {
    let session = session(GUESSING);
    let proposal = ask(&session, "stems", json!({"word": "dad"}));
    let first = &choices(&proposal)[0];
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
    let extra = ask(&session, "stems", json!({"word": "dad", "max": 3}));
    assert_eq!(extra["code"], "bad_request", "{extra}");
}

#[test]
fn stem_requests_change_neither_the_config_hash_nor_check_verdicts_nor_the_lexicon() {
    let check = json!({"checks": [{"word": "dad"}, {"word": "ga"}]});
    // The fresh session never saw a stems request; the other asks stems first, so the first check cannot be a cache hit.
    let fresh = session(GUESSING);
    let baseline = ask(&fresh, "check", check.clone());
    let session = session(GUESSING);
    let hash = session.config_hash().to_string();
    let proposal = ask(&session, "stems", json!({"word": "dad"}));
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
    let answer = ask_with(&session, "stems", json!({"word": "dad"}), &cancel);
    assert_eq!(answer["complete"], false, "{answer}");
    assert_eq!(answer["stopReason"], "cancelled", "{answer}");
    assert_eq!(answer["status"], "none", "{answer}");
    let fresh = ask(&session, "stems", json!({"word": "dad"}));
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
        json!({"word": "dad"}),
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
    let plain = ask(&session(GUESSING), "stems", json!({"word": "dad"}));
    for choice in choices(&plain) {
        assert!(choice["class"].get("properNoun").is_none(), "{plain}");
    }
    let flagged = ask(&flagged_session(&["posN"]), "stems", json!({"word": "dad"}));
    let list = choices(&flagged);
    assert!(!list.is_empty(), "{flagged}");
    for choice in list {
        assert_eq!(choice["class"]["properNoun"], true, "{flagged}");
        // The flag rides beside the class fields, not instead of them.
        assert!(choice["class"]["id"].is_string(), "{flagged}");
    }
    let other = ask(&flagged_session(&["posV"]), "stems", json!({"word": "dad"}));
    for choice in choices(&other) {
        assert!(choice["class"].get("properNoun").is_none(), "{other}");
    }
    // A preview carries it too.
    let class = choices(&flagged)[0]["class"]["id"].clone();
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

/// `--describe` lists the fields an answer carries; a flagged class shows every one of them.
#[test]
fn the_choice_class_and_parse_keys_equal_what_describe_lists() {
    let describe = pg_service::ops::stems::describe();
    let session = flagged_session(&["posN"]);
    let proposal = ask(&session, "stems", json!({"word": "dad"}));
    let first = &choices(&proposal)[0];
    assert_eq!(keys(first), listed(&describe, "fields"), "{first}");
    assert_eq!(keys(&first["class"]), listed(&describe, "class"), "{first}");
    assert_eq!(keys(&first["parse"]), listed(&describe, "parse"), "{first}");
    let preview = ask(
        &session,
        "stems",
        json!({"word": "dad", "stem": "da", "class": first["class"]["id"]}),
    );
    let one = &choices(&preview)[0];
    assert_eq!(keys(one), listed(&describe, "fields"), "{one}");
    assert_eq!(keys(&one["class"]), listed(&describe, "class"), "{one}");
    assert_eq!(keys(&one["parse"]), listed(&describe, "parse"), "{one}");
    assert_eq!(describe["serveOnly"], true);
}

/// The proposed stem is the root of the reading, not some real morpheme's id.
#[test]
fn the_root_of_a_parse_is_the_proposed_stem() {
    let session = session(GUESSING);
    let proposal = ask(&session, "stems", json!({"word": "dad"}));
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
        let one = &choices(&preview)[0];
        let at = one["parse"]["rootIndex"].as_u64().unwrap() as usize;
        assert_eq!(one["parse"]["morphemes"][at], choice["stem"], "{one}");
    }
}

/// Mode 2 shows the same reading mode 1 does for the same stem and class: the one with the fewest morphemes.
#[test]
fn the_preview_picks_the_same_reading_a_proposal_does() {
    let session = session(GUESSING);
    let proposal = ask(&session, "stems", json!({"word": "dad"}));
    for choice in choices(&proposal) {
        let preview = ask(
            &session,
            "stems",
            json!({"word": "dad", "stem": choice["stem"], "class": choice["class"]["id"]}),
        );
        assert_eq!(choices(&preview)[0], *choice, "{preview}");
    }
}

/// The grammar with `classes` extra noun classes (one per distinct set of MPR features) and `suffixes` suffix rules (`d`, `dd`, ...).
fn grown(classes: usize, suffixes: usize) -> String {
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

fn limits(answer: &Value) -> Vec<&str> {
    answer["limits"]
        .as_array()
        .map(|l| l.iter().map(|v| v.as_str().unwrap()).collect())
        .unwrap_or_default()
}

#[test]
fn more_qualifying_choices_than_three_say_max_choices() {
    let session = session(&grown(1, 0));
    let answer = ask(&session, "stems", json!({"word": "dad"}));
    assert_eq!(choices(&answer).len(), 3, "{answer}");
    assert_eq!(answer["complete"], false, "{answer}");
    assert_eq!(answer["stopReason"], "max_choices", "{answer}");
}

#[test]
fn more_than_eight_guessed_stems_are_capped_and_said_so() {
    let session = session(&grown(0, 9));
    let answer = ask(&session, "stems", json!({"word": "dadddddddddd"}));
    assert!(limits(&answer).contains(&"stems_capped"), "{answer}");
}

#[test]
fn more_than_sixty_four_classes_for_a_stem_are_capped_and_said_so() {
    let session = session(&grown(70, 0));
    let answer = ask(&session, "stems", json!({"word": "dad"}));
    assert!(limits(&answer).contains(&"classes_capped"), "{answer}");
}

#[test]
fn the_request_deadline_stops_a_proposal_and_says_so() {
    let session = session(&grown(70, 9));
    let answer = ask(
        &session,
        "stems",
        json!({"word": "dadddddddddd", "timeoutMs": 1}),
    );
    assert_eq!(answer["complete"], false, "{answer}");
    assert_eq!(answer["stopReason"], "deadline", "{answer}");
}

#[test]
fn a_work_or_memory_bound_stops_a_proposal_with_its_own_reason() {
    let work = ask(
        &session(GUESSING),
        "stems",
        json!({"word": "dad", "maxWork": 1}),
    );
    assert_eq!(work["complete"], false, "{work}");
    assert_eq!(work["stopReason"], "work_limit", "{work}");
    assert!(choices(&work).is_empty(), "{work}");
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
    let memory = ask(&tight, "stems", json!({"word": "dad"}));
    assert_eq!(memory["complete"], false, "{memory}");
    assert_eq!(memory["stopReason"], "memory_limit", "{memory}");
}

/// Today a Noun pattern offers Noun classes only, so a grammar's ProperNoun class is never proposed; the wildcard guess change flips this.
#[test]
fn a_noun_pattern_does_not_offer_the_proper_noun_class_yet() {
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
    let answer = ask(&session, "stems", json!({"word": "dad"}));
    let list = choices(&answer);
    assert!(!list.is_empty(), "{answer}");
    for choice in list {
        assert_eq!(choice["class"]["pos"]["label"], "N", "{answer}");
        assert!(choice["class"].get("properNoun").is_none(), "{answer}");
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
        let listed = stem_classes(&inventory);
        assert!(!listed.is_empty(), "{inventory}");
        let proposal = ask(&session, "stems", json!({"word": "dad"}));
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
            json!({"word": "dad", "stem": "da", "class": choices(&proposal)[0]["class"]["id"]}),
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
    let inventory = ask(&flagged_session(&["posN"]), "inventory", json!({}));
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
