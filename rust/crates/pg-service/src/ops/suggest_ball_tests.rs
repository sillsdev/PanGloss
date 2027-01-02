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
            // Suggestions, order, complete, stop reason and verified counts match; direct ball iteration skips screened-out misses.
            let (bg, eg) = (&ball.results[0], &each.results[0]);
            assert_eq!(bg.suggestions, eg.suggestions, "{word} E={edits}");
            assert_eq!(bg.complete, eg.complete, "{word} E={edits}");
            assert_eq!(bg.stop_reason, eg.stop_reason, "{word} E={edits}");
            assert_eq!(bg.verified, eg.verified, "{word} E={edits}");
            assert_eq!(bg.candidates_tried, eg.candidates_tried, "{word} E={edits}");
            assert!(
                bg.screened_out <= eg.screened_out,
                "{word} E={edits}: ball={} each={}",
                bg.screened_out,
                eg.screened_out
            );
            assert!(
                bg.candidates_made <= eg.candidates_made,
                "{word} E={edits}: ball={} each={}",
                bg.candidates_made,
                eg.candidates_made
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
            let hits = &ball.results[0].suggestions;
            let entered_edit2 = edits == 2
                && (hits.iter().all(|s| s.edits >= 2)
                    || (table.is_some() && hits.iter().any(|s| s.edits == 1)));
            if entered_edit2 {
                // At two edits when edit-2 actually runs, the untaped alphabet letter `z`.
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
    assert!(noted >= 2, "the off-alphabet fallback ran {noted} times");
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
    // `tka` has zero edit-1 hits, so the fallback `CostedTier2` path generates edit-2 candidates and hits `pool_cap = 5`.
    let req = request_with("tka", 2, Some(&unit_table()));
    let whole = super::run_with(
        &session,
        &req,
        &bounds,
        false,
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
        false,
        5,
        (None, &crate::suggest_weights::Weights::Shipped),
    )
    .unwrap();
    let group = &cut.results[0];
    assert!(!group.complete, "a truncated pool is not complete");
    assert_eq!(group.stop_reason, Some(crate::StopReason::WorkLimit));
    assert!(group.limits.iter().any(|l| l == "cost_candidates_capped"));
    assert!(group.suggestions.len() <= 5, "{group:?}");
    assert!(group.candidates_made > 0, "{group:?}");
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
        from_override: false,
        log_prob: None,
        analyses: None,
        has_verdict: false,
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

/// A minimal screen-usable grammar with roots `kém`, `kat`, `kam`, `kom`, and `tom` (no families, so `screen` is `Used` and `maxEditsApplied = 2`).
const MULTI_ROOT_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>Wave1</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="se"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sea"><Representations><Representation>e&#x0301;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sk"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="so"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="st"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t">
        <Name>Main</Name>
        <LexicalEntries>
          <LexicalEntry id="eKem" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKem"><PhoneticShape>ke&#x0301;m</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KEM</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="eKat" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKat"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KAT</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="eKam" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKam"><PhoneticShape>kam</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KAM</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="eKom" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aKom"><PhoneticShape>kom</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>KOM</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="eTom" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aTom"><PhoneticShape>tom</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TOM</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

fn multi_root() -> Session {
    let session = Session::open_hc_xml(MULTI_ROOT_XML, EngineConfig::cli()).unwrap();
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    session
}

#[test]
fn ball_edit2_uncosted_and_costed_find_survivors_with_tiny_max_candidates() {
    let session = guessing(EngineConfig::cli());
    for table in [None, Some(skewed_table())] {
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let mut line = json!({
            "word": "tka",
            "maxEdits": 2,
            "maxSuggestions": 10,
            "maxCandidates": 5,
            "timeoutMs": 10000
        });
        if let Some(table) = &table {
            line["costTable"] = table.clone();
        }
        let req: super::SuggestRequest = serde_json::from_value(line).unwrap();
        let ball = super::run_with(
            &session,
            &req,
            &bounds,
            true,
            None,
            &crate::suggest_weights::Weights::Shipped,
        )
        .unwrap();
        let group = &ball.results[0];
        assert_eq!(ball.screen, Some(ScreenState::Used));
        assert!(group.complete, "table={}: {group:?}", table.is_some());
        assert_eq!(group.stop_reason, None);
        assert_eq!(
            group
                .suggestions
                .iter()
                .map(|s| s.word.as_str())
                .collect::<Vec<_>>(),
            ["kat"],
            "direct ball iteration must find kat even with maxCandidates=5"
        );
        assert_eq!(group.verified, 1);
        assert_eq!(group.candidates_tried, 1);
        assert!(
            group.screened_out <= 30,
            "no blind edit-2 screening: {group:?}"
        );
    }
}

#[test]
fn ball_costed_edit2_matches_fallback_costs_and_respects_pool_cap() {
    let session = multi_root();
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "w", "version": "1", "source": "user",
        "defaultCosts": {"sub": 0.9, "ins": 0.8, "del": 0.7, "trans": 0.6},
        "sub": {"k": {"t": 0.2}, "o": {"e": 0.1}, "a": {"e": 0.4}}
    });
    // `tka` has zero edit-1 hits and three edit-2 survivors (`kam`, `kat`, `tom`).
    let open_toml = include_str!("../../weights/default.toml")
        .replace("edit2_offset = 101.0", "edit2_offset = 0.0");
    let open_weights = crate::suggest_weights::Weights::Host(std::sync::Arc::new(
        crate::suggest_weights::SuggestWeights::from_text(&open_toml).unwrap(),
    ));
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let req = request_with("tka", 2, Some(&table));
    let ball = super::run_with(&session, &req, &bounds, true, None, &open_weights).unwrap();
    let each = super::run_with(&session, &req, &bounds, false, None, &open_weights).unwrap();
    assert_eq!(ball.screen, Some(ScreenState::Used));
    assert_eq!(ball.results[0].suggestions, each.results[0].suggestions);
    assert_eq!(
        ball.results[0].suggestions.len(),
        3,
        "{:?}",
        ball.results[0]
    );

    // Truncating `ball.edit2` to `pool_cap = 1` keeps the single cheapest edit-2 survivor and reports `WorkLimit`.
    let cut = super::run_pooled(&session, &req, &bounds, true, 1, (None, &open_weights)).unwrap();
    let cut_group = &cut.results[0];
    assert!(!cut_group.complete, "{cut_group:?}");
    assert_eq!(cut_group.stop_reason, Some(crate::StopReason::WorkLimit));
    assert!(cut_group
        .limits
        .iter()
        .any(|l| l == "cost_candidates_capped"));
    assert_eq!(cut_group.suggestions.len(), 1);
    assert_eq!(cut_group.suggestions[0], ball.results[0].suggestions[0]);
}

