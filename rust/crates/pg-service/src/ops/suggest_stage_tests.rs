use std::sync::{Arc, Mutex};

use pg_parse::EngineConfig;
use serde_json::{json, Value};
use web_time::{Duration, Instant};

use super::*;
use crate::{handle_framed, CallCtx, CancelToken, Request, Response};

const GRAMMAR: &str = include_str!("../../tests/data/suggest-diacritic.xml");

fn session() -> Session {
    Session::open_hc_xml(GRAMMAR, EngineConfig::cli().with_work_cap(5_000_000)).unwrap()
}

/// Makes `firstAnswerMs` due at once (`now`) or once the search has published (`after_suggestions`, asked with `FIRST_LATE`).
struct Due;

impl Due {
    fn now() -> Self {
        SKEW.with(|skew| skew.set((10_000, 0)));
        Self
    }

    /// Due only once the search has published `found` suggestions, so the partial carries them.
    fn after_suggestions(found: usize) -> Self {
        SKEW.with(|skew| skew.set((2 * NEVER.as_millis() as u64, found)));
        Self
    }
}

impl Drop for Due {
    fn drop(&mut self) {
        SKEW.with(|skew| skew.set((0, 0)));
    }
}

/// A `firstAnswerMs` the real clock does not reach inside a test, under the skew `after_suggestions` adds.
const FIRST_LATE: u64 = 5_000;

/// Longer than any run: as a deadline it cannot pass, and as `firstAnswerMs` only the test skew reaches it.
const NEVER: Duration = Duration::from_secs(365 * 24 * 60 * 60);

type OnFrame = Box<dyn Fn(Response) + Send + Sync>;

/// The frames before the final one, and the final one.
fn ask_with(
    session: &Session,
    fields: Value,
    token: &CancelToken,
    on_frame: impl Fn(&Value) + Send + Sync + 'static,
) -> (Vec<Value>, Value) {
    let mut line = fields;
    line["id"] = json!("s");
    line["op"] = json!("suggest");
    let frames = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&frames);
    let sink: OnFrame = Box::new(move |frame: Response| {
        let frame = serde_json::to_value(frame).unwrap();
        seen.lock().unwrap().push(frame.clone());
        on_frame(&frame);
    });
    let last = match Request::from_value(line) {
        Ok(request) => handle_framed(
            session,
            request,
            &CallCtx {
                cancel: token,
                marks: None,
            },
            Some(sink),
        ),
        Err(refused) => *refused,
    };
    let frames = frames.lock().unwrap().clone();
    (frames, serde_json::to_value(last).unwrap())
}

fn ask(session: &Session, fields: Value) -> (Vec<Value>, Value) {
    ask_with(session, fields, &CancelToken::new(), |_| {})
}

#[test]
fn a_request_without_the_field_gets_one_frame_and_a_repeat_is_the_same_bytes() {
    let session = session();
    let (frames, first) = ask(&session, json!({"word": "kem"}));
    assert!(frames.is_empty());
    assert_eq!(first["type"], "result");
    assert!(first.get("stage").is_none(), "{first}");
    let (_, second) = ask(&session, json!({"word": "kem"}));
    assert_eq!(first, second, "a kept answer is the answer it kept");
}

#[test]
fn a_request_that_finishes_before_the_first_answer_sends_only_the_final_frame() {
    let session = session();
    let (frames, last) = ask(
        &session,
        json!({"word": "kem", "firstAnswerMs": 9000, "timeoutMs": 10000}),
    );
    assert!(frames.is_empty());
    assert_eq!(last["stage"], 2, "{last}");
}

#[test]
fn the_partial_comes_once_before_the_final_with_the_same_id() {
    let session = session();
    let _due = Due::now();
    let (frames, last) = ask(
        &session,
        json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}),
    );
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0]["type"], "partial");
    assert_eq!(frames[0]["id"], "s");
    assert_eq!(frames[0]["op"], "suggest");
    assert_eq!(frames[0]["stage"], 1);
    // Due at once, the partial may go before the search has published a group; any group it carries is the cut one.
    for group in frames[0]["results"].as_array().unwrap() {
        assert_eq!(group["stopReason"], "stage");
        assert_eq!(group["complete"], false);
    }
    assert_eq!(last["type"], "result");
    assert_eq!(last["id"], "s");
    assert_eq!(last["stage"], 2);
}

