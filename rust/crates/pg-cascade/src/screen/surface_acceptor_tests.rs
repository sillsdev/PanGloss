use std::sync::Arc;

use super::ball::Ball;
use super::surface_acceptor::{SurfaceBallPhase, SurfaceBallStop, SurfaceBuildCaps, SurfaceNfa};
use super::table::EPS;
use super::{BallOutcome, Screen, ScreenCaps, ScreenReason, Screened};
use crate::codec::DecodeLimits;
use crate::layer::{Input, NfaBuilder, NfaLayer, Output, ReduceCaps, ScreenLayers, Token};
use crate::{BuildMeter, Interrupt};

fn layer_from_arcs(
    universe: u32,
    states: usize,
    finals: &[u32],
    arcs: &[(u32, u32, u32, u32)],
) -> NfaLayer {
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("test", universe, &mut meter);
    for s in 0..states as u32 {
        b.add_state(finals.contains(&s)).unwrap();
    }
    b.set_start(0);
    for &(from, inp, out, to) in arcs {
        let i = if inp == EPS {
            Input::Eps
        } else {
            Input::Tok(inp)
        };
        let o = if out == EPS {
            Output::Eps
        } else {
            Output::Tok(out)
        };
        b.add_arc(from, i, o, to, &[], 0, 0).unwrap();
    }
    b.finish()
}

#[test]
fn surface_nfa_matches_screen_and_codec_round_trips() {
    // Layer 0 writes "ab" or "ac"; layer 1 deletes "b" or rewrites "c" -> "d".
    let l0 = layer_from_arcs(
        4,
        4,
        &[2, 3],
        &[(0, EPS, 0, 1), (1, EPS, 1, 2), (1, EPS, 2, 3)],
    );
    let l1 = layer_from_arcs(4, 1, &[0], &[(0, 0, 0, 0), (0, 1, EPS, 0), (0, 2, 3, 0)]);
    let raw = vec![l0, l1];
    let reduced = ScreenLayers::build_per_layer(&raw, ReduceCaps::default());
    let mut screen = Screen::new(&reduced.refs(), ScreenCaps::default());
    assert!(screen
        .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap());
    assert!(screen.has_surface_nfa());

    let mut tier2 = screen.fork();
    tier2.surface = Arc::new(None);
    for len in 0..=4 {
        let total = 4usize.pow(len as u32);
        for mut code in 0..total {
            let mut w = Vec::with_capacity(len);
            for _ in 0..len {
                w.push((code % 4) as Token);
                code /= 4;
            }
            assert_eq!(screen.screen(&w), tier2.screen(&w), "word {w:?}");
        }
    }
    assert_eq!(screen.screen(&[0]), Screened::Yes);
    assert_eq!(screen.screen(&[0, 3]), Screened::Yes);
    assert_eq!(screen.screen(&[0, 1]), Screened::No);
    assert_eq!(screen.screen(&[0, 2]), Screened::No);

    let encoded = screen.encode_tables().expect("encodes");
    let mut decoded =
        Screen::decode_tables(&encoded, DecodeLimits::default(), ScreenCaps::default())
            .expect("decodes");
    assert!(decoded.has_surface_nfa());
    assert_eq!(decoded.surface_nfa_bytes(), screen.surface_nfa_bytes());
    assert_eq!(decoded.screen(&[0]), Screened::Yes);
    assert_eq!(decoded.screen(&[0, 3]), Screened::Yes);
    assert_eq!(decoded.screen(&[0, 2]), Screened::No);
}

