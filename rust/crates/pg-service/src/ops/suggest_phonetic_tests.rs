//! `suggest`'s phonetic tiers 0.5 and 1.5 (#1188): order, one seen-set, the off switch and the caps.

#[cfg(feature = "screen")]
use std::collections::HashSet;

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::{CallCtx, CancelToken, Request, Session};

/// Roots `chat`, `kat`, `kach`, `takh` and `chach` over the letters a, t, k, c, h and the multigraph ch, which states the pairs ch/c and ch/h.
const GRAMMAR: &str = include_str!("../../tests/data/suggest-phonetic.xml");

/// What main answered for these requests before the tiers existed; see `baseline_requests`.
#[cfg(feature = "screen")]
const BASELINE: &str = include_str!("../../tests/data/suggest-phonetic-off-baseline.json");

/// The same letters plus the multigraph `th` (so `h` has two changes: `ch` and `th`), and roots `ccch`, `chchch` and `kat`. From `chcc` the two-change words `chchch` and `ccch` cost the same, and the generator ranks `chchch` first.
#[cfg(feature = "screen")]
const TIES: &str = include_str!("../../tests/data/suggest-phonetic-ties.xml");

/// Roots `tak`, `kat`, `kad`, `dat` and `cad`, and the rules t-to-d and k-to-c: every pair side is one letter.
#[cfg(feature = "screen")]
const SINGLE: &str = include_str!("../../tests/data/suggest-phonetic-single.xml");

#[cfg(feature = "screen")]
fn ties_session() -> Session {
    Session::open_hc_xml(TIES, EngineConfig::cli().with_guess(Some(true))).unwrap()
}

fn session() -> Session {
    Session::open_hc_xml(GRAMMAR, EngineConfig::cli().with_guess(Some(true))).unwrap()
}

fn ask(session: &Session, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("s");
    line["op"] = json!("suggest");
    if line.get("timeoutMs").is_none() {
        line["timeoutMs"] = json!(10_000);
    }
    line["maxSuggestions"] = json!(50);
    let response = crate::handle(
        session,
        Request::from_value(line).unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
        },
    );
    serde_json::to_value(response).unwrap()
}

/// `(word, kind, edits, cost)` of each suggestion, in answer order.
fn rows(answer: &Value) -> Vec<(String, String, u64, f64)> {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["word"].as_str().unwrap().to_string(),
                s["kind"].as_str().unwrap().to_string(),
                s["edits"].as_u64().unwrap(),
                s["cost"].as_f64().unwrap(),
            )
        })
        .collect()
}

/// A table on which `c` typed for `k` costs nothing.
fn free_slip() -> Value {
    json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 0.7, "ins": 0.9, "del": 0.4, "trans": 0.5},
        "sub": {"k": {"c": 0.0}}
    })
}

#[test]
fn one_phonetic_change_precedes_the_keyboard_slip() {
    let session = session();
    let answer = ask(&session, json!({"word": "cat", "maxEdits": 1}));
    // `chat` is also one insertion from `cat`; the phonetic tier names it first.
    assert_eq!(
        rows(&answer),
        vec![
            ("chat".into(), "phonetic".into(), 1, 0.5),
            ("kat".into(), "edit".into(), 1, 1.0)
        ],
        "{answer}"
    );
}

#[test]
fn maxedits_0_has_no_phonetic_candidate_and_1_has_no_tier_1_5() {
    let session = session();
    let none = ask(&session, json!({"word": "cat", "maxEdits": 0}));
    assert!(rows(&none).is_empty(), "{none}");
    let one = ask(&session, json!({"word": "cac", "maxEdits": 1}));
    assert!(rows(&one).iter().all(|r| r.2 <= 1), "{one}");
}