#[test]
fn ball_costed_edit2_lowers_and_promotes_unparsable_query() {
    let session = multi_root();
    // Query `kmm` is unparsable; `kam` is sub(m->a)=5.0, undercut by del(m)=0.05 + ins(a)=0.05 = 0.1.
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "p", "version": "1", "source": "user",
        "defaultCosts": {"sub": 5.0, "ins": 5.0, "del": 5.0, "trans": 5.0},
        "sub": {"o": {"m": 0.7}},
        "ins": {"m": 0.05},
        "del": {"a": 0.05}
    });
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let req: super::SuggestRequest = serde_json::from_value(json!({
        "word": "kmm",
        "maxEdits": 2,
        "maxSuggestions": 10,
        "maxCost": 0.7,
        "timeoutMs": 10000,
        "costTable": table
    }))
    .unwrap();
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
    assert_eq!(ball.results[0].suggestions, each.results[0].suggestions);
    let kam = ball.results[0]
        .suggestions
        .iter()
        .find(|s| s.word == "kam")
        .expect("promoted kam must be found");
    assert_eq!(kam.edits, 1);
    assert_eq!(kam.cost_units, 100_000, "0.05 + 0.05 = 0.1");
}

#[test]
fn fallback_mode_does_not_charge_screened_out_against_max_candidates_and_caps_separately() {
    let session = guessing(EngineConfig::cli());
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let req: super::SuggestRequest = serde_json::from_value(json!({
        "word": "tka",
        "maxEdits": 2,
        "maxSuggestions": 10,
        "maxCandidates": 2,
        "timeoutMs": 10000
    }))
    .unwrap();
    let fallback = super::run_with(
        &session,
        &req,
        &bounds,
        false,
        None,
        &crate::suggest_weights::Weights::Shipped,
    )
    .unwrap();
    let group = &fallback.results[0];
    assert!(group.screened_out > 20, "misses occurred: {group:?}");
    assert!(
        group.complete,
        "misses must not exhaust maxCandidates=2: {group:?}"
    );
    assert_eq!(
        group
            .suggestions
            .iter()
            .map(|s| s.word.as_str())
            .collect::<Vec<_>>(),
        ["kat"]
    );
    assert_eq!(group.candidates_tried, 1);

    // The separate fallback screen cap still bounds unbounded screening work with `WorkLimit`.
    let scorer = crate::ranking::WeightedLinearScorer::default_static();
    let signals = crate::ranking::SignalStore::empty_static();
    let mut search = super::Search::new(
        &session,
        0,
        &bounds,
        super::Screening {
            stage: None,
            state: ScreenState::Used,
            ball: false,
            scorer,
            signals,
        },
        web_time::Instant::now(),
        web_time::Duration::from_secs(10),
        10,
    );
    search.fallback_screen_cap = 10;
    let alphabet = super::alphabet_of(&session);
    let mut seen = std::collections::HashSet::from(["tka".to_string()]);
    let edit1 = crate::candidates::tier1("tka", &alphabet, &mut seen);
    let went_on = search.run_tier(
        edit1.into_iter().map(|word| crate::candidates::Candidate {
            word,
            kind: crate::candidates::Kind::Edit,
            edits: 1,
            cost: crate::cost_table::UNIT,
        }),
        false,
    );
    assert!(!went_on);
    assert_eq!(search.stop, Some(crate::StopReason::WorkLimit));
    assert_eq!(search.screened_out, 10);
    assert_eq!(search.tried, 0);
}

#[test]
fn ball_edit2_handles_empty_filter_and_seen_deduplication() {
    let session = guessing(EngineConfig::cli());
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let screen = session.screen(&pg_cascade::Interrupt::never()).unwrap();
    let alphabet = super::alphabet_of(&session);
    let scorer = crate::ranking::WeightedLinearScorer::default_static();
    let signals = crate::ranking::SignalStore::empty_static();
    let make_search = || {
        super::Search::new(
            &session,
            0,
            &bounds,
            super::Screening {
                stage: None,
                state: ScreenState::Used,
                ball: true,
                scorer,
                signals,
            },
            web_time::Instant::now(),
            web_time::Duration::from_secs(10),
            10,
        )
    };

    let empty = crate::screen::BallFilter::empty();
    assert!(empty.is_empty());
    let mut search = make_search();
    assert!(search.run_ball_edit2(&empty, &std::collections::HashSet::new()));
    assert_eq!(search.verified, 0, "empty filter verifies nothing");
    assert_eq!(search.tried, 0);

    // Use an edit-2 ball around `kt` and put every survivor in `seen` to verify seen deduplication.
    let crate::screen::Ball::Filter(filter) = screen.ball_filter(
        "kt",
        2,
        &alphabet,
        &bounds,
        web_time::Duration::from_secs(5),
    ) else {
        panic!("expected a ball filter");
    };
    assert!(!filter.is_empty());
    let mut seen: std::collections::HashSet<String> = filter.words().map(str::to_string).collect();
    seen.insert("kt".to_string());
    let mut search = make_search();
    assert!(search.run_ball_edit2(&filter, &seen));
    assert_eq!(search.verified, 0, "all words in seen must be skipped");
    assert_eq!(search.tried, 0);
}

#[test]
fn ball_costed_edit2_lowers_and_promotes_one_letter_chain() {
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>OneLetter</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sc"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t">
        <Name>Main</Name>
        <LexicalEntries>
          <LexicalEntry id="eC" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aC"><PhoneticShape>c</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>C</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = Session::open_hc_xml(XML, EngineConfig::cli()).unwrap();
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    // Query `a` reaches root `c` via direct sub(a->c)=5.0 or two-edit chain a->b (0.1) -> c (0.1) = 0.2.
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "chain", "version": "1", "source": "user",
        "defaultCosts": {"sub": 5.0, "ins": 5.0, "del": 5.0, "trans": 5.0},
        "sub": {"b": {"a": 0.1}, "c": {"b": 0.1}}
    });
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let req: super::SuggestRequest = serde_json::from_value(json!({
        "word": "a",
        "maxEdits": 2,
        "maxSuggestions": 10,
        "maxCost": 0.5,
        "timeoutMs": 10000,
        "costTable": table
    }))
    .unwrap();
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
    assert_eq!(ball.results[0].suggestions, each.results[0].suggestions);
    let c = ball.results[0]
        .suggestions
        .iter()
        .find(|s| s.word == "c")
        .expect("promoted 1-letter root c must be found");
    assert_eq!(c.edits, 1);
    assert_eq!(c.cost_units, 200_000, "0.1 + 0.1 = 0.2");
}