#[test]
fn surface_nfa_survivors_match_ball_run_and_respect_caps() {
    let l0 = layer_from_arcs(
        4,
        5,
        &[2, 4],
        &[
            (0, EPS, 0, 1),
            (1, EPS, 1, 2),
            (0, EPS, 0, 3),
            (3, EPS, 2, 4),
        ],
    );
    let l1 = layer_from_arcs(4, 1, &[0], &[(0, 0, 0, 0), (0, 1, 1, 0), (0, 2, 3, 0)]);
    let raw = vec![l0, l1];
    let reduced = ScreenLayers::build_per_layer(&raw, ReduceCaps::default());
    let mut screen = Screen::new(&reduced.refs(), ScreenCaps::default());
    assert!(screen
        .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap());

    // Deliberately unsorted arc order in `ball.arcs[1]`.
    let ball = Ball {
        finals: vec![false, false, true],
        arcs: vec![vec![(0, 1)], vec![(3, 2), (1, 2), (2, 2)], vec![]],
    };
    let got = screen
        .surface_survivors_stoppable(&ball, 100, 8, &mut || false)
        .expect("surface active")
        .expect("uncapped");
    let want = match screen.screen_ball(&ball, &mut |_| false) {
        BallOutcome::Survivors(b) => b.strings(100, 8).unwrap(),
        _ => panic!("expected survivors"),
    };
    assert_eq!(got, want);
    assert_eq!(got, vec![vec![0, 1], vec![0, 3]]);

    assert_eq!(
        screen.surface_survivors_stoppable_with_phase(&ball, 1, 8, &mut || false),
        Some((
            Err(SurfaceBallStop::Capped),
            Some(SurfaceBallPhase::Strings)
        ))
    );
    assert_eq!(
        screen.surface_survivors_stoppable_with_phase(&ball, 100, 1, &mut || false),
        Some((
            Err(SurfaceBallStop::Capped),
            Some(SurfaceBallPhase::Strings)
        ))
    );
    assert_eq!(
        screen.surface_survivors_stoppable_with_phase(&ball, 100, 8, &mut || true),
        Some((
            Err(SurfaceBallStop::Stopped),
            Some(SurfaceBallPhase::Forward)
        ))
    );
    let mut step_capped = screen.fork();
    step_capped.caps.max_steps = 1;
    assert_eq!(
        step_capped.screen(&[0, 3]),
        Screened::Undecided(ScreenReason::StepCap)
    );
    assert_eq!(
        step_capped.surface_survivors_stoppable_with_phase(&ball, 100, 8, &mut || false),
        Some((
            Err(SurfaceBallStop::StepCap),
            Some(SurfaceBallPhase::Forward)
        ))
    );
    let mut byte_capped = screen.fork();
    byte_capped.caps.max_bytes = 1;
    assert_eq!(
        byte_capped.screen(&[0, 3]),
        Screened::Undecided(ScreenReason::ByteCap)
    );
    assert_eq!(
        byte_capped.surface_survivors_stoppable_with_phase(&ball, 100, 8, &mut || false),
        Some((
            Err(SurfaceBallStop::ByteCap),
            Some(SurfaceBallPhase::Forward)
        ))
    );
}

#[test]
fn surface_nfa_respects_build_budgets_and_codec_rejects_bad_bytes() {
    let l0 = layer_from_arcs(2, 2, &[1], &[(0, EPS, 0, 1)]);
    let l1 = layer_from_arcs(2, 1, &[0], &[(0, 0, 1, 0)]);
    let raw = vec![l0, l1];
    let reduced = ScreenLayers::build_per_layer(&raw, ReduceCaps::default());
    let mut screen = Screen::new(&reduced.refs(), ScreenCaps::default());
    let tiny = SurfaceBuildCaps {
        max_bytes: 8,
        ..SurfaceBuildCaps::default()
    };
    assert!(!screen.add_surface_nfa(tiny, &Interrupt::never()).unwrap());
    assert!(!screen.has_surface_nfa());

    let too_many_layers = SurfaceBuildCaps {
        max_layers: 1,
        ..SurfaceBuildCaps::default()
    };
    assert!(!screen
        .add_surface_nfa(too_many_layers, &Interrupt::never())
        .unwrap());

    assert!(screen
        .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap());
    let mut encoded = Vec::new();
    let nfa = (*screen.surface).as_ref().unwrap();
    nfa.encode_into(&mut encoded);
    assert_eq!(encoded.len() as u64, nfa.serialized_bytes());
    let (round, used) =
        SurfaceNfa::decode_from(&encoded, 2, DecodeLimits::default(), 1024).unwrap();
    assert_eq!(used, encoded.len());
    assert_eq!(&round, nfa);
    assert!(SurfaceNfa::decode_from(
        &encoded[..encoded.len() - 1],
        2,
        DecodeLimits::default(),
        1024
    )
    .is_err());
    assert!(SurfaceNfa::decode_from(&encoded, 3, DecodeLimits::default(), 1024).is_err());
    assert!(SurfaceNfa::decode_from(
        &encoded,
        2,
        DecodeLimits::default(),
        encoded.len() as u64 - 1
    )
    .is_err());
    assert!(SurfaceNfa::decode_from(
        &encoded,
        2,
        DecodeLimits {
            max_states: 1,
            ..DecodeLimits::default()
        },
        1024
    )
    .is_err());
}

