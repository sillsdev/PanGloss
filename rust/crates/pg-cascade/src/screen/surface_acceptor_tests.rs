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
