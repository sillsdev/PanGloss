//! `suggest` with a cost table: pool order, deadline cuts, and that a table never drops a suggestion.

use std::sync::Arc;

use pg_parse::EngineConfig;
use web_time::{Duration, Instant};

use super::{Costing, ScreenState, Search, StopReason};
use crate::cost_table::CostTableWire;
use crate::{candidates, Bounds, CancelToken, GrammarSource, LoadReport, Session};

const GRAMMAR: &str = include_str!("../../tests/data/suggest-diacritic.xml");

fn session() -> Session {
    let grammar = Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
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

/// "vom" is one edit from `vem` (cost 0.2) and `fom` (cost 1.0); every other edit costs 0.5, so `fom` is the last of about 100.
fn costing() -> Costing {
    let wire: CostTableWire = serde_json::from_value(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 0.5, "ins": 0.5, "del": 0.5, "trans": 0.5},
        "sub": {"e": {"o": 0.2}, "f": {"v": 1.0}}
    }))
    .unwrap();
    Costing {
        table: wire.compiled().unwrap(),
        max_cost: None,
        pool_cap: candidates::MAX_COSTED_CANDIDATES,
    }
}

fn pool(session: &Session, costing: &Costing) -> Vec<candidates::Candidate> {
    let alphabet = super::alphabet_of(session);
    candidates::costed(
        "vom",
        &alphabet,
        &Default::default(),
        &costing.table,
        candidates::CostLimits {
            max_cost: None,
            max_edits: 1,
            cap: candidates::MAX_COSTED_CANDIDATES,
            work: None,
        },
        &mut || false,
    )
    .candidates
}

#[test]
fn the_cost_pool_holds_every_candidate_the_uncosted_tiers_make() {
    use std::collections::HashSet;
    let session = session();
    let costing = costing();
    let alphabet = super::alphabet_of(&session);
    let mut seen = HashSet::from(["vom".to_string()]);
    let edit1 = candidates::tier1("vom", &alphabet, &mut seen);
    let mut want: HashSet<String> = edit1.iter().cloned().collect();
    want.extend(candidates::Tier2::new(&edit1, &alphabet, seen).take(20_000));
    let have: HashSet<String> = candidates::costed(
        "vom",
        &alphabet,
        &HashSet::from(["vom".to_string()]),
        &costing.table,
        candidates::CostLimits {
            max_cost: None,
            max_edits: 2,
            cap: candidates::MAX_COSTED_CANDIDATES,
            work: None,
        },
        &mut || false,
    )
    .candidates
    .into_iter()
    .map(|c| c.word)
    .collect();
    assert!(want.is_subset(&have), "cost ordering dropped a candidate");
}

#[test]
fn a_cost_table_reorders_but_never_drops_a_suggestion() {
    use crate::{CallCtx, Request};
    use serde_json::{json, Value};
    let session = session();
    let ask = |table: Option<Value>| {
        let mut line =
            json!({"id": "s", "op": "suggest", "word": "vom", "maxEdits": 1, "maxSuggestions": 50});
        if let Some(table) = table {
            line["costTable"] = table;
        }
        let response = crate::handle(
            &session,
            Request::from_value(line).unwrap(),
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        );
        let answer: Value = serde_json::to_value(response).unwrap();
        let mut words: Vec<String> = answer["results"][0]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["word"].as_str().unwrap().to_string())
            .collect();
        words.sort();
        words
    };
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 0.5, "ins": 0.5, "del": 0.5, "trans": 0.5},
        "sub": {"e": {"o": 0.2}}
    });
    let plain = ask(None);
    assert!(!plain.is_empty());
    assert_eq!(ask(Some(table)), plain);
}

#[test]
fn a_deadline_that_cuts_the_pool_loses_only_the_costliest() {
    let session = session();
    let costing = costing();
    let pool = pool(&session, &costing);
    assert!(pool.len() > 100, "{}", pool.len());
    assert_eq!(pool[0].word, "vem");
    assert_eq!(pool.last().unwrap().word, "fom");
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let scorer = crate::ranking::WeightedLinearScorer::default_static();
    let signals = crate::ranking::SignalStore::empty_static();
    let mut search = Search {
        session: &session,
        slot_idx: 0,
        bounds: &bounds,
        language: None,
        screen: ScreenState::Building,
        started: Instant::now(),
        timeout: Duration::from_millis(300),
        max: 10,
        edit1_oversample_max: None,
        found: Vec::new(),
        limits: Vec::new(),
        tried: 0,
        work: None,
        budget: crate::ops::suggest_budget::SuggestWorkBudget::unbounded(),
        budget_stage: crate::ops::suggest_budget::SuggestStage::Tier0,
        verified: 0,
        screened_out: 0,
        made: 0,
        stop: None,
        pool_cut: None,
        more_after_full: false,
        settle: None,
        typed: "",
        swaps: Vec::new(),
        stage: None,
        max_edits: 0,
        requested_max_edits: 0,
        scorer,
        signals,
        kept: None,
        policy: crate::ranking::CandidateScorer::suggest_policy(scorer, signals),
        stage_now: 0,
        stage2_accepted: 0,
        use_ball: false,
        ball: None,
        ball_limited: false,
        confusable_words: std::collections::HashSet::new(),
        fallback_screen_cap: super::MAX_FALLBACK_SCREENED,
    };
    // The wall clock runs out as the second batch is read; the first batch is the 64 cheapest.
    let mut pulled = 0;
    let tier = pool.into_iter().inspect(|_| {
        pulled += 1;
        if pulled == 65 {
            std::thread::sleep(Duration::from_millis(400));
        }
    });
    assert!(!search.run_tier(tier, false));
    assert_eq!(search.stop, Some(StopReason::Deadline));
    assert_eq!(search.verified, 64);
    let words: Vec<&str> = search.found.iter().map(|s| s.word.as_str()).collect();
    assert_eq!(words, ["vem"], "the costliest, fom, was never parsed");
}