#[test]
fn surface_nfa_does_not_suppress_guess_top_and_stays_active_without_it() {
    use super::extra_top::ExtraTop;

    // Base lexicon accepts only [0]; [0, 3] requires the Σ* guess_top overlay.
    let l0 = layer_from_arcs(4, 2, &[1], &[(0, EPS, 0, 1)]);
    let l1 = layer_from_arcs(4, 1, &[0], &[(0, 0, 0, 0), (0, 3, 3, 0)]);
    let raw = vec![l0, l1];
    let reduced = ScreenLayers::build_per_layer(&raw, ReduceCaps::default());
    let mut screen = Screen::new(&reduced.refs(), ScreenCaps::default());
    assert!(screen
        .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap());
    assert!(screen.has_surface_nfa());
    assert_eq!(screen.screen(&[0, 3]), Screened::No);

    let guess = ExtraTop::sigma_star(4).expect("sigma_star fits");
    screen.set_guess_top(guess).unwrap();
    assert_eq!(screen.screen(&[0]), Screened::Yes);
    assert_eq!(screen.screen(&[0, 3]), Screened::Yes);
    assert!(screen.encode_tables().is_none());

    let ball = Ball {
        finals: vec![false, false, true],
        arcs: vec![vec![(0, 1)], vec![(3, 2)], vec![]],
    };
    assert!(screen
        .surface_survivors_stoppable(&ball, 16, 4, &mut || false)
        .is_none());

    screen.reset_top();
    assert_eq!(screen.screen(&[0, 3]), Screened::Yes);
    assert!(screen
        .surface_survivors_stoppable(&ball, 16, 4, &mut || false)
        .is_none());

    // Plain fork preserves both guess_top and surface.
    let mut forked = screen.fork();
    assert!(forked.has_surface_nfa());
    assert_eq!(forked.screen(&[0, 3]), Screened::Yes);

    // Non-guessing fork drops guess_top while keeping the base SurfaceNfa fast path.
    let mut unguessed = screen.fork_without_guess_top();
    assert!(unguessed.has_surface_nfa());
    assert_eq!(unguessed.screen(&[0]), Screened::Yes);
    assert_eq!(unguessed.screen(&[0, 3]), Screened::No);
    assert_eq!(
        unguessed.surface_survivors_stoppable(&ball, 16, 4, &mut || false),
        Some(Ok(vec![]))
    );
    let encoded = unguessed.encode_tables().expect("base screen encodes");
    let mut decoded =
        Screen::decode_tables(&encoded, DecodeLimits::default(), ScreenCaps::default()).unwrap();
    assert!(decoded.has_surface_nfa());
    decoded.drop_surface_nfa();
    assert!(!decoded.has_surface_nfa());
    assert!(decoded.surface_nfa_bytes().is_none());
    assert_eq!(decoded.screen(&[0]), Screened::Yes);
    assert_eq!(decoded.screen(&[0, 3]), Screened::No);
}

