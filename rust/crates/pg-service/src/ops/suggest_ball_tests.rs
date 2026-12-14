//! `suggest`'s ball screen against the candidate-at-a-time screen, with and without a cost table, and the cost pool's cap.

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use super::ScreenState;
use crate::{CancelToken, Session};

/// One root, `kat`, over the letters a, t and k; the grammar itself does not guess.
const GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

fn guessing(config: EngineConfig) -> Session {
    Session::open_hc_xml(GRAMMAR, config.with_guess(Some(true))).unwrap()
}

/// The answer as JSON, with the `ball_*` fallback notes, which only the ball side can carry, taken out.
pub(super) fn without_ball_notes(answer: &super::SuggestAnswer) -> Value {
    let mut value = serde_json::to_value(answer).unwrap();
    for group in value["results"].as_array_mut().unwrap() {
        if let Some(limits) = group.get_mut("limits").and_then(Value::as_array_mut) {
            limits.retain(|l| !l.as_str().unwrap().starts_with("ball_"));
        }
        if group["limits"].as_array().is_some_and(Vec::is_empty) {
            group.as_object_mut().unwrap().remove("limits");
        }
    }
    value
}

pub(super) fn request(word: &str, edits: u64) -> super::SuggestRequest {
    request_with(word, edits, None)
}

/// A cost table that makes `a` for `t` cheap and every other edit dear, so the order inside a tier is not the uncosted one.
pub(super) fn skewed_table() -> Value {
    json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 0.7, "ins": 0.9, "del": 0.4, "trans": 0.5},
        "sub": {"a": {"t": 0.1}, "k": {"a": 0.3}}
    })
}

/// A cost table that costs every edit one whole unit, as no table does.
pub(super) fn unit_table() -> Value {
    json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "u", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0}
    })
}

pub(super) fn request_with(word: &str, edits: u64, table: Option<&Value>) -> super::SuggestRequest {
    let mut line =
        json!({"word": word, "maxEdits": edits, "maxSuggestions": 50, "timeoutMs": 10000});
    if let Some(table) = table {
        line["costTable"] = table.clone();
    }
    serde_json::from_value(line).unwrap()
}

#[test]
fn the_ball_screen_answers_exactly_as_the_candidate_at_a_time_screen() {
    ball_equals_candidate_at_a_time(None);
}

#[test]
fn the_ball_screen_answers_exactly_as_the_candidate_at_a_time_screen_with_a_cost_table() {
    ball_equals_candidate_at_a_time(Some(&skewed_table()));
}

fn ball_equals_candidate_at_a_time(table: Option<&Value>) {
    let session = guessing(EngineConfig::cli());
    let mut screened = 0;
    let mut found = 0;
    for word in ["kt", "tak", "akt", "kata", "kakat", "ak", "Kat", "tkta"] {
        for edits in 1..=2u64 {
            let cancel = CancelToken::new();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let req = request_with(word, edits, table);
            let ball = super::run_with(&session, &req, &bounds, true).unwrap();
            let each = super::run_with(&session, &req, &bounds, false).unwrap();
            assert_eq!(ball.screen, Some(ScreenState::Used));
            // suggestions, order, complete, stop reason and every counter
            assert_eq!(
                without_ball_notes(&ball),
                without_ball_notes(&each),
                "{word} E={edits}"
            );
            assert!(each.results[0].limits.is_empty(), "no ball, no ball notes");
            screened += ball.results[0].screened_out;
            found += ball.results[0].suggestions.len();
        }
    }
    assert!(screened > 100, "the screen excluded nothing: {screened}");
    assert!(found > 3, "nothing was suggested: {found}");
}

/// The fixture with an accented `a` (two code points in NFD), `ŋ`, and the digraph `ts`, whose lone `s` the character table cannot segment.
fn marked() -> Session {
    let extra = "<SegmentDefinition id=\"segAcute\"><Representations><Representation>a\u{301}</Representation></Representations>\n          <FeatureValue feature=\"seg6\" symbolValues=\"idA\" /></SegmentDefinition>\n        <SegmentDefinition id=\"segEng\"><Representations><Representation>\u{14b}</Representation></Representations>\n          <FeatureValue feature=\"seg6\" symbolValues=\"idK\" /></SegmentDefinition>\n        <SegmentDefinition id=\"segTs\"><Representations><Representation>ts</Representation></Representations>\n          <FeatureValue feature=\"seg6\" symbolValues=\"idK\" /></SegmentDefinition>\n      </SegmentDefinitions>";
    let xml = GRAMMAR.replacen("</SegmentDefinitions>", extra, 1);
    Session::open_hc_xml(&xml, EngineConfig::cli().with_guess(Some(true))).unwrap()
}