#[test]
fn with_a_table_that_prices_the_slip_at_zero_a_phonetic_candidate_still_comes_first() {
    let session = session();
    let table = free_slip();
    let with = ask(
        &session,
        json!({"word": "cat", "maxEdits": 1, "costTable": table}),
    );
    assert_eq!(
        rows(&with),
        vec![
            ("chat".into(), "phonetic".into(), 1, 0.5),
            ("kat".into(), "edit".into(), 1, 0.0)
        ],
        "{with}"
    );
    // Without the tiers the cheap slip leads, which is what makes the order above the tier's doing.
    let without = ask(
        &session,
        json!({"word": "cat", "maxEdits": 1, "costTable": table, "phonetic": false}),
    );
    assert_eq!(rows(&without)[0].0, "kat", "{without}");
}

#[test]
fn max_cost_bounds_the_phonetic_cost_too() {
    let session = session();
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "c", "version": "1", "source": "user",
        "defaultCosts": {"sub": 0.3, "ins": 0.3, "del": 0.3, "trans": 0.3}
    });
    let dear = ask(
        &session,
        json!({"word": "cat", "maxEdits": 1, "costTable": table, "maxCost": 0.4}),
    );
    assert_eq!(
        rows(&dear),
        vec![
            ("chat".into(), "edit".into(), 1, 0.3),
            ("kat".into(), "edit".into(), 1, 0.3)
        ],
        "a phonetic change costs 0.5, over the ceiling: {dear}"
    );
    let room = ask(
        &session,
        json!({"word": "cat", "maxEdits": 1, "costTable": table, "maxCost": 0.6}),
    );
    assert_eq!(rows(&room)[0].1, "phonetic", "{room}");
}

#[cfg(feature = "screen")]
#[test]
fn tier_1_5_is_two_phonetic_changes_then_one_plus_an_edit_before_edit_2() {
    let session = session();
    let unit_table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "u", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0}
    });
    // Without a table the mixed words keep parent order, the later-starting change first; with one they sort by (cost, word).
    for (table, mixed) in [
        (None, ["kach", "chat"]),
        (Some(unit_table), ["chat", "kach"]),
    ] {
        let mut request = json!({"word": "cac", "maxEdits": 2});
        if let Some(table) = table {
            request["costTable"] = table;
        }
        let answer = ask(&session, request);
        assert_eq!(answer["screen"], "used", "{answer}");
        assert_eq!(
            rows(&answer),
            vec![
                ("chach".into(), "phonetic".into(), 2, 1.0),
                (mixed[0].into(), "phonetic".into(), 2, 1.5),
                (mixed[1].into(), "phonetic".into(), 2, 1.5),
                ("kat".into(), "edit".into(), 2, 2.0),
            ],
            "{answer}"
        );
    }
}

#[cfg(feature = "screen")]
#[test]
fn each_word_is_asked_of_the_screen_and_the_verdict_once_per_request() {
    use crate::verdict::asked;
    let session = session();
    let table = free_slip();
    let mut kinds: HashSet<String> = HashSet::new();
    for word in ["cat", "Cat", "cak", "cac", "hat", "kac", "ktt"] {
        for edits in [1u64, 2] {
            for with_table in [false, true] {
                let mut request = json!({"word": word, "maxEdits": edits});
                if with_table {
                    request["costTable"] = table.clone();
                }
                asked::record();
                let answer = ask(&session, request.clone());
                let (verdicts, screens) = asked::take();
                for (label, list) in [("verdict", &verdicts), ("screen", &screens)] {
                    let distinct: HashSet<&String> = list.iter().collect();
                    assert_eq!(
                        distinct.len(),
                        list.len(),
                        "{label} asked a word twice for {request}: {:?}",
                        list.iter()
                            .filter(|w| list.iter().filter(|o| o == w).count() > 1)
                            .collect::<HashSet<_>>()
                    );
                }
                let group = &answer["results"][0];
                assert!(!screens.is_empty(), "the screen was asked for {request}");
                assert!(
                    group["candidatesTried"].as_u64().unwrap() >= screens.len() as u64,
                    "{answer}"
                );
                kinds.extend(rows(&answer).into_iter().map(|r| r.1));
            }
        }
    }
    assert!(
        kinds.contains("phonetic") && kinds.contains("edit"),
        "{kinds:?}"
    );
}