/// The ball (on a `screen` build) and the cost pool both start from the script-swapped word: a table changes the order, not which words come back.
#[test]
fn a_cost_table_on_a_wrong_script_word_searches_from_the_swapped_word() {
    use serde_json::{json, Value};

    use crate::{CallCtx, Request};
    let session = Session::open_hc_xml(
        include_str!("../../tests/data/wrong-script.xml"),
        EngineConfig::cli(),
    )
    .unwrap();
    let ask = |table: Option<Value>| {
        let mut line = json!({"id": "s", "op": "suggest", "word": "t\u{430}x", "maxEdits": 1, "maxSuggestions": 50});
        if let Some(table) = table {
            line["costTable"] = table;
        }
        let response = crate::handle(
            &session,
            Request::from_value(line).unwrap(),
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        );
        let answer: Value = serde_json::to_value(response).unwrap();
        let mut found: Vec<(String, String, f64)> = answer["results"][0]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["word"].as_str().unwrap().to_string(),
                    s["kind"].as_str().unwrap().to_string(),
                    s["cost"].as_f64().unwrap(),
                )
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    };
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0}
    });
    let plain = ask(None);
    assert!(plain.iter().any(|(word, _, _)| word == "tay"), "{plain:?}");
    assert_eq!(ask(Some(table)), plain);
}

#[test]
fn a_cut_pool_names_why_it_is_incomplete() {
    use super::pool_cut_reason as why;
    assert_eq!(why(false, false, false), None);
    assert_eq!(why(true, false, false), Some(StopReason::WorkLimit));
    assert_eq!(why(false, true, false), Some(StopReason::Deadline));
    assert_eq!(why(false, true, true), Some(StopReason::Cancelled));
    // the clock outranks the cap: it is the reason more candidates were never made
    assert_eq!(why(true, true, false), Some(StopReason::Deadline));
}

fn search<'a>(session: &'a Session, bounds: &'a Bounds, max: usize) -> Search<'a> {
    let scorer = crate::ranking::WeightedLinearScorer::default_static();
    let signals = crate::ranking::SignalStore::empty_static();
    Search {
        session,
        slot_idx: 0,
        bounds,
        language: None,
        screen: ScreenState::Building,
        started: Instant::now(),
        timeout: Duration::from_secs(60),
        max,
        edit1_oversample_max: None,
        found: Vec::new(),
        limits: Vec::new(),
        tried: 0,
        work: None,
        budget: crate::ops::suggest_budget::SuggestWorkBudget::unbounded(),
        budget_stage: crate::ops::suggest_budget::SuggestStage::Tier0,
        verified: 0,
        screened_out: 0,
        made: 0,
        stop: None,
        pool_cut: None,
        more_after_full: false,
        settle: None,
        typed: "",
        swaps: Vec::new(),
        stage: None,
        max_edits: 0,
        requested_max_edits: 0,
        scorer,
        signals,
        kept: None,
        policy: crate::ranking::CandidateScorer::suggest_policy(scorer, signals),
        stage_now: 0,
        stage2_accepted: 0,
        use_ball: false,
        ball: None,
        ball_limited: false,
        confusable_words: std::collections::HashSet::new(),
        fallback_screen_cap: super::MAX_FALLBACK_SCREENED,
    }
}

fn costing_of(table: serde_json::Value) -> Costing {
    let wire: CostTableWire = serde_json::from_value(table).unwrap();
    Costing {
        table: wire.compiled().unwrap(),
        max_cost: None,
        pool_cap: candidates::MAX_COSTED_CANDIDATES,
    }
}

/// The search as it ran before edit-1 was verified ahead of edit-2's generation: one pool of both tiers, then both verified.
fn one_pool(search: &mut Search<'_>, word: &str, costing: &Costing) {
    let alphabet = super::alphabet_of(search.session);
    let seen = std::collections::HashSet::from([word.to_string()]);
    let pool = candidates::costed(
        word,
        &alphabet,
        &seen,
        &costing.table,
        candidates::CostLimits {
            max_cost: None,
            max_edits: 2,
            cap: costing.pool_cap,
            work: None,
        },
        &mut || false,
    );
    let (edit1, edit2): (Vec<_>, Vec<_>) = pool.candidates.into_iter().partition(|c| c.edits == 1);
    if search.run_tier(edit1.into_iter(), !edit2.is_empty()) && !edit2.is_empty() {
        search.run_tier(edit2.into_iter(), false);
    }
}

type Seen = (Vec<(String, u8, u64)>, bool, Option<StopReason>);

fn outcome(search: &Search<'_>) -> Seen {
    let found = search
        .found
        .iter()
        .map(|s| (s.word.clone(), s.edits, s.cost_units))
        .collect();
    (
        found,
        search.more_after_full,
        search.stop.or(search.pool_cut),
    )
}

/// A request that finishes answers exactly as one pool did: the same words, order, costs and `max` stop, whether a two-edit path lowers an edit-1 cost or not.
#[test]
fn edit_1_first_answers_a_finished_request_as_one_pool_did() {
    let session = session();
    let tables = [
        serde_json::json!({
            "schema": "pangloss.costTable", "schemaVersion": 1, "id": "a", "version": "1", "source": "user",
            "defaultCosts": {"sub": 0.5, "ins": 0.5, "del": 0.5, "trans": 0.5},
            "sub": {"e": {"o": 0.2}, "f": {"v": 1.0}}
        }),
        // A substitution costs 1.0, a delete and an insert 0.3 each: two edits undercut one.
        serde_json::json!({
            "schema": "pangloss.costTable", "schemaVersion": 1, "id": "b", "version": "1", "source": "user",
            "defaultCosts": {"sub": 1.0, "ins": 0.3, "del": 0.3, "trans": 1.0}
        }),
        serde_json::json!({
            "schema": "pangloss.costTable", "schemaVersion": 1, "id": "c", "version": "1", "source": "user",
            "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0}
        }),
        serde_json::json!({
            "schema": "pangloss.costTable", "schemaVersion": 1, "id": "d", "version": "1", "source": "user",
            "defaultCosts": {"sub": 0.0, "ins": 0.4, "del": 0.4, "trans": 0.4}
        }),
    ];
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    // Lower `edit2_offset` so tier-confidence early stopping does not skip edit-2 while comparing against `one_pool`.
    let open_weights = std::sync::Arc::new(
        crate::suggest_weights::SuggestWeights::from_text(
            &include_str!("../../weights/default.toml")
                .replace("edit2_offset = 101.0", "edit2_offset = 0.0"),
        )
        .unwrap(),
    );
    let open_scorer = crate::ranking::WeightedLinearScorer::new(open_weights);
    let mut raised = false;
    for table in tables {
        let costing = costing_of(table);
        let open_signals =
            crate::ranking::SignalStore::empty().with_min_edit_units(costing.table.cheapest_edit());
        let open_policy =
            crate::ranking::CandidateScorer::suggest_policy(&open_scorer, &open_signals);
        for word in ["vom", "vem", "fom"] {
            for max in [1, 2, 3, 5, 10, 50, 500] {
                let mut before = search(&session, &bounds, max);
                let mut after = search(&session, &bounds, max);
                for s in [&mut before, &mut after] {
                    s.scorer = &open_scorer;
                    s.signals = &open_signals;
                    s.policy = open_policy;
                }
                one_pool(&mut before, word, &costing);
                let alphabet = super::alphabet_of(&session);
                let seen = std::collections::HashSet::from([word.to_string()]);
                after.run_costed((word, &alphabet, &seen), (&costing, 2), &mut |_| false);
                if after.tier_confidence_stops_before_edit2() {
                    let before_e1: Vec<_> = before
                        .found
                        .iter()
                        .filter(|s| s.edits <= 1)
                        .map(|s| (s.word.clone(), s.edits, s.cost_units))
                        .collect();
                    let (after_found, _, after_stop) = outcome(&after);
                    assert_eq!(after_found, before_e1, "{word} max {max}");
                    assert_eq!(after_stop, None, "{word} max {max}");
                } else {
                    assert_eq!(outcome(&after), outcome(&before), "{word} max {max}");
                }
                raised |= before
                    .found
                    .iter()
                    .any(|s| s.edits == 1 && s.cost_units < crate::cost_table::UNIT);
            }
        }
    }
    assert!(
        raised,
        "no table made a two-edit path undercut an edit-1 cost"
    );
}