#[test]
fn tier0_and_edit1_hits_skip_edit2_mark_complete_and_populate_suggest_cache() {
    let session = multi_root();
    let ask = |fields: Value| {
        let mut line = fields;
        line["id"] = json!("s");
        line["op"] = json!("suggest");
        let resp = crate::handle(
            &session,
            crate::Request::from_value(line).unwrap(),
            &crate::CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        );
        serde_json::to_value(resp).unwrap()
    };

    // 1. `kem` has tier0 hit `kém` (diacritic); edit-2 word `kam`/`kom` must NOT be entered, answer is complete and cached.
    let first_t0 = ask(json!({"word": "kem", "maxEdits": 2, "maxSuggestions": 10}));
    let g0 = &first_t0["results"][0];
    assert_eq!(first_t0["screen"], "used", "{first_t0}");
    assert_eq!(g0["complete"], true, "{first_t0}");
    assert!(g0.get("stopReason").is_none(), "{first_t0}");
    assert!(
        g0["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["edits"].as_u64().unwrap() < 2),
        "tier0 hit must not enter edit-2: {first_t0}"
    );
    let verdicts_after_first = session.cached_verdicts();
    let second_t0 = ask(json!({"word": "kem", "maxEdits": 2, "maxSuggestions": 10}));
    assert_eq!(second_t0, first_t0);
    assert_eq!(
        session.cached_verdicts(),
        verdicts_after_first,
        "cached tier0 hit must ask no new verdicts"
    );

    // 2. `kt` has edit-1 hit `kat` (1 edit < maxSuggestions=10); edit-2 word `kam` must not be entered, complete and cached.
    let first_e1 = ask(json!({"word": "kt", "maxEdits": 2, "maxSuggestions": 10}));
    let g1 = &first_e1["results"][0];
    assert_eq!(g1["complete"], true, "{first_e1}");
    assert!(g1.get("stopReason").is_none(), "{first_e1}");
    let e1_words: Vec<&str> = g1["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    assert_eq!(e1_words, ["kat"], "edit-1 hit must skip edit-2: {first_e1}");
    let verdicts_after_e1 = session.cached_verdicts();
    let second_e1 = ask(json!({"word": "kt", "maxEdits": 2, "maxSuggestions": 10}));
    assert_eq!(second_e1, first_e1);
    assert_eq!(session.cached_verdicts(), verdicts_after_e1);

    // 3. When earlier tiers find nothing (`tka`), edit-2 still runs and returns survivors in deterministic sorted NFD order.
    let e2 = ask(json!({"word": "tka", "maxEdits": 2, "maxSuggestions": 10}));
    assert_eq!(e2["results"][0]["complete"], true, "{e2}");
    let e2_words: Vec<&str> = e2["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    assert_eq!(e2_words, ["kam", "kat", "tom"], "{e2}");
    assert_eq!(e2["results"][0]["suggestions"][0]["edits"], 2);

    // 4. With lowered `edit2_offset = 0.0` and raised `edit1_offset = 5.0`, edit-2 can beat edit-1 so `kt` still enters edit-2 and finds `kam`.
    let open_toml = include_str!("../../weights/default.toml")
        .replace("edit1_offset = 0.0", "edit1_offset = 5.0")
        .replace("edit2_offset = 101.0", "edit2_offset = 0.0");
    let open_e1 = ask(json!({
        "word": "kt",
        "maxEdits": 2,
        "maxSuggestions": 10,
        "suggestWeights": open_toml
    }));
    let open_words: Vec<&str> = open_e1["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    assert!(
        open_words.contains(&"kam"),
        "open weights must enter edit-2: {open_e1}"
    );
}

#[test]
fn virama_and_higher_ccc_mark_bypass_ball_for_nfd_parity() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ViramaNfd</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="s0"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s1"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s2"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s3"><Representations><Representation>&#x323;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s4"><Representations><Representation>&#x302;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s5"><Representations><Representation>&#xBCD;</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions></MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="e0" partOfSpeech="posN">
            <Allomorphs><Allomorph id="a0"><PhoneticShape>e&#xBCD;&#x323;&#x302;</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>M0</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
        <MorphologicalRules></MorphologicalRules>
        <PhonologicalRules></PhonologicalRules>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = Session::open_hc_xml(xml, EngineConfig::cli()).unwrap();
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    // Wire suggestions are NFC, where e + U+0BCD + U+0323 + U+0302 is U+1EC7 + U+0BCD.
    let target = "\u{1ec7}\u{bcd}";
    let table = unit_table();
    for (word, edits, table_opt) in [
        ("e\u{323}\u{302}k\u{bcd}", 1, None),
        ("e\u{323}\u{302}kt\u{bcd}", 2, Some(&table)),
    ] {
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let req = request_with(word, edits, table_opt);
        let ball = super::run_with(
            &session,
            &req,
            &bounds,
            true,
            None,
            &crate::suggest_weights::Weights::Shipped,
        )
        .unwrap();
        let plain = super::run_with(
            &session,
            &req,
            &bounds,
            false,
            None,
            &crate::suggest_weights::Weights::Shipped,
        )
        .unwrap();
        let ball_json = serde_json::to_value(&ball).unwrap();
        let words: Vec<&str> = ball_json["results"][0]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["word"].as_str().unwrap())
            .collect();
        assert!(
            words.contains(&target),
            "{word:?} missed {target:?}: {ball_json}"
        );
        let limits = ball_json["results"][0]["limits"].as_array().unwrap();
        assert!(
            limits.iter().any(|l| l == "ball_undecided"),
            "expected ball_undecided fallback for {word:?}: {ball_json}"
        );
        assert_eq!(
            without_ball_notes(&ball),
            without_ball_notes(&plain),
            "ball vs plain mismatch for {word:?}"
        );
    }
}

#[test]
fn edits1_plain_word_uses_ball_even_when_alphabet_has_virama_and_higher_mark() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ViramaMixed</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="s0"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s1"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s2"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s3"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s4"><Representations><Representation>&#x323;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s5"><Representations><Representation>&#x302;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s6"><Representations><Representation>&#xBCD;</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions></MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="e0" partOfSpeech="posN">
            <Allomorphs><Allomorph id="a0"><PhoneticShape>e&#xBCD;&#x323;&#x302;</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>M0</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="e1" partOfSpeech="posN">
            <Allomorphs><Allomorph id="a1"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>M1</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
        <MorphologicalRules></MorphologicalRules>
        <PhonologicalRules></PhonologicalRules>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = Session::open_hc_xml(xml, EngineConfig::cli()).unwrap();
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    let table = unit_table();
    let run = |word: &str, edits: u64, table_opt: Option<&serde_json::Value>| {
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let req = request_with(word, edits, table_opt);
        let ball = super::run_with(
            &session,
            &req,
            &bounds,
            true,
            None,
            &crate::suggest_weights::Weights::Shipped,
        )
        .unwrap();
        let plain = super::run_with(
            &session,
            &req,
            &bounds,
            false,
            None,
            &crate::suggest_weights::Weights::Shipped,
        )
        .unwrap();
        assert_eq!(without_ball_notes(&ball), without_ball_notes(&plain));
        serde_json::to_value(&ball).unwrap()
    };

    // Edit-1 on a plain word cannot place an alphabet virama after an alphabet ccc>9 mark.
    let plain_e1 = run("kak", 1, None);
    let limits_e1 = plain_e1["results"][0]
        .get("limits")
        .and_then(|v| v.as_array());
    assert!(
        limits_e1.is_none_or(|a| !a.iter().any(|l| l == "ball_undecided")),
        "edit-1 plain word should use ball: {plain_e1}"
    );
    let words_e1: Vec<&str> = plain_e1["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    assert!(words_e1.contains(&"kat"), "{plain_e1}");

    // Edit-2 on a plain word with no edit-1 hit enters edit-2 and must still bypass the ball.
    let plain_e2 = run("kkk", 2, Some(&table));
    assert!(
        plain_e2["results"][0]
            .get("limits")
            .and_then(|v| v.as_array())
            .is_some_and(|a| a.iter().any(|l| l == "ball_undecided")),
        "edit-2 plain word must bypass ball: {plain_e2}"
    );
    let words_e2: Vec<&str> = plain_e2["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    assert!(words_e2.contains(&"kat"), "{plain_e2}");

    // Edit-1 with one mark class in the word and the other in the alphabet must still bypass.
    let higher_e1 = run("e\u{323}\u{302}", 1, None);
    assert!(
        higher_e1["results"][0]
            .get("limits")
            .and_then(|v| v.as_array())
            .is_some_and(|a| a.iter().any(|l| l == "ball_undecided")),
        "higher mark word with virama in alphabet must bypass: {higher_e1}"
    );
    let higher_words: Vec<&str> = higher_e1["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    assert!(higher_words.contains(&"\u{1ec7}\u{bcd}"), "{higher_e1}");

    let virama_e1 = run("e\u{bcd}", 1, None);
    assert!(
        virama_e1["results"][0]
            .get("limits")
            .and_then(|v| v.as_array())
            .is_some_and(|a| a.iter().any(|l| l == "ball_undecided")),
        "virama word with higher mark in alphabet must bypass: {virama_e1}"
    );
}

/// Six equal-length roots (`aap`, `bbp`, `ccp`, `ddp`, `eep`, `zzp`) all exactly edit-2 from `xxp` with no edit-1 hits.
fn edit2_roots_session() -> Session {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>SixEdit2</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sc"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sd"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="se"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sp"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sx"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sz"><Representations><Representation>z</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t">
        <Name>Main</Name>
        <LexicalEntries>
          <LexicalEntry id="eA" partOfSpeech="posN"><Allomorphs><Allomorph id="aA"><PhoneticShape>aap</PhoneticShape></Allomorph></Allomorphs><MorphemeId>A</MorphemeId></LexicalEntry>
          <LexicalEntry id="eB" partOfSpeech="posN"><Allomorphs><Allomorph id="aB"><PhoneticShape>bbp</PhoneticShape></Allomorph></Allomorphs><MorphemeId>B</MorphemeId></LexicalEntry>
          <LexicalEntry id="eC" partOfSpeech="posN"><Allomorphs><Allomorph id="aC"><PhoneticShape>ccp</PhoneticShape></Allomorph></Allomorphs><MorphemeId>C</MorphemeId></LexicalEntry>
          <LexicalEntry id="eD" partOfSpeech="posN"><Allomorphs><Allomorph id="aD"><PhoneticShape>ddp</PhoneticShape></Allomorph></Allomorphs><MorphemeId>D</MorphemeId></LexicalEntry>
          <LexicalEntry id="eE" partOfSpeech="posN"><Allomorphs><Allomorph id="aE"><PhoneticShape>eep</PhoneticShape></Allomorph></Allomorphs><MorphemeId>E</MorphemeId></LexicalEntry>
          <LexicalEntry id="eZ" partOfSpeech="posN"><Allomorphs><Allomorph id="aZ"><PhoneticShape>zzp</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Z</MorphemeId></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let session = Session::open_hc_xml(xml, EngineConfig::cli()).unwrap();
    session.screen(&pg_cascade::Interrupt::never()).unwrap();
    session
}

fn edit2_ball_for_xxp(session: &Session) -> crate::screen::BallFilter {
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let alphabet = session.alphabet_of(0).read_with(None);
    let screen = session.screen(&pg_cascade::Interrupt::never()).unwrap();
    let crate::screen::Ball::Filter(filter) = screen.ball_filter(
        "xxp",
        2,
        alphabet.as_ref(),
        &bounds,
        web_time::Duration::from_secs(5),
    ) else {
        panic!("expected a ball filter for xxp");
    };
    filter
}

fn weights_doc_only(
    doc_word_weight: f64,
) -> std::sync::Arc<crate::suggest_weights::SuggestWeights> {
    let text = format!(
        "format = \"pangloss-suggest-weights/v1\"\n\
         language = \"default\"\n\
         [edit]\nsub = 1.0\nins = 1.0\ndel = 1.0\ntrans = 1.0\n\
         [variant]\ncase = 0.0\ndiacritic = 0.0\nscript = 0.0\n\
         [tier]\nedit1_offset = 0.0\nedit2_offset = 101.0\n\
         [wordlist]\nvouched_cost_scale = 0.0\n\
         [frequency]\nunits_per_nat = 0.0\ndocument_weight = 0.0\nattested_word_weight = 0.0\ndoc_word_weight = {doc_word_weight}\n\
         [keyboard]\nscale = 1.0\n"
    );
    std::sync::Arc::new(crate::suggest_weights::SuggestWeights::from_text(&text).unwrap())
}

fn run_ball_edit2_with(
    session: &Session,
    filter: &crate::screen::BallFilter,
    scorer: &dyn crate::ranking::CandidateScorer,
    signals: &crate::ranking::SignalStore<'_>,
    max: usize,
    work: Option<u64>,
) -> (usize, usize, Vec<String>) {
    let seen = std::collections::HashSet::new();
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let mut search = super::Search::new(
        session,
        0,
        &bounds,
        super::Screening {
            stage: None,
            state: ScreenState::Used,
            ball: true,
            scorer,
            signals,
        },
        web_time::Instant::now(),
        web_time::Duration::from_secs(10),
        max,
    );
    search.stage_now = 2;
    search.set_work_limit(work);
    search.run_ball_edit2(filter, &seen);
    let words = search.found.into_iter().map(|s| s.word).collect();
    (search.stage2_accepted, search.verified as usize, words)
}

#[test]
fn ball_edit2_verifies_prior_first_under_tight_cap_and_breaks_ties_deterministically() {
    let session = edit2_roots_session();
    let filter = edit2_ball_for_xxp(&session);
    let scorer = crate::ranking::WeightedLinearScorer::new(weights_doc_only(1.0));

    // High doc count promotes alphabetically last `zzp` ahead of `aap`.
    let doc_high =
        crate::ranking::SurfaceWordCounts::from_entries([("zzp", 500u32), ("ccp", 5u32)]);
    let signals = crate::ranking::SignalStore::empty().with_doc_word_counts(Some(&doc_high));
    let (_, verified, words) =
        run_ball_edit2_with(&session, &filter, &scorer, &signals, 1, Some(1));
    assert_eq!((verified, words.as_slice()), (1, &["zzp".to_string()][..]));

    // Equal doc counts tie-break deterministically in NFD order (`bbp` before `ccp`).
    let doc_tie = crate::ranking::SurfaceWordCounts::from_entries([("ccp", 50u32), ("bbp", 50u32)]);
    let signals_tie = crate::ranking::SignalStore::empty().with_doc_word_counts(Some(&doc_tie));
    let (_, verified, words) =
        run_ball_edit2_with(&session, &filter, &scorer, &signals_tie, 1, Some(1));
    assert_eq!((verified, words.as_slice()), (1, &["bbp".to_string()][..]));

    // Vouched word (`zzp`) is verified ahead of unvouched alphabetically earlier `aap`.
    let wl = crate::word_lists::WordListsDocument::from_lists("und", ["zzp"], []).unwrap();
    let held = crate::held_word_lists::HeldWordLists::default().with("und", true, &wl);
    let signals_vouched = crate::ranking::SignalStore::empty().with_word_lists(Some(&held));
    let (_, verified, words) =
        run_ball_edit2_with(&session, &filter, &scorer, &signals_vouched, 1, Some(1));
    assert_eq!((verified, words.as_slice()), (1, &["zzp".to_string()][..]));
}

struct CustomEdit2Scorer<'a> {
    max_bonus: f64,
    max_swing: f64,
    hints: &'a [(&'static str, f64)],
    costs: &'a [(&'static str, u64)],
    default_cost: u64,
    uses_shape: bool,
}