#[test]
fn a_partial_is_a_prefix_of_the_final_answer_for_each_language() {
    let session = session();
    let _due = Due::after_suggestions(1);
    let (frames, last) = ask(
        &session,
        json!({"word": "kem", "firstAnswerMs": FIRST_LATE, "timeoutMs": 10_000, "maxSuggestions": 20}),
    );
    assert_eq!(frames.len(), 1, "{frames:?}");
    let shown = frames[0]["results"].as_array().unwrap();
    assert!(
        shown
            .iter()
            .any(|g| !g["suggestions"].as_array().unwrap().is_empty()),
        "the partial shows a suggestion: {frames:?}"
    );
    let finished = last["results"].as_array().unwrap();
    assert!(shown.len() <= finished.len());
    for (early, late) in shown.iter().zip(finished) {
        assert_eq!(early["language"], late["language"]);
        assert_eq!(early["weights"], late["weights"]);
        assert_eq!(early["weights"]["language"], "default");
        assert_eq!(early["weights"]["sha"].as_str().map(str::len), Some(64));
        let (early, late) = (
            early["suggestions"].as_array().unwrap(),
            late["suggestions"].as_array().unwrap(),
        );
        assert!(early.len() <= late.len());
        assert_eq!(
            early[..],
            late[..early.len()],
            "nothing shown is dropped or reordered"
        );
    }
}

#[test]
fn a_partial_shows_grammar_words_only_and_the_final_adds_the_vouched_ones() {
    let session = session();
    let document =
        crate::WordListsDocument::from_lists("xx", ["kez"], std::iter::empty::<&str>()).unwrap();
    session.replace_word_lists("xx", true, &document);
    let _due = Due::after_suggestions(1);
    let (frames, last) = ask(
        &session,
        json!({"word": "kem", "firstAnswerMs": FIRST_LATE, "timeoutMs": 10_000, "maxSuggestions": 20}),
    );
    assert_eq!(frames.len(), 1, "{frames:?}");
    let sourced = |frame: &Value| {
        frame["results"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g["suggestions"].as_array().unwrap().clone())
            .filter(|s| s.get("source").is_some())
            .count()
    };
    // With the screen build the partial can go before any group exists; it never carries a vouched word either way.
    assert_eq!(sourced(&frames[0]), 0, "{frames:?}");
    assert_eq!(sourced(&last), 1, "{last}");
}

/// A search over the fixture grammar for at most `max` suggestions.
fn search_of<'a>(session: &'a Session, bounds: &'a Bounds, max: usize) -> Search<'a> {
    let scorer = crate::ranking::WeightedLinearScorer::default_static();
    let signals = crate::ranking::SignalStore::empty_static();
    Search {
        session,
        slot_idx: 0,
        bounds,
        language: None,
        screen: ScreenState::Absent,
        started: Instant::now(),
        // No reachable deadline: the searches compared here must end by their own limits, whatever the load.
        timeout: NEVER,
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
        max_edits: 2,
        requested_max_edits: 2,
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
        fallback_screen_cap: super::super::MAX_FALLBACK_SCREENED,
    }
}

/// "vom" has two edit-1 answers: `vem` (cost 0.2) and `fom`, whose one substitution costs 5.0 but whose two-edit path (an extra `v`, a missing `f`) costs 0.1, so the finished pool puts `fom` first.
fn undercut_costing() -> super::super::Costing {
    let wire: crate::cost_table::CostTableWire = serde_json::from_value(json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 0.5, "ins": 0.5, "del": 0.5, "trans": 0.5},
        "sub": {"e": {"o": 0.2}, "f": {"v": 5.0}},
        "ins": {"v": 0.05},
        "del": {"f": 0.05}
    }))
    .unwrap();
    super::super::Costing {
        table: wire.compiled().unwrap(),
        max_cost: None,
        pool_cap: crate::candidates::MAX_COSTED_CANDIDATES,
    }
}

