//! Training counts in `suggest`, hand-checked on the `suggest-diacritic` grammar: `vom` is one edit from the roots `vem` and `fom`.

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use super::SuggestionKind;
use crate::morpheme_stats::{count_texts, Training};
use crate::{CallCtx, CancelToken, Request, Session};

const XML: &str = include_str!("../../tests/data/suggest-diacritic.xml");
const OTHER_XML: &str = include_str!("../../tests/data/wrong-script.xml");

fn open(xml: &str) -> Session {
    Session::open_hc_xml(xml, EngineConfig::cli().with_work_cap(5_000_000)).unwrap()
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("r");
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(request) => crate::handle(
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

/// The document counting `text` in `session`'s grammar.
fn stats_of(session: &Session, text: &str) -> Value {
    serde_json::to_value(count_texts(session, [text.as_bytes()], 1).unwrap()).unwrap()
}

fn load(session: &Session, text: &str) -> Value {
    ask(
        session,
        "morphemeStats",
        json!({"document": stats_of(session, text)}),
    )
}

fn vom(session: &Session) -> Value {
    ask(session, "suggest", json!({"word": "vom", "maxEdits": 1}))
}

fn suggestions(answer: &Value) -> Vec<(String, f64)> {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| {
            (
                s["word"].as_str().unwrap().to_string(),
                s["cost"].as_f64().unwrap(),
            )
        })
        .collect()
}

fn words(answer: &Value) -> Vec<String> {
    suggestions(answer).into_iter().map(|(w, _)| w).collect()
}

#[test]
fn with_no_counts_the_costs_are_the_edits_and_loading_then_clearing_changes_nothing() {
    let session = open(XML);
    let before = vom(&session);
    assert_eq!(words(&before).len(), 2, "{before}");
    assert!(suggestions(&before).iter().all(|(_, cost)| *cost == 1.0));
    let first = words(&before)[0].clone();
    let second = words(&before)[1].clone();

    let loaded = load(&session, &format!("{second} {second} {second} {second}\n"));
    assert_eq!(loaded["loaded"], true, "{loaded}");
    assert_ne!(vom(&session), before, "counts must reorder this tie");

    let cleared = ask(&session, "morphemeStats", json!({"clear": true}));
    assert_eq!(
        (cleared["loaded"].clone(), cleared["changed"].clone()),
        (json!(false), json!(true))
    );
    assert_eq!(
        vom(&session),
        before,
        "{first} then {second}, exactly as before"
    );
    assert_eq!(
        ask(&session, "morphemeStats", json!({"clear": true}))["changed"],
        false
    );
}

#[test]
fn the_commoner_morpheme_ranks_first_and_costs_less_by_under_one_edit() {
    let session = open(XML);
    let base = words(&vom(&session));
    for common in &base {
        let other = base.iter().find(|w| *w != common).unwrap();
        load(
            &session,
            &format!("{common} {common} {common} {common} {other}\n"),
        );
        let ranked = suggestions(&vom(&session));
        assert_eq!(&ranked[0].0, common, "{ranked:?}");
        assert!(ranked[0].1 < ranked[1].1, "{ranked:?}");
        for (_, cost) in &ranked {
            assert!((1.0..2.0).contains(cost), "{ranked:?}");
        }
        let mut sorted = words(&vom(&session));
        sorted.sort();
        let mut want = base.clone();
        want.sort();
        assert_eq!(sorted, want, "counts never add or remove a candidate");
    }
}

#[test]
fn an_unseen_morpheme_is_counted_not_dropped_and_ties_keep_the_search_order() {
    let session = open(XML);
    let base = vom(&session);
    // The counted word is neither candidate, so both are unseen: the same cost, so the same order.
    load(&session, "kib kib kib\n");
    let ranked = vom(&session);
    assert_eq!(words(&ranked), words(&base));
    let costs = suggestions(&ranked);
    assert_eq!(costs[0].1, costs[1].1);
    assert!(costs[0].1 > 1.0 && costs[0].1 < 2.0, "{costs:?}");
}

#[test]
fn a_cached_answer_is_kept_per_counts_document_and_never_served_for_another() {
    let session = open(XML);
    let base = words(&vom(&session));
    let (a, b) = (&base[0], &base[1]);
    load(&session, &format!("{a} {a} {a} {b}\n"));
    assert_eq!(&words(&vom(&session))[0], a);
    let one = session.suggestions.lock().unwrap().len();
    assert_eq!(&words(&vom(&session))[0], a, "a hit ranks the same");
    assert_eq!(session.suggestions.lock().unwrap().len(), one);
    load(&session, &format!("{b} {b} {b} {a}\n"));
    assert_eq!(&words(&vom(&session))[0], b, "new counts, new answer");
    assert_eq!(session.suggestions.lock().unwrap().len(), one + 1);
    ask(&session, "morphemeStats", json!({"clear": true}));
    assert_eq!(
        words(&vom(&session)),
        base,
        "cleared counts, the search order"
    );
}

#[test]
fn one_snapshot_serves_a_request_even_if_the_counts_change_meanwhile() {
    let session = open(XML);
    let base = words(&vom(&session));
    let (a, b) = (&base[0], &base[1]);
    load(&session, &format!("{b} {b} {b} {a}\n"));
    let snapshot = session.training();
    // Counts are cleared after the request took its snapshot.
    ask(&session, "morphemeStats", json!({"clear": true}));
    let token = CancelToken::new();
    let bounds = crate::Bounds::unbounded(&token);
    let request: super::super::SuggestRequest =
        serde_json::from_value(json!({"word": "vom", "maxEdits": 1})).unwrap();
    let answer =
        super::super::run_with_training(&session, &request, &bounds, snapshot.as_deref()).unwrap();
    let ranked = serde_json::to_value(&answer).unwrap();
    assert_eq!(&words(&ranked)[0], b, "ranked by the snapshot");
    assert!(suggestions(&ranked)[0].1 > 1.0);
    // The answer kept under the snapshot's key is not served to a request that holds none.
    assert_eq!(words(&vom(&session)), base);
    assert!(suggestions(&vom(&session)).iter().all(|(_, c)| *c == 1.0));
}

const TABLE: &str = r#"{"schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
    "defaultCosts": {"sub": 0.5, "ins": 0.5, "del": 0.5, "trans": 0.5},
    "sub": {"e": {"o": 0.2}, "f": {"v": 0.25}}}"#;

