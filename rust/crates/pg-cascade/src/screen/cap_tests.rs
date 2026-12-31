//! Each loop of the screen stops at its cap with `Undecided`, never `No`.

use super::tests::nfa;
use super::*;

fn caps(max_bytes: u64, max_steps: u64) -> ScreenCaps {
    ScreenCaps {
        max_states: usize::MAX,
        max_bytes,
        max_steps,
    }
}

fn refs(layers: &[crate::NfaLayer]) -> Vec<&dyn Layer> {
    layers.iter().map(|l| l as &dyn Layer).collect()
}

/// Reads and writes any token of `{0, 1}`.
fn identity() -> crate::NfaLayer {
    nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    )
}

/// A chain of `n` states, each reading `0` and writing nothing; no state is final.
fn dead_chain(n: u32) -> crate::NfaLayer {
    let arcs: Vec<_> = (0..n - 1).map(|i| (i, Some(0), None, i + 1)).collect();
    nfa(2, &vec![false; n as usize], &arcs)
}

fn identity_table() -> Table {
    Table::read(&identity(), u64::MAX).unwrap()
}

#[test]
fn refinement_stops_at_the_step_cap() {
    let word = TokenNfa::word(&[0; 300]);
    let mut scratch = Scratch::default();
    let mut run = |max_steps| {
        scratch.labels.begin_word(2, None);
        let mut steps = 0;
        preimage(
            &identity_table(),
            &word,
            caps(u64::MAX, max_steps),
            0,
            &mut steps,
            None,
            &mut scratch,
        )
    };
    assert!(run(u64::MAX).is_ok());
    assert_eq!(run(5_000).err(), Some(ScreenReason::StepCap));
}

#[test]
fn a_long_word_stops_in_refinement_as_undecided() {
    // the layer next to the top is searched, not refined, so a second layer below it is the one refined; the early `Yes` would answer first, so it is off
    let layers = [identity(), identity(), identity()];
    let word = [0; 300];
    let mut full = Screen::new(&refs(&layers), ScreenCaps::default());
    full.mutation = Some(Mutation::NoWitness);
    assert_eq!(full.screen(&word), Screened::Yes);
    let mut tiny = Screen::new(&refs(&layers), caps(u64::MAX, 5_000));
    tiny.mutation = Some(Mutation::NoWitness);
    assert_eq!(
        tiny.screen(&word),
        Screened::Undecided(ScreenReason::StepCap)
    );
}

#[test]
fn a_long_word_stops_in_the_fused_search_as_undecided() {
    // two layers: the one next to the top is searched with the top, never refined
    let layers = [identity(), identity()];
    let word = [0; 300];
    let mut full = Screen::new(&refs(&layers), ScreenCaps::default());
    full.mutation = Some(Mutation::NoWitness);
    assert_eq!(full.screen(&word), Screened::Yes);
    assert_eq!(full.stats().preimages, 1, "{:?}", full.stats());
    let mut tiny = Screen::new(&refs(&layers), caps(u64::MAX, 200));
    tiny.mutation = Some(Mutation::NoWitness);
    assert_eq!(
        tiny.screen(&word),
        Screened::Undecided(ScreenReason::StepCap)
    );
    let mut small = Screen::new(&refs(&layers), caps(1, u64::MAX));
    small.mutation = Some(Mutation::NoWitness);
    assert_eq!(
        small.screen(&word),
        Screened::Undecided(ScreenReason::ByteCap)
    );
}

#[test]
fn the_top_layer_search_stops_at_the_step_cap() {
    let layers = [dead_chain(200)];
    let mut full = Screen::new(&refs(&layers), ScreenCaps::default());
    assert_eq!(full.screen(&[0]), Screened::No);
    assert!(full.stats().steps > 100, "{:?}", full.stats());
    let mut tiny = Screen::new(&refs(&layers), caps(u64::MAX, 50));
    assert_eq!(
        tiny.screen(&[0]),
        Screened::Undecided(ScreenReason::StepCap)
    );
}

#[test]
fn the_top_layer_search_stops_at_the_byte_cap() {
    let layers = [dead_chain(200)];
    let tables = Screen::new(&refs(&layers), ScreenCaps::default())
        .stats()
        .table_bytes;
    let mut tiny = Screen::new(&refs(&layers), caps(tables + 200, u64::MAX));
    assert_eq!(
        tiny.screen(&[0]),
        Screened::Undecided(ScreenReason::ByteCap)
    );
}

