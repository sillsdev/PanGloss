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
        screen: ScreenState::Unavailable,
        started: Instant::now(),
        timeout: Duration::from_millis(300),
        max: 10,
        found: Vec::new(),
        limits: Vec::new(),
        tried: 0,
        verified: 0,
        screened_out: 0,
        stop: None,
        pool_cut: None,
        more_after_full: false,
        swaps: Vec::new(),
        prior: Default::default(),
        #[cfg(feature = "screen")]
        use_ball: false,
        #[cfg(feature = "screen")]
        ball: None,
        #[cfg(feature = "screen")]
        ball_two: false,
        #[cfg(feature = "screen")]
        hold_notes: false,
        #[cfg(feature = "screen")]
        held_notes: Vec::new(),
    };
    // The wall clock runs out as the second batch is read; the first batch is the 64 cheapest.
    let mut pulled = 0;
    let tier = pool.into_iter().inspect(|_| {
        pulled += 1;
        if pulled == 65 {
            std::thread::sleep(Duration::from_millis(400));
        }
    });
    assert!(!search.run_tier(tier, || false));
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

#[cfg(feature = "screen")]
#[test]
fn the_limits_codes_held_for_edit_2_come_out_in_the_order_they_were_held() {
    let session = session();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let mut search = Search {
        session: &session,
        bounds: &bounds,
        screen: ScreenState::Unavailable,
        started: Instant::now(),
        timeout: Duration::from_millis(300),
        max: 10,
        found: Vec::new(),
        limits: Vec::new(),
        tried: 0,
        verified: 0,
        screened_out: 0,
        stop: None,
        pool_cut: None,
        more_after_full: false,
        swaps: Vec::new(),
        prior: Default::default(),
        #[cfg(feature = "screen")]
        use_ball: false,
        #[cfg(feature = "screen")]
        ball: None,
        #[cfg(feature = "screen")]
        ball_two: false,
        #[cfg(feature = "screen")]
        hold_notes: false,
        #[cfg(feature = "screen")]
        held_notes: Vec::new(),
    };
    search.hold_notes = true;
    search.ball_note("ball_capped".to_string());
    search.ball_note("ball_undecided".to_string());
    search.hold_notes = false;
    assert!(search.limits.is_empty());
    search.ball_two = true;
    search.edit_2_ball("vem", &crate::candidates::Alphabet::new(["v", "e", "m"]));
    assert_eq!(search.limits, ["ball_capped", "ball_undecided"]);
}