impl crate::ranking::CandidateScorer for CustomEdit2Scorer<'_> {
    fn weights_used(&self) -> super::SuggestWeightsUsed {
        super::SuggestWeightsUsed {
            language: "custom-edit2-test".to_string(),
            sha: "0".repeat(64),
        }
    }
    fn uses_word_shape_signals(&self) -> bool {
        self.uses_shape
    }
    fn surface_prior_hint(&self, word: &str, _signals: &crate::ranking::SignalStore<'_>) -> f64 {
        self.hints
            .iter()
            .find_map(|&(w, h)| (w == word).then_some(h))
            .unwrap_or(0.0)
    }
    fn max_prior_bonus(&self, _signals: &crate::ranking::SignalStore<'_>) -> f64 {
        self.max_bonus
    }
    fn max_frequency_swing(&self, _signals: &crate::ranking::SignalStore<'_>) -> f64 {
        self.max_swing
    }
    fn suggest_policy(
        &self,
        _signals: &crate::ranking::SignalStore<'_>,
    ) -> crate::ranking::SuggestSearchPolicy {
        crate::ranking::SuggestSearchPolicy {
            stages_strictly_ordered: false,
            has_dynamic_signals: true,
            stage_floors: [0, crate::cost_table::UNIT, 103 * crate::cost_table::UNIT],
        }
    }
    fn score_suggest(
        &self,
        features: &crate::ranking::SuggestFeatures<'_>,
        _signals: &crate::ranking::SignalStore<'_>,
    ) -> crate::ranking::SuggestScore {
        let base = 103 * crate::cost_table::UNIT;
        let cost = self
            .costs
            .iter()
            .find_map(|&(w, c)| (w == features.word).then_some(c))
            .unwrap_or(self.default_cost);
        crate::ranking::SuggestScore {
            cost_units: cost,
            base_cost_units: base,
            penalty_units: 0,
            log_prob: None,
        }
    }
    fn rescore_suggest_with_penalty(
        &self,
        features: &crate::ranking::SuggestFeatures<'_>,
        penalty_units: u64,
        signals: &crate::ranking::SignalStore<'_>,
    ) -> crate::ranking::SuggestScore {
        let mut s = self.score_suggest(features, signals);
        s.penalty_units = penalty_units;
        s
    }
    fn rerank_cached_suggest(
        &self,
        cached: &crate::ranking::CachedSuggestFeatures<'_>,
        _signals: &crate::ranking::SignalStore<'_>,
    ) -> crate::ranking::SuggestScore {
        crate::ranking::SuggestScore {
            cost_units: cached.base_cost_units,
            base_cost_units: cached.base_cost_units,
            penalty_units: 0,
            log_prob: None,
        }
    }
    fn prepare_stems<'a>(
        &'a self,
        _signals: &'a crate::ranking::SignalStore<'a>,
    ) -> Box<dyn crate::ranking::StemScorer + 'a> {
        unreachable!()
    }
}