/// Edit-1 is verified in full before edit-2 generation reads the clock once, so a slow generation cannot take its time.
#[test]
fn edit_1_is_verified_before_edit_2_is_made() {
    let session = session();
    let costing = costing();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let mut search = search(&session, &bounds, 50);
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);
    let mut verified_at_generation = None;
    search.run_costed(("vom", &alphabet, &seen), (&costing, 2), &mut |verified| {
        verified_at_generation.get_or_insert(verified);
        true
    });
    let edit1 = pool(&session, &costing).len() as u64;
    assert_eq!(verified_at_generation, Some(edit1));
    let words: Vec<&str> = search.found.iter().map(|s| s.word.as_str()).collect();
    assert!(words.contains(&"vem"), "{words:?}");
    assert_eq!(search.pool_cut, Some(StopReason::Deadline));
    assert!(search
        .limits
        .contains(&"cost_generation_stopped".to_string()));
}

/// With `maxCost` the pool is not split, and its edit-2 generation still obeys the clock: it stops, says so, and keeps the edit-1 answers.
#[test]
fn a_max_cost_request_cuts_edit_2_generation_and_keeps_edit_1() {
    let session = session();
    let mut costing = costing();
    costing.max_cost = Some(crate::cost_table::UNIT * 10);
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let mut search = search(&session, &bounds, 50);
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);
    search.run_costed(("vom", &alphabet, &seen), (&costing, 2), &mut |_| true);
    let words: Vec<&str> = search.found.iter().map(|s| s.word.as_str()).collect();
    assert!(words.contains(&"vem"), "{words:?}");
    assert!(search
        .limits
        .contains(&"cost_generation_stopped".to_string()));
    assert_eq!(search.pool_cut, Some(StopReason::Deadline));
}

/// A timeout already spent stops a `maxCost` request during edit-1 before edit-2 is ever made.
#[test]
fn a_max_cost_request_with_a_spent_timeout_returns_at_once() {
    let session = session();
    let mut costing = costing();
    costing.max_cost = Some(crate::cost_table::UNIT * 10);
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let mut search = search(&session, &bounds, 50);
    search.timeout = Duration::from_millis(1);
    std::thread::sleep(Duration::from_millis(5));
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);
    let at = Instant::now();
    search.run_costed(("vom", &alphabet, &seen), (&costing, 2), &mut |_| false);
    assert!(at.elapsed() < Duration::from_secs(2));
    assert!(!search
        .limits
        .contains(&"cost_generation_stopped".to_string()));
    assert_eq!(search.stop, Some(StopReason::Deadline));
}

/// `maxCandidates` ends a costed search by count, not by the clock: the same answer every run, and `work_limit` says why.
#[test]
fn max_candidates_stops_a_costed_search_by_count() {
    let session = session();
    let costing = costing();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);
    let run = |work: Option<u64>| {
        let open_weights = std::sync::Arc::new(
            crate::suggest_weights::SuggestWeights::from_text(
                &include_str!("../../weights/default.toml")
                    .replace("edit2_offset = 101.0", "edit2_offset = 0.0"),
            )
            .unwrap(),
        );
        let open_scorer = crate::ranking::WeightedLinearScorer::new(open_weights);
        let open_signals =
            crate::ranking::SignalStore::empty().with_min_edit_units(costing.table.cheapest_edit());
        let mut search = search(&session, &bounds, 50);
        search.scorer = &open_scorer;
        search.signals = &open_signals;
        search.policy =
            crate::ranking::CandidateScorer::suggest_policy(&open_scorer, &open_signals);
        search.set_work_limit(work);
        search.run_costed(("vom", &alphabet, &seen), (&costing, 2), &mut |_| false);
        let words: Vec<String> = search.found.iter().map(|s| s.word.clone()).collect();
        assert!(search.made > 0);
        (words, search.pool_cut, search.limits.clone())
    };
    let (all, cut, _) = run(None);
    assert_eq!(cut, None);
    let (few, cut, limits) = run(Some(200));
    assert_eq!(cut, Some(StopReason::WorkLimit));
    assert!(limits.contains(&"cost_generation_stopped".to_string()));
    assert!(!few.is_empty() && few.len() < all.len(), "{few:?}");
    assert_eq!(run(Some(200)).0, few);
}

/// `candidatesMade` counts each edit once: the split path (edit-1 pool, then a pool that makes edit-1 again) reports what the one-pool path does.
#[test]
fn made_counts_edit_1_once_in_the_split_path() {
    let session = session();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);
    let made = |max_cost: Option<u64>| {
        let mut costing = costing();
        costing.max_cost = max_cost;
        let mut search = search(&session, &bounds, 50);
        search.run_costed(("vom", &alphabet, &seen), (&costing, 2), &mut |_| false);
        search.made
    };
    let (split, one_pool) = (
        made(None),
        made(Some(crate::cost_table::CostTable::units_of(200.0))),
    );
    assert!(split > 100, "{split}");
    assert_eq!(split, one_pool);
}