#[cfg(feature = "screen")]
#[test]
fn the_accepted_pre_checks_lowercase_verdict_serves_the_case_candidate() {
    use crate::verdict::asked;
    let session = session();
    // `Kat` is rejected as written but `kat` is a word: the pre-check asks both and no tier runs.
    asked::record();
    let accepted = ask(&session, json!({"word": "Kat", "maxEdits": 2}));
    let (verdicts, _) = asked::take();
    assert_eq!(accepted["results"][0]["status"], "accepted", "{accepted}");
    assert_eq!(verdicts, vec!["Kat".to_string(), "kat".to_string()]);
    // With a supplied root the screen stands down and every candidate goes to the verdict: the case candidate `cat` was judged by the pre-check and is not asked again, nor is any word asked twice.
    let lexicon = session.lexicon().unwrap();
    let signature = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(pg_lexicon::AddRequest {
            stem: "tat".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    asked::record();
    let answer = ask(&session, json!({"word": "Cat", "maxEdits": 1}));
    let (verdicts, screens) = asked::take();
    assert_eq!(answer["screen"], "unavailable", "{answer}");
    assert!(screens.is_empty());
    let distinct: HashSet<&String> = verdicts.iter().collect();
    assert_eq!(distinct.len(), verdicts.len(), "{verdicts:?}");
    assert!(
        verdicts.len() > 30,
        "every candidate was asked: {}",
        verdicts.len()
    );
    assert_eq!(verdicts.iter().filter(|w| *w == "cat").count(), 1);
    assert_eq!(
        rows(&answer)[0],
        ("chat".into(), "phonetic".into(), 1, 0.5),
        "{answer}"
    );
}

/// The requests whose answers `BASELINE` holds, in its order.
#[cfg(feature = "screen")]
fn baseline_requests() -> Vec<Value> {
    serde_json::from_str::<Vec<Value>>(BASELINE)
        .unwrap()
        .into_iter()
        .map(|entry| entry["request"].clone())
        .collect()
}

#[cfg(feature = "screen")]
#[test]
fn phonetic_false_answers_byte_for_byte_as_main_did() {
    let session = session();
    let golden: Vec<Value> = serde_json::from_str(BASELINE).unwrap();
    assert_eq!(golden.len(), baseline_requests().len());
    assert!(golden.len() >= 40);
    let mut changed_by_default = 0;
    for entry in &golden {
        let mut request = entry["request"].clone();
        let default_answer = ask(&session, request.clone());
        request["phonetic"] = json!(false);
        let off = ask(&session, request.clone());
        // The grammar id names the build, which is not what the answer is about.
        let bytes = |mut answer: Value| {
            answer.as_object_mut().unwrap().remove("grammarId");
            serde_json::to_string(&answer).unwrap()
        };
        assert_eq!(
            bytes(off.clone()),
            bytes(entry["answer"].clone()),
            "phonetic:false differs from main for {request}"
        );
        if default_answer != off {
            changed_by_default += 1;
        }
    }
    assert!(
        changed_by_default > 10,
        "the tiers change answers on this grammar, so the comparison has teeth: {changed_by_default}"
    );
}

#[cfg(feature = "screen")]
#[test]
fn a_two_change_list_past_its_cap_says_so_in_limits() {
    let session = session();
    // 24 places each have one change, so 276 pairs of changes, over the cap of 256.
    let word = "ca".repeat(24);
    for table in [None, Some(free_slip())] {
        let mut request = json!({"word": word, "maxEdits": 2, "timeoutMs": 3000});
        if let Some(table) = table {
            request["costTable"] = table;
        }
        let answer = ask(&session, request);
        let limits = answer["results"][0]["limits"].to_string();
        assert!(limits.contains("phonetic_two_changes_capped"), "{answer}");
        assert!(!limits.contains("phonetic_one_change_capped"), "{answer}");
    }
}

#[test]
fn a_grammar_with_no_pairs_has_no_phonetic_tiers() {
    let plain = include_str!("../../tests/data/screen-guess-roots-grammar.xml");
    let session = Session::open_hc_xml(plain, EngineConfig::cli().with_guess(Some(true))).unwrap();
    let on = ask(&session, json!({"word": "kt", "maxEdits": 1}));
    let off = ask(
        &session,
        json!({"word": "kt", "maxEdits": 1, "phonetic": false}),
    );
    assert_eq!(on, off);
    assert_eq!(rows(&on)[0].1, "edit");
}

#[cfg(feature = "screen")]
#[test]
fn tier_1_5_words_of_equal_cost_come_in_word_order_with_a_table() {
    let session = ties_session();
    let unit_table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "u", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0}
    });
    let answer = ask(
        &session,
        json!({"word": "chcc", "maxEdits": 2, "costTable": unit_table}),
    );
    let two: Vec<(String, f64)> = rows(&answer)
        .into_iter()
        .filter(|r| r.1 == "phonetic" && r.2 == 2)
        .map(|r| (r.0, r.3))
        .collect();
    assert_eq!(
        two,
        vec![("ccch".to_string(), 1.0), ("chchch".to_string(), 1.0)],
        "{answer}"
    );
}