#[test]
fn the_raw_preimage_charges_its_dense_index() {
    // the word never matches the layer's output, so one node is reachable but the index holds 1000 x 1001 cells
    let arcs: Vec<_> = (0..999).map(|i| (i, Some(0), Some(1), i + 1)).collect();
    let layer = nfa(2, &vec![true; 1000], &arcs);
    let table = Table::read(&layer, u64::MAX).unwrap();
    let word = TokenNfa::word(&[0; 1000]);
    let mut scratch = Scratch::default();
    let mut run = |max_bytes| {
        scratch.labels.begin_word(2, None);
        let mut steps = 0;
        preimage(
            &table,
            &word,
            caps(max_bytes, u64::MAX),
            0,
            &mut steps,
            None,
            &mut scratch,
        )
    };
    assert!(run(u64::MAX).is_ok());
    assert_eq!(run(1 << 20).err(), Some(ScreenReason::ByteCap));
}

#[test]
fn the_raw_preimage_charges_its_rows() {
    let layers = [identity(), identity()];
    let tables = Screen::new(&refs(&layers), ScreenCaps::default())
        .stats()
        .table_bytes;
    let word = TokenNfa::word(&[0; 2000]);
    let table = Table::read(&layers[1], u64::MAX).unwrap();
    let held = word.bytes();
    let mut steps = 0;
    let room = caps(tables + held + 20_000, u64::MAX);
    let mut scratch = Scratch::default();
    scratch.labels.begin_word(2, None);
    assert_eq!(
        preimage(&table, &word, room, tables, &mut steps, None, &mut scratch).err(),
        Some(ScreenReason::ByteCap)
    );
}

#[test]
fn a_table_read_stops_inside_one_wide_state() {
    let arcs: Vec<_> = (0..2000).map(|i| (0, Some(i), Some(0), i + 1)).collect();
    let layer = nfa(2000, &[true; 2001], &arcs);
    let table = Table::read(&layer, u64::MAX).unwrap();
    assert!(table.bytes() > 20_000, "{}", table.bytes());
    assert_eq!(
        Table::read(&layer, 1_000).err(),
        Some(ScreenReason::ByteCap)
    );
    let layers = [layer];
    let mut screen = Screen::new(&refs(&layers), caps(1_000, u64::MAX));
    assert_eq!(screen.refusal(), Some(ScreenReason::ByteCap));
    assert_eq!(
        screen.screen(&[0]),
        Screened::Undecided(ScreenReason::ByteCap)
    );
}

#[test]
fn the_dense_and_the_hash_index_give_the_same_pre_image() {
    let layers = [identity(), identity()];
    let table = Table::read(&layers[1], u64::MAX).unwrap();
    let run = |limit: usize, word: &[u32]| {
        let mut scratch = Scratch::with_dense_limit(limit);
        scratch.labels.begin_word(2, None);
        let mut steps = 0;
        let out = preimage(
            &table,
            &TokenNfa::word(word),
            ScreenCaps::default(),
            0,
            &mut steps,
            None,
            &mut scratch,
        );
        (out.ok().unwrap(), steps)
    };
    for word in [&[0, 1, 1, 0][..], &[1][..], &[0; 40][..]] {
        let dense = run(DENSE_LIMIT, word);
        let hashed = run(0, word);
        assert!(
            dense.0 == hashed.0,
            "the two indexes built different automata"
        );
        assert_eq!(dense.1, hashed.1, "the two indexes counted different steps");
    }
}