#[test]
fn settled_edit_1_never_generates_edit_2_even_with_counts_and_max_candidates() {
    use crate::{CallCtx, Request};
    use serde_json::{json, Value};

    let session = session();
    // Load counts so `may_stop(1)` is false inside edit-1 (forces full edit-1 verification, then `done_before(2, true)`).
    let doc = crate::morpheme_stats::count_texts(&session, [b"vem fom vem".as_slice()], 1).unwrap();
    let loaded = crate::handle(
        &session,
        Request::from_value(json!({"id": "m", "op": "morphemeStats", "document": serde_json::to_value(doc).unwrap()})).unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    assert_eq!(serde_json::to_value(loaded).unwrap()["type"], "result");

    // Table with costs in [0.5, 1.0]: 2 * cheapest_edit (1.0) >= max_edit1 (1.0), so edit-2 cannot undercut edit-1.
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "cldr-like", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 0.5, "del": 0.5, "trans": 0.8}
    });
    // `maxCandidates: 150` exceeds edit-1 (~100) so an eager edit-2 build would hit WorkLimit instead of MaxSuggestions.
    let response = crate::handle(
        &session,
        Request::from_value(json!({
            "id": "s",
            "op": "suggest",
            "word": "vom",
            "maxSuggestions": 1,
            "maxEdits": 2,
            "maxCandidates": 150,
            "costTable": table,
        }))
        .unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    let answer: Value = serde_json::to_value(response).unwrap();
    let group = &answer["results"][0];
    assert_eq!(group["stopReason"], "max_suggestions", "{answer}");
    assert!(
        group["limits"].as_array().is_none_or(Vec::is_empty),
        "no cost_generation_stopped when edit-1 already settled: {answer}"
    );
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);
    let edit1_only = candidates::costed(
        "vom",
        &alphabet,
        &seen,
        &costing_of(json!({
            "schema": "pangloss.costTable", "schemaVersion": 1, "id": "cldr-like", "version": "1", "source": "user",
            "defaultCosts": {"sub": 1.0, "ins": 0.5, "del": 0.5, "trans": 0.8}
        }))
        .table,
        candidates::CostLimits {
            max_cost: None,
            max_edits: 1,
            cap: candidates::MAX_COSTED_CANDIDATES,
            work: None,
        },
        &mut || false,
    );
    assert_eq!(
        group["candidatesMade"].as_u64(),
        Some(edit1_only.generated),
        "zero edit-2 candidates generated: {answer}"
    );
}

#[test]
fn a_max_cost_request_verifies_edit_1_before_edit_2_is_made() {
    let session = session();
    let mut costing = costing();
    costing.max_cost = Some(crate::cost_table::UNIT * 10);
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let mut search = search(&session, &bounds, 50);
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);
    let mut verified_at_generation = None;
    search.run_costed(("vom", &alphabet, &seen), (&costing, 2), &mut |verified| {
        verified_at_generation.get_or_insert(verified);
        true
    });
    let edit1 = pool(&session, &costing).len() as u64;
    assert_eq!(verified_at_generation, Some(edit1));
}

#[test]
fn settled_edit_1_without_counts_stops_before_generating_edit_2() {
    let session = session();
    let cldr = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "cldr-like", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 0.5, "del": 0.5, "trans": 0.8}
    }));
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);
    let mut search = search(&session, &bounds, 1);
    search.set_work_limit(Some(150));
    let mut gen_called = false;
    search.run_costed(("vom", &alphabet, &seen), (&cldr, 2), &mut |_| {
        gen_called = true;
        false
    });
    assert!(
        !gen_called,
        "edit-2 generation must not start once edit-1 fills max"
    );
    assert_eq!(search.pool_cut, None);
    assert!(search.more_after_full);
    assert!(search.limits.is_empty(), "{:?}", search.limits);
    let edit1_only = candidates::costed_edit1("vom", &alphabet, &seen, &cldr.table, None);
    assert_eq!(search.made, edit1_only.generated);
}

#[test]
fn custom_table_with_edit2_offset_preserves_settled_order() {
    let session = session();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);
    // sub=1.0, ins=0.3, del=0.3: 2 * cheapest (0.6) < max_edit1 (1.0), so 2-edit path lowers `fom` (1.0 -> 0.6).
    let custom = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "custom", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 0.3, "del": 0.3, "trans": 1.0}
    }));
    for (label, offset) in [("offset-0.6", Some("0.6")), ("offset-0", Some("0.0"))] {
        let custom_weights = offset.map(|o| {
            let text = include_str!("../../weights/default.toml")
                .replace("edit2_offset = 101.0", &format!("edit2_offset = {o}"));
            crate::suggest_weights::SuggestWeights::from_text(&text).unwrap()
        });
        let custom_scorer = custom_weights
            .map(std::sync::Arc::new)
            .map(crate::ranking::WeightedLinearScorer::new);
        let custom_signals =
            crate::ranking::SignalStore::empty().with_min_edit_units(custom.table.cheapest_edit());
        for max in [1usize, 2, 5, 50] {
            let mut before = search(&session, &bounds, max);
            let mut after = search(&session, &bounds, max);
            if let Some(cs) = custom_scorer.as_ref() {
                let policy = crate::ranking::CandidateScorer::suggest_policy(cs, &custom_signals);
                for s in [&mut before, &mut after] {
                    s.scorer = cs;
                    s.signals = &custom_signals;
                    s.policy = policy;
                }
            }
            one_pool(&mut before, "vom", &custom);
            after.run_costed(("vom", &alphabet, &seen), (&custom, 2), &mut |_| false);
            // Match final `group()` post-processing (stable sort by `cost_units` and truncate to `max`).
            for s in [&mut before, &mut after] {
                s.found.sort_by_key(|item| item.cost_units);
                if s.found.len() > s.max {
                    s.found.truncate(s.max);
                    s.more_after_full = true;
                }
            }
            if after.tier_confidence_stops_before_edit2() {
                let before_e1: Vec<_> = before
                    .found
                    .iter()
                    .filter(|s| s.edits <= 1)
                    .map(|s| (s.word.clone(), s.edits, s.cost_units))
                    .collect();
                let (after_found, _, after_stop) = outcome(&after);
                assert_eq!(after_found, before_e1, "{label} max={max}");
                assert_eq!(after_stop, None, "{label} max={max}");
            } else {
                assert_eq!(outcome(&after), outcome(&before), "{label} max={max}");
            }
        }
    }
}