#[test]
fn ball_edit2_stops_soundly_using_max_prior_bonus_and_handles_edge_cases() {
    use crate::cost_table::UNIT;
    use crate::ranking::SignalStore;

    let session = edit2_roots_session();
    let filter = edit2_ball_for_xxp(&session);
    let base = 103 * UNIT;
    let empty = SignalStore::empty();

    // WeightedLinearScorer with doc_word_counts only stops after 1 hit instead of 4x oversampling.
    let doc_scorer = crate::ranking::WeightedLinearScorer::new(weights_doc_only(1.0));
    let doc = crate::ranking::SurfaceWordCounts::from_entries([("zzp", 500u32)]);
    let doc_signals = SignalStore::empty().with_doc_word_counts(Some(&doc));
    let (accepted, verified, words) =
        run_ball_edit2_with(&session, &filter, &doc_scorer, &doc_signals, 1, None);
    assert_eq!((accepted, verified), (1, 1));
    assert_eq!(words, ["zzp"]);

    // Finite bonus/swing with consistent hints (hint <= max_bonus <= max_swing): stops after zzp + ccp (2 < 4 < 6).
    let finite = CustomEdit2Scorer {
        max_bonus: 500.0,
        max_swing: 500.0,
        hints: &[("zzp", 500.0), ("ccp", 400.0)],
        costs: &[("zzp", base + 400), ("ccp", base + 200)],
        default_cost: base + 500,
        uses_shape: false,
    };
    let (accepted, verified, words) =
        run_ball_edit2_with(&session, &filter, &finite, &empty, 1, None);
    assert_eq!((accepted, verified), (2, 2));
    assert!(
        words.iter().any(|w| w == "ccp"),
        "must not miss ccp: {words:?}"
    );

    // Unbounded swing falls back to 4x cap (4 < 6 roots), proving cap rather than ball exhaustion.
    let infinite = CustomEdit2Scorer {
        max_bonus: 500.0,
        max_swing: f64::INFINITY,
        hints: &[("zzp", 500.0), ("ccp", 400.0)],
        costs: &[("zzp", base + 400), ("ccp", base + 200)],
        default_cost: base + 500,
        uses_shape: false,
    };
    let (accepted, _, _) = run_ball_edit2_with(&session, &filter, &infinite, &empty, 1, None);
    assert_eq!(accepted, 4);

    // Custom scorer with max_bonus=200 + max_penalty=300 (swing=500): aap (hint=0, penalty=0, cost=base+200) must not be dropped after zzp (cost=base+300).
    let bonus_plus_penalty = CustomEdit2Scorer {
        max_bonus: 200.0,
        max_swing: 500.0,
        hints: &[("zzp", 200.0)],
        costs: &[("zzp", base + 300), ("aap", base + 200)],
        default_cost: base + 700,
        uses_shape: false,
    };
    let (accepted, _, words) =
        run_ball_edit2_with(&session, &filter, &bonus_plus_penalty, &empty, 1, None);
    assert_eq!(
        accepted, 2,
        "must stop right after verifying aap (base+200)"
    );
    assert!(
        words.iter().any(|w| w == "aap"),
        "must not drop aap when max_swing includes max_penalty: {words:?}"
    );

    // Non-finite hints (+Inf and NaN) sort ahead of finite hints and disable floor pruning.
    for (bad_hint, label) in [(f64::INFINITY, "+inf"), (f64::NAN, "nan")] {
        let non_finite = CustomEdit2Scorer {
            max_bonus: 500.0,
            max_swing: 500.0,
            hints: &[("zzp", bad_hint), ("ccp", 400.0)],
            costs: &[("zzp", base + 400), ("ccp", base + 200)],
            default_cost: base + 500,
            uses_shape: false,
        };
        let (_, verified, words) =
            run_ball_edit2_with(&session, &filter, &non_finite, &empty, 1, Some(1));
        assert_eq!(verified, 1, "{label}");
        assert_eq!(words, ["zzp"], "{label} must sort ahead of finite hints");

        let (accepted, _, _) = run_ball_edit2_with(&session, &filter, &non_finite, &empty, 1, None);
        assert_eq!(accepted, 4, "{label} must fall back to 4x cap");
    }

    // TRNG active with maxCost still returns None from ball_edit2_remaining_floors.
    let stats = crate::morpheme_stats::count_texts(&session, [b"zzp aap".as_slice()], 1).unwrap();
    let training = crate::morpheme_stats::Training::load(&session, &stats).unwrap();
    let trng_signals = SignalStore::empty()
        .with_training(Some(&training))
        .with_doc_word_counts(Some(&doc))
        .with_max_cost_units(Some(2 * UNIT));
    let default_scorer = crate::ranking::WeightedLinearScorer::default_scorer();
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let trng_search = super::Search::new(
        &session,
        0,
        &bounds,
        super::Screening {
            stage: None,
            state: ScreenState::Used,
            ball: true,
            scorer: &default_scorer,
            signals: &trng_signals,
        },
        web_time::Instant::now(),
        web_time::Duration::from_secs(10),
        1,
    );
    assert!(
        trng_search
            .ball_edit2_remaining_floors(&[(false, 500.0, "zzp")], false)
            .is_none(),
        "TRNG + maxCost must disable remaining-floor pruning"
    );
}