fn costed(session: &Session, extra: Value) -> Vec<(String, f64)> {
    let mut req = json!({"word": "vom", "maxEdits": 1, "costTable": serde_json::from_str::<Value>(TABLE).unwrap()});
    for (k, v) in extra.as_object().unwrap() {
        req[k] = v.clone();
    }
    suggestions(&ask(session, "suggest", req))
}

#[test]
fn with_a_cost_table_counts_never_carry_a_candidate_past_the_next_cost() {
    let session = open(XML);
    let base = costed(&session, json!({}));
    assert_eq!(
        base.iter()
            .map(|(w, c)| (w.as_str(), *c))
            .collect::<Vec<_>>(),
        vec![("vem", 0.2), ("fom", 0.25)]
    );
    // vem is unseen and would add about 0.1, which unclamped puts it past fom's 0.25.
    load(&session, "fom fom fom fom\n");
    let ranked = costed(&session, json!({}));
    assert_eq!(
        ranked.iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>(),
        vec!["vem", "fom"]
    );
    assert!(ranked[0].1 < ranked[1].1, "{ranked:?}");
    let mut sorted = ranked.clone();
    sorted.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
    assert_eq!(sorted, ranked, "sorting by cost gives the order sent");
}

#[test]
fn counts_never_lift_a_cost_past_max_cost() {
    let session = open(XML);
    load(&session, "fom fom fom fom\n");
    // fom costs 0.25 and is left out; vem costs 0.2 and its penalty would give about 0.3.
    let ranked = costed(&session, json!({"maxCost": 0.21}));
    assert_eq!(ranked.len(), 1, "{ranked:?}");
    assert_eq!(ranked[0].0, "vem");
    assert!(ranked[0].1 <= 0.21, "{ranked:?}");
}

#[test]
fn a_reply_sorted_by_cost_is_the_order_sent_in_every_group() {
    let session = open(XML);
    let base = words(&vom(&session));
    for common in &base {
        load(&session, &format!("{common} {common} {common}\n"));
        let ranked = suggestions(&vom(&session));
        let mut sorted = ranked.clone();
        sorted.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
        assert_eq!(sorted, ranked);
    }
}

#[test]
fn a_document_of_another_grammar_is_refused_and_the_counts_held_stay() {
    let session = open(XML);
    let other = open(OTHER_XML);
    let base = words(&vom(&session));
    load(&session, &format!("{0} {0} {0} {1}\n", base[1], base[0]));
    let held = vom(&session);
    let refused = ask(
        &session,
        "morphemeStats",
        json!({"document": stats_of(&other, "tay tay\n")}),
    );
    assert_eq!(refused["type"], "error", "{refused}");
    assert_eq!(refused["code"], "bad_request");
    assert_eq!(refused["reason"], "inventory_digest", "{refused}");
    assert_eq!(vom(&session), held);
}

