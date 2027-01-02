//! Training counts in `suggest`, hand-checked on the `suggest-diacritic` grammar: `vom` is one edit from the roots `vem` and `fom`.

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::morpheme_stats::{count_texts, ShapeRoot, Training};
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
    let one = session.overlay.suggestions.lock().unwrap().len();
    assert_eq!(&words(&vom(&session))[0], a, "a hit ranks the same");
    assert_eq!(session.overlay.suggestions.lock().unwrap().len(), one);
    load(&session, &format!("{b} {b} {b} {a}\n"));
    assert_eq!(&words(&vom(&session))[0], b, "new counts, new answer");
    assert_eq!(session.overlay.suggestions.lock().unwrap().len(), one + 1);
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
fn adding_and_removing_stems_in_one_class_updates_class_size_and_suggest_cost() {
    let session = open(XML);
    // Load counts before adding stems so Training is verified to pick up lexicon changes without reload.
    load(&session, "fom fom vem\n");
    let before = vom(&session);
    let training = session.training().unwrap();
    let shape = training.shape();
    assert!(training.added_roots(&session).is_empty());

    let lexicon = session.lexicon().expect("the fixture has a lexicon");
    // Pick eFom's class (posV: eKib, eZod, eKem, eFom, eTay -> base=5; in "fom fom vem", R=2, ur=1).
    let fom_entry = session
        .grammar()
        .entries
        .iter()
        .find(|e| session.grammar().morphemes[e.morpheme.0 as usize].xml_key == "eFom")
        .expect("eFom");
    let sig = lexicon
        .catalog()
        .exact_for_pattern_entry(session.grammar(), fom_entry)
        .expect("eFom has a stem class")
        .id
        .clone();
    let class = training.class_id(sig.as_str()).unwrap();
    let base = shape.lexicon().class_size(class);
    let lex_roots: Vec<u32> = (0..shape.lexicon().roots() as u32)
        .filter(|&r| shape.lexicon().root_class(r) == class)
        .collect();
    assert_eq!(lex_roots.len() as u32, base);

    let sum_class = |added: &[u32]| -> f64 {
        let extra = added.get(class as usize).copied().unwrap_or(0);
        let lex: f64 = lex_roots
            .iter()
            .map(|&r| shape.p_root(class, ShapeRoot::Lexical(r), added))
            .sum();
        lex + f64::from(extra) * shape.p_root(class, ShapeRoot::Added { class }, added)
    };
    assert!((sum_class(&[]) - 1.0).abs() < 1e-12);

    let vum_cost = || {
        suggestions(&vom(&session))
            .into_iter()
            .find(|(w, _)| w == "vum")
            .expect("vum suggested")
            .1
    };
    let vum_surprise = || {
        let verdict = session.check_word(
            "vum",
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        );
        let added = training.added_roots(&session);
        training
            .penalty_surprise(&verdict.structured, &added)
            .unwrap()
    };
    let added_root = ShapeRoot::Added { class };

    // Add first stem (vum) to class: |C| = base + 1.
    let first = lexicon
        .add(pg_lexicon::AddRequest {
            stem: "vum".into(),
            gloss: String::new(),
            signatures: vec![sig.clone()],
            expected_revision: None,
        })
        .unwrap();
    let one = training.added_roots(&session);
    assert_eq!(one[class as usize], 1);
    assert_eq!(shape.class_size(class, &one), base + 1);
    let p_one = shape.p_root(class, added_root, &one);
    let s_one = vum_surprise();
    let c_one = vum_cost();
    // With 1 added stem (|C|=base+1=6): P(vum|C)=(0+1/6)/3=1/18.
    assert_eq!(base, 5);
    assert!((p_one - 1.0 / 18.0).abs() < 1e-12, "p_one={p_one}");
    assert!((sum_class(&one) - 1.0).abs() < 1e-12);

    // Add second stem (vam) to the same class: |C| = base + 2.
    let second = lexicon
        .add(pg_lexicon::AddRequest {
            stem: "vam".into(),
            gloss: String::new(),
            signatures: vec![sig.clone()],
            expected_revision: None,
        })
        .unwrap();
    let two = training.added_roots(&session);
    assert_eq!(two[class as usize], 2);
    assert_eq!(shape.class_size(class, &two), base + 2);
    let p_two = shape.p_root(class, added_root, &two);
    // For an unseen or added root, P(r | c) is strictly proportional to 1 / |C|.
    let want_ratio = f64::from(base + 1) / f64::from(base + 2);
    assert!(
        (p_two / p_one - want_ratio).abs() < 1e-12,
        "p_two={p_two}, p_one={p_one}, want ratio {want_ratio}"
    );
    let s_two = vum_surprise();
    assert!(
        (s_two - s_one - (f64::from(base + 2) / f64::from(base + 1)).ln()).abs() < 1e-12,
        "s_two={s_two}, s_one={s_one}"
    );
    let c_two = vum_cost();
    assert!(c_two > c_one, "c_two={c_two} should exceed c_one={c_one}");
    // With 2 added stems (|C|=base+2=7): P(vum|C)=(0+1/7)/3=1/21.
    assert!((p_two - 1.0 / 21.0).abs() < 1e-12, "p_two={p_two}");
    assert!((sum_class(&two) - 1.0).abs() < 1e-12);

    // Remove second stem (vam): |C| shrinks back to base + 1.
    let mut without = lexicon.export_document();
    without.entries.retain(|entry| entry.id != second.value.id);
    lexicon.import_document(without).unwrap();
    let back_one = training.added_roots(&session);
    assert_eq!(back_one[class as usize], 1);
    assert_eq!(shape.class_size(class, &back_one), base + 1);
    assert!((shape.p_root(class, added_root, &back_one) - p_one).abs() < 1e-12);
    assert!((vum_surprise() - s_one).abs() < 1e-12);
    assert_eq!(vum_cost(), c_one);
    assert!((sum_class(&back_one) - 1.0).abs() < 1e-12);

    // Remove first stem (vum): |C| returns to base and suggest matches the original reply.
    let mut without = lexicon.export_document();
    without.entries.retain(|entry| entry.id != first.value.id);
    lexicon.import_document(without).unwrap();
    assert!(training.added_roots(&session).is_empty());
    assert_eq!(shape.class_size(class, &[]), base);
    assert!((sum_class(&[]) - 1.0).abs() < 1e-12);
    assert_eq!(vom(&session), before);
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

#[test]
fn blended_document_weight_interpolates_training_and_live_document_probabilities() {
    let session = open(XML);
    let base = words(&vom(&session));
    let (a, b) = (base[0].clone(), base[1].clone());
    let forms_of = |root: &str| -> String {
        if root == "fom" {
            "fom fomes fomid fomut fomon fomidon".to_string()
        } else {
            "vem vemid vemut vemon vemidon".to_string()
        }
    };
    // Static training strongly favors `a`.
    load(&session, &format!("{a} {a} {a} {a} {a} {a} {b}\n"));
    let doc_res = ask(
        &session,
        "documentStats",
        json!({
            "documentId": "doc1",
            "replace": forms_of(&b),
        }),
    );
    assert_eq!(doc_res["type"], "result", "{doc_res}");

    let default_toml = include_str!("../../weights/default.toml");
    let with_weight = |w: &str| {
        default_toml
            .replace("document_weight = 0.0", &format!("document_weight = {w}"))
            .replace("units_per_nat = 0.033", "units_per_nat = 0.5")
    };

    // w = 0.0: training wins (`a` first), even with `documentId` pointing at `b`-heavy doc.
    let ans_w0 = ask(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "doc1",
            "suggestWeights": with_weight("0.0"),
        }),
    );
    assert_eq!(words(&ans_w0)[0], a, "{ans_w0}");
    assert_eq!(ans_w0["documentCoverage"], "complete");

    let cache_stats_before_doc = session.overlay.suggestions.lock().unwrap().stats();
    let cache_len_before_doc = session.overlay.suggestions.lock().unwrap().len();
    // w = 1.0: live document wins (`b` first), overriding static training without touching SuggestCache.
    let ans_w1 = ask(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "doc1",
            "suggestWeights": with_weight("1.0"),
        }),
    );
    assert_eq!(words(&ans_w1)[0], b, "{ans_w1}");
    assert_eq!(ans_w1["results"][0]["complete"], true, "{ans_w1}");
    assert_eq!(ans_w1["documentCoverage"], "complete");
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().len(),
        cache_len_before_doc
    );
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().stats(),
        cache_stats_before_doc
    );

    // w = 0.5: blended probability puts `b` ahead when doc strongly favors `b`, and cost sits between w=0 and w=1.
    let ans_w05 = ask(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "doc1",
            "suggestWeights": with_weight("0.5"),
        }),
    );
    let cost_for = |ans: &Value, target: &str| {
        suggestions(ans)
            .into_iter()
            .find(|(w, _)| w == target)
            .unwrap()
            .1
    };
    let c0 = cost_for(&ans_w0, &b);
    let c05 = cost_for(&ans_w05, &b);
    let c1 = cost_for(&ans_w1, &b);
    assert!(c1 < c05 && c05 < c0, "c1={c1} c05={c05} c0={c0}");

    // Active open-document requests bypass SuggestCache read and write completely.
    let cache_len = session.overlay.suggestions.lock().unwrap().len();
    let cache_stats = session.overlay.suggestions.lock().unwrap().stats();
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "doc1", "replace": forms_of(&a)}),
        )["type"],
        "result"
    );
    let ans_after = ask(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "doc1",
            "suggestWeights": with_weight("1.0"),
        }),
    );
    assert_eq!(words(&ans_after)[0], a, "{ans_after}");
    assert_eq!(ans_after["results"][0]["complete"], true, "{ans_after}");
    assert_eq!(session.overlay.suggestions.lock().unwrap().len(), cache_len);
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().stats(),
        cache_stats
    );
}