/// The edit-2 settle (a request reaches it where the screen is used) re-costs and reorders edit-1 suggestions after a partial showed them in the pool's order; the finished search is the unstaged one.
#[test]
fn with_a_cost_table_the_final_may_reorder_what_the_partial_showed_and_is_the_unstaged_answer() {
    let session = session();
    let costing = undercut_costing();
    let alphabet = super::super::alphabet_of(&session);
    let seen = std::collections::HashSet::from(["vom".to_string()]);
    let words = |search: &Search<'_>| -> Vec<(String, u64)> {
        search
            .found
            .iter()
            .map(|s| (s.word.clone(), s.cost_units))
            .collect()
    };

    let token = CancelToken::new();
    let plain_bounds = Bounds::unbounded(&token);
    let mut plain = search_of(&session, &plain_bounds, 10);
    plain.run_costed(("vom", &alphabet, &seen), (&costing, 2), &mut |_| false);

    let sent = Arc::new(Mutex::new(Vec::new()));
    let seen_frames = Arc::clone(&sent);
    let bounds = Bounds::unbounded(&token).with_partial(Some(PartialSink::new(move |body| {
        seen_frames
            .lock()
            .unwrap()
            .push(serde_json::to_value(body).unwrap());
    })));
    let request: SuggestRequest = serde_json::from_value(
        json!({"word": "vom", "firstAnswerMs": NEVER.as_millis() as u64, "timeoutMs": 10_000}),
    )
    .unwrap();
    let _due = Due::after_suggestions(2);
    let stage = Stage::of(&request, &bounds, "vom".to_string(), None).unwrap();
    let mut staged = search_of(&session, &bounds, 10);
    staged.stage = Some(&stage);
    staged.run_costed(("vom", &alphabet, &seen), (&costing, 2), &mut |_| false);
    let finished = words(&staged);
    drop(staged);
    drop(stage);

    let frames = sent.lock().unwrap().clone();
    assert_eq!(frames.len(), 1, "{frames:?}");
    let shown: Vec<&str> = frames[0]["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect();
    assert_eq!(
        shown,
        ["vem", "fom"],
        "the partial has the pool's edit-1 order"
    );
    assert_eq!(
        finished[..2],
        [("fom".to_string(), 100_000), ("vem".to_string(), 200_000)]
    );
    assert_eq!(finished, words(&plain), "the final is the unstaged answer");
}

#[test]
fn a_partial_never_lists_more_than_max_suggestions() {
    let session = session();
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let mut search = search_of(&session, &bounds, 2);
    for word in ["a", "b", "c"] {
        search.found.push(super::super::Suggestion {
            word: word.to_string(),
            kind: super::super::SuggestionKind::Edit,
            edits: 1,
            changes: Vec::new(),
            source: None,
            cost_units: 0,
            base_cost_units: 0,
            penalty_units: 0,
            search_index: 0,
            from_grammar: true,
            from_override: false,
            log_prob: None,
            analyses: None,
            has_verdict: false,
        });
    }
    assert_eq!(search.snapshot().suggestions.len(), 2);
}

#[test]
fn a_cancelled_request_sends_no_partial_and_an_uncancelled_one_does() {
    let request: SuggestRequest =
        serde_json::from_value(json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}))
            .unwrap();
    for (cancelled, expected) in [(true, 0), (false, 1)] {
        let token = CancelToken::new();
        let sent = Arc::new(Mutex::new(0));
        let seen = Arc::clone(&sent);
        let bounds = Bounds::unbounded(&token).with_partial(Some(PartialSink::new(move |_| {
            *seen.lock().unwrap() += 1;
        })));
        let _due = Due::now();
        if cancelled {
            token.cancel();
        }
        let stage = Stage::of(&request, &bounds, "kem".to_string(), None).unwrap();
        stage.emit();
        drop(stage);
        assert_eq!(*sent.lock().unwrap(), expected, "cancelled: {cancelled}");
    }
}

#[test]
fn a_kept_answer_is_the_final_frame_alone() {
    let session = session();
    let _ = ask(&session, json!({"word": "kem"}));
    let _due = Due::now();
    let (frames, last) = ask(
        &session,
        json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}),
    );
    assert!(frames.is_empty());
    assert_eq!(last["stage"], 2);
    assert_eq!(last["results"][0]["complete"], true);
}

#[test]
fn a_cancel_between_the_partial_and_the_final_ends_the_search_and_keeps_nothing() {
    let session = session();
    let token = CancelToken::new();
    let trip = token.clone();
    let _due = Due::now();
    let (frames, last) = ask_with(
        &session,
        json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}),
        &token,
        move |_| trip.cancel(),
    );
    assert_eq!(frames.len(), 1);
    assert_eq!(last["type"], "result");
    assert_eq!(last["results"][0]["stopReason"], "cancelled", "{last}");
    assert_eq!(session.overlay.suggestions.lock().unwrap().len(), 0);
}