#[test]
fn the_dense_stamped_index_and_hash_index_agree_across_wraparound_and_caps() {
    // Mix epsilon moves, narrow arcs, and multiple states so pre-images visit sparse subsets of q x s.
    let layer = nfa(
        3,
        &[false, false, true],
        &[
            (0, None, None, 1),
            (0, Some(0), Some(1), 1),
            (1, Some(1), Some(0), 2),
            (1, Some(2), None, 2),
            (2, Some(0), Some(0), 0),
            (2, Some(2), Some(2), 2),
        ],
    );
    let table = Table::read(&layer, u64::MAX).unwrap();
    let mut dense_scratch = Scratch::with_dense_limit(DENSE_LIMIT);
    dense_scratch.dense.set_stamp_for_test(u32::MAX - 2);
    let mut hash_scratch = Scratch::with_dense_limit(0);

    let words: &[&[u32]] = &[
        &[1, 0, 2],
        &[0; 25],
        &[2, 1, 0, 1, 2],
        &[1],
        &[],
        &[0, 1, 2, 0],
    ];
    for (idx, &word) in words.iter().enumerate() {
        let nfa_w = TokenNfa::word(word);
        // On idx == 1 (stamp reaches u32::MAX), trip StateCap mid-product before wrapping to 1 on idx == 2.
        let cap = if idx == 1 {
            ScreenCaps {
                max_states: 2,
                ..ScreenCaps::default()
            }
        } else {
            ScreenCaps::default()
        };
        dense_scratch.labels.begin_word(3, None);
        hash_scratch.labels.begin_word(3, None);
        let mut dense_steps = 0;
        let mut hash_steps = 0;
        let dense_out = preimage(
            &table,
            &nfa_w,
            cap,
            0,
            &mut dense_steps,
            None,
            &mut dense_scratch,
        );
        let hash_out = preimage(
            &table,
            &nfa_w,
            cap,
            0,
            &mut hash_steps,
            None,
            &mut hash_scratch,
        );
        assert!(
            dense_out == hash_out,
            "word {idx} differed across stamped dense and hash index"
        );
        assert_eq!(
            dense_steps, hash_steps,
            "word {idx} step counts differed across stamped dense and hash index"
        );
    }
}

#[test]
fn scratch_trim_excess_bounds_retained_capacity_and_preserves_correctness() {
    let arcs: Vec<_> = (0..19).map(|i| (i, Some(0), Some(0), i + 1)).collect();
    let layer = nfa(2, &[true; 20], &arcs);
    let table = Table::read(&layer, u64::MAX).unwrap();
    let mut scratch = Scratch::default();
    scratch.labels.begin_word(2, None);
    let mut steps = 0;
    let big = preimage(
        &table,
        &TokenNfa::word(&[0; 200]),
        ScreenCaps::default(),
        0,
        &mut steps,
        None,
        &mut scratch,
    );
    assert!(big.is_ok());
    assert!(scratch.dense.capacity() >= 20 * 201);

    scratch.trim_excess(20_000);
    assert!(
        scratch.dense.capacity() <= (20_000 / dense::DenseIndex::CELL_BYTES) as usize,
        "dense capacity stayed at {}",
        scratch.dense.capacity()
    );

    scratch.labels.begin_word(2, None);
    let mut steps_reused = 0;
    let reused = preimage(
        &table,
        &TokenNfa::word(&[0, 0]),
        ScreenCaps::default(),
        0,
        &mut steps_reused,
        None,
        &mut scratch,
    )
    .unwrap();
    let mut fresh = Scratch::default();
    fresh.labels.begin_word(2, None);
    let mut steps_fresh = 0;
    let expected = preimage(
        &table,
        &TokenNfa::word(&[0, 0]),
        ScreenCaps::default(),
        0,
        &mut steps_fresh,
        None,
        &mut fresh,
    )
    .unwrap();
    assert!(reused == expected && steps_reused == steps_fresh);
}

#[test]
fn a_reused_scratch_gives_the_answer_of_a_fresh_one_and_still_trips_the_byte_cap() {
    let layers = [identity(), identity()];
    let table = Table::read(&layers[1], u64::MAX).unwrap();
    let mut shared = Scratch::default();
    let go = |scratch: &mut Scratch, word: &[u32], max_bytes: u64| {
        scratch.labels.begin_word(2, None);
        let mut steps = 0;
        let out = preimage(
            &table,
            &TokenNfa::word(word),
            caps(max_bytes, u64::MAX),
            0,
            &mut steps,
            None,
            scratch,
        );
        (out.ok(), steps)
    };
    // a big word first fills the arena; a cap stops a second one half way; then small words follow
    assert!(go(&mut shared, &[0; 500], u64::MAX).0.is_some());
    assert!(go(&mut shared, &[0; 500], 20_000).0.is_none());
    for word in [&[1, 0][..], &[][..], &[0, 0, 1][..]] {
        let reused = go(&mut shared, word, u64::MAX);
        let fresh = go(&mut Scratch::default(), word, u64::MAX);
        assert!(reused.0 == fresh.0 && reused.1 == fresh.1);
    }
    assert!(go(&mut shared, &[0; 500], 20_000).0.is_none());
}