#[test]
fn surface_nfa_matches_tier2_on_random_multilayer_cascades() {
    use super::set_arc_tests::shape_layer;
    use crate::tests::Rng;

    let mut rng = Rng(0x5EED_CAFE_1234_5678);
    let uni = 3u32;
    for case in 0..80 {
        let depth = 1 + (rng.below(4) as usize);
        let raw: Vec<NfaLayer> = (0..depth)
            .map(|_| shape_layer(&mut rng, uni, true))
            .collect();
        let reduced = ScreenLayers::build_per_layer(&raw, ReduceCaps::default());
        let mut tier1 = Screen::new(&reduced.refs(), ScreenCaps::default());
        assert!(
            tier1
                .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
                .unwrap(),
            "case {case}: expected surface NFA"
        );
        let mut tier2 = tier1.fork();
        tier2.drop_surface_nfa();
        for len in 0..=5 {
            let total = (uni as usize).pow(len as u32);
            for mut code in 0..total {
                let mut w = Vec::with_capacity(len);
                for _ in 0..len {
                    w.push((code % uni as usize) as Token);
                    code /= uni as usize;
                }
                assert_eq!(
                    tier1.screen(&w),
                    tier2.screen(&w),
                    "case {case}, depth {depth}, word {w:?}"
                );
            }
        }
    }
}

#[test]
fn surface_nfa_handles_wide_unexpanded_sets_and_repeated_layers() {
    use crate::TokenSet;

    // Input sets > 64 and Any pairs > 256 force unexpanded `WideArc` paths for all `WideOut` variants.
    let uni = 160u32;
    let first: Vec<u32> = (0..66).collect();
    let second: Vec<u32> = (66..132).collect();
    let set_outs: Vec<u32> = (132..152).collect();
    let tok_out = 155u32;

    let mut meter = BuildMeter::default_limits();
    let mut b0 = NfaBuilder::new("l0", uni, &mut meter);
    b0.add_state(false).unwrap();
    b0.add_state(true).unwrap();
    b0.set_start(0);
    let s_first = b0.add_set(TokenSet::from_tokens(uni, &first)).unwrap();
    let s_second = b0.add_set(TokenSet::from_tokens(uni, &second)).unwrap();
    b0.add_arc(0, Input::Class(s_first), Output::Same, 1, &[], 0, 0)
        .unwrap();
    b0.add_arc(0, Input::Class(s_second), Output::Same, 1, &[], 0, 0)
        .unwrap();
    let l0 = b0.finish();

    let mut b1 = NfaBuilder::new("l1", uni, &mut meter);
    b1.add_state(false).unwrap();
    b1.add_state(true).unwrap();
    b1.set_start(0);
    let s_first = b1.add_set(TokenSet::from_tokens(uni, &first)).unwrap();
    let s_second = b1.add_set(TokenSet::from_tokens(uni, &second)).unwrap();
    let s_out = b1.add_set(TokenSet::from_tokens(uni, &set_outs)).unwrap();
    // Disjoint input classes ensure `WideOut::Eps`, `Same`, `Tok`, and `Set` cannot mask each other.
    b1.add_arc(0, Input::Class(s_first), Output::Eps, 1, &[], 0, 0)
        .unwrap();
    for &t in &set_outs {
        b1.add_arc(0, Input::Class(s_first), Output::Tok(t), 1, &[], 0, 0)
            .unwrap();
    }
    b1.add_arc(0, Input::Class(s_second), Output::Same, 1, &[], 0, 0)
        .unwrap();
    b1.add_arc(
        0,
        Input::Class(s_second),
        Output::Tok(tok_out),
        1,
        &[],
        0,
        0,
    )
    .unwrap();
    // Second wide layer keeps every output alive so repeated stacks also exercise wide arcs.
    b1.add_arc(1, Input::Class(s_out), Output::Same, 1, &[], 0, 0)
        .unwrap();
    let l1 = b1.finish();

    let raw = vec![l0, l1];
    let reduced = ScreenLayers::build_per_layer(&raw, ReduceCaps::default());
    let refs = reduced.refs();
    let mut tier1 = Screen::new(&[refs[0], refs[1]], ScreenCaps::default());
    assert!(tier1
        .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap());
    let mut tier2 = tier1.fork();
    tier2.drop_surface_nfa();
    for w in [
        &[][..],
        &[0],
        &[65],
        &[66],
        &[131],
        &[132],
        &[151],
        &[152],
        &[155],
        &[156],
    ] {
        assert_eq!(tier1.screen(w), tier2.screen(w), "single layer word {w:?}");
    }
    assert_eq!(tier1.screen(&[]), Screened::Yes);
    assert_eq!(tier1.screen(&[132]), Screened::Yes);
    assert_eq!(tier1.screen(&[66]), Screened::Yes);
    assert_eq!(tier1.screen(&[155]), Screened::Yes);
    assert_eq!(tier1.screen(&[0]), Screened::No);
    assert_eq!(tier1.screen(&[152]), Screened::No);

    let stack = [refs[0], refs[1], refs[1], refs[1]];
    let mut rep1 = Screen::new(&stack, ScreenCaps::default());
    assert!(rep1
        .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap());
    let mut rep2 = rep1.fork();
    rep2.drop_surface_nfa();
    for w in [&[][..], &[0], &[66], &[132], &[155]] {
        assert_eq!(rep1.screen(w), rep2.screen(w), "repeated word {w:?}");
    }
}