#[test]
fn a_cancelled_request_is_never_answered_from_the_kept_answers() {
    let session = session();
    let _ = ask(&session, json!({"word": "kem"}));
    let token = CancelToken::new();
    token.cancel();
    let (_, last) = ask_with(&session, json!({"word": "kem"}), &token, |_| {});
    assert_eq!(last["results"][0]["stopReason"], "cancelled", "{last}");
}

#[test]
fn a_failure_after_the_partial_is_the_terminal_error_frame() {
    let session = session();
    let _due = Due::now();
    let (frames, last) = ask_with(
        &session,
        json!({"word": "kem", "firstAnswerMs": 5, "timeoutMs": 100}),
        &CancelToken::new(),
        |_| panic!("the host's writer failed"),
    );
    assert_eq!(frames.len(), 1);
    assert_eq!(last["type"], "error");
    assert_eq!(last["code"], "internal");
    assert_eq!(last["id"], "s");
}

#[test]
fn a_timer_sends_the_partial_while_the_search_is_busy_elsewhere() {
    let token = CancelToken::new();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&sent);
    let bounds = Bounds::unbounded(&token).with_partial(Some(PartialSink::new(move |body| {
        seen.lock()
            .unwrap()
            .push((Instant::now(), serde_json::to_value(body).unwrap()));
    })));
    let request: SuggestRequest =
        serde_json::from_value(json!({"word": "kem", "firstAnswerMs": 30, "timeoutMs": 100}))
            .unwrap();
    let started = Instant::now();
    let stage = Stage::of(&request, &bounds, "kem".to_string(), None).unwrap();
    stage.set_screen(None);
    while sent.lock().unwrap().is_empty() && started.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let frames = sent.lock().unwrap().clone();
    assert_eq!(
        frames.len(),
        1,
        "nothing polled the stage; the timer sent it"
    );
    let late = frames[0].0 - started;
    assert!(late >= Duration::from_millis(30), "{late:?}");
    assert_eq!(frames[0].1["results"], json!([]), "nothing published yet");
    drop(stage);
    assert_eq!(sent.lock().unwrap().len(), 1);
}

#[test]
fn a_finished_answer_is_kept_and_a_repeat_is_not_searched() {
    let session = session();
    let (_, first) = ask(&session, json!({"word": "kem"}));
    assert_eq!(first["results"][0]["complete"], true, "{first}");
    assert_eq!(session.overlay.suggestions.lock().unwrap().len(), 1);
    let before = session.cached_verdicts();
    let (_, second) = ask(&session, json!({"word": "kem"}));
    assert_eq!(first, second);
    assert_eq!(session.cached_verdicts(), before, "a hit asks no verdict");
    // A different bound that changes the answer is a different key.
    let _ = ask(&session, json!({"word": "kem", "maxSuggestions": 20}));
    assert_eq!(session.overlay.suggestions.lock().unwrap().len(), 2);
}

#[test]
fn a_cut_answer_is_never_kept() {
    let session = session();
    let (_, cut) = ask(&session, json!({"word": "kem", "maxSuggestions": 1}));
    if cut["results"][0]["complete"] == false {
        assert_eq!(session.overlay.suggestions.lock().unwrap().len(), 0);
    }
    let token = CancelToken::new();
    token.cancel();
    let request = Request::from_value(json!({"id": "c", "op": "suggest", "word": "kam"})).unwrap();
    let _ = crate::handle(
        &session,
        request,
        &CallCtx {
            cancel: &token,
            marks: None,
        },
    );
    let kept = session.overlay.suggestions.lock().unwrap().len();
    assert!(kept <= 1, "a cancelled search stores nothing: {kept}");
}

#[test]
fn ready_advertises_the_recommended_staging() {
    let ready = serde_json::to_value(session().ready()).unwrap();
    assert_eq!(
        ready["suggestStaging"],
        json!({"firstAnswerMs": 1000, "timeoutMs": 3000})
    );
}

#[test]
fn first_answer_ms_must_leave_room_before_the_deadline() {
    let session = session();
    for bad in [json!(0), json!(1000), json!(5000)] {
        let (_, last) = ask(&session, json!({"word": "kem", "firstAnswerMs": bad}));
        assert_eq!(last["type"], "error", "{bad}");
        assert_eq!(last["code"], "bad_request");
    }
}