#[test]
fn a_row_the_grammar_lacks_or_repeats_is_refused() {
    let session = open(XML);
    let mut doc = stats_of(&session, "fom fom\n");
    let row = doc["morphemes"][0].clone();
    let mut stranger = row.clone();
    stranger["key"] = json!("noSuchMorpheme");
    doc["morphemes"].as_array_mut().unwrap().push(stranger);
    let unknown = ask(&session, "morphemeStats", json!({"document": doc.clone()}));
    assert_eq!(unknown["reason"], "row", "{unknown}");
    doc["morphemes"].as_array_mut().unwrap().pop();
    doc["morphemes"].as_array_mut().unwrap().push(row);
    let twice = ask(&session, "morphemeStats", json!({"document": doc}));
    assert_eq!(twice["reason"], "row", "{twice}");
    assert!(session.training().is_none());
}

#[test]
fn another_schema_version_is_refused() {
    let session = open(XML);
    let mut doc = stats_of(&session, "fom\n");
    doc["schemaVersion"] = json!(2);
    let refused = ask(&session, "morphemeStats", json!({"document": doc}));
    assert_eq!(refused["reason"], "document", "{refused}");
}

#[test]
fn the_held_size_is_the_grammars_inventory_and_a_larger_grammar_is_refused() {
    let session = open(XML);
    let small = serde_json::from_value(stats_of(&session, "fom\n")).unwrap();
    let big =
        serde_json::from_value(stats_of(&session, &"fom vem kib zod tay\n".repeat(5_000))).unwrap();
    let (a, b) = (
        Training::load(&session, &small).unwrap(),
        Training::load(&session, &big).unwrap(),
    );
    assert_eq!(a.held(), b.held());
    let refused = Training::load_within(&session, &small, 1).unwrap_err();
    assert!(
        matches!(refused, crate::morpheme_stats::LoadError::TooLarge { .. }),
        "{refused}"
    );
}

#[test]
fn a_penalty_stops_below_the_next_distinct_cost_and_at_max_cost() {
    use super::super::{SuggestAnswer, SuggestGroup, SuggestStatus, Suggestion};
    let suggestion = |word: &str, kind, edits, cost_units, penalty_units| Suggestion {
        word: word.to_string(),
        kind,
        edits,
        changes: Vec::new(),
        source: None,
        cost_units,
        penalty_units,
    };
    let answer = |suggestions| SuggestAnswer {
        word: "x".into(),
        screen: None,
        max_edits_applied: 1,
        results: vec![SuggestGroup {
            language: None,
            source: crate::Source::Grammar,
            status: SuggestStatus::Suggestions,
            max_edits_applied: 1,
            suggestions,
            complete: true,
            stop_reason: None,
            limits: Vec::new(),
            candidates_tried: 4,
            candidates_made: 0,
            verified: 4,
            screened_out: 0,
        }],
        stage: None,
    };
    let list = || {
        vec![
            suggestion("script", SuggestionKind::Script, 0, 0, 900_000),
            suggestion("case", SuggestionKind::Case, 0, 0, 900_000),
            suggestion("edit-a", SuggestionKind::Edit, 1, 1_000_000, 900_000),
            suggestion("edit-b", SuggestionKind::Edit, 1, 1_000_000, 100_000),
            suggestion("two", SuggestionKind::Edit, 2, 103_000_000, 900_000),
        ]
    };
    let mut got = answer(list());
    super::rank(&mut got, None, &crate::suggest_weights::Weights::Shipped);
    let costs: Vec<(&str, u64)> = got.results[0]
        .suggestions
        .iter()
        .map(|s| (s.word.as_str(), s.cost_units))
        .collect();
    // The script swap is never lifted; each other candidate stays under the next tier's cost.
    assert_eq!(
        costs,
        vec![
            ("script", 0),
            ("case", 900_000),
            ("edit-b", 1_100_000),
            ("edit-a", 1_900_000),
            ("two", 103_900_000),
        ]
    );
    assert!(costs.windows(2).all(|w| w[0].1 <= w[1].1));
    let mut capped = answer(list());
    super::rank(
        &mut capped,
        Some(1_500_000),
        &crate::suggest_weights::Weights::Shipped,
    );
    let costs: Vec<u64> = capped.results[0]
        .suggestions
        .iter()
        .map(|s| s.cost_units)
        .collect();
    assert_eq!(costs, vec![0, 900_000, 1_100_000, 1_500_000, 103_000_000]);
}

