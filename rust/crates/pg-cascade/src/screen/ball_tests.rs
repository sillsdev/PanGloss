//! The ball screen against per-candidate screening on random layer stacks, and its caps.

use std::collections::BTreeSet;

use super::tests::{built_stack, random_word};
use super::*;
use crate::tests::Rng;

fn units(word: &[Token]) -> Vec<Vec<Token>> {
    word.iter().map(|&t| vec![t]).collect()
}

fn alphabet(uni: u32) -> Vec<Vec<Token>> {
    (0..uni).map(|t| vec![t]).collect()
}

/// One edit by hand: delete, substitute, insert, swap two different neighbours.
fn edit1_by_hand(w: &[Token], uni: u32) -> BTreeSet<Vec<Token>> {
    let mut out = BTreeSet::new();
    for i in 0..w.len() {
        let mut d = w.to_vec();
        d.remove(i);
        out.insert(d);
        for t in 0..uni {
            if t != w[i] {
                let mut s = w.to_vec();
                s[i] = t;
                out.insert(s);
            }
        }
        if i + 1 < w.len() && w[i] != w[i + 1] {
            let mut s = w.to_vec();
            s.swap(i, i + 1);
            out.insert(s);
        }
    }
    for i in 0..=w.len() {
        for t in 0..uni {
            let mut s = w.to_vec();
            s.insert(i, t);
            out.insert(s);
        }
    }
    out
}

fn ball_by_hand(w: &[Token], uni: u32, k: u8) -> BTreeSet<Vec<Token>> {
    let mut all: BTreeSet<Vec<Token>> = BTreeSet::from([w.to_vec()]);
    for _ in 0..k {
        let more: Vec<_> = all.iter().flat_map(|x| edit1_by_hand(x, uni)).collect();
        all.extend(more);
    }
    all
}

fn strings_of(b: &Ball) -> BTreeSet<Vec<Token>> {
    b.strings(1 << 20, 64)
        .expect("a finite ball")
        .into_iter()
        .collect()
}

#[test]
fn the_ball_is_the_edit_closure_of_the_word() {
    let mut rng = Rng(0xba11);
    for _ in 0..40 {
        let uni = 2 + rng.below(3) as u32;
        let w = random_word(&mut rng, uni);
        for k in 0..=2u8 {
            let ball = ball_build::edit_ball(&units(&w), &alphabet(uni), k);
            assert_eq!(strings_of(&ball), ball_by_hand(&w, uni, k), "{w:?} k={k}");
        }
    }
}

#[test]
fn survivors_equal_per_candidate_screening_on_random_stacks() {
    let mut rng = Rng(0x0919_ba11);
    let (mut compared, mut survived, mut decided, mut capped) = (0u64, 0u64, 0u64, 0u64);
    for inst in 0..120 {
        let (uni, built) = built_stack(&mut rng, inst);
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let mut screen = Screen::new(&refs, ScreenCaps::default());
        for _ in 0..6 {
            let w = random_word(&mut rng, uni);
            for k in 1..=2u8 {
                let ball = ball_build::edit_ball(&units(&w), &alphabet(uni), k);
                let expect: BTreeSet<Vec<Token>> = strings_of(&ball)
                    .into_iter()
                    .filter(|c| screen.screen(c) == Screened::Yes)
                    .collect();
                let got = match screen.screen_ball(&ball, &mut |_| false) {
                    BallOutcome::Survivors(got) => got,
                    BallOutcome::Undecided(_) => {
                        capped += 1;
                        continue;
                    }
                    BallOutcome::Stopped => panic!("nothing asked to stop"),
                };
                decided += 1;
                compared += strings_of(&ball).len() as u64;
                survived += expect.len() as u64;
                assert_eq!(strings_of(&got), expect, "{w:?} k={k}");
            }
        }
    }
    assert!(
        decided > 500 && survived > 500,
        "{compared} {survived} {decided}"
    );
    assert!(
        capped * 20 < decided,
        "a cap fired too often: {capped} of {decided}"
    );
}

fn tiny(max_states: usize, max_bytes: u64, max_steps: u64) -> ScreenCaps {
    ScreenCaps {
        max_states,
        max_bytes,
        max_steps,
    }
}

#[test]
fn a_cap_leaves_the_whole_ball_undecided_and_never_no() {
    let mut rng = Rng(0xca9);
    for caps in [
        tiny(2, u64::MAX, u64::MAX),
        tiny(usize::MAX, 1, u64::MAX),
        tiny(usize::MAX, u64::MAX, 5),
    ] {
        let mut fired = 0;
        for inst in 0..40 {
            let (uni, built) = built_stack(&mut rng, inst);
            let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
            let mut screen = Screen::new(&refs, caps);
            let w = random_word(&mut rng, uni);
            let ball = ball_build::edit_ball(&units(&w), &alphabet(uni), 2);
            match screen.screen_ball(&ball, &mut |_| false) {
                BallOutcome::Undecided(_) => fired += 1,
                BallOutcome::Survivors(s) => {
                    // a ball a cap did not touch still answers exactly
                    let mut open = Screen::new(&refs, ScreenCaps::default());
                    let BallOutcome::Survivors(want) = open.screen_ball(&ball, &mut |_| false)
                    else {
                        panic!("uncapped screen decides");
                    };
                    assert_eq!(strings_of(&s), strings_of(&want));
                }
                BallOutcome::Stopped => panic!("nothing asked to stop"),
            }
        }
        assert!(fired > 20, "the cap never fired: {caps:?}");
    }
}

#[test]
fn a_stop_ends_the_run_without_an_answer() {
    let mut rng = Rng(0x570b);
    let (uni, built) = built_stack(&mut rng, 1);
    let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
    let mut screen = Screen::new(&refs, ScreenCaps::default());
    let w = random_word(&mut rng, uni);
    let ball = ball_build::edit_ball(&units(&w), &alphabet(uni), 2);
    assert!(matches!(
        screen.screen_ball(&ball, &mut |_| true),
        BallOutcome::Stopped
    ));
}

#[test]
fn a_token_outside_the_alphabet_is_undecided() {
    let mut rng = Rng(0x7007);
    let (uni, built) = built_stack(&mut rng, 0);
    let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
    let mut screen = Screen::new(&refs, ScreenCaps::default());
    let ball = ball_build::edit_ball(&units(&[0]), &alphabet(uni + 1), 1);
    assert!(matches!(
        screen.screen_ball(&ball, &mut |_| false),
        BallOutcome::Undecided(ScreenReason::TokenOutsideAlphabet)
    ));
}