#[test]
fn active_doc_word_counts_bypass_suggest_cache_read_and_write() {
    let session = open(XML);
    let default_toml = include_str!("../../weights/default.toml");
    let wc_toml = default_toml.replace("doc_word_weight = 0.032", "doc_word_weight = 0.5");

    // Prime SuggestCache with a complete doc-free answer for the same weights.
    let doc_free = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeights": wc_toml}),
    );
    assert_eq!(doc_free["results"][0]["complete"], true, "{doc_free}");
    let cache_len_after_prime = session.overlay.suggestions.lock().unwrap().len();
    let stats_after_prime = session.overlay.suggestions.lock().unwrap().stats();
    assert_eq!(cache_len_after_prime, 1);

    // Open a zero-parse doc with recorded occurrences so `doc_word_counts` is active.
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "wc1", "replace": "vem vem vem", "maxChecks": 0}),
        )["type"],
        "result"
    );

    // Same weights + same word (would HIT cache if use_cache were true): must bypass lookup and insert.
    let with_doc_same = ask(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "wc1",
            "suggestWeights": wc_toml,
        }),
    );
    assert_eq!(
        with_doc_same["results"][0]["complete"], true,
        "{with_doc_same}"
    );
    assert_eq!(with_doc_same["documentCoverage"], "partial");
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().len(),
        cache_len_after_prime
    );
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().stats(),
        stats_after_prime,
        "active doc_word_counts must not read or write SuggestCache"
    );

    // Fresh weights (would INSERT into cache if use_cache were true): must leave len and stats unchanged.
    let wc_toml_2 = default_toml.replace("doc_word_weight = 0.032", "doc_word_weight = 1.0");
    let with_doc_fresh = ask(
        &session,
        "suggest",
        json!({
            "word": "vom",
            "maxEdits": 1,
            "documentId": "wc1",
            "suggestWeights": wc_toml_2,
        }),
    );
    assert_eq!(
        with_doc_fresh["results"][0]["complete"], true,
        "{with_doc_fresh}"
    );
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().len(),
        cache_len_after_prime
    );
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().stats(),
        stats_after_prime,
        "active doc_word_counts must not insert a new SuggestCache entry"
    );
}

