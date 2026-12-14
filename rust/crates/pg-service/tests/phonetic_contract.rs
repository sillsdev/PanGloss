//! The phonetic contract (#1189): what `inventory` says a grammar derives, the zero-pair case, `maxEdits: 0`, and the unknown-field refusal.

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, Request, Session};
use serde_json::{json, Value};

const WITH_PAIRS: &str = include_str!("data/suggest-phonetic.xml");
const NO_PAIRS: &str = include_str!("data/screen-guess-roots-grammar.xml");

fn session(xml: &str) -> Session {
    Session::open_hc_xml(xml, EngineConfig::cli().with_guess(Some(true))).unwrap()
}

fn ask(session: &Session, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("p");
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

#[test]
fn inventory_counts_the_pairs_per_source_and_lists_the_skipped_rules() {
    let answer = ask(&session(WITH_PAIRS), json!({"op": "inventory"}));
    let block = &answer["phonetic"];
    // The multigraph `ch` against `c` and `h`.
    assert_eq!(block["pairs"]["multigraph"], 2, "{answer}");
    for source in ["rule", "geminate", "ruleDeletion"] {
        assert!(block["pairs"][source].is_u64(), "{source}: {answer}");
    }
    assert!(block["skipped"].is_array(), "{answer}");
    assert_eq!(block["skippedTruncated"], false, "{answer}");
}

/// `WITH_PAIRS` plus one rule `k to t` on the stratum and `orphans` rules on no stratum.
fn with_rules(orphans: usize) -> String {
    let rule = |id: &str| {
        format!("<PhonologicalRule id=\"{id}\"><Name>{id}</Name><PhoneticInput><PhoneticSequence><Segment segment=\"segK\" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment=\"segT\" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>")
    };
    let mut rules = rule("k-to-t");
    for i in 0..orphans {
        rules.push_str(&rule(&format!("orphan{i}")));
    }
    WITH_PAIRS
        .replace(
            "<NaturalClasses></NaturalClasses>",
            &format!("<NaturalClasses></NaturalClasses><PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions>"),
        )
        .replace(
            "<Stratum characterDefinitionTable=\"table1\">",
            "<Stratum characterDefinitionTable=\"table1\" phonologicalRules=\"k-to-t\">",
        )
}

#[test]
fn inventory_pins_a_rule_pair_and_a_skip_reason() {
    let answer = ask(&session(&with_rules(1)), json!({"op": "inventory"}));
    let block = &answer["phonetic"];
    assert_eq!(block["pairs"]["rule"], 1, "{answer}");
    assert_eq!(block["pairs"]["multigraph"], 2, "{answer}");
    assert_eq!(
        block["skipped"],
        json!([{"rule": "orphan0", "reason": "noStratum"}]),
        "{answer}"
    );
    assert_eq!(block["skippedTruncated"], false, "{answer}");
}

#[test]
fn inventory_lists_at_most_200_skipped_rules_and_says_when_it_cut() {
    let at_cap = ask(&session(&with_rules(200)), json!({"op": "inventory"}));
    assert_eq!(at_cap["phonetic"]["skipped"].as_array().unwrap().len(), 200);
    assert_eq!(at_cap["phonetic"]["skippedTruncated"], false);
    let over = ask(&session(&with_rules(201)), json!({"op": "inventory"}));
    assert_eq!(over["phonetic"]["skipped"].as_array().unwrap().len(), 200);
    assert_eq!(over["phonetic"]["skippedTruncated"], true);
}

#[test]
fn a_grammar_with_no_pairs_has_zero_counts_and_the_block_is_present() {
    let answer = ask(&session(NO_PAIRS), json!({"op": "inventory"}));
    assert_eq!(
        answer["phonetic"]["pairs"],
        json!({"rule": 0, "geminate": 0, "ruleDeletion": 0, "multigraph": 0}),
        "{answer}"
    );
    assert!(answer["phonetic"]["skipped"].is_array(), "{answer}");
}

#[test]
fn max_edits_0_returns_no_phonetic_suggestion() {
    let session = session(WITH_PAIRS);
    for word in ["cat", "chat", "kach", "cac"] {
        let answer = ask(
            &session,
            json!({"op": "suggest", "word": word, "maxEdits": 0}),
        );
        let kinds: Vec<&str> = answer["results"][0]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["kind"].as_str().unwrap())
            .collect();
        assert!(!kinds.contains(&"phonetic"), "{word}: {answer}");
        assert!(
            kinds
                .iter()
                .all(|k| ["case", "diacritic", "script"].contains(k)),
            "{word}: {answer}"
        );
    }
}

#[test]
fn an_unknown_suggest_request_field_is_still_refused() {
    let answer = ask(
        &session(WITH_PAIRS),
        json!({"op": "suggest", "word": "cat", "phoneticc": true}),
    );
    assert_eq!(answer["code"], "bad_request", "{answer}");
}