/// Over 130 tokens, a one-state layer that reads token `i` and writes `f(i)`.
fn wide_layer(f: impl Fn(u32) -> u32) -> crate::NfaLayer {
    let arcs: Vec<_> = (0..130).map(|i| (0, Some(i), Some(f(i)), 0)).collect();
    nfa(130, &[true], &arcs)
}

#[test]
fn a_cap_inside_a_block_on_set_labels_is_undecided_and_never_a_wrong_no() {
    // the middle layer maps every token to 0, so its pre-image of a word of zeros is a chain of 130-token set arcs
    let layers = [wide_layer(|i| i), wide_layer(|_| 0), wide_layer(|i| i)];
    let words: Vec<Vec<u32>> = vec![vec![0; 40], vec![0, 0], vec![5, 0], vec![0; 3]];
    let mut open = Screen::new(&refs(&layers), ScreenCaps::default());
    let tables = open.stats().table_bytes;
    let truth: Vec<Screened> = words.iter().map(|w| open.screen(w)).collect();
    assert_eq!(truth[0], Screened::Yes);
    assert_eq!(truth[2], Screened::No);
    let mut hit = 0;
    for room in [100, 1_000, 10_000, 100_000] {
        let mut capped = Screen::new(&refs(&layers), caps(tables + room, u64::MAX));
        for (w, want) in words.iter().zip(&truth) {
            match capped.screen(w) {
                Screened::Undecided(ScreenReason::ByteCap) => hit += 1,
                got => assert_eq!(got, *want, "a byte cap changed the answer of {w:?}"),
            }
        }
    }
    assert!(hit > 0, "no byte cap was reached");
}

/// Two identity layers under an identity top and a 300-token word: the early `Yes` has a 301-state automaton to test.
fn long_identity_word() -> (Vec<crate::NfaLayer>, Vec<u32>) {
    (vec![identity(), identity()], vec![0; 300])
}

#[test]
fn a_long_word_under_a_tiny_step_cap_is_yes_with_the_early_test_on_and_its_steps_count() {
    let (layers, word) = long_identity_word();
    let mut off = Screen::new(&refs(&layers), caps(u64::MAX, 200));
    off.mutation = Some(Mutation::NoWitness);
    assert_eq!(
        off.screen(&word),
        Screened::Undecided(ScreenReason::StepCap)
    );
    let mut on = Screen::new(&refs(&layers), caps(u64::MAX, 200));
    assert_eq!(on.screen(&word), Screened::Yes);
    assert_eq!(on.witness_hits, 1);
    // the early test's steps are counted, and are not charged to the word's cap
    assert!(on.stats().steps > 200, "{:?}", on.stats());
}

/// The top writes only `0`s and the word ends in `1`, so the early test misses and the full search fails late.
fn top_misses_the_word() -> (Vec<crate::NfaLayer>, Vec<u32>) {
    let top = nfa(2, &[true], &[(0, None, Some(0), 0)]);
    let mut word = vec![0; 299];
    word.push(1);
    (vec![top, identity(), identity()], word)
}

#[test]
fn an_early_test_that_misses_leaves_the_step_cap_undecided_never_no() {
    let (layers, word) = top_misses_the_word();
    let mut full = Screen::new(&refs(&layers), ScreenCaps::default());
    full.witness_min = 0;
    assert_eq!(full.screen(&word), Screened::No);
    assert_eq!(full.witness_hits, 0);
    for witness_max in [1, 300_000] {
        let mut tiny = Screen::new(&refs(&layers), caps(u64::MAX, 200));
        tiny.witness_min = 0;
        tiny.witness_max = witness_max;
        assert_eq!(
            tiny.screen(&word),
            Screened::Undecided(ScreenReason::StepCap),
            "witness_max {witness_max}"
        );
        assert_eq!(tiny.witness_hits, 0);
    }
}

#[test]
fn an_exhausted_early_test_gives_the_answer_the_pipeline_gives_without_it() {
    let (layers, word) = long_identity_word();
    for cap in [200, u64::MAX] {
        let mut off = Screen::new(&refs(&layers), caps(u64::MAX, cap));
        off.mutation = Some(Mutation::NoWitness);
        let expect = off.screen(&word);
        let mut starved = Screen::new(&refs(&layers), caps(u64::MAX, cap));
        starved.witness_min = 0;
        starved.witness_max = 1;
        assert_eq!(starved.screen(&word), expect, "cap {cap}");
        assert_eq!(starved.witness_hits, 0, "cap {cap}");
    }
}