#[test]
fn active_doc_recency_boosts_recent_word_and_bypasses_suggest_cache() {
    use crate::morpheme_stats::{count_texts, Training};
    use crate::ranking::SurfaceWordCounts;

    let session = open(XML);
    let stats = count_texts(&session, [std::io::Cursor::new("fom vem")], 1).unwrap();
    let wc = SurfaceWordCounts::from_entries([("fom", 1u32), ("vem", 1u32), ("filler", 9_998u32)]);
    let training = Training::load(&session, &stats)
        .unwrap()
        .with_word_counts(std::sync::Arc::new(wc));
    session.replace_training_of(0, Some(training));

    let default_toml = include_str!("../../weights/default.toml");
    let rec_toml = default_toml
        .replace("doc_word_weight = 0.032", "doc_word_weight = 0.0")
        .replace("doc_recency_weight = 0.0", "doc_recency_weight = 0.5");

    // Prime SuggestCache with a doc-free answer for the same recency weights.
    let doc_free = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "suggestWeights": rec_toml}),
    );
    assert_eq!(doc_free["results"][0]["complete"], true, "{doc_free}");
    let cache_len_after_prime = session.overlay.suggestions.lock().unwrap().len();
    let stats_after_prime = session.overlay.suggestions.lock().unwrap().stats();

    // Open a zero-parse doc where "fom" is most recent; "fom" must lead and bypass SuggestCache.
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "rec1", "replace": "vem filler filler filler filler filler fom", "maxChecks": 0}),
        )["type"],
        "result"
    );
    let first = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "documentId": "rec1", "suggestWeights": rec_toml}),
    );
    assert_eq!(words(&first), ["fom", "vem"], "{first}");
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().len(),
        cache_len_after_prime
    );
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().stats(),
        stats_after_prime,
        "active doc_recency must not read or write SuggestCache"
    );

    // Update the doc so "vem" is now most recent; order must flip immediately.
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "rec1", "replace": "fom filler filler filler filler filler vem", "maxChecks": 0}),
        )["type"],
        "result"
    );
    let second = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "documentId": "rec1", "suggestWeights": rec_toml}),
    );
    assert_eq!(words(&second), ["vem", "fom"], "{second}");
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().len(),
        cache_len_after_prime
    );
    assert_eq!(
        session.overlay.suggestions.lock().unwrap().stats(),
        stats_after_prime
    );
}