#[test]
fn counts_never_move_a_candidate_across_a_tier_even_when_a_table_prices_edit_2_lower() {
    use super::super::{SuggestAnswer, SuggestGroup, SuggestStatus, Suggestion};
    let suggestion = |word: &str, edits, cost_units, penalty_units| Suggestion {
        word: word.to_string(),
        kind: SuggestionKind::Edit,
        edits,
        changes: Vec::new(),
        source: None,
        cost_units,
        penalty_units,
    };
    let mut answer = SuggestAnswer {
        word: "x".into(),
        screen: None,
        max_edits_applied: 2,
        results: vec![SuggestGroup {
            language: None,
            source: crate::Source::Grammar,
            status: SuggestStatus::Suggestions,
            max_edits_applied: 2,
            // The table prices the edit-2 word below the edit-1 word; the search sent edit-1 first.
            suggestions: vec![
                suggestion("one", 1, 800_000, 500_000),
                suggestion("two", 2, 101_300_000, 0),
            ],
            complete: true,
            stop_reason: None,
            limits: Vec::new(),
            candidates_tried: 2,
            candidates_made: 0,
            verified: 2,
            screened_out: 0,
        }],
        stage: None,
    };
    super::rank(&mut answer, None, &crate::suggest_weights::Weights::Shipped);
    let words: Vec<&str> = answer.results[0]
        .suggestions
        .iter()
        .map(|s| s.word.as_str())
        .collect();
    assert_eq!(words, vec!["one", "two"]);
}

#[test]
fn with_a_cost_table_and_two_edits_counts_keep_the_tier_order() {
    let session = open(XML);
    let tiers = |session: &Session| -> Vec<u64> {
        let mut req = json!({"word": "vom", "maxEdits": 2, "costTable": serde_json::from_str::<Value>(TABLE).unwrap()});
        req["maxSuggestions"] = json!(20);
        let answer = ask(session, "suggest", req);
        answer["results"][0]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["edits"].as_u64().unwrap())
            .collect()
    };
    let before = tiers(&session);
    assert!(before.windows(2).all(|w| w[0] <= w[1]), "{before:?}");
    load(&session, "fom fom fom fom\n");
    assert_eq!(tiers(&session), before);
}

#[test]
fn counts_keep_cost_order_equal_to_the_order_sent_within_max_cost() {
    use super::super::{SuggestAnswer, SuggestGroup, SuggestStatus, Suggestion};
    let suggestion = |word: &str, edits, cost_units, penalty_units| Suggestion {
        word: word.to_string(),
        kind: SuggestionKind::Edit,
        edits,
        changes: Vec::new(),
        source: None,
        cost_units,
        penalty_units,
    };
    for max_cost in [None, Some(1_000_000)] {
        // A cheap edit-2 and an edit-1 the table prices dearer; the edit-2 offset puts the edit-2 words above the edit-1 top.
        let found = vec![
            suggestion("a", 1, 200_000, 400_000),
            suggestion("b", 1, 800_000, 400_000),
            suggestion("c", 2, 101_300_000, 0),
            suggestion("d", 2, 101_800_000, 400_000),
            suggestion("e", 2, 102_200_000, 100_000),
        ];
        let mut answer = SuggestAnswer {
            word: "x".into(),
            screen: None,
            max_edits_applied: 2,
            results: vec![SuggestGroup {
                language: None,
                source: crate::Source::Grammar,
                status: SuggestStatus::Suggestions,
                max_edits_applied: 2,
                suggestions: found,
                complete: true,
                stop_reason: None,
                limits: Vec::new(),
                candidates_tried: 5,
                candidates_made: 0,
                verified: 5,
                screened_out: 0,
            }],
            stage: None,
        };
        super::rank(
            &mut answer,
            max_cost,
            &crate::suggest_weights::Weights::Shipped,
        );
        let sent: Vec<(u8, u64)> = answer.results[0]
            .suggestions
            .iter()
            .map(|s| (s.edits, s.cost_units))
            .collect();
        assert!(sent.windows(2).all(|w| w[0].0 <= w[1].0), "tiers: {sent:?}");
        assert!(
            sent.windows(2).all(|w| w[0].1 <= w[1].1),
            "cost order: {sent:?}"
        );
        if let Some(m) = max_cost {
            // Only a base cost the search sent may stand above maxCost.
            assert!(
                sent.iter().all(
                    |s| s.1 <= m + if s.0 == 2 { 101_000_000 } else { 0 } || s.1 == 102_200_000
                ),
                "{sent:?}"
            );
        }
    }
}

#[test]
fn zz_explore() {
    let session = open(XML);
    for (name, req) in [
        ("plain2", json!({"word": "vom", "maxEdits": 2})),
        (
            "tab2",
            json!({"word": "vom", "maxEdits": 2, "costTable": serde_json::from_str::<Value>(TABLE).unwrap()}),
        ),
    ] {
        eprintln!("{name}: {:?}", suggestions(&ask(&session, "suggest", req)));
    }
    eprintln!("{}", TABLE);
}