#[test]
fn cooperative_stop_aborts_refinement_fused_and_top_search() {
    // Refinement (3 layers, NoWitness).
    let layers3 = [identity(), identity(), identity()];
    let word = [0; 300];
    let mut refine = Screen::new(&refs(&layers3), ScreenCaps::default());
    refine.mutation = Some(Mutation::NoWitness);
    assert_eq!(
        refine.screen_with_stop(&word, u64::MAX, &mut |_| true),
        None
    );
    assert_eq!(refine.stats().no, 0);
    assert_eq!(refine.stats().yes, 0);

    // Cooperative stop never triggers CapAnswersNo.
    let mut no_fault = Screen::new(&refs(&layers3), ScreenCaps::default());
    no_fault.mutation = Some(Mutation::CapAnswersNo);
    assert_eq!(
        no_fault.screen_with_stop(&word, u64::MAX, &mut |_| true),
        None
    );
    assert_eq!(no_fault.stats().no, 0);

    // Fused search (2 layers, NoWitness): stop on poll #1 finishes mid-word with fewer steps.
    let layers2 = [identity(), identity()];
    let mut full_fused = Screen::new(&refs(&layers2), ScreenCaps::default());
    full_fused.mutation = Some(Mutation::NoWitness);
    assert_eq!(full_fused.screen(&word), Screened::Yes);
    let mut stopped_fused = Screen::new(&refs(&layers2), ScreenCaps::default());
    stopped_fused.mutation = Some(Mutation::NoWitness);
    let mut polls = 0usize;
    let out = stopped_fused.screen_with_stop(&word, u64::MAX, &mut |_| {
        polls += 1;
        polls >= 1
    });
    assert_eq!(out, None);
    assert_eq!(stopped_fused.stats().no, 0);
    assert!(stopped_fused.stats().steps < full_fused.stats().steps);

    // Top-layer search (1 layer, dead chain > 256 nodes): stops mid-DFS at poll #2.
    let top_only = [dead_chain(600)];
    let mut full_top = Screen::new(&refs(&top_only), ScreenCaps::default());
    assert_eq!(full_top.screen(&[0]), Screened::No);
    let mut stopped_top = Screen::new(&refs(&top_only), ScreenCaps::default());
    let mut top_polls = 0usize;
    let top_out = stopped_top.screen_with_stop(&[0], u64::MAX, &mut |_| {
        top_polls += 1;
        top_polls >= 2
    });
    assert_eq!(top_out, None);
    assert_eq!(stopped_top.stats().no, 0);
    assert_eq!(top_polls, 2);
    assert!(stopped_top.stats().steps < full_top.stats().steps);
}

#[test]
fn screen_with_stop_tightens_step_cap_and_restores_default() {
    let layers = [identity(), identity(), identity()];
    let word = [0; 300];
    let mut screen = Screen::new(&refs(&layers), ScreenCaps::default());
    screen.mutation = Some(Mutation::NoWitness);
    assert_eq!(
        screen.screen_with_stop(&word, 5_000, &mut |_| false),
        Some(Screened::Undecided(ScreenReason::StepCap))
    );
    // Subsequent `screen` sees the restored default step cap.
    assert_eq!(screen.screen(&word), Screened::Yes);

    // A caller passing a larger `max_steps` cannot loosen the screen's own cap.
    let mut tight = Screen::new(&refs(&layers), caps(u64::MAX, 5_000));
    tight.mutation = Some(Mutation::NoWitness);
    assert_eq!(
        tight.screen_with_stop(&word, u64::MAX, &mut |_| false),
        Some(Screened::Undecided(ScreenReason::StepCap))
    );
}

#[test]
fn cooperative_stop_aborts_witness_early_test() {
    let (layers, word) = long_identity_word();
    let mut screen = Screen::new(&refs(&layers), ScreenCaps::default());
    screen.witness_min = 0;
    assert_eq!(
        screen.screen_with_stop(&word, u64::MAX, &mut |_| true),
        None
    );
    assert_eq!(screen.witness_hits, 0);
    assert_eq!(screen.stats().yes, 0);
    assert_eq!(screen.stats().no, 0);
}
