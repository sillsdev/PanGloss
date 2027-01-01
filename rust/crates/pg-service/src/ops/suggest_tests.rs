//! Unit tests of `suggest`.

/// Each grammar slot keeps its own edit alphabet, on the cached path the product runs.
#[test]
fn each_grammar_slot_edits_with_its_own_letters() {
    use std::{collections::HashSet, sync::Arc};

    use crate::{GrammarInput, GrammarSource, LoadReport, Session};

    const XML: &str = include_str!("../../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
    let input = |tag: &str, letter: &str| GrammarInput {
        grammar: Arc::new(pg_grammar::load(XML).expect("fixture grammar loads")),
        source: GrammarSource {
            semantic_hash: tag.repeat(16),
            writing_system_digest: None,
        },
        config: pg_parse::EngineConfig::cli(),
        report: LoadReport {
            metadata: crate::rich_trace::TraceMetadata {
                vernacular_writing_systems: vec![tag.to_string()],
                exemplar_characters: vec![letter.to_string()],
                ..Default::default()
            },
            ..Default::default()
        },
        language_override: None,
    };
    let session = Session::open_multi(vec![input("qaa", "q"), input("qab", "x")]).unwrap();
    // Both slots, twice, so the second answer comes from the cache.
    for (slot, own, other) in [(0, 'q', 'x'), (1, 'x', 'q'), (0, 'q', 'x'), (1, 'x', 'q')] {
        let edits = crate::candidates::tier1("a", session.alphabet_of(slot), &mut HashSet::new());
        assert!(
            edits.iter().any(|w| w.contains(own)),
            "slot {slot}: {edits:?}"
        );
        assert!(
            !edits.iter().any(|w| w.contains(other)),
            "slot {slot}: {edits:?}"
        );
    }
}

#[test]
fn a_word_every_route_reaches_is_asked_once() {
    use pg_parse::EngineConfig;
    use serde_json::{json, Value};

    use crate::{CallCtx, CancelToken, Request, Session};

    let xml = include_str!("../../tests/data/wrong-script.xml");
    let session = Session::open_hc_xml(xml, EngineConfig::cli()).unwrap();
    // Cyrillic a in tay: the script tier asks `tay`, and the case and diacritic tier is built on it.
    let sent = "t\u{430}y";
    let line = json!({"id": "s", "op": "suggest", "word": sent, "maxEdits": 0});
    let response = crate::handle(
        &session,
        Request::from_value(line).unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    let answer: Value = serde_json::to_value(response).unwrap();
    let group = &answer["results"][0];
    let alphabet = super::alphabet_of(&session);
    let (tier0, _) = super::candidates::tier0("tay", &alphabet);
    let distinct: std::collections::HashSet<_> = tier0.iter().map(|c| &c.word).collect();
    assert!(
        !distinct.contains(&"tay".to_string()),
        "the swapped word is not its own variant"
    );
    // One for the swapped word, one for each distinct variant of it, none twice.
    assert_eq!(group["candidatesTried"], 1 + distinct.len() as u64);
    assert_eq!(group["suggestions"].as_array().unwrap().len(), 1);
}

#[test]
fn no_candidate_word_is_reached_from_two_tiers() {
    use std::collections::HashSet;

    use unicode_normalization::UnicodeNormalization;

    use crate::candidates::{self, Alphabet, Candidate, Kind, Tier2};
    use crate::cost_table;
    let alphabet = Alphabet::new(["a", "t", "k", "a\u{301}"]);
    let word: String = "Kat".nfd().collect();
    let (tier0, _) = candidates::tier0(&word, &alphabet);
    let mut seen: HashSet<String> = tier0.iter().map(|c| c.word.clone()).collect();
    seen.insert(word.nfd().collect());
    let edit1 = candidates::tier1(&word, &alphabet, &mut seen);
    let mut all: Vec<Candidate> = tier0;
    all.extend(edit1.iter().cloned().map(|word| Candidate {
        word,
        kind: Kind::Edit,
        edits: 1,
        cost: cost_table::UNIT,
    }));
    all.extend(Tier2::new(&edit1, &alphabet, seen).map(|word| Candidate {
        word,
        kind: Kind::Edit,
        edits: 2,
        cost: 2 * cost_table::UNIT,
    }));
    let distinct: HashSet<&String> = all.iter().map(|c| &c.word).collect();
    assert_eq!(
        distinct.len(),
        all.len(),
        "a word is screened and parsed once per request"
    );
    assert!(!distinct.contains(&word));
}

#[cfg(not(target_arch = "wasm32"))]
mod screen {
    use pg_cascade::Interrupt;
    use pg_parse::EngineConfig;
    use serde_json::{json, Value};

    use super::super::ball_tests::{request, without_ball_notes};
    use super::super::ScreenState;
    use crate::screen::{Verdict, Word};
    use crate::{CallCtx, CancelToken, Request, Session};

    /// One root, `kat`, over the letters a, t and k; the grammar itself does not guess.
    const GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

    fn guessing(config: EngineConfig) -> Session {
        let session = Session::open_hc_xml(GRAMMAR, config.with_guess(Some(true))).unwrap();
        // A suggest never waits for the build, so a test that wants the screen builds it first.
        session.screen(&pg_cascade::Interrupt::never()).unwrap();
        session
    }

    fn ask(session: &Session, fields: Value) -> Value {
        let mut line = fields;
        line["id"] = json!("s");
        line["op"] = json!("suggest");
        let response = crate::handle(
            session,
            Request::from_value(line).unwrap(),
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        );
        serde_json::to_value(response).unwrap()
    }

    #[test]
    fn on_a_guessing_session_the_screen_never_says_no_to_a_word_check_accepts() {
        let session = guessing(EngineConfig::cli());
        let screen = session.screen(&Interrupt::never()).unwrap();
        assert!(screen.refusal().is_none(), "the screen is built");
        let mut forms: Vec<String> = Vec::new();
        let letters = ["a", "t", "k"];
        forms.push(String::new());
        let mut frontier = vec![String::new()];
        for _ in 0..4 {
            let mut next = Vec::new();
            for base in &frontier {
                for l in letters {
                    next.push(format!("{base}{l}"));
                }
            }
            forms.extend(next.iter().cloned());
            frontier = next;
        }
        forms.retain(|f| !f.is_empty());
        let batch: Vec<Word> = forms
            .iter()
            .enumerate()
            .map(|(index, w)| Word {
                index,
                wordform: w.clone(),
                count: 1,
            })
            .collect();
        let mut no = vec![false; forms.len()];
        screen
            .run(
                &batch,
                &[],
                1,
                None,
                |_| false,
                |row| {
                    if row.outcome == Verdict::No {
                        no[row.index] = true;
                    }
                    Ok(())
                },
            )
            .unwrap();
        let mut accepted = 0;
        for (i, form) in forms.iter().enumerate() {
            let verdict = session.check_word(
                form,
                &CallCtx {
                    cancel: &CancelToken::new(),
                    marks: None,
                },
            );
            if verdict.status == crate::Status::Accepted {
                accepted += 1;
                assert!(!no[i], "the screen said no to {form}, which check accepts");
            }
        }
        assert_eq!(accepted, 1, "only kat is a word");
        assert!(no.iter().any(|n| *n), "the screen says no to some words");

        // suggest asks that screen, so it is used and edit 2 stays open
        session.screen(&Interrupt::never()).unwrap();
        let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
        assert_eq!(answer["screen"], "used", "{answer}");
        assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
        assert_eq!(answer["results"][0]["suggestions"][0]["word"], "kat");
    }

    #[test]
    fn a_supplied_root_keeps_the_screen_active_on_a_non_compounding_session() {
        let session = guessing(EngineConfig::cli());
        session.screen(&Interrupt::never()).unwrap();
        assert_eq!(ask(&session, json!({"word": "tak"}))["screen"], "used");
        let lexicon = session.lexicon().unwrap();
        let signature = lexicon.catalog().signatures()[0].id.clone();
        lexicon
            .add(pg_lexicon::AddRequest {
                stem: "tak".into(),
                gloss: String::new(),
                signatures: vec![signature],
                expected_revision: None,
            })
            .unwrap();
        let answer = ask(&session, json!({"word": "tk", "maxEdits": 2}));
        assert_eq!(answer["screen"], "used", "{answer}");
        assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
        assert_eq!(
            answer["results"][0]["suggestions"][0]["word"], "tak",
            "{answer}"
        );
    }

    /// A session as `serve` has it: the screen's warm-up started, not finished.
    fn cold() -> Session {
        cold_with(|_| {})
    }

    /// As [`cold`], with `arm` run on the session before the build starts, so a fast machine cannot finish it first.
    fn cold_with(arm: impl FnOnce(&Session)) -> Session {
        let session =
            Session::open_hc_xml(GRAMMAR, EngineConfig::cli().with_guess(Some(true))).unwrap();
        arm(&session);
        session.prebuild_screen();
        session
    }

    #[test]
    fn a_host_without_a_warm_up_builds_on_first_use_and_never_says_building() {
        let session =
            Session::open_hc_xml(GRAMMAR, EngineConfig::cli().with_guess(Some(true))).unwrap();
        let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
        assert_eq!(answer["screen"], "used", "{answer}");
        assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
    }

    #[test]
    fn a_suggest_during_the_build_says_building_and_caps_edits_at_one() {
        let session = cold_with(|s| s.screen_builds().probe.hold_build(true));
        let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
        assert_eq!(answer["screen"], "building", "{answer}");
        assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
        session.screen_builds().probe.hold_build(false);
        session.screen(&Interrupt::never()).unwrap();
        let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
        assert_eq!(answer["screen"], "used", "{answer}");
    }

    #[test]
    fn a_build_that_panicked_is_reported_failed_on_every_suggest() {
        let session = cold_with(|s| {
            s.screen_builds()
                .probe
                .panic_build
                .store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let first = ask(&session, json!({"word": "kt", "maxEdits": 2}));
        // the build thread may still be starting; a later ask finds its failure kept
        assert!(
            ["building", "failed"].contains(&first["screen"].as_str().unwrap()),
            "{first}"
        );
        assert!(session.screen(&Interrupt::never()).is_err());
        for _ in 0..2 {
            let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
            assert_eq!(answer["screen"], "failed", "{answer}");
            assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
        }
    }

    #[test]
    fn a_suggest_never_waits_for_the_build_and_the_next_finds_the_screen() {
        let session = cold();
        let first = ask(&session, json!({"word": "kt", "maxEdits": 2}));
        assert!(
            ["building", "used"].contains(&first["screen"].as_str().unwrap()),
            "{first}"
        );
        session.screen(&Interrupt::never()).unwrap();
        let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
        assert_eq!(answer["screen"], "used", "{answer}");
        assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
    }

    #[test]
    fn a_script_fix_plus_a_typo_is_screened_from_the_swapped_word() {
        use std::collections::HashSet;

        use crate::candidates::{self, Tier2};
        let session = guessing(EngineConfig::cli());
        // Cyrillic a, and a doubled t: the script tier swaps to `katt`, one edit reaches `kat`.
        let sent = "k\u{430}tt";
        let alphabet = alphabet(&session);
        let (tier0, _) = candidates::tier0("katt", &alphabet);
        let mut seen: HashSet<String> = tier0.iter().map(|c| c.word.clone()).collect();
        seen.insert("katt".to_string());
        let edit1 = candidates::tier1("katt", &alphabet, &mut seen);
        let edit2: Vec<String> = Tier2::new(&edit1, &alphabet, seen).collect();
        let mut found = 0;
        for edits in 1..=2u64 {
            let cancel = CancelToken::new();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let req = request(sent, edits);
            let ball = super::super::run_with(
                &session,
                &req,
                &bounds,
                true,
                None,
                &crate::suggest_weights::Weights::Shipped,
            )
            .unwrap();
            let each = super::super::run_with(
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
                "E={edits}"
            );
            let group = &ball.results[0];
            assert!(
                group.limits.iter().all(|l| !l.starts_with("ball_")),
                "the ball decided: {:?}",
                group.limits
            );
            assert!(group.complete);
            let kat = group
                .suggestions
                .iter()
                .find(|s| s.word == "kat")
                .expect("kat is one edit from the swapped word");
            assert_eq!(kat.edits, 1);
            assert!(!kat.changes.is_empty(), "the swap is listed");
            // The swapped word, every case and diacritic variant, word-split halves, and each edit candidate; screened-out misses do not charge `candidates_tried`.
            let split_checks = super::super::split::split_pairs("katt").len() * 2;
            let expected = 1
                + tier0.len()
                + split_checks
                + edit1.len()
                + if edits == 2 { edit2.len() } else { 0 };
            for run in [group, &each.results[0]] {
                assert_eq!(run.candidates_tried, run.verified, "E={edits}");
                assert!(
                    run.verified + run.screened_out <= expected as u64,
                    "E={edits}"
                );
            }
            assert!(group.screened_out > 0);
            assert!(group.screened_out <= each.results[0].screened_out);
            found += group.suggestions.len();
        }
        assert!(found > 1);
    }

    /// A search over the fixture, with the clock and cancel as given.
    fn searching<'a>(
        session: &'a Session,
        bounds: &'a crate::bounds::Bounds,
        timeout: std::time::Duration,
    ) -> super::super::Search<'a> {
        let scorer = crate::ranking::WeightedLinearScorer::default_static();
        let signals = crate::ranking::SignalStore::empty_static();
        super::super::Search::new(
            session,
            0,
            bounds,
            super::super::Screening {
                state: ScreenState::Used,
                ball: true,
                stage: None,
                scorer,
                signals,
            },
            web_time::Instant::now(),
            timeout,
            10,
        )
    }

    fn alphabet(session: &Session) -> crate::candidates::Alphabet {
        super::super::alphabet_of(session)
    }

    #[test]
    fn a_ball_that_decides_filters_the_edit_tier() {
        let session = guessing(EngineConfig::cli());
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let mut search = searching(&session, &bounds, std::time::Duration::from_secs(60));
        search.ball_screen("kt", &alphabet(&session), 2, std::time::Duration::MAX);
        assert!(search.ball.is_some());
        assert_eq!(search.stop, None);
    }

    #[test]
    fn a_deadline_before_the_ball_keeps_what_was_found_and_stops() {
        let session = guessing(EngineConfig::cli());
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let mut search = searching(&session, &bounds, std::time::Duration::ZERO);
        search.found.push(super::super::Suggestion {
            word: "kat".into(),
            kind: super::super::SuggestionKind::Case,
            edits: 0,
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
        search.ball_screen("kt", &alphabet(&session), 2, std::time::Duration::MAX);
        assert!(search.ball.is_none());
        assert_eq!(search.stop, Some(crate::StopReason::Deadline));
        assert_eq!(search.found.len(), 1);
    }

    #[test]
    fn a_cancel_before_the_ball_stops_as_cancelled() {
        let session = guessing(EngineConfig::cli());
        let cancel = CancelToken::new();
        cancel.cancel();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let mut search = searching(&session, &bounds, std::time::Duration::from_secs(60));
        search.ball_screen("kt", &alphabet(&session), 1, std::time::Duration::MAX);
        assert!(search.ball.is_none());
        assert_eq!(search.stop, Some(crate::StopReason::Cancelled));
    }

    #[test]
    fn an_edit_1_ball_that_overruns_its_share_leaves_the_tier_to_the_per_candidate_screen() {
        let session = guessing(EngineConfig::cli());
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let mut search = searching(&session, &bounds, std::time::Duration::from_secs(60));
        search.ball_screen("kt", &alphabet(&session), 1, std::time::Duration::ZERO);
        assert!(search.ball.is_none());
        assert_eq!(search.stop, None, "the request still has time");
    }

    #[test]
    fn a_stop_during_the_ball_run_is_a_deadline_not_a_filter() {
        // The ball run itself sees a spent clock.
        let session = guessing(EngineConfig::cli());
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let screen = session.screen(&Interrupt::never()).unwrap();
        let ball = screen.ball_filter(
            "kt",
            2,
            &alphabet(&session),
            &bounds,
            std::time::Duration::ZERO,
        );
        assert!(matches!(ball, crate::screen::Ball::Stopped), "{ball:?}");
    }

    #[test]
    fn a_guessing_session_with_a_pattern_root_keeps_its_screen_and_edit_two() {
        let pattern = include_str!("../../tests/data/screen-guess-pattern-grammar.xml");
        let session =
            Session::open_hc_xml(pattern, EngineConfig::cli().with_guess(Some(true))).unwrap();
        assert!(session
            .screen(&Interrupt::never())
            .unwrap()
            .refusal()
            .is_none());
        let answer = ask(&session, json!({"word": "gad", "maxEdits": 2}));
        assert_eq!(answer["screen"], json!(ScreenState::Used), "{answer}");
        assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
        // Pruning for suggest runs without the Σ* guess overlay, so a guess-only word is rejected while `ga` is kept.
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let rejected = crate::ops::suggest_screen::screen_rejects_words(
            &session,
            0,
            &bounds,
            ["ga", "gad", "gag"].into_iter(),
            3,
            || false,
        );
        assert_eq!(rejected, vec![false, false, true]);
    }

    #[test]
    fn structured_d2_recovers_typos_when_screen_is_refused() {
        let session = Session::open_hc_xml(
            include_str!("../../tests/data/suggest-diacritic.xml"),
            EngineConfig::cli(),
        )
        .unwrap();
        let _ = session.screen(&Interrupt::never());
        // `mof` (longswapchar), `omf` (movechar), and `fofom` (doubletwochars) are all d=2 from `fom` with no edit-1 hit.
        for typo in ["mof", "omf", "fofom"] {
            let answer = ask(&session, json!({"word": typo, "maxEdits": 2}));
            assert_eq!(answer["screen"], json!(ScreenState::Refused), "{answer}");
            assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
            let hits = answer["results"][0]["suggestions"].as_array().unwrap();
            assert!(
                hits.iter().any(|s| s["word"] == "fom" && s["edits"] == 2),
                "{typo}: {answer}"
            );
        }
        // Costed path with a refused screen also runs the structured d=2 fast-path.
        let table = json!({
            "schema": "pangloss.costTable",
            "schemaVersion": 1,
            "id": "d2-refused",
            "version": "1",
            "source": "user",
            "defaultCosts": {"sub": 0.5, "ins": 1.0, "del": 1.0, "trans": 1.0}
        });
        let costed = ask(
            &session,
            json!({"word": "mof", "maxEdits": 2, "costTable": table}),
        );
        assert_eq!(costed["screen"], json!(ScreenState::Refused), "{costed}");
        let hits = costed["results"][0]["suggestions"].as_array().unwrap();
        assert!(
            hits.iter()
                .any(|s| s["word"] == "fom" && s["edits"] == 2 && s["cost"] == 102.0),
            "{costed}"
        );
    }

    #[test]
    fn parse_only_budget_tracks_tried_and_stops_at_max_candidates() {
        let session = Session::open_hc_xml(
            include_str!("../../tests/data/suggest-diacritic.xml"),
            EngineConfig::cli(),
        )
        .unwrap();
        let _ = session.screen(&Interrupt::never());
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let scorer = crate::ranking::WeightedLinearScorer::default_static();
        let signals = crate::ranking::SignalStore::empty();
        let mut search = super::super::Search::new(
            &session,
            0,
            &bounds,
            super::super::Screening {
                stage: None,
                state: ScreenState::Used,
                ball: false,
                scorer,
                signals: &signals,
            },
            web_time::Instant::now(),
            web_time::Duration::from_secs(10),
            5,
        );
        search.set_work_limit(Some(2));
        let alphabet = alphabet(&session);
        let mut seen = std::collections::HashSet::from(["zzq".to_string()]);
        let edit1 = crate::candidates::tier1("zzq", &alphabet, &mut seen);
        let cands = edit1.into_iter().map(|word| crate::candidates::Candidate {
            word,
            kind: crate::candidates::Kind::Edit,
            edits: 1,
            cost: crate::cost_table::UNIT,
        });
        assert!(!search.run_tier(cands, true));
        assert_eq!(search.tried, 2);
        assert_eq!(search.budget.snapshot().spent_parses, 2);
        assert_eq!(search.stop, Some(crate::StopReason::WorkLimit));
    }

    #[test]
    fn screen_rejects_records_spent_screens_without_charging_max_candidates() {
        let session = guessing(EngineConfig::cli());
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let scorer = crate::ranking::WeightedLinearScorer::default_static();
        let signals = crate::ranking::SignalStore::empty();
        let mut search = super::super::Search::new(
            &session,
            0,
            &bounds,
            super::super::Screening {
                stage: None,
                state: ScreenState::Used,
                ball: false,
                scorer,
                signals: &signals,
            },
            web_time::Instant::now(),
            web_time::Duration::from_secs(10),
            5,
        );
        search.set_work_limit(Some(3));
        let chunk = vec![
            crate::candidates::Candidate {
                word: "tta".to_string(),
                kind: crate::candidates::Kind::Edit,
                edits: 1,
                cost: crate::cost_table::UNIT,
            },
            crate::candidates::Candidate {
                word: "kka".to_string(),
                kind: crate::candidates::Kind::Edit,
                edits: 1,
                cost: crate::cost_table::UNIT,
            },
        ];
        let _ = search.screen_rejects(&chunk);
        let snap = search.budget.snapshot();
        assert_eq!(snap.spent_screens, 2);
        assert_eq!(snap.spent_parses, 0);
        assert_eq!(snap.total_spent, 0);
        assert_eq!(search.budget.remaining_total(), 3);
    }

    #[test]
    fn ball_screen_edit2_filter_deactivates_root_ngram_stage() {
        use crate::ops::suggest_budget::{
            BudgetConfig, StageMask, SuggestStage, SuggestWorkBudget,
        };
        let session = guessing(EngineConfig::cli());
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let scorer = crate::ranking::WeightedLinearScorer::default_static();
        let signals = crate::ranking::SignalStore::empty();
        let mut search = super::super::Search::new(
            &session,
            0,
            &bounds,
            super::super::Screening {
                stage: None,
                state: ScreenState::Used,
                ball: true,
                scorer,
                signals: &signals,
            },
            web_time::Instant::now(),
            web_time::Duration::from_secs(10),
            5,
        );
        search.budget = SuggestWorkBudget::new(
            BudgetConfig::default_anytime(Some(600)),
            StageMask::for_request(2, 2, true),
        );
        assert_eq!(search.budget.remaining_for(SuggestStage::Edit2), 536);
        let alphabet = alphabet(&session);
        search.ball_screen("kt", &alphabet, 2, web_time::Duration::from_secs(5));
        assert!(search.ball.is_some(), "expected edit-2 ball filter for kt");
        assert_eq!(
            search.budget.snapshot().effective_reserves[SuggestStage::RootNgram as usize],
            0
        );
        assert_eq!(search.budget.remaining_for(SuggestStage::Edit2), 600);
    }
}