#[test]
fn zero_doc_word_weight_never_materializes_cached_word_counts() {
    let session = open(XML);
    let zero_wc = include_str!("../../weights/default.toml")
        .replace("doc_word_weight = 0.032", "doc_word_weight = 0.0");
    assert_eq!(
        ask(
            &session,
            "documentStats",
            json!({"documentId": "d0", "replace": "vem vem fom", "maxChecks": 0}),
        )["type"],
        "result"
    );
    let before = ask(&session, "suggest", json!({"word": "vom", "maxEdits": 1}));
    let with_doc_off = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "documentId": "d0", "suggestWeights": zero_wc}),
    );
    assert_eq!(suggestions(&before), suggestions(&with_doc_off));
    assert_eq!(with_doc_off["documentCoverage"], "partial");
    {
        let docs = session.documents().lock().unwrap();
        assert!(!docs.get("d0").unwrap().has_cached_word_counts());
    }

    // With default weights (doc_word_weight = 0.032), `documentId` materializes cached word counts automatically.
    let with_doc_default = ask(
        &session,
        "suggest",
        json!({"word": "vom", "maxEdits": 1, "documentId": "d0"}),
    );
    assert_eq!(with_doc_default["documentCoverage"], "partial");
    {
        let docs = session.documents().lock().unwrap();
        assert!(docs.get("d0").unwrap().has_cached_word_counts());
    }
}
