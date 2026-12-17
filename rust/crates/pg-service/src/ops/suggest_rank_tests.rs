//! Training counts in `suggest`, hand-checked on the `suggest-diacritic` grammar: `vom` is one edit from the roots `vem` and `fom`.

use pg_parse::EngineConfig;
use serde_json::{json, Value};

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

/// The document counting each word of `text` as a text of its own, so a word's count is its number of texts.
fn stats_of(session: &Session, text: &str) -> Value {
    let texts: Vec<&[u8]> = text.split_whitespace().map(str::as_bytes).collect();
    serde_json::to_value(count_texts(session, texts, 1).unwrap()).unwrap()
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
fn a_word_made_of_unseen_morphemes_is_scored_not_dropped() {
    let session = open(XML);
    let base = vom(&session);
    // The counted word is neither candidate, so both are scored from the priors alone.
    load(&session, "kib kib kib\n");
    let ranked = vom(&session);
    let (mut got, mut want) = (words(&ranked), words(&base));
    got.sort();
    want.sort();
    assert_eq!(got, want, "counts never add or remove a candidate");
    let costs = suggestions(&ranked);
    assert!(costs[0].1 <= costs[1].1, "{costs:?}");
    for (_, cost) in &costs {
        assert!(*cost > 1.0 && *cost < 2.0, "{costs:?}");
    }
}

#[test]
fn counts_change_the_costs_under_the_default_weights() {
    let session = open(XML);
    let base = suggestions(&vom(&session));
    load(&session, "fom fom fom vem\n");
    assert_ne!(suggestions(&vom(&session)), base, "default weights count");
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
    doc["roots"]
        .as_array_mut()
        .unwrap()
        .push(json!("~noSuchRoot"));
    let unknown = ask(&session, "morphemeStats", json!({"document": doc.clone()}));
    assert_eq!(unknown["reason"], "row", "{unknown}");
    doc["roots"].as_array_mut().unwrap().pop();
    let first = doc["roots"][0].clone();
    doc["roots"].as_array_mut().unwrap().push(first);
    let twice = ask(&session, "morphemeStats", json!({"document": doc}));
    assert_eq!(twice["reason"], "row", "{twice}");
    assert!(session.training().is_none());
}

#[test]
fn another_schema_version_is_refused() {
    let session = open(XML);
    let mut doc = stats_of(&session, "fom\n");
    doc["schemaVersion"] = json!(3);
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
fn a_word_of_an_added_stem_does_not_outrank_an_equal_edit_word_with_a_well_attested_root() {
    let session = open(XML);
    let lexicon = session.lexicon().expect("the fixture has a lexicon");
    let signature = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(pg_lexicon::AddRequest {
            stem: "vum".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    load(&session, "vem fom kib zod vem tay\n");
    let ranked = suggestions(&vom(&session));
    let cost = |w: &str| ranked.iter().find(|(word, _)| word == w).map(|s| s.1);
    let (added, attested) = (cost("vum").expect("added"), cost("vem").expect("vem"));
    assert!(added > attested, "{ranked:?}");
    assert!(
        added > 1.0,
        "the added stem pays a shape surprise: {ranked:?}"
    );
}

#[test]
fn loading_the_same_document_again_changes_nothing() {
    let session = open(XML);
    let doc = stats_of(&session, "fom fom vem\n");
    let first = ask(&session, "morphemeStats", json!({"document": doc.clone()}));
    assert_eq!(first["changed"], true, "{first}");
    let again = ask(&session, "morphemeStats", json!({"document": doc}));
    assert_eq!(again["changed"], false, "{again}");
}

#[test]
fn a_repeated_row_or_total_is_refused() {
    let session = open(XML);
    let doc = stats_of(&session, "fom fom vem\n");
    for (table, what) in [
        ("classRows", "class row"),
        ("rootRows", "root row"),
        ("rootTotals", "root total"),
    ] {
        let mut bad = doc.clone();
        let rows = bad[table].as_array_mut().unwrap();
        if table == "rootTotals" {
            let first = rows[0].clone();
            rows.push(first);
        } else {
            let entry = rows[0].as_array_mut().unwrap();
            let pair = entry[1].as_array().unwrap()[0].clone();
            entry[1].as_array_mut().unwrap().push(pair);
        }
        let refused = ask(&session, "morphemeStats", json!({"document": bad}));
        assert_eq!(refused["reason"], "row", "{what}: {refused}");
    }
    assert!(session.training().is_none());
}

#[test]
fn a_document_whose_counts_overflow_is_refused() {
    let session = open(XML);
    let mut doc = stats_of(&session, "fom fom vem\n");
    let huge = u64::MAX - 1;
    doc["classRows"][0][1][0][1] = json!(huge);
    doc["classRows"][1][1][0][1] = json!(huge);
    let refused = ask(&session, "morphemeStats", json!({"document": doc}));
    assert_eq!(refused["reason"], "row", "{refused}");
    assert!(session.training().is_none());
}