#[cfg(feature = "screen")]
#[test]
fn a_one_change_list_past_its_cap_says_so_in_limits() {
    let session = ties_session();
    // 64 places each have two changes (`h` to `ch` or to `th`), so 128 words, over the cap of 64.
    let word = "h".repeat(64);
    for table in [None, Some(free_slip())] {
        let mut request = json!({"word": word, "maxEdits": 1, "timeoutMs": 3000});
        if let Some(table) = table {
            request["costTable"] = table;
        }
        let answer = ask(&session, request);
        let limits = answer["results"][0]["limits"].to_string();
        assert!(limits.contains("phonetic_one_change_capped"), "{answer}");
    }
}

/// How many words tier 1.5 and edit 2 put to the per-candidate screen: the whole request's less the maxEdits 1 request's, which has no such tier.
#[cfg(feature = "screen")]
fn tier_1_5_per_candidate_asks(session: &Session, word: &str, table: Option<&Value>) -> usize {
    use crate::verdict::asked;
    let mut counts = [0usize; 2];
    for (at, edits) in [1u64, 2].into_iter().enumerate() {
        let mut request = json!({"word": word, "maxEdits": edits});
        if let Some(table) = table {
            request["costTable"] = table.clone();
        }
        asked::record();
        ask(session, request);
        counts[at] = asked::per_candidate_count();
        let _ = asked::take();
    }
    counts[1] - counts[0]
}

#[cfg(feature = "screen")]
#[test]
fn one_letter_pairs_keep_the_edit_2_ball_through_tier_1_5() {
    let single = Session::open_hc_xml(SINGLE, EngineConfig::cli().with_guess(Some(true))).unwrap();
    let table = free_slip();
    let mut phonetic_two = 0;
    for word in ["tac", "dak", "cat", "kcd", "ttc"] {
        for table in [None, Some(&table)] {
            assert_eq!(
                tier_1_5_per_candidate_asks(&single, word, table),
                0,
                "{word}: tier 1.5 and edit 2 are the ball's"
            );
            let mut request = json!({"word": word, "maxEdits": 2});
            if let Some(table) = table {
                request["costTable"] = table.clone();
            }
            phonetic_two += rows(&ask(&single, request))
                .iter()
                .filter(|r| r.1 == "phonetic" && r.2 == 2)
                .count();
        }
    }
    assert!(
        phonetic_two > 0,
        "tier 1.5 found words, so the test reads it"
    );
}