#[test]
fn surface_nfa_collapses_dead_input_suffix_across_many_finals() {
    // Layer 0 accepts distinct prefixes; layer 1 copies input then enters a pure-output suffix.
    let l0 = layer_from_arcs(
        4,
        5,
        &[1, 2, 3, 4],
        &[
            (0, EPS, 0, 1),
            (0, EPS, 1, 2),
            (1, EPS, 0, 3),
            (2, EPS, 1, 4),
        ],
    );
    let l1 = layer_from_arcs(
        4,
        4,
        &[0, 3],
        &[
            (0, 0, 0, 0),
            (0, 1, 1, 0),
            (0, EPS, 2, 1),
            (1, EPS, 3, 2),
            (2, EPS, 2, 3),
        ],
    );
    // Also exercise a pure-output layer 1 whose start state cannot read input at all.
    let l1_pure_out = layer_from_arcs(4, 3, &[2], &[(0, EPS, 2, 1), (1, EPS, 3, 2)]);
    let l0_final_start = layer_from_arcs(4, 2, &[0, 1], &[(0, EPS, 0, 1)]);
    let raw = vec![l0, l1, l1_pure_out, l0_final_start];
    let reduced = ScreenLayers::build_per_layer(&raw, ReduceCaps::default());
    let refs = reduced.refs();

    for stack in [
        vec![refs[0], refs[1]],
        vec![refs[0], refs[2]],
        vec![refs[3], refs[2]],
    ] {
        let mut tier1 = Screen::new(&stack, ScreenCaps::default());
        assert!(tier1
            .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
            .unwrap());
        let mut tier2 = tier1.fork();
        tier2.drop_surface_nfa();
        for len in 0..=5 {
            let total = 4usize.pow(len as u32);
            for mut code in 0..total {
                let mut w = Vec::with_capacity(len);
                for _ in 0..len {
                    w.push((code % 4) as Token);
                    code /= 4;
                }
                assert_eq!(tier1.screen(&w), tier2.screen(&w), "word {w:?}");
            }
        }
    }
    // Confirm the final-start `(DEAD_A, 0)` stack actually accepts `[2, 3]` and rejects `[0]`.
    let mut final_start = Screen::new(&[refs[3], refs[2]], ScreenCaps::default());
    assert!(final_start
        .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap());
    assert_eq!(final_start.screen(&[2, 3]), Screened::Yes);
    assert_eq!(final_start.screen(&[0]), Screened::No);
}

