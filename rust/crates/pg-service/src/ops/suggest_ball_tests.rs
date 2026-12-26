//! `suggest`'s ball screen against the candidate-at-a-time screen, with and without a cost table, and the cost pool's cap.

use pg_parse::EngineConfig;
use serde_json::{json, Value};

use super::ScreenState;
use crate::{CancelToken, Session};

/// One root, `kat`, over the letters a, t and k; the grammar itself does not guess.
const GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

fn guessing(config: EngineConfig) -> Session {
    let session = Session::open_hc_xml(GRAMMAR, config.with_guess(Some(true))).unwrap();
    // A suggest never waits for the build, so a test that wants the screen builds it first.
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    session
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
            let ball = super::run_with(
                &session,
                &req,
                &bounds,
                true,
                None,
                &crate::suggest_weights::Weights::Shipped,
            )
            .unwrap();
            let each = super::run_with(
                &session,
                &req,
                &bounds,
                false,
                None,
                &crate::suggest_weights::Weights::Shipped,
            )
            .unwrap();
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
    let session = Session::open_hc_xml(&xml, EngineConfig::cli().with_guess(Some(true))).unwrap();
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    session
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
    let session = marked();
    let mut entries = crate::script::entries_of(&session, 0);
    entries.push("z");
    let forms = crate::script::lexicon_forms_of(&session, 0);
    let with_z = crate::candidates::Alphabet::with_attested(entries, forms);
    assert!(
        session.grammars[0].alphabet.set(with_z).is_ok(),
        "the alphabet was built before the test could set it"
    );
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
            let ball = super::run_with(
                &session,
                &req,
                &bounds,
                true,
                None,
                &crate::suggest_weights::Weights::Shipped,
            )
            .unwrap();
            let each = super::run_with(
                &session,
                &req,
                &bounds,
                false,
                None,
                &crate::suggest_weights::Weights::Shipped,
            )
            .unwrap();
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
        let uncosted = super::run_with(
            &session,
            &plain,
            &bounds,
            true,
            None,
            &crate::suggest_weights::Weights::Shipped,
        )
        .unwrap();
        for use_ball in [true, false] {
            let answer = super::run_with(
                &session,
                &costed,
                &bounds,
                use_ball,
                None,
                &crate::suggest_weights::Weights::Shipped,
            )
            .unwrap();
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
    let whole = super::run_with(
        &session,
        &req,
        &bounds,
        true,
        None,
        &crate::suggest_weights::Weights::Shipped,
    )
    .unwrap();
    assert!(whole.results[0].complete);
    assert_eq!(whole.results[0].stop_reason, None);
    assert!(whole.results[0].limits.is_empty(), "{:?}", whole.results[0]);
    let cut = super::run_pooled(
        &session,
        &req,
        &bounds,
        true,
        5,
        (None, &crate::suggest_weights::Weights::Shipped),
    )
    .unwrap();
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
    let each = super::run_with(
        &session,
        &req,
        &bounds,
        false,
        None,
        &crate::suggest_weights::Weights::Shipped,
    )
    .unwrap();
    let sound = super::run_with(
        &session,
        &req,
        &bounds,
        true,
        None,
        &crate::suggest_weights::Weights::Shipped,
    )
    .unwrap();
    assert_eq!(without_ball_notes(&sound), without_ball_notes(&each));
    assert_eq!(each.results[0].suggestions[0].word, "kat");
    crate::screen::tests_support_wrong_drop(true);
    let planted = super::run_with(
        &session,
        &req,
        &bounds,
        true,
        None,
        &crate::suggest_weights::Weights::Shipped,
    )
    .unwrap();
    crate::screen::tests_support_wrong_drop(false);
    assert_ne!(
        without_ball_notes(&planted),
        without_ball_notes(&each),
        "a survivor wrongly excluded must change the answer the comparison reads"
    );
    assert!(planted.results[0].suggestions.is_empty());
}

#[test]
fn cancelled_ball_screen_returns_stopped_immediately() {
    let session = guessing(EngineConfig::cli());
    let cancel = CancelToken::new();
    cancel.cancel();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let screen = session.screen(&pg_cascade::Interrupt::never()).unwrap();
    let alphabet = super::alphabet_of(&session);
    let outcome = screen.ball_filter(
        "kat",
        2,
        &alphabet,
        &bounds,
        web_time::Duration::from_secs(5),
    );
    assert!(matches!(outcome, crate::screen::Ball::Stopped));
}

#[test]
fn edit_ball_limit_is_bounded_when_deadline_is_active_and_max_when_unbounded() {
    let session = guessing(EngineConfig::cli());
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let scorer = crate::ranking::WeightedLinearScorer::new(std::sync::Arc::clone(
        crate::suggest_weights::SuggestWeights::default_weights(),
    ));
    let signals = crate::ranking::SignalStore::empty();
    let screening = super::Screening {
        stage: None,
        state: ScreenState::Used,
        ball: true,
        scorer: &scorer,
        signals: &signals,
    };
    let finite = super::Search::new(
        &session,
        0,
        &bounds,
        screening,
        web_time::Instant::now(),
        web_time::Duration::from_millis(1000),
        10,
    );
    assert!(finite.edit_ball_limit() <= web_time::Duration::from_millis(500));

    let infinite = super::Search::new(
        &session,
        0,
        &bounds,
        screening,
        web_time::Instant::now(),
        web_time::Duration::MAX,
        10,
    );
    assert_eq!(infinite.edit_ball_limit(), web_time::Duration::MAX);
}

#[test]
fn may_stop_in_stage2_respects_dynamic_oversample_cap() {
    let session = guessing(EngineConfig::cli());
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let scorer = crate::ranking::WeightedLinearScorer::new(std::sync::Arc::clone(
        crate::suggest_weights::SuggestWeights::default_weights(),
    ));
    let signals = crate::ranking::SignalStore::empty();
    let screening = super::Screening {
        stage: None,
        state: ScreenState::Used,
        ball: true,
        scorer: &scorer,
        signals: &signals,
    };
    let make_suggestion = |i: usize| super::Suggestion {
        word: format!("w{i}"),
        kind: super::SuggestionKind::Edit,
        edits: 2,
        changes: Vec::new(),
        source: None,
        cost_units: 500,
        base_cost_units: 200,
        penalty_units: 300,
        search_index: i as u32,
        from_grammar: true,
    };

    for (max, expected_cap) in [(1usize, 4usize), (20usize, 64usize)] {
        let mut search = super::Search::new(
            &session,
            0,
            &bounds,
            screening,
            web_time::Instant::now(),
            web_time::Duration::from_millis(1000),
            max,
        );
        search.policy.has_dynamic_signals = true;
        search.policy.stage_floors = [0, 0, 0];
        search.found = (0..max).map(make_suggestion).collect();

        search.stage2_accepted = expected_cap - 1;
        assert!(
            !search.may_stop(2),
            "max={max} must not stop at {} < {expected_cap}",
            expected_cap - 1
        );

        search.stage2_accepted = expected_cap;
        assert!(
            !search.may_stop(1),
            "max={max} must not apply Stage-2 oversample cap while still in Stage 1"
        );
        assert!(
            search.may_stop(2),
            "max={max} must stop at {expected_cap} == min(max * 4, 64)"
        );
        assert!(search.done_before(2, true));
        assert!(
            search.more_after_full,
            "max={max} hitting the Stage-2 cap with remaining candidates must mark incomplete"
        );
    }
}