#[cfg(feature = "screen")]
#[test]
fn a_multigraph_pair_screens_tier_1_5_candidate_by_candidate() {
    // `ch` against `c` and `h`: a word of that tier may lie past the ball, so the ball ends before it.
    let session = session();
    for table in [None, Some(&free_slip())] {
        assert!(tier_1_5_per_candidate_asks(&session, "cac", table) > 0);
    }
}

#[cfg(feature = "screen")]
#[test]
fn the_ball_kept_for_tier_1_5_answers_as_the_candidate_by_candidate_screen_does() {
    let single = Session::open_hc_xml(SINGLE, EngineConfig::cli().with_guess(Some(true))).unwrap();
    let table = free_slip();
    for word in ["tac", "dak", "cat", "kcd", "ttc", "dd"] {
        for with_table in [false, true] {
            let mut line = json!({"word": word, "maxEdits": 2, "maxSuggestions": 50});
            if with_table {
                line["costTable"] = table.clone();
            }
            let request: super::SuggestRequest = serde_json::from_value(line).unwrap();
            let cancel = CancelToken::new();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let ball = super::run_with(&single, &request, &bounds, true).unwrap();
            let each = super::run_with(&single, &request, &bounds, false).unwrap();
            let strip = |answer: &super::SuggestAnswer| {
                let mut value = serde_json::to_value(answer).unwrap();
                let group = &mut value["results"][0];
                group.as_object_mut().unwrap().remove("limits");
                group.as_object_mut().unwrap().remove("screenedOut");
                value
            };
            assert_eq!(strip(&ball), strip(&each), "{word} table={with_table}");
        }
    }
}

#[cfg(feature = "screen")]
const MARKED: &str = include_str!("../../tests/data/suggest-phonetic-marked.xml");

#[cfg(feature = "screen")]
#[test]
fn a_marked_word_screens_tier_1_5_candidate_by_candidate() {
    // An edit unit is a base with its marks, which the one-letter pair does not name: the ball must not decide this word's tier 1.5.
    let single = Session::open_hc_xml(MARKED, EngineConfig::cli().with_guess(Some(true))).unwrap();
    for table in [None, Some(&free_slip())] {
        assert!(tier_1_5_per_candidate_asks(&single, "ta\u{301}c", table) > 0);
        assert_eq!(
            tier_1_5_per_candidate_asks(&single, "tac", table),
            0,
            "an unmarked word keeps the ball"
        );
    }
}

#[cfg(feature = "screen")]
#[test]
fn an_early_ball_that_overruns_its_share_leaves_the_answer_to_the_old_path() {
    use super::ball::tests::SHARE;
    let single = Session::open_hc_xml(SINGLE, EngineConfig::cli().with_guess(Some(true))).unwrap();
    let table = free_slip();
    for word in ["tac", "dak", "cat", "kcd"] {
        for with_table in [false, true] {
            let mut line = json!({"word": word, "maxEdits": 2, "maxSuggestions": 50});
            if with_table {
                line["costTable"] = table.clone();
            }
            let request: super::SuggestRequest = serde_json::from_value(line).unwrap();
            let cancel = CancelToken::new();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let run = |share| {
                SHARE.with(|s| s.set(share));
                let answer = super::run_with(&single, &request, &bounds, true).unwrap();
                SHARE.with(|s| s.set(None));
                let mut value = serde_json::to_value(answer).unwrap();
                value["results"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("screenedOut");
                value
            };
            let none = run(Some(web_time::Duration::ZERO));
            let kept = run(None);
            assert_eq!(
                none["results"][0]["suggestions"], kept["results"][0]["suggestions"],
                "{word}"
            );
            let limits = none["results"][0]["limits"].to_string();
            assert!(
                !limits.contains("deadline") && !limits.contains("timed_out"),
                "{limits}"
            );
        }
    }
}