#[test]
fn key_of_takes_casing_from_the_queried_grammar_not_slot_zero() {
    use crate::{GrammarInput, GrammarSource, LoadReport};

    let input = |tag: &str| GrammarInput {
        grammar: Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads")),
        source: GrammarSource {
            semantic_hash: tag.repeat(16),
            writing_system_digest: None,
        },
        config: EngineConfig::cli(),
        report: LoadReport {
            metadata: crate::rich_trace::TraceMetadata {
                vernacular_writing_systems: vec![tag.to_string()],
                ..Default::default()
            },
            ..Default::default()
        },
        language_override: None,
    };
    let session = Session::open_multi(vec![input("en"), input("tr")]).unwrap();
    let weights = crate::suggest_weights::Weights::Shipped;
    let key_for = |langs: Option<Vec<&str>>| {
        let token = CancelToken::new();
        let policy = session.overlay.text_policy();
        let bounds = Bounds::unbounded(&token).with_text_policy(policy);
        let request: SuggestRequest = serde_json::from_value(json!({
            "word": "kem",
            "languages": langs,
        }))
        .unwrap();
        key_of(&session, &request, &bounds, 0, Vec::new(), &weights)
    };

    assert_eq!(key_for(None).casing, None);
    assert_eq!(key_for(Some(vec!["en"])).casing, None);
    assert_eq!(key_for(Some(vec!["tr"])).casing.as_deref(), Some("tr"));
    assert_eq!(
        key_for(Some(vec!["en", "tr"])).casing.as_deref(),
        Some(",tr")
    );

    let set_policy = |body: &str| {
        let req = Request::from_value(json!({
            "op": "textPolicy",
            "id": "p",
            "language": "en",
            "document": format!("format = \"pangloss-text-policy/v1\"\n{body}"),
        }))
        .unwrap();
        let token = CancelToken::new();
        let res = crate::handle(
            &session,
            req,
            &CallCtx {
                cancel: &token,
                marks: None,
            },
        );
        assert_eq!(
            serde_json::to_value(res).unwrap()["type"],
            "result",
            "textPolicy {body}"
        );
    };

    set_policy("language = \"en\"");
    assert_eq!(key_for(Some(vec!["tr"])).casing, None);
    assert_eq!(key_for(Some(vec!["en", "tr"])).casing, None);

    set_policy("[normalization]\ncase_locale = \"tr\"");
    assert_eq!(key_for(Some(vec!["en"])).casing.as_deref(), Some("tr"));
    assert_eq!(key_for(Some(vec!["tr"])).casing.as_deref(), Some("tr"));
    assert_eq!(
        key_for(Some(vec!["en", "tr"])).casing.as_deref(),
        Some("tr,tr")
    );
}

#[test]
fn key_of_separates_cost_tables_with_same_id_and_version_by_content_hash() {
    let session = session();
    let weights = crate::suggest_weights::Weights::Shipped;
    let token = CancelToken::new();
    let bounds = Bounds::unbounded(&token);
    let table_a: crate::cost_table::CostTableWire = serde_json::from_value(json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "shared", "version": "1", "source": "user",
        "ins": {"a": 0.2, "b": 0.5}
    }))
    .unwrap();
    let table_a_reordered: crate::cost_table::CostTableWire = serde_json::from_str(
        r#"{"ins":{"b":0.5,"a":0.2},"source":"user","version":"1","id":"shared","schemaVersion":1,"schema":"pangloss.costTable"}"#,
    )
    .unwrap();
    let table_b: crate::cost_table::CostTableWire = serde_json::from_value(json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "shared", "version": "1", "source": "user",
        "ins": {"a": 0.9, "b": 0.5}
    }))
    .unwrap();
    let key_for = |table: crate::cost_table::CostTableWire| {
        let request: SuggestRequest = serde_json::from_value(json!({
            "word": "kem",
            "costTable": table,
        }))
        .unwrap();
        key_of(&session, &request, &bounds, 0, Vec::new(), &weights)
    };

    let key_a = key_for(table_a.clone());
    let key_a_reordered = key_for(table_a_reordered);
    let key_b = key_for(table_b);
    assert_eq!(key_a.cost_table, Some(table_a.content_hash_hex()));
    assert_eq!(key_a.cost_table, key_a_reordered.cost_table);
    assert_ne!(key_a.cost_table, key_b.cost_table);
    assert_ne!(key_a, key_b);
}
