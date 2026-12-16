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
    let mut search = Search {
        session: &session,
        bounds: &bounds,
        language: None,
        screen: ScreenState::Building,
        started: Instant::now(),
        timeout: Duration::from_millis(300),
        max: 10,
        found: Vec::new(),
        limits: Vec::new(),
        tried: 0,
        work: None,
        verified: 0,
        screened_out: 0,
        made: 0,
        stop: None,
        pool_cut: None,
        more_after_full: false,
        settle: None,
        swaps: Vec::new(),
        stage: None,
        max_edits: 0,
        training: None,
        penalty: 0,
        #[cfg(feature = "screen")]
        use_ball: false,
        #[cfg(feature = "screen")]
        ball: None,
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
    Search {
        session,
        bounds,
        language: None,
        screen: ScreenState::Building,
        started: Instant::now(),
        timeout: Duration::from_secs(60),
        max,
        found: Vec::new(),
        limits: Vec::new(),
        tried: 0,
        work: None,
        verified: 0,
        screened_out: 0,
        made: 0,
        stop: None,
        pool_cut: None,
        more_after_full: false,
        settle: None,
        swaps: Vec::new(),
        stage: None,
        max_edits: 0,
        training: None,
        penalty: 0,
        #[cfg(feature = "screen")]
        use_ball: false,
        #[cfg(feature = "screen")]
        ball: None,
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
    let mut raised = false;
    for table in tables {
        let costing = costing_of(table);
        for word in ["vom", "vem", "fom"] {
            for max in [1, 2, 3, 5, 10, 50, 500] {
                let mut before = search(&session, &bounds, max);
                one_pool(&mut before, word, &costing);
                let mut after = search(&session, &bounds, max);
                let alphabet = super::alphabet_of(&session);
                let seen = std::collections::HashSet::from([word.to_string()]);
                after.run_costed((word, &alphabet, &seen), (&costing, 2), &mut |_| false);
                assert_eq!(outcome(&after), outcome(&before), "{word} max {max}");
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

/// A timeout already spent stops a `maxCost` request's generation without the hook.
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
    assert!(search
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
        let mut search = search(&session, &bounds, 50);
        search.work = work;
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

/// Under a table an edit-2 suggestion never costs less than the edit-1 suggestions sent before it, so sorting by cost gives the order sent.
#[test]
fn a_tier_floor_keeps_cost_monotone_across_tiers() {
    use super::{raise_to_tier_floor, Suggestion, SuggestionKind};
    let make = |edits: u8, cost_units: u64| Suggestion {
        word: format!("w{edits}{cost_units}"),
        kind: SuggestionKind::Edit,
        edits,
        changes: Vec::new(),
        source: None,
        cost_units,
        penalty_units: 0,
    };
    let mut found = vec![
        make(1, 500),
        make(1, 900),
        make(2, 200),
        make(2, 1500),
        make(2, 100),
    ];
    raise_to_tier_floor(&mut found);
    let costs: Vec<u64> = found.iter().map(|s| s.cost_units).collect();
    assert_eq!(costs, [500, 900, 900, 1500, 900]);
    let mut none = vec![make(2, 200), make(2, 100)];
    raise_to_tier_floor(&mut none);
    assert_eq!(
        none.iter().map(|s| s.cost_units).collect::<Vec<_>>(),
        [200, 100]
    );
}