#[test]
fn max_candidates_over_unique_candidates_reaches_dearer_edit2_ops() {
    let session = session();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["kib".to_string()]);
    // Cheap 0.5 subs, dearer 0.6 indels and 0.8 transposes.
    let cldr = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "cldr-ops", "version": "1", "source": "user",
        "defaultCosts": {"sub": 0.5, "ins": 0.6, "del": 0.6, "trans": 0.8}
    }));
    let edit1 = candidates::costed_edit1("kib", &alphabet, &seen, &cldr.table, None);
    let budget = edit1.one.len() as u64 + 150;
    let mut search = search(&session, &bounds, 50);
    search.set_work_limit(Some(budget));
    search.run_costed(("kib", &alphabet, &seen), (&cldr, 2), &mut |_| false);
    // Counting unique candidates rather than raw `edit1_with` emissions lets `made` exceed `budget` while bounding unique work.
    assert!(search.made > budget, "made={} budget={budget}", search.made);
    assert_eq!(search.stop.or(search.pool_cut), Some(StopReason::WorkLimit));
}

#[test]
fn max_cost_with_promoted_words_keeps_cheaper_promoted_when_found_is_nearly_full() {
    let xml = GRAMMAR.replacen(
        "</LexicalEntries>",
        "<LexicalEntry id=\"eBom\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"aBom\"><PhoneticShape>bom</PhoneticShape></Allomorph></Allomorphs><MorphemeId>BOM</MorphemeId></LexicalEntry></LexicalEntries>",
        1,
    );
    let grammar = Arc::new(pg_grammar::load(&xml).unwrap());
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    let mut costing = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "promote", "version": "1", "source": "user",
        "defaultCosts": {"sub": 5.0, "ins": 5.0, "del": 5.0, "trans": 5.0},
        "sub": {"e": {"o": 0.7}},
        "ins": {"v": 0.05},
        "del": {"f": 0.05, "b": 0.05}
    }));
    costing.max_cost = Some(crate::cost_table::CostTable::units_of(0.7));

    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);

    // With max=1, `found` already holds `vem` (0.7); promoted `bom` (0.1) must replace it.
    let mut s1 = search(&session, &bounds, 1);
    s1.run_costed(("vom", &alphabet, &seen), (&costing, 2), &mut |_| false);
    assert_eq!(
        s1.found
            .iter()
            .map(|s| (s.word.as_str(), s.cost_units))
            .collect::<Vec<_>>(),
        [("bom", 100_000)]
    );
    assert!(s1.more_after_full);

    // With max=2, `found` holds `vem` (0.7) = max - 1; BOTH promoted `bom` and `fom` (0.1) must be verified and kept.
    let mut s2 = search(&session, &bounds, 2);
    s2.run_costed(("vom", &alphabet, &seen), (&costing, 2), &mut |_| false);
    assert_eq!(
        s2.found
            .iter()
            .map(|s| (s.word.as_str(), s.cost_units))
            .collect::<Vec<_>>(),
        [("bom", 100_000), ("fom", 100_000)]
    );
    assert!(s2.more_after_full);
}

#[test]
fn unordered_weights_preserve_completeness_and_do_not_drop_cheaper_edit1() {
    use crate::{CallCtx, Request};
    use serde_json::{json, Value};

    let session = session();
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "u", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0}
    });
    let offset0 = include_str!("../../weights/default.toml")
        .replace("edit2_offset = 101.0", "edit2_offset = 0.0");

    // Find total valid suggestions for "vom" at maxEdits=2, then ask with maxSuggestions == total.
    let full: Value = serde_json::to_value(crate::handle(
        &session,
        Request::from_value(json!({
            "id": "f",
            "op": "suggest",
            "word": "vom",
            "maxEdits": 2,
            "maxSuggestions": 50,
            "costTable": table,
            "suggestWeights": offset0,
        }))
        .unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    ))
    .unwrap();
    let total = full["results"][0]["suggestions"].as_array().unwrap().len() as u64;
    assert!(total >= 2, "{full}");
    let exact: Value = serde_json::to_value(crate::handle(
        &session,
        Request::from_value(json!({
            "id": "e",
            "op": "suggest",
            "word": "vom",
            "maxEdits": 2,
            "maxSuggestions": total,
            "costTable": table,
            "suggestWeights": offset0,
        }))
        .unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    ))
    .unwrap();
    assert_eq!(exact["results"][0]["complete"], true, "{exact}");
    assert!(exact["results"][0].get("stopReason").is_none(), "{exact}");

    // When `variant.diacritic > edit1`, edit-1 `vem` (1.0) must not be dropped behind diacritic `kém` (5.0).
    let costly_diacritic =
        include_str!("../../weights/default.toml").replace("diacritic = 0.0", "diacritic = 5.0");
    let reply: Value = serde_json::to_value(crate::handle(
        &session,
        Request::from_value(json!({
            "id": "d",
            "op": "suggest",
            "word": "kem",
            "maxEdits": 2,
            "maxSuggestions": 1,
            "costTable": table,
            "suggestWeights": costly_diacritic,
        }))
        .unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    ))
    .unwrap();
    assert_eq!(
        reply["results"][0]["suggestions"][0]["word"], "vem",
        "{reply}"
    );
    assert_eq!(
        reply["results"][0]["suggestions"][0]["cost"], 1.0,
        "{reply}"
    );
}