#[test]
fn surface_nfa_presorted_ball_arcs_handles_revisited_unsorted_states() {
    // Accepts (0|1)*3 | (0|1)*02*3 so BFS visits ball state 1 from both NFA states 0 and 1.
    let l0 = layer_from_arcs(
        4,
        3,
        &[2],
        &[
            (0, EPS, 0, 0),
            (0, EPS, 1, 0),
            (0, EPS, 0, 1),
            (1, EPS, 2, 1),
            (1, EPS, 3, 2),
            (0, EPS, 3, 2),
        ],
    );
    let raw = vec![l0];
    let reduced = ScreenLayers::build_per_layer(&raw, ReduceCaps::default());
    let mut screen = Screen::new(&reduced.refs(), ScreenCaps::default());
    assert!(screen
        .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap());

    // Acyclic ball revisiting unsorted state 1 (duplicate `(3, 3)` arc) with empty state 2.
    let ball = Ball {
        finals: vec![false, false, false, true],
        arcs: vec![
            vec![(2, 1), (0, 1), (1, 1)],
            vec![(3, 3), (1, 2), (2, 2), (0, 2), (3, 2), (3, 3)],
            vec![],
            vec![],
        ],
    };
    let got = screen
        .surface_survivors_stoppable(&ball, 200, 3, &mut || false)
        .expect("surface active")
        .expect("uncapped");
    let want = match screen.screen_ball(&ball, &mut |_| false) {
        BallOutcome::Survivors(b) => b.strings(200, 3).unwrap(),
        _ => panic!("expected survivors"),
    };
    assert_eq!(got, want);
    assert!(!got.is_empty());

    // Second back-to-back call ensures `NfaScratch::{b_row, b_sorted}` does not leak across calls.
    let second = Ball {
        finals: vec![false, false, true],
        arcs: vec![vec![(3, 2), (0, 1)], vec![(3, 2)], vec![]],
    };
    let got2 = screen
        .surface_survivors_stoppable(&second, 200, 3, &mut || false)
        .expect("surface active")
        .expect("uncapped");
    let want2 = match screen.screen_ball(&second, &mut |_| false) {
        BallOutcome::Survivors(b) => b.strings(200, 3).unwrap(),
        _ => panic!("expected survivors"),
    };
    assert_eq!(got2, want2);
    assert_eq!(got2, vec![vec![0, 3], vec![3]]);
}

