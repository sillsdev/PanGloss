use rustc_hash::FxHashSet;

use super::*;
use crate::budget::BuildMeter;
use crate::layer::{Input, NfaBuilder, Output, Tag};

fn test_layers() -> Vec<NfaLayer> {
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("lex", 4, &mut meter);
    let s0 = b.add_state(false).unwrap();
    let s1 = b.add_state(false).unwrap();
    let s2 = b.add_state(true).unwrap();
    let s3 = b.add_state(true).unwrap();
    b.set_start(s0);
    // Path 1: token 0 tagged root(10) then token 1 -> accepts "0,1"
    b.add_arc(
        s0,
        Input::Tok(0),
        Output::Tok(0),
        s1,
        &[Tag::root(10)],
        0,
        0,
    )
    .unwrap();
    b.add_arc(s1, Input::Tok(1), Output::Tok(1), s2, &[], 0, 0)
        .unwrap();
    // Path 2: token 2 tagged root(20) -> accepts "2"
    b.add_arc(
        s0,
        Input::Tok(2),
        Output::Tok(2),
        s3,
        &[Tag::root(20)],
        0,
        0,
    )
    .unwrap();
    vec![b.finish()]
}

fn tag_mark(tag: u32) -> MarkSpec {
    let mut tags = FxHashSet::default();
    tags.insert(Tag::root(tag));
    MarkSpec {
        tags,
        any_nonhead: false,
        changed_layers: Vec::new(),
    }
}

#[test]
fn magg_pre_filter_matches_direct_execution_across_threads() {
    let layers = test_layers();
    let w0 = [0u32, 1];
    let w1 = [2u32];
    let w2 = [3u32];
    let words = [Some(&w0[..]), Some(&w1[..]), None, Some(&w2[..])];
    let plain_no = [false, false, false, true];
    let needs = BitSet::filled(words.len(), true);
    // Five eligible passes triggers Phase 1 M_agg (>= MAGG_MIN_QUERIES).
    let tasks: Vec<QueryTask> = [10, 20, 30, 10, 20]
        .into_iter()
        .map(|t| QueryTask {
            passes: vec![QueryPass {
                mark: tag_mark(t),
                needs: needs.clone(),
            }],
        })
        .collect();

    let direct = QueryEngine::run(
        &layers,
        &words,
        &tasks,
        &plain_no,
        QueryEngineConfig::default().with_skip_magg(true),
        &Interrupt::never(),
    );
    assert!(direct.stopped.is_none());

    for threads in [1, 2] {
        let magg = QueryEngine::run(
            &layers,
            &words,
            &tasks,
            &plain_no,
            QueryEngineConfig::default().with_threads(threads),
            &Interrupt::never(),
        );
        assert!(magg.stopped.is_none());
        for (got, want) in magg.queries.iter().zip(&direct.queries) {
            assert_eq!(got.answers, want.answers, "threads={threads}");
            assert_eq!(got.pass_counts, want.pass_counts, "threads={threads}");
            assert_eq!(got.finished_passes, 1);
        }
    }
    assert_eq!(direct.queries[0].answers[0], Some(QueryAnswer::Maybe));
    assert_eq!(direct.queries[0].answers[1], Some(QueryAnswer::No));
    assert_eq!(direct.queries[0].answers[2], None);
    assert_eq!(direct.queries[0].answers[3], Some(QueryAnswer::No));
}

#[test]
fn interrupted_run_reports_stop_reason() {
    let layers = test_layers();
    let w0 = [0u32, 1];
    let words = [Some(&w0[..])];
    let tasks = vec![QueryTask {
        passes: vec![QueryPass {
            mark: tag_mark(10),
            needs: BitSet::filled(1, true),
        }],
    }];
    let stop = Interrupt::from_poll(|| Some(InterruptReason::Cancelled));
    let outcome = QueryEngine::run(
        &layers,
        &words,
        &tasks,
        &[false],
        QueryEngineConfig::default(),
        &stop,
    );
    assert_eq!(outcome.stopped, Some(InterruptReason::Cancelled));
    assert_eq!(outcome.queries[0].finished_passes, 0);
    assert!(outcome.queries[0].answers.iter().all(Option::is_none));
}

#[test]
fn magg_partial_stop_clears_unfinished_answers() {
    let layers = test_layers();
    let w0 = [0u32, 1];
    let w_none = [3u32];
    let words = [Some(&w0[..]), Some(&w_none[..])];
    let needs = BitSet::filled(2, true);
    // Four distinct marks trigger Phase 1 M_agg; duplicates test grouped clearing on stop.
    let tasks: Vec<QueryTask> = [10, 20, 30, 40, 10, 20]
        .into_iter()
        .map(|t| QueryTask {
            passes: vec![QueryPass {
                mark: tag_mark(t),
                needs: needs.clone(),
            }],
        })
        .collect();
    // Let QueryBase::new and M_agg finish (first 5 polls), then stop during Phase 2.
    let polls = AtomicUsize::new(0);
    let stop = Interrupt::from_poll(move || {
        (polls.fetch_add(1, Ordering::Relaxed) >= 5).then_some(InterruptReason::Cancelled)
    });
    let outcome = QueryEngine::run(
        &layers,
        &words,
        &tasks,
        &[false, false],
        QueryEngineConfig::default(),
        &stop,
    );
    assert_eq!(outcome.stopped, Some(InterruptReason::Cancelled));
    for query in &outcome.queries {
        assert_eq!(query.finished_passes, 0);
        assert!(
            query.answers.iter().all(Option::is_none),
            "unfinished query must not retain partial M_agg `No` answers: {:?}",
            query.answers
        );
        assert_eq!(query.pass_counts, vec![[0; 3]]);
    }
}