#[test]
fn confusable_pair_recovers_d2_digraph_and_outranks_generic_edits() {
    use crate::{CallCtx, Request};
    use serde_json::{json, Value};

    let session = session();
    let table = json!({
        "schema": "pangloss.costTable",
        "schemaVersion": 1,
        "id": "rep",
        "version": "1",
        "source": "user",
        "confusables": [
            {"from": "ph", "to": "f", "cost": 0.3},
            {"from": "v", "to": "f", "cost": 0.25}
        ]
    });
    // `phom` is raw edit distance 2 from `fom`, yet `ph -> f` offers it at cost 0.3.
    let digraph: Value = serde_json::to_value(crate::handle(
        &session,
        Request::from_value(json!({
            "id": "rep1",
            "op": "suggest",
            "word": "phom",
            "maxEdits": 1,
            "costTable": table,
        }))
        .unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    ))
    .unwrap();
    let hits = digraph["results"][0]["suggestions"].as_array().unwrap();
    assert_eq!(hits[0]["word"], "fom", "{digraph}");
    assert_eq!(hits[0]["cost"], 0.3, "{digraph}");
    assert_eq!(hits[0]["edits"], 1, "{digraph}");

    // `vom` is edit-1 from both `vem` (cost 1.0) and `fom` (confusable cost 0.25).
    let ranked: Value = serde_json::to_value(crate::handle(
        &session,
        Request::from_value(json!({
            "id": "rep2",
            "op": "suggest",
            "word": "vom",
            "maxEdits": 2,
            "costTable": table,
        }))
        .unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    ))
    .unwrap();
    let ranked_hits = ranked["results"][0]["suggestions"].as_array().unwrap();
    assert_eq!(ranked_hits[0]["word"], "fom", "{ranked}");
    assert_eq!(ranked_hits[0]["cost"], 0.25, "{ranked}");
    assert!(
        ranked_hits.iter().position(|s| s["word"] == "fom").unwrap()
            < ranked_hits.iter().position(|s| s["word"] == "vem").unwrap(),
        "{ranked}"
    );
}

#[test]
fn confusable_pair_survives_edit1_ball_screen() {
    use crate::{CallCtx, Request};
    use serde_json::{json, Value};

    let session = Session::open_hc_xml(
        include_str!("../../tests/data/screen-guess-roots-grammar.xml"),
        EngineConfig::cli().with_guess(Some(true)),
    )
    .unwrap();
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    // `ttat` uses only alphabet letters and is raw distance 2 from `kat` (`tt -> k`), so the edit-1 ball alone would exclude it.
    let table = json!({
        "schema": "pangloss.costTable",
        "schemaVersion": 1,
        "id": "rep-ball",
        "version": "1",
        "source": "user",
        "confusables": [
            {"from": "tt", "to": "k", "cost": 0.35}
        ]
    });
    let reply: Value = serde_json::to_value(crate::handle(
        &session,
        Request::from_value(json!({
            "id": "rep-ball",
            "op": "suggest",
            "word": "ttat",
            "maxEdits": 2,
            "costTable": table,
        }))
        .unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    ))
    .unwrap();
    assert_eq!(reply["screen"], "used", "{reply}");
    let hits = reply["results"][0]["suggestions"].as_array().unwrap();
    assert_eq!(hits[0]["word"], "kat", "{reply}");
    assert_eq!(hits[0]["cost"], 0.35, "{reply}");
    assert_eq!(hits[0]["edits"], 1, "{reply}");
    // `kat` must not appear a second time as an edit-2 suggestion.
    assert_eq!(
        hits.iter().filter(|s| s["word"] == "kat").count(),
        1,
        "{reply}"
    );
}

#[test]
fn confusable_lowering_raw_edit1_updates_edit2_parent_cost() {
    let session = session();
    // `vob` -> `vom` is raw edit-1 (`b -> m`, default 1.0 > max_cost 0.5); confusable `b -> m` at 0.2 promotes it into `edit1.parents` so `vem` and `fom` are reached at 0.3.
    let wire: CostTableWire = serde_json::from_value(serde_json::json!({
        "schema": "pangloss.costTable",
        "schemaVersion": 1,
        "id": "parent-sync",
        "version": "1",
        "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "sub": {"f": {"v": 0.1}, "e": {"o": 0.1}},
        "confusables": [{"from": "b", "to": "m", "cost": 0.2}]
    }))
    .unwrap();
    let costing = Costing {
        table: wire.compiled().unwrap(),
        max_cost: Some(crate::cost_table::CostTable::units_of(0.5)),
        pool_cap: candidates::MAX_COSTED_CANDIDATES,
    };
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let mut search = search(&session, &bounds, 50);
    let alphabet = super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vob".to_string()]);
    search.run_costed(("vob", &alphabet, &seen), (&costing, 2), &mut |_| false);
    let want_cost = 101 * crate::cost_table::UNIT + 3 * crate::cost_table::UNIT / 10;
    for target in ["fom", "vem"] {
        let hit = search
            .found
            .iter()
            .find(|s| s.word == target)
            .unwrap_or_else(|| {
                panic!(
                    "expected {target} via promoted parent vom: {:?}",
                    search.found
                )
            });
        assert_eq!(hit.edits, 2);
        assert_eq!(hit.cost_units, want_cost);
    }
}