#[test]
fn extra_surface_matches_tier2_for_union_and_replace_and_rejects_foreign_screen() {
    use super::extra_top::ExtraTop;

    // Base lexicon accepts `[0]` -> `[0]`; extra accepts `[1]` -> `[3]` and `[0]` -> `[0]` (overlap tests dedup).
    let l0 = layer_from_arcs(4, 2, &[1], &[(0, EPS, 0, 1)]);
    let l1 = layer_from_arcs(
        4,
        1,
        &[0],
        &[(0, 0, 0, 0), (0, 1, 3, 0), (0, 2, 2, 0), (0, 3, 3, 0)],
    );
    let s_extra = layer_from_arcs(4, 3, &[1, 2], &[(0, EPS, 1, 1), (0, EPS, 0, 2)]);
    let raw = vec![l0, l1];
    let reduced = ScreenLayers::build_per_layer(&raw, ReduceCaps::default());
    let extra_raw = [s_extra];
    let extra_reduced = ScreenLayers::build_per_layer(&extra_raw, ReduceCaps::default());
    let extra = ExtraTop::read(extra_reduced.refs()[0], super::SUPPLIED_TOP_MAX_BYTES).unwrap();

    let mut base = Screen::new(&reduced.refs(), ScreenCaps::default());
    assert!(base
        .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap());
    let es = base
        .build_extra_surface_nfa(&extra, SurfaceBuildCaps::default(), &Interrupt::never())
        .unwrap()
        .expect("extra surface builds");
    assert!(base.extra_surface_matches(&extra, &es));

    // A separate screen with distinct `tables`/`ids` Arcs must reject the foreign `ExtraSurface`.
    let mut foreign = Screen::new(&reduced.refs(), ScreenCaps::default());
    assert!(!foreign.extra_surface_matches(&extra, &es));
    assert_eq!(
        foreign.set_union_top_with_surface(extra.clone(), es.clone()),
        Err(ScreenReason::SuppliedRoots)
    );
    assert_eq!(
        foreign.set_replaced_top_with_surface(extra.clone(), es.clone()),
        Err(ScreenReason::SuppliedRoots)
    );

    // Union mode matches Tier-2 for every word up to length 3 and for ball survivors.
    let mut union_t1 = base.fork();
    union_t1
        .set_union_top_with_surface(extra.clone(), es.clone())
        .unwrap();
    let mut union_t2 = base.fork();
    union_t2.drop_surface_nfa();
    union_t2.set_union_top(extra.clone()).unwrap();
    for len in 0..=3 {
        let total = 4usize.pow(len as u32);
        for mut code in 0..total {
            let mut w = Vec::with_capacity(len);
            for _ in 0..len {
                w.push((code % 4) as Token);
                code /= 4;
            }
            assert_eq!(union_t1.screen(&w), union_t2.screen(&w), "union word {w:?}");
        }
    }
    assert_eq!(union_t1.screen(&[0]), Screened::Yes);
    assert_eq!(union_t1.screen(&[3]), Screened::Yes);
    assert_eq!(union_t1.screen(&[2]), Screened::No);

    let ball = Ball {
        finals: vec![false, true],
        arcs: vec![vec![(3, 1), (0, 1), (2, 1)], vec![]],
    };
    let got = union_t1
        .surface_survivors_stoppable(&ball, 100, 8, &mut || false)
        .expect("union surface active")
        .expect("uncapped");
    let want = match union_t2.screen_ball(&ball, &mut |_| false) {
        BallOutcome::Survivors(b) => b.strings(100, 8).unwrap(),
        _ => panic!("expected survivors"),
    };
    assert_eq!(got, want);
    assert_eq!(got, vec![vec![0], vec![3]]);
    assert_eq!(
        union_t1.surface_survivors_stoppable_with_phase(&ball, 1, 8, &mut || false),
        Some((
            Err(SurfaceBallStop::Capped),
            Some(SurfaceBallPhase::Strings)
        ))
    );

    // Byte cap counts base + extra surface + extra table bytes.
    let mut tight = union_t1.fork();
    tight.caps.max_bytes = es.serialized_bytes();
    assert_eq!(
        tight.screen(&[3]),
        Screened::Undecided(ScreenReason::ByteCap)
    );
    assert_eq!(
        tight.surface_survivors_stoppable_with_phase(&ball, 100, 8, &mut || false),
        Some((
            Err(SurfaceBallStop::ByteCap),
            Some(SurfaceBallPhase::Forward)
        ))
    );

    // `reset_top()` clears `overlay_surface`, restoring base-only answers.
    union_t1.reset_top();
    assert_eq!(union_t1.screen(&[0]), Screened::Yes);
    assert_eq!(union_t1.screen(&[3]), Screened::No);

    // Replace mode accepts only `extra ∘ Z` (`[0]` and `[3]`).
    let s_only = layer_from_arcs(4, 2, &[1], &[(0, EPS, 1, 1)]);
    let only_raw = [s_only];
    let only_reduced = ScreenLayers::build_per_layer(&only_raw, ReduceCaps::default());
    let only_extra = ExtraTop::read(only_reduced.refs()[0], super::SUPPLIED_TOP_MAX_BYTES).unwrap();
    let only_es = base
        .build_extra_surface_nfa(
            &only_extra,
            SurfaceBuildCaps::default(),
            &Interrupt::never(),
        )
        .unwrap()
        .expect("replace extra surface builds");
    let mut replace_t1 = base.fork();
    replace_t1
        .set_replaced_top_with_surface(only_extra, only_es)
        .unwrap();
    assert_eq!(replace_t1.screen(&[0]), Screened::No);
    assert_eq!(replace_t1.screen(&[3]), Screened::Yes);
    assert_eq!(
        replace_t1.surface_survivors_stoppable(&ball, 100, 8, &mut || false),
        Some(Ok(vec![vec![3]]))
    );
}