#[test]
fn bitset_handles_word_boundary_lengths() {
    for len in [0usize, 1, 63, 64, 65, 1000] {
        let mut empty = BitSet::filled(len, false);
        assert_eq!(empty.len(), len);
        assert_eq!(empty.is_empty(), len == 0);
        assert!(!empty.any());
        assert!(empty.iter().all(|b| !b));

        let full = BitSet::filled(len, true);
        assert_eq!(full.len(), len);
        assert_eq!(full.any(), len > 0);
        assert!(full.iter().all(|b| b));
        for i in 0..len {
            assert!(full.get(i), "len={len}, i={i}");
        }

        if len > 0 {
            let last = len - 1;
            empty.set(0, true);
            empty.set(last, true);
            assert!(empty.any());
            assert!(empty.get(0));
            assert!(empty.get(last));
            for i in 1..last {
                assert!(!empty.get(i), "len={len}, i={i}");
            }
            empty.set(0, false);
            empty.set(last, false);
            assert!(!empty.any());

            let bools: Vec<bool> = (0..len).map(|i| i % 3 == 0 || i == last).collect();
            let from_b = BitSet::from_bools(&bools);
            assert_eq!(from_b.iter().collect::<Vec<_>>(), bools);
        }
        if len == 1000 {
            assert_eq!(empty.byte_len(), 16 * 8);
        }
    }
}