#[test]
fn the_ball_screen_agrees_with_the_per_candidate_screen_on_each_fallback() {
    ball_agrees_on_each_fallback(None);
}

#[test]
fn the_ball_screen_agrees_with_the_per_candidate_screen_on_each_fallback_with_a_cost_table() {
    ball_agrees_on_each_fallback(Some(&skewed_table()));
}

fn ball_agrees_on_each_fallback(table: Option<&Value>) {
    // `z` is an alphabet letter the grammar has no tape symbol for, as an exemplar character can be.
    super::tests::EXTRA_LETTERS.with(|l| *l.borrow_mut() = vec!["z".to_string()]);
    let session = marked();
    let mut screened = 0;
    let mut found = 0;
    let mut noted = 0;
    let words = [
        "k\u{e1}t",   // NFC accent
        "ka\u{301}t", // NFD accent
        "t\u{e1}k",
        "k\u{14b}t", // eng
        "qat",       // a word letter outside the alphabet
        "tsak",      // a digraph; a lone `s` is an invalid shape
        "Kat",
        "ak",
    ];
    for word in words {
        for edits in 1..=2u64 {
            let cancel = CancelToken::new();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let req = request_with(word, edits, table);
            let ball = super::run_with(&session, &req, &bounds, true).unwrap();
            let each = super::run_with(&session, &req, &bounds, false).unwrap();
            assert_eq!(ball.screen, Some(ScreenState::Used));
            assert_eq!(
                without_ball_notes(&ball),
                without_ball_notes(&each),
                "{word:?} E={edits}"
            );
            let notes = &ball.results[0].limits;
            if ball.results[0].status == super::SuggestStatus::Accepted {
                continue;
            }
            if word == "qat" || edits == 2 {
                // an off-alphabet word at any edit; at two edits the untaped alphabet letter `z`
                assert!(
                    notes.iter().any(|n| n == "ball_off_alphabet"),
                    "{word:?} E={edits}: {notes:?}"
                );
                noted += 1;
            } else {
                assert!(
                    !notes.iter().any(|n| n.starts_with("ball_")),
                    "{word:?} E={edits}: {notes:?}"
                );
            }
            screened += ball.results[0].screened_out;
            found += ball.results[0].suggestions.len();
        }
    }
    super::tests::EXTRA_LETTERS.with(|l| l.borrow_mut().clear());
    assert!(screened > 100, "the screen excluded nothing: {screened}");
    assert!(found > 3, "nothing was suggested: {found}");
    assert!(noted >= 6, "the off-alphabet fallback ran {noted} times");
}

/// The words a group suggests, with kind, edits and cost, sorted so only the set is compared.
fn suggestion_set(answer: &super::SuggestAnswer) -> Vec<String> {
    let mut set: Vec<String> = answer.results[0]
        .suggestions
        .iter()
        .map(|s| format!("{} {:?} {} {}", s.word, s.kind, s.edits, s.cost_units))
        .collect();
    set.sort();
    set
}

#[test]
fn a_table_costing_every_edit_a_unit_answers_as_no_table_does_at_two_edits() {
    let session = guessing(EngineConfig::cli());
    let table = unit_table();
    let mut found = 0;
    for word in ["kt", "tak", "akt", "kata", "ak", "Kat"] {
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let plain = request(word, 2);
        let costed = request_with(word, 2, Some(&table));
        let uncosted = super::run_with(&session, &plain, &bounds, true).unwrap();
        for use_ball in [true, false] {
            let answer = super::run_with(&session, &costed, &bounds, use_ball).unwrap();
            assert_eq!(answer.max_edits_applied, 2);
            assert!(answer.results[0].complete, "{word}");
            assert!(uncosted.results[0].complete, "{word}");
            // the table reorders and never drops: the same set, in (tier, cost, word) order
            assert_eq!(
                suggestion_set(&answer),
                suggestion_set(&uncosted),
                "{word} ball={use_ball}"
            );
            let order: Vec<_> = answer.results[0]
                .suggestions
                .iter()
                .map(|s| (s.edits, s.cost_units, s.word.clone()))
                .collect();
            let mut sorted = order.clone();
            sorted.sort();
            assert_eq!(order, sorted, "{word} ball={use_ball}");
        }
        found += uncosted.results[0].suggestions.len();
    }
    assert!(found > 3, "nothing was suggested: {found}");
}