#[test]
fn ball_edit2_normalizes_survivor_to_nfc_for_surface_prior_hint() {
    use unicode_normalization::UnicodeNormalization;

    let session = multi_root();
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let alphabet = session.alphabet_of(0).read_with(None);
    let screen = session.screen(&pg_cascade::Interrupt::never()).unwrap();
    let crate::screen::Ball::Filter(filter) = screen.ball_filter(
        "kem",
        2,
        alphabet.as_ref(),
        &bounds,
        web_time::Duration::from_secs(5),
    ) else {
        panic!("expected a ball filter");
    };
    let kem_nfc: String = "ke\u{301}m".nfc().collect();
    assert_eq!(kem_nfc, "k\u{e9}m");
    assert!(
        filter.words().any(|w| w == "ke\u{301}m"),
        "multi_root edit-2 ball for kem must include NFD ke\\u{{301}}m"
    );

    let nfc_only = CustomEdit2Scorer {
        max_bonus: 500.0,
        max_swing: 500.0,
        hints: &[("k\u{e9}m", 500.0)],
        costs: &[],
        default_cost: 103 * crate::cost_table::UNIT,
        uses_shape: false,
    };
    let empty = crate::ranking::SignalStore::empty();
    let (_, verified, words) =
        run_ball_edit2_with(&session, &filter, &nfc_only, &empty, 1, Some(1));
    assert_eq!(verified, 1);
    assert_eq!(words, ["k\u{e9}m"]);
}

#[test]
fn edit2_ball_limit_is_quarter_remaining_and_max_when_unbounded() {
    let session = multi_root();
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let scorer = crate::ranking::WeightedLinearScorer::default_static();
    let signals = crate::ranking::SignalStore::empty();
    let screening = super::Screening {
        stage: None,
        state: ScreenState::Used,
        ball: true,
        scorer,
        signals: &signals,
    };
    let bounded = super::Search::new(
        &session,
        0,
        &bounds,
        screening,
        web_time::Instant::now(),
        web_time::Duration::from_millis(1_000),
        5,
    );
    let e2 = bounded.edit2_ball_limit();
    assert!(e2 <= web_time::Duration::from_millis(250), "{e2:?}");
    assert!(e2 > web_time::Duration::from_millis(100), "{e2:?}");

    let unbounded = super::Search::new(
        &session,
        0,
        &bounds,
        screening,
        web_time::Instant::now(),
        web_time::Duration::MAX,
        5,
    );
    assert_eq!(unbounded.edit2_ball_limit(), web_time::Duration::MAX);
}

#[allow(clippy::too_many_arguments)]
fn run_costed_ball_with(
    session: &Session,
    word: &str,
    filter: &crate::screen::BallFilter,
    costing: &super::Costing,
    scorer: &dyn crate::ranking::CandidateScorer,
    signals: &crate::ranking::SignalStore<'_>,
    max: usize,
    work: Option<u64>,
) -> (
    usize,
    usize,
    Vec<String>,
    Vec<String>,
    Option<crate::StopReason>,
) {
    let seen = std::collections::HashSet::new();
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let alphabet = session.alphabet_of(0).read_with(None);
    let edit1 = crate::candidates::costed_edit1(
        word,
        alphabet.as_ref(),
        &seen,
        &costing.table,
        costing.max_cost,
    );
    let mut search = super::Search::new(
        session,
        0,
        &bounds,
        super::Screening {
            stage: None,
            state: ScreenState::Used,
            ball: true,
            scorer,
            signals,
        },
        web_time::Instant::now(),
        web_time::Duration::from_secs(10),
        max,
    );
    search.stage_now = 2;
    search.set_work_limit(work);
    search.run_costed_ball(filter, &seen, &edit1, alphabet.as_ref(), costing, 0, false);
    let words = search.found.into_iter().map(|s| s.word).collect();
    (
        search.stage2_accepted,
        search.verified as usize,
        words,
        search.limits,
        search.pool_cut,
    )
}

fn flat_costing(pool_cap: usize) -> super::Costing {
    let u = crate::cost_table::UNIT;
    super::Costing {
        table: std::sync::Arc::new(crate::cost_table::CostTable::flat([u, u, u, u])),
        max_cost: None,
        pool_cap,
    }
}