#[test]
fn small_set_table_bytes_batches_without_deadlock_and_guards_wave_overshoot() {
    let layers = test_layers();
    let w0 = [0u32, 1];
    let w1 = [2u32];
    let words = [Some(&w0[..]), Some(&w1[..])];
    let needs = BitSet::filled(words.len(), true);
    let tasks: Vec<QueryTask> = [10, 20, 30]
        .into_iter()
        .map(|t| QueryTask {
            passes: vec![QueryPass {
                mark: tag_mark(t),
                needs: needs.clone(),
            }],
        })
        .collect();
    let unbounded = QueryEngine::run(
        &layers,
        &words,
        &tasks,
        &[false, false],
        QueryEngineConfig::default().with_threads(4),
        &Interrupt::never(),
    );
    // Tiny budget (`1 B`) forces 1-query batches yet still makes progress.
    let tiny = QueryEngine::run(
        &layers,
        &words,
        &tasks,
        &[false, false],
        QueryEngineConfig::default()
            .with_threads(4)
            .with_set_table_bytes(1),
        &Interrupt::never(),
    );
    assert!(tiny.stopped.is_none());
    for (got, want) in tiny.queries.iter().zip(&unbounded.queries) {
        assert_eq!(got.answers, want.answers);
        assert_eq!(got.pass_counts, want.pass_counts);
        assert_eq!(got.finished_passes, 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut budget = WaveBudget {
            next: 0,
            end: 10,
            limit: 100,
            claimed: 80,
            built: 4,
            est_hint: 0,
            in_flight: 0,
            seen: FxHashSet::default(),
        };
        // `est = 20`: one more query fits (`80 + 20 <= 100`), a second would overshoot (`80 + 40 > 100`).
        assert_eq!(budget.try_claim(), Some(0));
        assert_eq!(budget.try_claim(), None);

        // Empty budget always allows the first probe query so huge single queries never deadlock.
        let mut empty = WaveBudget {
            next: 0,
            end: 3,
            limit: 1,
            claimed: 0,
            built: 0,
            est_hint: 0,
            in_flight: 0,
            seen: FxHashSet::default(),
        };
        assert_eq!(empty.try_claim(), Some(0));
        assert_eq!(empty.try_claim(), None);
    }
}

#[test]
fn wave_flushes_partial_batch_when_single_query_exceeds_half_budget() {
    let layers = test_layers();
    let base = QueryBase::new(&layers, QueryCaps::default(), &Interrupt::never()).unwrap();
    let mut seen = FxHashSet::default();
    let q0 = base
        .build_query(&tag_mark(10), &Interrupt::never())
        .unwrap();
    let q0_bytes = q0.add_distinct_table_bytes(&mut seen);
    assert!(
        q0_bytes >= 2,
        "expected non-trivial table bytes: {q0_bytes}"
    );
    // Strictly in `(limit / 2, limit)` so wave 1 keeps `q0` unflushed and wave 2's `try_claim` returns `None`.
    let limit = q0_bytes + q0_bytes / 2;
    assert!(q0_bytes < limit && q0_bytes.saturating_mul(2) > limit);

    let w0 = [0u32, 1];
    let w1 = [2u32];
    let words = [Some(&w0[..]), Some(&w1[..])];
    let needs = BitSet::filled(words.len(), true);
    let tasks: Vec<QueryTask> = [10, 20, 30]
        .into_iter()
        .map(|t| QueryTask {
            passes: vec![QueryPass {
                mark: tag_mark(t),
                needs: needs.clone(),
            }],
        })
        .collect();
    let unbounded = QueryEngine::run(
        &layers,
        &words,
        &tasks,
        &[false, false],
        QueryEngineConfig::default().with_threads(1),
        &Interrupt::never(),
    );
    let tight = QueryEngine::run(
        &layers,
        &words,
        &tasks,
        &[false, false],
        QueryEngineConfig::default()
            .with_threads(4)
            .with_set_table_bytes(limit),
        &Interrupt::never(),
    );
    assert!(tight.stopped.is_none());
    for (got, want) in tight.queries.iter().zip(&unbounded.queries) {
        assert_eq!(got.answers, want.answers);
        assert_eq!(got.pass_counts, want.pass_counts);
        assert_eq!(got.finished_passes, 1);
    }
}

#[test]
fn canonical_mark_dedup_groups_identical_specs_and_matches_single_runs() {
    let layers = test_layers();
    let w0 = [0u32, 1];
    let w1 = [2u32];
    let w2 = [3u32];
    let words = [Some(&w0[..]), Some(&w1[..]), Some(&w2[..])];
    let plain_no = [false, false, true];

    let mut tags_ab = FxHashSet::default();
    tags_ab.insert(Tag::root(10));
    tags_ab.insert(Tag::root(20));
    let mut tags_ba = FxHashSet::default();
    tags_ba.insert(Tag::root(20));
    tags_ba.insert(Tag::root(10));
    let mark_a = MarkSpec {
        tags: tags_ab,
        any_nonhead: false,
        changed_layers: Vec::new(),
    };
    let mark_b = MarkSpec {
        tags: tags_ba,
        any_nonhead: false,
        changed_layers: Vec::new(),
    };
    let mark_c = MarkSpec {
        tags: FxHashSet::default(),
        any_nonhead: false,
        changed_layers: vec![0, 0],
    };
    let mark_d = MarkSpec {
        tags: FxHashSet::default(),
        any_nonhead: false,
        changed_layers: vec![0],
    };
    let tasks = vec![
        QueryTask {
            passes: vec![QueryPass {
                mark: mark_a.clone(),
                needs: BitSet::from_bools(&[true, false, true]),
            }],
        },
        QueryTask {
            passes: vec![QueryPass {
                mark: mark_b,
                needs: BitSet::from_bools(&[false, true, false]),
            }],
        },
        QueryTask {
            passes: vec![QueryPass {
                mark: mark_a,
                needs: BitSet::from_bools(&[true, true, false]),
            }],
        },
        QueryTask {
            passes: vec![QueryPass {
                mark: mark_c,
                needs: BitSet::from_bools(&[true, false, true]),
            }],
        },
        QueryTask {
            passes: vec![QueryPass {
                mark: mark_d,
                needs: BitSet::from_bools(&[false, true, true]),
            }],
        },
    ];
    let jobs: Vec<FullPassJob<'_>> = tasks
        .iter()
        .enumerate()
        .map(|(qi, t)| FullPassJob {
            query_index: qi,
            pass_index: 0,
            mark: &t.passes[0].mark,
            needs: &t.passes[0].needs,
        })
        .collect();
    let groups = deduplicate_jobs(&jobs, words.len());
    assert_eq!(groups.len(), 2, "5 jobs collapse to 2 canonical marks");
    assert_eq!(groups[0].jobs.len(), 3);
    assert_eq!(groups[1].jobs.len(), 2);
    assert_eq!(
        groups[0].union_needs.iter().collect::<Vec<_>>(),
        vec![true, true, true]
    );

    let grouped = QueryEngine::run(
        &layers,
        &words,
        &tasks,
        &plain_no,
        QueryEngineConfig::default().with_threads(2),
        &Interrupt::never(),
    );
    assert!(grouped.stopped.is_none());
    for (i, task) in tasks.iter().enumerate() {
        let solo = QueryEngine::run(
            &layers,
            &words,
            std::slice::from_ref(task),
            &plain_no,
            QueryEngineConfig::default().with_skip_magg(true),
            &Interrupt::never(),
        );
        let got = &grouped.queries[i];
        let want = &solo.queries[0];
        assert_eq!(got.answers, want.answers, "task {i}");
        assert_eq!(got.pass_counts, want.pass_counts, "task {i}");
        assert_eq!(got.pass_refusals, want.pass_refusals, "task {i}");
        assert_eq!(got.carriers, want.carriers, "task {i}");
        assert_eq!(got.finished_passes, 1, "task {i}");
    }
}