#[test]
fn a_pool_cut_to_its_cap_says_so_and_an_uncut_one_says_nothing() {
    let session = guessing(EngineConfig::cli());
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let req = request_with("kt", 2, Some(&unit_table()));
    let whole = super::run_with(&session, &req, &bounds, true).unwrap();
    assert!(whole.results[0].complete);
    assert_eq!(whole.results[0].stop_reason, None);
    assert!(whole.results[0].limits.is_empty(), "{:?}", whole.results[0]);
    let cut = super::run_pooled(&session, &req, &bounds, true, 5).unwrap();
    let group = &cut.results[0];
    assert!(!group.complete, "a truncated pool is not complete");
    assert_eq!(group.stop_reason, Some(crate::StopReason::WorkLimit));
    assert!(group.limits.iter().any(|l| l == "cost_candidates_capped"));
    assert!(
        group.candidates_tried < whole.results[0].candidates_tried,
        "the cut left edit-2 candidates untried: {} of {}",
        group.candidates_tried,
        whole.results[0].candidates_tried
    );
}

#[test]
fn a_wrong_exclusion_makes_the_comparison_go_red() {
    let session = guessing(EngineConfig::cli());
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let req = request("kt", 1);
    let each = super::run_with(&session, &req, &bounds, false).unwrap();
    let sound = super::run_with(&session, &req, &bounds, true).unwrap();
    assert_eq!(without_ball_notes(&sound), without_ball_notes(&each));
    assert_eq!(each.results[0].suggestions[0].word, "kat");
    crate::screen::tests_support_wrong_drop(true);
    let planted = super::run_with(&session, &req, &bounds, true).unwrap();
    crate::screen::tests_support_wrong_drop(false);
    assert_ne!(
        without_ball_notes(&planted),
        without_ball_notes(&each),
        "a survivor wrongly excluded must change the answer the comparison reads"
    );
    assert!(planted.results[0].suggestions.is_empty());
}

/// Asks `word` for `max_edits` on `session` with a deterministic tick budget: one tick per verification or edit-2 parent expanded.
fn answer_in_ticks(
    session: &Session,
    word: &str,
    ticks: u64,
    table: Option<&Value>,
    max_edits: u64,
) -> super::SuggestAnswer {
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let request = request_with(word, max_edits, table);
    super::suggest_costed::TICKS.with(|t| t.set(Some(ticks)));
    let answer = super::run_with(session, &request, &bounds, true).unwrap();
    super::suggest_costed::TICKS.with(|t| t.set(None));
    answer
}

/// #1259: a table is built tier by tier, so a budget that ends before edit 2 is made still gets every edit-1 answer.
#[test]
fn a_table_never_answers_fewer_suggestions_than_no_table_for_the_same_budget() {
    let session = guessing(EngineConfig::cli());
    for table in [unit_table(), skewed_table()] {
        let mut compared = 0;
        for word in ["kt", "tak", "akt", "ak", "kata"] {
            // The budget that exactly covers the edit-1 tier: its verifications.
            let one = answer_in_ticks(&session, word, u64::MAX, None, 1);
            let ticks = one.results[0].verified;
            if one.results[0].suggestions.is_empty() {
                continue;
            }
            let plain = answer_in_ticks(&session, word, ticks, None, 2);
            let costed = answer_in_ticks(&session, word, ticks, Some(&table), 2);
            let (plain, costed) = (&plain.results[0], &costed.results[0]);
            assert!(
                costed.suggestions.len() >= plain.suggestions.len(),
                "{word}: table {} vs none {}",
                costed.suggestions.len(),
                plain.suggestions.len()
            );
            compared += 1;
        }
        assert!(
            compared >= 2,
            "too few words had edit-1 answers: {compared}"
        );
    }
}

/// The answer, edit-1 words then edit-2 words, is in (tier, cost, word) order, and cost orders inside a tier.
#[test]
fn the_answer_is_in_tier_then_cost_then_word_order() {
    let session = guessing(EngineConfig::cli());
    let table = skewed_table();
    let mut two = 0;
    for word in ["kt", "tak", "akt", "ak", "kata"] {
        let answer = answer_in_ticks(&session, word, u64::MAX, Some(&table), 2);
        let order: Vec<_> = answer.results[0]
            .suggestions
            .iter()
            .map(|s| (s.edits, s.cost_units, s.word.clone()))
            .collect();
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(order, sorted, "{word}");
        two += order.iter().filter(|(edits, _, _)| *edits == 2).count();
    }
    assert!(two > 0, "edit 2 was never reached");
}