#[test]
fn costed_ball_verifies_prior_first_and_stops_after_one_hit() {
    let session = edit2_roots_session();
    let filter = edit2_ball_for_xxp(&session);
    let costing = flat_costing(crate::candidates::MAX_COSTED_CANDIDATES);
    let scorer = crate::ranking::WeightedLinearScorer::new(weights_doc_only(1.0));
    let doc = crate::ranking::SurfaceWordCounts::from_entries([("zzp", 500u32), ("ccp", 5u32)]);
    let signals = crate::ranking::SignalStore::empty().with_doc_word_counts(Some(&doc));
    let (accepted, verified, words, _, _) = run_costed_ball_with(
        &session, "xxp", &filter, &costing, &scorer, &signals, 1, None,
    );
    assert_eq!((accepted, verified), (1, 1));
    assert_eq!(words, ["zzp"]);
}

#[test]
fn costed_ball_pool_cap_truncates_by_cost_before_prior_sort() {
    let session = edit2_roots_session();
    let filter = edit2_ball_for_xxp(&session);
    // Table keys are intended -> typed, so `a` -> `x` prices `aap` as the costliest edit-2 survivor.
    let wire: crate::cost_table::CostTableWire = serde_json::from_value(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "sub": {"a": {"x": 5.0}}
    }))
    .unwrap();
    let costing = super::Costing {
        table: wire.compiled().unwrap(),
        max_cost: None,
        pool_cap: 5,
    };
    let scorer = crate::ranking::WeightedLinearScorer::new(weights_doc_only(1.0));
    let doc = crate::ranking::SurfaceWordCounts::from_entries([("aap", 500u32), ("bbp", 10u32)]);
    let signals = crate::ranking::SignalStore::empty().with_doc_word_counts(Some(&doc));
    let (accepted, verified, words, limits, pool_cut) = run_costed_ball_with(
        &session, "xxp", &filter, &costing, &scorer, &signals, 1, None,
    );
    assert!(
        limits.iter().any(|l| l == "cost_candidates_capped"),
        "{limits:?}"
    );
    assert_eq!(pool_cut, Some(crate::StopReason::WorkLimit));
    assert_eq!((accepted, verified), (1, 1));
    assert_eq!(
        words,
        ["bbp"],
        "costliest aap must be dropped before prior-first re-sort"
    );
}

#[test]
fn costed_ball_without_dynamic_signals_preserves_cost_word_order() {
    let session = edit2_roots_session();
    let filter = edit2_ball_for_xxp(&session);
    // Table keys are intended -> typed, so `ccp` and `eep` tie as the cheapest edit-2 survivors.
    let wire: crate::cost_table::CostTableWire = serde_json::from_value(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "sub": {"e": {"x": 0.5}, "c": {"x": 0.5}}
    }))
    .unwrap();
    let costing = super::Costing {
        table: wire.compiled().unwrap(),
        max_cost: None,
        pool_cap: crate::candidates::MAX_COSTED_CANDIDATES,
    };
    let scorer = crate::ranking::WeightedLinearScorer::new(weights_doc_only(0.0));
    let empty = crate::ranking::SignalStore::empty();
    let (_, verified, words, _, _) = run_costed_ball_with(
        &session,
        "xxp",
        &filter,
        &costing,
        &scorer,
        &empty,
        1,
        Some(1),
    );
    assert_eq!(verified, 1);
    assert_eq!(words, ["ccp"], "tie at equal edit cost keeps word order");
}

#[test]
fn costed_ball_non_finite_hints_and_unbounded_swing_fall_back_to_4x_cap() {
    use crate::cost_table::UNIT;
    let session = edit2_roots_session();
    let filter = edit2_ball_for_xxp(&session);
    let costing = flat_costing(crate::candidates::MAX_COSTED_CANDIDATES);
    let base = 103 * UNIT;
    let empty = crate::ranking::SignalStore::empty();

    for (bad_hint, label) in [(f64::INFINITY, "+inf"), (f64::NAN, "nan")] {
        let non_finite = CustomEdit2Scorer {
            max_bonus: 500.0,
            max_swing: 500.0,
            hints: &[("zzp", bad_hint), ("ccp", 400.0)],
            costs: &[("zzp", base + 400), ("ccp", base + 200)],
            default_cost: base + 500,
            uses_shape: false,
        };
        let (_, verified, words, _, _) = run_costed_ball_with(
            &session,
            "xxp",
            &filter,
            &costing,
            &non_finite,
            &empty,
            1,
            Some(1),
        );
        assert_eq!(verified, 1, "{label}");
        assert_eq!(words, ["zzp"], "{label} must sort ahead of finite hints");

        let (accepted, _, _, _, _) = run_costed_ball_with(
            &session,
            "xxp",
            &filter,
            &costing,
            &non_finite,
            &empty,
            1,
            None,
        );
        assert_eq!(accepted, 4, "{label} must fall back to 4x cap");
    }

    let infinite = CustomEdit2Scorer {
        max_bonus: 500.0,
        max_swing: f64::INFINITY,
        hints: &[("zzp", 500.0), ("ccp", 400.0)],
        costs: &[("zzp", base + 400), ("ccp", base + 200)],
        default_cost: base + 500,
        uses_shape: false,
    };
    let (accepted, _, _, _, _) = run_costed_ball_with(
        &session, "xxp", &filter, &costing, &infinite, &empty, 1, None,
    );
    assert_eq!(accepted, 4);
}

#[test]
fn costed_ball_normalizes_survivor_to_nfc_for_surface_prior_hint() {
    use unicode_normalization::UnicodeNormalization;

    let session = multi_root();
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let alphabet = session.alphabet_of(0).read_with(None);
    let screen = session.screen(&pg_cascade::Interrupt::never()).unwrap();
    let crate::screen::Ball::Filter(filter) = screen.ball_filter(
        "kem",
        2,
        alphabet.as_ref(),
        &bounds,
        web_time::Duration::from_secs(5),
    ) else {
        panic!("expected a ball filter");
    };
    let kem_nfc: String = "ke\u{301}m".nfc().collect();
    assert_eq!(kem_nfc, "k\u{e9}m");
    assert!(filter.words().any(|w| w == "ke\u{301}m"));

    let nfc_only = CustomEdit2Scorer {
        max_bonus: 500.0,
        max_swing: 500.0,
        hints: &[("k\u{e9}m", 500.0)],
        costs: &[],
        default_cost: 103 * crate::cost_table::UNIT,
        uses_shape: false,
    };
    let costing = flat_costing(crate::candidates::MAX_COSTED_CANDIDATES);
    let empty = crate::ranking::SignalStore::empty();
    let (_, verified, words, _, _) = run_costed_ball_with(
        &session,
        "kem",
        &filter,
        &costing,
        &nfc_only,
        &empty,
        1,
        Some(1),
    );
    assert_eq!(verified, 1);
    assert_eq!(words, ["k\u{e9}m"]);
}