#[test]
fn keyboard_costed_query_settled_in_edit1_skips_ball_screen2_and_edit2() {
    let session = session();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let alphabet = super::alphabet_of(&session);
    // Adjacent key cost 0.25 vs distant 1.0 violates triangle inequality (2 * 0.25 = 0.5 < 1.0).
    let kb_non_metric = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "kb-025", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 0.8},
        "sub": {"m": {"b": 0.25}, "e": {"o": 0.25}, "f": {"v": 0.25}}
    }));

    // Single edit-1 hit `vem` costing 0.25 <= two_cheapest (0.5): cannot be lowered, must skip `ball_screen(2)`.
    super::costed::EDIT2_ENTRIES.with(|c| c.set(0));
    let mut single = search(&session, &bounds, 10);
    let seen_veb = std::collections::HashSet::from(["veb".to_string()]);
    single.run_costed(
        ("veb", &alphabet, &seen_veb),
        (&kb_non_metric, 2),
        &mut |_| false,
    );
    assert_eq!(
        single
            .found
            .iter()
            .map(|s| s.word.as_str())
            .collect::<Vec<_>>(),
        ["vem"]
    );
    assert_eq!(
        super::costed::EDIT2_ENTRIES.with(|c| c.get()),
        0,
        "settled single edit-1 hit at or below two_cheapest must skip ball_screen(2) and edit-2"
    );

    // Two edit-1 hits `vem` and `fom`, both costing 0.25 <= two_cheapest (0.5): cannot swap, must skip `ball_screen(2)`.
    super::costed::EDIT2_ENTRIES.with(|c| c.set(0));
    let mut cheap_pair = search(&session, &bounds, 10);
    let seen_vom = std::collections::HashSet::from(["vom".to_string()]);
    cheap_pair.run_costed(
        ("vom", &alphabet, &seen_vom),
        (&kb_non_metric, 2),
        &mut |_| false,
    );
    assert_eq!(
        cheap_pair
            .found
            .iter()
            .map(|s| s.word.as_str())
            .collect::<Vec<_>>(),
        ["fom", "vem"]
    );
    assert_eq!(
        super::costed::EDIT2_ENTRIES.with(|c| c.get()),
        0,
        "edit-1 hits all at or below two_cheapest must skip ball_screen(2) and edit-2"
    );

    // Real en-US keyboard table (adjacent 0.5, indel 0.6, trans 0.8, default 1.0) obeys triangle inequality.
    let en_us_wire: CostTableWire = serde_json::from_value(
        serde_json::to_value(pg_keyboard::build_cost_table(
            &pg_keyboard::layout("en-US")
                .or_else(|| pg_keyboard::layout(pg_keyboard::default_layout_id()))
                .expect("layout"),
        ))
        .unwrap(),
    )
    .unwrap();
    let en_us = Costing {
        table: en_us_wire.compiled().unwrap(),
        max_cost: None,
        pool_cap: candidates::MAX_COSTED_CANDIDATES,
    };
    super::costed::EDIT2_ENTRIES.with(|c| c.set(0));
    let mut metric_pair = search(&session, &bounds, 10);
    metric_pair.run_costed(("vom", &alphabet, &seen_vom), (&en_us, 2), &mut |_| false);
    assert_eq!(metric_pair.found.len(), 2);
    assert_eq!(
        super::costed::EDIT2_ENTRIES.with(|c| c.get()),
        0,
        "triangle-inequality keyboard table must skip ball_screen(2) and edit-2"
    );
}

#[test]
fn non_metric_table_still_settles_when_rank_can_swap_or_edit2_competes() {
    let session = session();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let alphabet = super::alphabet_of(&session);

    // Two edit-1 hits for `vom`: `vem` (0.7) and `fom` (1.0); a 2-edit path `vom -> om -> fom` costs 0.1 and must swap ahead of `vem` even under default `edit2_offset = 101.0`.
    let swap_table = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "swap", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "sub": {"e": {"o": 0.7}},
        "ins": {"v": 0.05},
        "del": {"f": 0.05}
    }));
    super::costed::EDIT2_ENTRIES.with(|c| c.set(0));
    let mut swapped = search(&session, &bounds, 2);
    let seen_vom = std::collections::HashSet::from(["vom".to_string()]);
    swapped.run_costed(("vom", &alphabet, &seen_vom), (&swap_table, 2), &mut |_| {
        false
    });
    assert_eq!(super::costed::EDIT2_ENTRIES.with(|c| c.get()), 1);
    assert_eq!(
        swapped
            .found
            .iter()
            .map(|s| (s.word.as_str(), s.edits, s.cost_units))
            .collect::<Vec<_>>(),
        [("fom", 1, 100_000), ("vem", 1, 700_000)]
    );

    // With `edit2_offset = 0.0`, a cheap 2-edit path (`veb -> keb -> kib` at 0.5) must still run edit-2 and outrank the expensive edit-1 substitution (`vem` at 1.0).
    let open_weights = std::sync::Arc::new(
        crate::suggest_weights::SuggestWeights::from_text(
            &include_str!("../../weights/default.toml")
                .replace("edit2_offset = 101.0", "edit2_offset = 0.0"),
        )
        .unwrap(),
    );
    let open_scorer = crate::ranking::WeightedLinearScorer::new(open_weights);
    let compete_table = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "compete", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "sub": {"k": {"v": 0.25}, "i": {"e": 0.25}}
    }));
    let open_signals = crate::ranking::SignalStore::empty()
        .with_min_edit_units(compete_table.table.cheapest_edit());
    let mut competing = search(&session, &bounds, 5);
    competing.scorer = &open_scorer;
    competing.signals = &open_signals;
    competing.policy = crate::ranking::CandidateScorer::suggest_policy(&open_scorer, &open_signals);
    super::costed::EDIT2_ENTRIES.with(|c| c.set(0));
    let seen_veb = std::collections::HashSet::from(["veb".to_string()]);
    competing.run_costed(
        ("veb", &alphabet, &seen_veb),
        (&compete_table, 2),
        &mut |_| false,
    );
    competing.scorer.sort_suggest(&mut competing.found);
    assert_eq!(super::costed::EDIT2_ENTRIES.with(|c| c.get()), 1);
    assert_eq!(competing.found[0].word, "kib", "{:?}", competing.found);
    assert_eq!(competing.found[0].edits, 2);
    assert_eq!(competing.found[0].cost_units, 500_000);
    assert!(
        competing
            .found
            .iter()
            .position(|s| s.word == "kib")
            .unwrap()
            < competing
                .found
                .iter()
                .position(|s| s.word == "vem")
                .unwrap(),
        "{:?}",
        competing.found
    );
}

#[test]
fn single_edit1_hit_and_confusable_two_step_still_lower_cost_under_non_metric_table() {
    let session = session();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let alphabet = super::alphabet_of(&session);

    // Single edit-1 hit `vem` for `veb` (sub=1.0) must still be lowered to 0.2 via delete+insert (0.1 + 0.1).
    let cheap_indel = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "indel-01", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 0.1, "del": 0.1, "trans": 1.0}
    }));
    super::costed::EDIT2_ENTRIES.with(|c| c.set(0));
    let mut single = search(&session, &bounds, 10);
    let seen_veb = std::collections::HashSet::from(["veb".to_string()]);
    single.run_costed(
        ("veb", &alphabet, &seen_veb),
        (&cheap_indel, 2),
        &mut |_| false,
    );
    assert_eq!(super::costed::EDIT2_ENTRIES.with(|c| c.get()), 1);
    assert_eq!(
        single
            .found
            .iter()
            .map(|s| (s.word.as_str(), s.edits, s.cost_units))
            .collect::<Vec<_>>(),
        [("vem", 1, 200_000)]
    );

    // Confusable `v -> b` (0.1) + `sub(f, b)` (1.0) = 1.1 < 2 * cheapest_edit (2.0) must lower `fom` (1.5 -> 1.1) ahead of `vem` (1.2).
    let conf_table = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "conf-lower", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.5, "ins": 1.5, "del": 1.5, "trans": 1.5},
        "sub": {"f": {"b": 1.0}, "e": {"o": 1.2}},
        "confusables": [{"from": "v", "to": "b", "cost": 0.1}]
    }));
    super::costed::EDIT2_ENTRIES.with(|c| c.set(0));
    let mut conf = search(&session, &bounds, 10);
    let seen_vom = std::collections::HashSet::from(["vom".to_string()]);
    conf.run_costed(("vom", &alphabet, &seen_vom), (&conf_table, 2), &mut |_| {
        false
    });
    assert_eq!(super::costed::EDIT2_ENTRIES.with(|c| c.get()), 1);
    assert_eq!(
        conf.found
            .iter()
            .map(|s| (s.word.as_str(), s.edits, s.cost_units))
            .collect::<Vec<_>>(),
        [("fom", 1, 1_100_000), ("vem", 1, 1_200_000)]
    );
}