#[test]
fn costed_ball_cheap_confusable_keeps_stage_floor_sound_under_prior_first() {
    let session = edit2_roots_session();
    let cancel = CancelToken::new();
    let bounds = crate::bounds::Bounds::unbounded(&cancel);
    let wire: crate::cost_table::CostTableWire = serde_json::from_value(serde_json::json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "conf-floor", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "confusables": [{"from": "x", "to": "b", "cost": 0.1}]
    }))
    .unwrap();
    let costing = super::Costing {
        table: wire.compiled().unwrap(),
        max_cost: None,
        pool_cap: crate::candidates::MAX_COSTED_CANDIDATES,
    };
    let scorer = crate::ranking::WeightedLinearScorer::new(weights_doc_only(0.25));
    // `zzp` sorts ahead by prior hint, but `bbp` (confusable + edit) has a strictly lower final score.
    let doc = crate::ranking::SurfaceWordCounts::from_entries([("zzp", 100u32), ("bbp", 10u32)]);
    let req = super::SuggestRequest {
        word: "xxp".to_string(),
        max_suggestions: Some(1),
        max_edits: Some(2),
        ..request("xxp", 1)
    };
    let group = super::search_grammar_slot(
        (&session, 0),
        &req,
        &bounds,
        (ScreenState::Used, true, None),
        (web_time::Instant::now(), web_time::Duration::from_secs(10)),
        None,
        (Some(&costing), crate::candidates::MAX_COSTED_CANDIDATES),
        (None, None, Some(&doc), None),
        &scorer,
        None,
    );
    let words: Vec<&str> = group.suggestions.iter().map(|s| s.word.as_str()).collect();
    assert_eq!(
        words,
        ["bbp"],
        "cheap confusable edit-2 survivor bbp must win over zzp: {:?}",
        group.suggestions
    );
}

#[cfg(feature = "morphlm")]
#[test]
fn morphlm_edit1_oversample_respects_phase2_reserve_and_deterministic_mode() {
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
        edits: 1,
        changes: Vec::new(),
        source: None,
        cost_units: 100 + i as u64,
        base_cost_units: 100 + i as u64,
        penalty_units: 0,
        search_index: i as u32,
        from_grammar: true,
        from_override: false,
        log_prob: None,
        analyses: None,
        has_verdict: false,
    };
    let max = 5usize;

    // Finite timeout with time above reserve keeps oversampling to max.max(20).
    let mut roomy = super::Search::new(
        &session,
        0,
        &bounds,
        screening,
        web_time::Instant::now(),
        web_time::Duration::from_millis(2000),
        max,
    );
    roomy.edit1_oversample_max = Some(max.max(20));
    roomy.policy.stages_strictly_ordered = true;
    roomy.found = (0..max).map(make_suggestion).collect();
    assert_eq!(roomy.edit1_target_max(), 20);
    assert!(!roomy.may_stop(1));

    // Finite timeout inside the 300ms reserve stops oversampling once max verified hits exist.
    let mut tight = super::Search::new(
        &session,
        0,
        &bounds,
        screening,
        web_time::Instant::now() - web_time::Duration::from_millis(1800),
        web_time::Duration::from_millis(2000),
        max,
    );
    tight.edit1_oversample_max = Some(max.max(20));
    tight.policy.stages_strictly_ordered = true;
    tight.found = (0..max - 1).map(make_suggestion).collect();
    assert_eq!(
        tight.edit1_target_max(),
        20,
        "fewer than max hits must keep searching even inside the reserve"
    );
    assert!(!tight.may_stop(1));
    tight.found.push(make_suggestion(max - 1));
    assert_eq!(tight.edit1_target_max(), max);
    assert_eq!(
        tight.edit1_keep_max(),
        20,
        "truncation cap stays at oversample max so already-verified hits are preserved"
    );
    assert!(tight.may_stop(1));

    // Deterministic timeoutMs == 0 (Duration::MAX) never consults the clock.
    let mut det = super::Search::new(
        &session,
        0,
        &bounds,
        screening,
        web_time::Instant::now() - web_time::Duration::from_secs(60),
        web_time::Duration::MAX,
        max,
    );
    det.edit1_oversample_max = Some(max.max(20));
    det.policy.stages_strictly_ordered = true;
    det.found = (0..max).map(make_suggestion).collect();
    assert_eq!(det.edit1_target_max(), 20);
    assert!(!det.may_stop(1));
}

#[test]
fn run_costed_best_first_marks_capped_even_when_edit2_below_pool_cap() {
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
    let table = std::sync::Arc::new(crate::cost_table::CostTable::flat(
        [crate::cost_table::UNIT; 4],
    ));
    let costing = super::Costing {
        table,
        max_cost: Some(2 * crate::cost_table::UNIT),
        pool_cap: 10,
    };
    let edit1 = crate::candidates::CostedEdit1 {
        candidates: Vec::new(),
        one: std::collections::HashMap::new(),
        parents: Vec::new(),
        max_one_cost: 0,
        generated: 0,
    };
    let seen = std::collections::HashSet::new();
    let bf = crate::screen::CostedBallWords {
        words: vec![("kat".to_string(), 2 * crate::cost_table::UNIT)],
        capped_results: true,
        pops: 1,
    };
    let mut search = super::Search::new(
        &session,
        0,
        &bounds,
        screening,
        web_time::Instant::now(),
        web_time::Duration::from_secs(5),
        10,
    );
    search.run_costed_best_first(&bf, &seen, &edit1, &costing, 0, false);
    assert_eq!(search.pool_cut, Some(super::StopReason::WorkLimit));
    assert!(
        search.limits.iter().any(|l| l == "cost_candidates_capped"),
        "expected cost_candidates_capped in {:?}",
        search.limits
    );
}

#[test]
fn run_costed_best_first_handles_dynamic_signals_and_preserves_utf8_order() {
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
    let table = std::sync::Arc::new(crate::cost_table::CostTable::flat(
        [crate::cost_table::UNIT; 4],
    ));
    let costing = super::Costing {
        table,
        max_cost: Some(2 * crate::cost_table::UNIT),
        pool_cap: 10,
    };
    let edit1 = crate::candidates::CostedEdit1 {
        candidates: Vec::new(),
        one: std::collections::HashMap::new(),
        parents: Vec::new(),
        max_one_cost: 0,
        generated: 0,
    };
    let seen = std::collections::HashSet::new();
    let bf = crate::screen::CostedBallWords {
        words: vec![
            ("aka".to_string(), 2 * crate::cost_table::UNIT),
            ("kat".to_string(), 2 * crate::cost_table::UNIT),
        ],
        capped_results: false,
        pops: 2,
    };
    let mut search = super::Search::new(
        &session,
        0,
        &bounds,
        screening,
        web_time::Instant::now(),
        web_time::Duration::from_secs(5),
        10,
    );
    search.policy.has_dynamic_signals = true;
    search.run_costed_best_first(&bf, &seen, &edit1, &costing, 0, false);
    assert_eq!(search.pool_cut, None);
    let words: Vec<&str> = search.found.iter().map(|s| s.word.as_str()).collect();
    assert_eq!(words, vec!["kat"]);
}