#[test]
fn costed_ball_limited_runs_structured_d2_ahead_of_costed_tier2() {
    let session = session();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let alphabet = super::alphabet_of(&session);
    // Flat 0.5 table obeys the triangle inequality: `mof` -> `fom` (longswapchar) costs 1.0 (1_000_000).
    let flat_table = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "flat-05", "version": "1", "source": "user",
        "defaultCosts": {"sub": 0.5, "ins": 0.5, "del": 0.5, "trans": 0.5}
    }));
    let seen = std::collections::HashSet::from(["mof".to_string()]);
    let edit1 = candidates::costed_edit1(
        "mof",
        &alphabet,
        &seen,
        &flat_table.table,
        flat_table.max_cost,
    );
    let two_cheapest = flat_table
        .table
        .cheapest_edit()
        .saturating_add(flat_table.table.cheapest_edit());

    // Under a tight candidate budget, `ball_limited = false` hits CostedTier2's work limit without finding `fom`.
    let mut brute = search(&session, &bounds, 5);
    brute.ball_limited = false;
    brute.set_work_limit(Some(10));
    let edit1_brute = candidates::costed_edit1(
        "mof",
        &alphabet,
        &seen,
        &flat_table.table,
        flat_table.max_cost,
    );
    brute.run_costed_fallback_edit2(
        ("mof", &alphabet, &seen),
        edit1_brute,
        &flat_table,
        0,
        false,
        two_cheapest,
        &mut |_| false,
    );
    assert!(
        !brute.found.iter().any(|s| s.word == "fom"),
        "brute-force CostedTier2 should miss fom under tight work cap: {:?}",
        brute.found
    );

    // With `ball_limited = true`, structured d=2 runs first and finds `fom` with its exact costed score.
    let mut limited = search(&session, &bounds, 5);
    limited.ball_limited = true;
    limited.set_work_limit(Some(10));
    let seen_d2 = limited.run_costed_fallback_edit2(
        ("mof", &alphabet, &seen),
        edit1,
        &flat_table,
        0,
        false,
        two_cheapest,
        &mut |_| false,
    );
    assert!(
        seen_d2.as_ref().is_some_and(|s| s.contains("fom")),
        "expected structured d=2 seen set to record fom: {seen_d2:?}"
    );
    let fom = limited
        .found
        .iter()
        .find(|s| s.word == "fom")
        .expect("ball_limited must find structured d=2 candidate fom");
    assert_eq!(fom.edits, 2);
    assert_eq!(fom.base_cost_units, 102_000_000);

    // When `max_cost` is below `fom`'s structured d=2 cost, `fom` must be filtered out.
    let capped_table = Costing {
        table: flat_table.table.clone(),
        max_cost: Some(900_000),
        pool_cap: flat_table.pool_cap,
    };
    let edit1_capped = candidates::costed_edit1(
        "mof",
        &alphabet,
        &seen,
        &capped_table.table,
        capped_table.max_cost,
    );
    let mut filtered = search(&session, &bounds, 5);
    filtered.ball_limited = true;
    filtered.run_costed_fallback_edit2(
        ("mof", &alphabet, &seen),
        edit1_capped,
        &capped_table,
        0,
        false,
        two_cheapest,
        &mut |_| false,
    );
    assert!(
        !filtered.found.iter().any(|s| s.word == "fom"),
        "max_cost must exclude fom: {:?}",
        filtered.found
    );

    // When `max == 1`, stopping after structured d=2 leaves `more_after_full = true` because CostedTier2 follows.
    let edit1_one = candidates::costed_edit1(
        "mof",
        &alphabet,
        &seen,
        &flat_table.table,
        flat_table.max_cost,
    );
    let mut one_slot = search(&session, &bounds, 1);
    one_slot.ball_limited = true;
    one_slot.run_costed_fallback_edit2(
        ("mof", &alphabet, &seen),
        edit1_one,
        &flat_table,
        0,
        false,
        two_cheapest,
        &mut |_| false,
    );
    assert_eq!(one_slot.found.len(), 1);
    assert_eq!(one_slot.found[0].word, "fom");
    assert!(
        one_slot.more_after_full,
        "stopping in structured d=2 with CostedTier2 remaining must mark incomplete"
    );

    // Non-metric table (`may_lower_edit1 = true`) with `ball_limited = true` still runs structured d=2 ahead of CostedTier2.
    let cheap_indel = costing_of(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "indel-bl", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 0.1, "del": 0.1, "trans": 1.0}
    }));
    let edit1_nm = candidates::costed_edit1(
        "mof",
        &alphabet,
        &seen,
        &cheap_indel.table,
        cheap_indel.max_cost,
    );
    let mut nm = search(&session, &bounds, 5);
    nm.ball_limited = true;
    nm.set_work_limit(Some(10));
    let nm_seen = nm.run_costed_fallback_edit2(
        ("mof", &alphabet, &seen),
        edit1_nm,
        &cheap_indel,
        0,
        true,
        200_000,
        &mut |_| false,
    );
    assert!(
        nm_seen.as_ref().is_some_and(|s| s.contains("fom")),
        "non-metric ball_limited must run structured d=2: {nm_seen:?}"
    );
    assert!(
        nm.found.iter().any(|s| s.word == "fom" && s.edits == 2),
        "non-metric ball_limited must find fom: {:?}",
        nm.found
    );
}
