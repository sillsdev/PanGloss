//! The ball screen against per-candidate screening on random layer stacks, and its caps.

use std::collections::BTreeSet;

use super::tests::{built_stack, random_word};
use super::*;
use crate::tests::Rng;

fn units(word: &[Token]) -> Vec<Vec<Token>> {
    word.iter().map(|&t| vec![t]).collect()
}

pub(super) fn ball(w: &[Token], uni: u32, k: u8) -> Ball {
    ball_build::edit_ball(&units(w), &alphabet(uni), k, u64::MAX, &first_token)
        .expect("an unbounded build")
}

/// The default letter rule: a unit's class is its first token and none may replace its own class.
fn first_token(u: &[Token]) -> (u32, bool) {
    (u[0], false)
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

pub(super) fn strings_of(b: &Ball) -> BTreeSet<Vec<Token>> {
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
            let ball = ball(&w, uni, k);
            assert_eq!(strings_of(&ball), ball_by_hand(&w, uni, k), "{w:?} k={k}");
        }
    }
}

#[test]
fn survivors_equal_per_candidate_screening_on_random_stacks() {
    let mut rng = Rng(0x0919_ba11);
    let (mut compared, mut survived, mut decided, mut capped, mut skips) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    for inst in 0..120 {
        let (uni, built) = built_stack(&mut rng, inst);
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let mut screen = Screen::new(&refs, ScreenCaps::default());
        for _ in 0..6 {
            let w = random_word(&mut rng, uni);
            for k in 1..=2u8 {
                let ball = ball(&w, uni, k);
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
                skips += screen.stats().cycle_skips;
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
    assert!(skips > 0, "no ball block ever repeated");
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
            let ball = ball(&w, uni, 2);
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
    let ball = ball(&w, uni, 2);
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
    let ball =
        ball_build::edit_ball(&units(&[0]), &alphabet(uni + 1), 1, u64::MAX, &first_token).unwrap();
    assert!(matches!(
        screen.screen_ball(&ball, &mut |_| false),
        BallOutcome::Undecided(ScreenReason::TokenOutsideAlphabet)
    ));
}

/// The unit-level edit closure by hand: units are token strings, a substitute needs a different base, and a word never loses its last unit.
fn edit1_units(w: &[Vec<Token>], alpha: &[Vec<Token>]) -> BTreeSet<Vec<Vec<Token>>> {
    let mut out = BTreeSet::new();
    for i in 0..w.len().saturating_sub(1) {
        if w[i] != w[i + 1] {
            let mut s = w.to_vec();
            s.swap(i, i + 1);
            out.insert(s);
        }
    }
    if w.len() > 1 {
        for i in 0..w.len() {
            let mut d = w.to_vec();
            d.remove(i);
            out.insert(d);
        }
    }
    for i in 0..w.len() {
        for v in alpha.iter().filter(|v| v[0] != w[i][0]) {
            let mut s = w.to_vec();
            s[i] = v.clone();
            out.insert(s);
        }
    }
    for i in 0..=w.len() {
        for v in alpha {
            let mut s = w.to_vec();
            s.insert(i, v.clone());
            out.insert(s);
        }
    }
    out
}

/// Units with marks: `a`, `a` with mark 3, `a` with marks 3 and 4, `n`, `n` with mark 3, `e`.
fn marked_alphabet() -> Vec<Vec<Token>> {
    vec![
        vec![0],
        vec![0, 3],
        vec![0, 3, 4],
        vec![1],
        vec![1, 3],
        vec![2],
    ]
}

fn marked_ball_by_hand(w: &[Vec<Token>], k: u8) -> BTreeSet<Vec<Token>> {
    let alpha = marked_alphabet();
    let mut all: BTreeSet<Vec<Vec<Token>>> = BTreeSet::from([w.to_vec()]);
    for _ in 0..k {
        let more: Vec<_> = all.iter().flat_map(|x| edit1_units(x, &alpha)).collect();
        all.extend(more);
    }
    all.into_iter()
        .filter(|u| !u.is_empty())
        .map(|u| u.concat())
        .collect()
}

#[test]
fn marked_units_move_whole_and_same_base_units_are_not_substitutes() {
    let alpha = marked_alphabet();
    for w in [
        vec![vec![0, 3], vec![1]],
        vec![vec![1, 3], vec![0], vec![2]],
        vec![vec![0], vec![0, 3, 4]],
        vec![vec![2]],
    ] {
        for k in 1..=2u8 {
            let got = ball_build::edit_ball(&w, &alpha, k, u64::MAX, &first_token).unwrap();
            let got: BTreeSet<Vec<Token>> = strings_of(&got)
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect();
            assert_eq!(got, marked_ball_by_hand(&w, k), "{w:?} k={k}");
        }
    }
}

fn mutant_differs(m: ball_build::BallMutation) -> bool {
    ball_build::MUTATION.with(|c| c.set(Some(m)));
    let mut rng = Rng(0x0ba11ed);
    let mut differs = false;
    for _ in 0..20 {
        let uni = 2 + rng.below(3) as u32;
        let w = random_word(&mut rng, uni);
        for k in 1..=2u8 {
            differs |= strings_of(&ball(&w, uni, k)) != ball_by_hand(&w, uni, k);
        }
    }
    ball_build::MUTATION.with(|c| c.set(None));
    differs
}

#[test]
fn mutation_dropping_an_insert_goes_red() {
    assert!(mutant_differs(ball_build::BallMutation::DropsInsert));
}

#[test]
fn mutation_dropping_a_delete_goes_red() {
    assert!(mutant_differs(ball_build::BallMutation::DropsDelete));
}

#[test]
fn mutation_dropping_a_substitute_goes_red() {
    assert!(mutant_differs(ball_build::BallMutation::DropsSubstitute));
}

#[test]
fn mutation_dropping_a_swap_goes_red() {
    assert!(mutant_differs(ball_build::BallMutation::DropsSwap));
}

#[test]
fn mutation_one_edit_too_few_goes_red() {
    assert!(mutant_differs(ball_build::BallMutation::OneEditTooFew));
}

#[test]
fn mutation_one_edit_too_many_goes_red() {
    assert!(mutant_differs(ball_build::BallMutation::OneEditTooMany));
}

/// Runs the random stacks through the ball with `mutation`; counts balls whose answer is neither the unmutated answer nor `Undecided`.
fn ball_mismatches(mutation: Option<Mutation>, caps: ScreenCaps, instances: u32) -> (u64, u64) {
    let mut rng = Rng(0x0ba11ed2);
    let (mut bad, mut undecided) = (0, 0);
    for inst in 0..instances {
        let (uni, built) = built_stack(&mut rng, inst);
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let mut open = Screen::new(&refs, ScreenCaps::default());
        let mut screen = Screen::new(&refs, caps);
        screen.mutation = mutation;
        for _ in 0..2 {
            let w = random_word(&mut rng, uni);
            let b = ball(&w, uni, 2);
            let BallOutcome::Survivors(want) = open.screen_ball(&b, &mut |_| false) else {
                continue;
            };
            match screen.screen_ball(&b, &mut |_| false) {
                BallOutcome::Survivors(got) => {
                    bad += u64::from(strings_of(&got) != strings_of(&want))
                }
                BallOutcome::Undecided(_) => undecided += 1,
                BallOutcome::Stopped => panic!("nothing asked to stop"),
            }
        }
    }
    (bad, undecided)
}

#[test]
fn mutation_a_wrong_ball_cycle_phase_goes_red() {
    let (bad, _) = ball_mismatches(Some(Mutation::BallWrongPhase), ScreenCaps::default(), 40);
    assert!(bad > 0);
}

#[test]
fn mutation_skipping_the_forward_pass_goes_red() {
    let (bad, _) = ball_mismatches(Some(Mutation::BallSkipsForward), ScreenCaps::default(), 40);
    assert!(bad > 0);
}

#[test]
fn a_cap_in_the_forward_pass_is_undecided_never_an_empty_answer() {
    let mut forward = 0;
    for shift in [3, 8, 13] {
        for caps in [
            tiny(usize::MAX, u64::MAX, 1 << shift),
            tiny(1 << shift, u64::MAX, u64::MAX),
            tiny(usize::MAX, 2_000 << shift, u64::MAX),
        ] {
            let (bad, _) = ball_mismatches(None, caps, 16);
            assert_eq!(bad, 0, "{caps:?}");
            let (bad, _) = ball_mismatches(Some(Mutation::BallForwardCapIsNo), caps, 16);
            forward += bad;
        }
    }
    assert!(forward > 0, "no cap ever fired inside the forward pass");
}

#[test]
fn a_ball_that_does_not_fit_the_bytes_is_not_built() {
    let mut rng = Rng(0xb17e);
    let w = random_word(&mut rng, 4);
    assert!(ball_build::edit_ball(&units(&w), &alphabet(4), 2, 100, &first_token).is_none());
    assert!(ball_build::edit_ball(&units(&w), &alphabet(4), 2, 1 << 30, &first_token).is_some());
}

#[test]
fn mutation_determinising_that_loses_a_final_goes_red() {
    let (bad, _) = ball_mismatches(
        Some(Mutation::BallDeterminiseLosesFinal),
        ScreenCaps::default(),
        40,
    );
    assert!(bad > 0);
}

#[test]
fn edit_ball_and_strings_and_reduce_stop_cooperatively() {
    let mut rng = Rng(0xc009_5709);
    let (uni, built) = built_stack(&mut rng, 3);
    let w = random_word(&mut rng, uni);
    let word = units(&w);
    let alpha = alphabet(uni);

    let mut never = || false;
    let built_ball =
        ball_build::edit_ball_stoppable(&word, &alpha, 2, 1 << 30, &first_token, &mut never)
            .expect("unstopped edit_ball succeeds");

    let mut always = || true;
    assert_eq!(
        ball_build::edit_ball_stoppable(&word, &alpha, 2, 1 << 30, &first_token, &mut always).err(),
        Some(ball_build::BuildStop::Stopped)
    );
    assert_eq!(
        built_ball.strings_stoppable(1 << 20, 64, &mut always).err(),
        Some(super::StringsStop::Stopped)
    );

    let mut hits = 0usize;
    let mut after_two = || {
        hits += 1;
        hits >= 2
    };
    assert_eq!(
        ball_build::edit_ball_stoppable(&word, &alpha, 2, 1 << 30, &first_token, &mut after_two)
            .err(),
        Some(ball_build::BuildStop::Stopped)
    );

    let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
    let mut screen = Screen::new(&refs, ScreenCaps::default());
    let outcome = screen.screen_ball(&built_ball, &mut |_| true);
    assert!(matches!(outcome, BallOutcome::Stopped));

    let mut polls = 0usize;
    let outcome = screen.screen_ball(&built_ball, &mut |_| {
        polls += 1;
        polls >= 2
    });
    assert!(matches!(outcome, BallOutcome::Stopped));

    let (ok_outcome, ok_phase) = screen.screen_ball_with_phase(&built_ball, &mut |_| false);
    assert!(matches!(ok_outcome, BallOutcome::Survivors(_)));
    assert_eq!(ok_phase, None);

    let (stop_outcome, stop_phase) = screen.screen_ball_with_phase(&built_ball, &mut |_| true);
    assert!(matches!(stop_outcome, BallOutcome::Stopped));
    assert_eq!(stop_phase, Some(super::BallPhase::Load));
}

#[test]
fn off_alphabet_query_units_match_edit_closure_and_surface_nfa() {
    const OFF: u32 = 99;
    let mut rng = Rng(0x0ff_a19);
    for inst in 0..40 {
        let (uni, built) = built_stack(&mut rng, inst);
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let mut screen = Screen::new(&refs, ScreenCaps::default());
        let alpha = alphabet(uni);
        let query_letter = |u: ball_build::QueryUnit<'_>| match u {
            ball_build::QueryUnit::Tokens(toks) => (toks[0], false),
            ball_build::QueryUnit::OffAlphabet(_) => (u32::MAX, false),
        };
        let off_closure = |w: &[Option<Token>], k: u8| -> BTreeSet<Vec<Token>> {
            let mut all: BTreeSet<Vec<Option<Token>>> = BTreeSet::from([w.to_vec()]);
            for _ in 0..k {
                let mut next = Vec::new();
                for cur in &all {
                    for i in 0..cur.len() {
                        let mut d = cur.clone();
                        d.remove(i);
                        next.push(d);
                        for t in 0..uni {
                            if cur[i] != Some(t) {
                                let mut s = cur.clone();
                                s[i] = Some(t);
                                next.push(s);
                            }
                        }
                        if i + 1 < cur.len() && cur[i] != cur[i + 1] {
                            let mut s = cur.clone();
                            s.swap(i, i + 1);
                            next.push(s);
                        }
                    }
                    for i in 0..=cur.len() {
                        for t in 0..uni {
                            let mut s = cur.clone();
                            s.insert(i, Some(t));
                            next.push(s);
                        }
                    }
                }
                all.extend(next);
            }
            all.into_iter()
                .filter_map(|s| s.into_iter().collect())
                .collect()
        };
        let base: Vec<Token> = random_word(&mut rng, uni).into_iter().take(2).collect();
        let mut with_one: Vec<Option<Token>> = base.iter().copied().map(Some).collect();
        with_one.push(None);
        let mut with_two: Vec<Option<Token>> = vec![None];
        with_two.extend(base.iter().copied().map(Some));
        with_two.push(None);
        for (sample, k) in [(&with_one, 1u8), (&with_one, 2u8), (&with_two, 2u8)] {
            let tok_bufs: Vec<Vec<Token>> = sample
                .iter()
                .map(|t| t.map_or_else(Vec::new, |v| vec![v]))
                .collect();
            let q: Vec<ball_build::QueryUnit<'_>> = sample
                .iter()
                .enumerate()
                .map(|(i, t)| match t {
                    Some(_) => ball_build::QueryUnit::Tokens(tok_bufs[i].as_slice()),
                    None => ball_build::QueryUnit::OffAlphabet(OFF),
                })
                .collect();
            let b = ball_build::edit_ball_query_stoppable(
                &q,
                &alpha,
                k,
                u64::MAX,
                &query_letter,
                &mut || false,
            )
            .expect("off-alphabet ball builds");
            assert!(
                b.max_token().is_none_or(|t| t < uni),
                "no sentinel leaks into Ball arcs"
            );
            let want_ball = off_closure(sample, k);
            assert_eq!(strings_of(&b), want_ball, "{sample:?} k={k}");
            let want_surv: BTreeSet<Vec<Token>> = want_ball
                .into_iter()
                .filter(|c| screen.screen(c) == Screened::Yes)
                .collect();
            if let BallOutcome::Survivors(got) = screen.screen_ball(&b, &mut |_| false) {
                assert_eq!(strings_of(&got), want_surv, "screen_ball {sample:?} k={k}");
            }
            if let Some(Ok(nfa_got)) =
                screen.surface_survivors_stoppable(&b, 1 << 20, 64, &mut || false)
            {
                let nfa_set: BTreeSet<Vec<Token>> = nfa_got.into_iter().collect();
                assert_eq!(nfa_set, want_surv, "surface_nfa {sample:?} k={k}");
            }
        }
    }
    // More off-alphabet positions than edits leaves an empty language with no sentinels.
    let alpha = alphabet(2);
    let q = [
        ball_build::QueryUnit::OffAlphabet(0),
        ball_build::QueryUnit::OffAlphabet(1),
    ];
    let b = ball_build::edit_ball_query_stoppable(
        &q,
        &alpha,
        1,
        u64::MAX,
        &|_| (u32::MAX, false),
        &mut || false,
    )
    .expect("over-budget off-alphabet ball builds empty");
    assert!(strings_of(&b).is_empty());
}

mod image_tests {
    use std::collections::{BTreeSet, VecDeque};

    use rustc_hash::FxHashMap;

    use super::super::ball_run::{Halt, F_INDEX_MIN_ROW};
    use super::super::set_arc_tests::shape_layer;
    use super::super::*;
    use crate::layer::{Input, Layer, NfaBuilder, NfaLayer, Output};
    use crate::tests::Rng;
    use crate::TokenSet;

    fn make_label(labels: &mut LabelTable, members: &[u32]) -> u32 {
        labels.acc_clear();
        for &m in members {
            labels.acc_add(m);
        }
        labels.acc_finish()
    }

    fn build_nfa(finals: Vec<bool>, rows: Vec<Vec<(u32, u32)>>) -> TokenNfa {
        let mut off = Vec::with_capacity(rows.len() + 1);
        let mut arcs = Vec::new();
        off.push(0);
        for row in rows {
            arcs.extend(row);
            off.push(arcs.len() as u32);
        }
        TokenNfa { finals, off, arcs }
    }

    /// Reference pre-vectorization `image()` expanding every set token-by-token.
    fn image_reference(
        tables: &[&Table],
        f: &TokenNfa,
        b: &TokenNfa,
        labels: &mut LabelTable,
        caps: ScreenCaps,
    ) -> TokenNfa {
        if f.is_empty() || b.is_empty() {
            return TokenNfa::empty();
        }
        let mut reduce = crate::layer::ReduceScratch::default();
        type Node = (u32, u32, u32, u32);
        const FORK: u32 = u32::MAX;
        let mut ids: FxHashMap<Node, u32> = FxHashMap::default();
        let start = |i: usize| (i as u32, tables[i].start, 0, 0);
        let first = if tables.len() == 1 {
            start(0)
        } else {
            (FORK, 0, 0, 0)
        };
        let mut nodes: Vec<Node> = vec![first];
        ids.insert(first, 0);
        reduce.begin();
        let mut i = 0;
        let mut ev: Vec<u32> = Vec::new();
        let mut av: Vec<(u32, u32)> = Vec::new();
        while i < nodes.len() {
            let (ti, q, fs, bq) = nodes[i];
            i += 1;
            ev.clear();
            av.clear();
            let mut intern = |n: Node, nodes: &mut Vec<Node>| -> u32 {
                let len = nodes.len() as u32;
                *ids.entry(n).or_insert_with(|| {
                    nodes.push(n);
                    len
                })
            };
            if ti == FORK {
                for at in 0..tables.len() {
                    ev.push(intern(start(at), &mut nodes));
                }
                let (eps_from, arcs_from) = (reduce.eps.len(), reduce.arcs.len());
                reduce.eps.extend(ev.iter().copied());
                reduce.close_node(false, eps_from, arcs_from);
                continue;
            }
            let t = tables[ti as usize];
            let frow = f.row(fs);
            let lab: &LabelTable = labels;
            let reads = |inp: u32| {
                frow.iter()
                    .filter(move |&&(label, _)| lab.contains(label, inp))
            };
            t.each_quiet(q, |inp, to| {
                if inp == EPS {
                    ev.push(intern((ti, to, fs, bq), &mut nodes));
                } else {
                    for &(_, f2) in reads(inp) {
                        ev.push(intern((ti, to, f2, bq), &mut nodes));
                    }
                }
            });
            for &(blabel, b2) in b.row(bq) {
                for o in labels.members(blabel) {
                    t.each_writing(q, o, |inp, to| {
                        if inp == EPS {
                            av.push((o, intern((ti, to, fs, b2), &mut nodes)));
                        } else {
                            for &(_, f2) in reads(inp) {
                                av.push((o, intern((ti, to, f2, b2), &mut nodes)));
                            }
                        }
                    });
                }
            }
            let (eps_from, arcs_from) = (reduce.eps.len(), reduce.arcs.len());
            reduce.eps.extend(ev.iter().copied());
            av.sort_unstable_by_key(|&(o, id)| (id, o));
            av.dedup();
            let mut k = 0;
            while k < av.len() {
                let id = av[k].1;
                let mut e = k + 1;
                while e < av.len() && av[e].1 == id {
                    e += 1;
                }
                let label = if e == k + 1 {
                    av[k].0
                } else {
                    labels.acc_clear();
                    for &(o, _) in &av[k..e] {
                        labels.acc_add(o);
                    }
                    labels.acc_finish()
                };
                reduce.arcs.push((label, id));
                k = e;
            }
            let fin = t.finals[q as usize] && f.finals[fs as usize] && b.finals[bq as usize];
            reduce.close_node(fin, eps_from, arcs_from);
        }
        let mut steps = 0;
        reduce
            .reduce_with_stop(
                &mut steps,
                (caps.max_steps, caps.max_bytes),
                None,
                labels,
                None,
            )
            .expect("reference reduce succeeds")
    }

    /// Strings accepted by `nfa` up to `max_len`, capped so wide alphabets stay fast.
    fn accepted_strings(
        nfa: &TokenNfa,
        labels: &LabelTable,
        max_len: usize,
        limit: usize,
    ) -> Option<BTreeSet<Vec<u32>>> {
        if nfa.is_empty() {
            return Some(BTreeSet::new());
        }
        let mut out = BTreeSet::new();
        let mut seen: FxHashMap<(u32, Vec<u32>), ()> = FxHashMap::default();
        let mut q = VecDeque::new();
        q.push_back((0u32, Vec::new()));
        seen.insert((0, Vec::new()), ());
        while let Some((s, w)) = q.pop_front() {
            if nfa.finals[s as usize] {
                out.insert(w.clone());
                if out.len() > limit {
                    return None;
                }
            }
            if w.len() == max_len {
                continue;
            }
            for &(label, to) in nfa.row(s) {
                for tok in labels.members(label) {
                    let mut nw = w.clone();
                    nw.push(tok);
                    if nw.len() <= max_len && seen.insert((to, nw.clone()), ()).is_none() {
                        q.push_back((to, nw));
                        if seen.len() > limit * 4 {
                            return None;
                        }
                    }
                }
            }
        }
        Some(out)
    }

    /// Whether `nfa` accepts `word`.
    fn accepts(nfa: &TokenNfa, labels: &LabelTable, word: &[u32]) -> bool {
        if nfa.is_empty() {
            return false;
        }
        let mut cur: BTreeSet<u32> = [0].into_iter().collect();
        for &tok in word {
            let mut next = BTreeSet::new();
            for s in cur {
                for &(label, to) in nfa.row(s) {
                    if labels.contains(label, tok) {
                        next.insert(to);
                    }
                }
            }
            if next.is_empty() {
                return false;
            }
            cur = next;
        }
        cur.into_iter().any(|s| nfa.finals[s as usize])
    }

    /// Builds a random `TokenNfa` over `uni`, optionally forcing dense rows to exercise `FIndex`.
    fn random_nfa(
        rng: &mut Rng,
        labels: &mut LabelTable,
        uni: u32,
        states: u32,
        force_dense_row: bool,
    ) -> TokenNfa {
        let finals: Vec<bool> = (0..states).map(|_| rng.chance(40)).collect();
        let mut rows: Vec<Vec<(u32, u32)>> = vec![Vec::new(); states as usize];
        for (s, row) in rows.iter_mut().enumerate() {
            let extra = if force_dense_row && s == 0 {
                6 + rng.below(4) as usize
            } else {
                rng.below(5) as usize
            };
            for _ in 0..extra {
                let to = rng.below(u64::from(states)) as u32;
                let label = if rng.chance(55) {
                    rng.below(u64::from(uni)) as u32
                } else {
                    let members: Vec<u32> = (0..uni)
                        .filter(|_| rng.chance(if uni > 64 { 20 } else { 55 }))
                        .collect();
                    if members.is_empty() {
                        rng.below(u64::from(uni)) as u32
                    } else {
                        make_label(labels, &members)
                    }
                };
                row.push((label, to));
            }
        }
        build_nfa(finals, rows)
    }

    #[allow(clippy::too_many_arguments)]
    fn assert_images_equal(
        layers: &[&dyn Layer],
        tables: &[Table],
        f: &TokenNfa,
        b: &TokenNfa,
        labels: &LabelTable,
        uni: u32,
        rng: &mut Rng,
        ctx: &str,
    ) {
        let mut screen = Screen::new(layers, ScreenCaps::default());
        screen.scratch.labels = labels.clone();
        let mut ref_labels = labels.clone();
        let refs: Vec<&Table> = tables.iter().collect();
        let mut steps = 0u64;
        let got = screen
            .image(&refs, f, b, 0, &mut steps, &mut |_| false)
            .ok()
            .expect("vectorized image succeeds");
        let want = image_reference(&refs, f, b, &mut ref_labels, ScreenCaps::default());
        assert_eq!(got.is_empty(), want.is_empty(), "{ctx}: emptiness mismatch");
        if uni <= 6 {
            let gs = accepted_strings(&got, &screen.scratch.labels, 4, 2000).unwrap();
            let ws = accepted_strings(&want, &ref_labels, 4, 2000).unwrap();
            assert_eq!(gs, ws, "{ctx}: exact language mismatch");
        } else {
            // Check exact acceptance on sampled words including empty and single-token words.
            assert_eq!(
                accepts(&got, &screen.scratch.labels, &[]),
                accepts(&want, &ref_labels, &[]),
                "{ctx}: empty word mismatch"
            );
            let mut probes = Vec::new();
            let mut q: VecDeque<(u32, u32, Vec<u32>)> = VecDeque::new();
            if !got.is_empty() {
                q.push_back((0, 0, Vec::new()));
            }
            while let Some((s, depth, w)) = q.pop_front() {
                if got.finals[s as usize] {
                    probes.push(w.clone());
                }
                if depth < 3 && probes.len() < 40 {
                    for &(label, to) in got.row(s) {
                        if let Some(tok) = screen.scratch.labels.members(label).next() {
                            let mut nw = w.clone();
                            nw.push(tok);
                            q.push_back((to, depth + 1, nw));
                        }
                    }
                }
            }
            for _ in 0..80 {
                let len = rng.below(5) as usize;
                let w: Vec<u32> = (0..len).map(|_| rng.below(u64::from(uni)) as u32).collect();
                probes.push(w);
            }
            for w in probes {
                assert_eq!(
                    accepts(&got, &screen.scratch.labels, &w),
                    accepts(&want, &ref_labels, &w),
                    "{ctx}: word {w:?} mismatch"
                );
            }
        }
    }

    #[test]
    fn vectorized_image_matches_reference_on_all_label_kinds_and_indexed_f() {
        let uni = 130u32;
        let mut meter = crate::BuildMeter::default_limits();
        let mut b1 = NfaBuilder::new("t1", uni, &mut meter);
        let s0 = b1.add_state(false).unwrap();
        let s1 = b1.add_state(true).unwrap();
        let s2 = b1.add_state(true).unwrap();
        let c_in = b1
            .add_set(TokenSet::from_tokens(uni, &[0, 1, 2, 64, 65, 128, 129]))
            .unwrap();
        let c_same = b1
            .add_set(TokenSet::from_tokens(uni, &[1, 3, 64, 66, 129]))
            .unwrap();
        let c_quiet = b1
            .add_set(TokenSet::from_tokens(uni, &[4, 67, 127]))
            .unwrap();
        // EPS->EPS self-loop, set->EPS, EPS->Tok, Set->Same, Class->Image (SetOut::Any set), Tok->Tok.
        b1.add_arc(s0, Input::Eps, Output::Eps, s0, &[], 0, 0)
            .unwrap();
        b1.add_arc(s0, Input::Class(c_quiet), Output::Eps, s1, &[], 0, 0)
            .unwrap();
        b1.add_arc(s0, Input::Eps, Output::Tok(5), s1, &[], 0, 0)
            .unwrap();
        b1.add_arc(s0, Input::Class(c_same), Output::Same, s1, &[], 0, 0)
            .unwrap();
        b1.add_arc(s0, Input::Class(c_in), Output::Tok(10), s2, &[], 0, 0)
            .unwrap();
        b1.add_arc(s0, Input::Class(c_in), Output::Tok(70), s2, &[], 0, 0)
            .unwrap();
        b1.add_arc(s0, Input::Tok(2), Output::Tok(128), s1, &[], 0, 0)
            .unwrap();
        b1.add_arc(s1, Input::Class(c_same), Output::Same, s1, &[], 0, 0)
            .unwrap();
        b1.add_arc(s1, Input::Tok(10), Output::Eps, s2, &[], 0, 0)
            .unwrap();
        let l1 = b1.finish();

        let mut b2 = NfaBuilder::new("t2", uni, &mut meter);
        let p0 = b2.add_state(true).unwrap();
        let p1 = b2.add_state(true).unwrap();
        let pset = b2
            .add_set(TokenSet::from_tokens(uni, &[0, 5, 64, 70, 128]))
            .unwrap();
        b2.add_arc(p0, Input::Class(pset), Output::Same, p1, &[], 0, 0)
            .unwrap();
        b2.add_arc(p1, Input::Class(pset), Output::Tok(64), p0, &[], 0, 0)
            .unwrap();
        let l2 = b2.finish();

        let t1 = Table::read(&l1, u64::MAX).unwrap();
        let t2 = Table::read(&l2, u64::MAX).unwrap();
        let mut labels = LabelTable::default();
        labels.begin_word(uni, None);
        let f_set = make_label(&mut labels, &[0, 2, 4, 64, 65, 67, 128, 129]);
        let b_set = make_label(&mut labels, &[1, 5, 10, 64, 70, 128, 129]);
        // State 0 has >= 5 arcs mixing single tokens (with NFA duplicate token 2) and sets to exercise FIndex.
        let f = build_nfa(
            vec![false, true, true],
            vec![
                vec![(1, 1), (2, 1), (2, 2), (3, 1), (10, 2), (f_set, 1)],
                vec![(f_set, 1), (64, 2)],
                vec![(66, 2)],
            ],
        );
        let b = build_nfa(
            vec![true, true],
            vec![vec![(b_set, 1), (128, 0)], vec![(b_set, 1), (5, 0)]],
        );
        let mut rng = Rng(0x1a6e_0001);
        assert_images_equal(&[&l1], &[t1], &f, &b, &labels, uni, &mut rng, "single");
        let t1 = Table::read(&l1, u64::MAX).unwrap();
        assert_images_equal(
            &[&l1, &l2],
            &[t1, t2],
            &f,
            &b,
            &labels,
            uni,
            &mut rng,
            "fork",
        );
        // Empty `f` and empty `b` fast paths.
        let empty_nfa = TokenNfa::empty();
        let t1 = Table::read(&l1, u64::MAX).unwrap();
        assert_images_equal(
            &[&l1],
            &[t1],
            &empty_nfa,
            &b,
            &labels,
            uni,
            &mut rng,
            "empty_f",
        );
        let t1 = Table::read(&l1, u64::MAX).unwrap();
        assert_images_equal(
            &[&l1],
            &[t1],
            &f,
            &empty_nfa,
            &labels,
            uni,
            &mut rng,
            "empty_b",
        );
    }

    #[test]
    fn vectorized_image_differential_small_and_wide_alphabets() {
        let mut rng = Rng(0x1a6e_d1ff);
        let mut saw_same = 0u64;
        let mut saw_any_set = 0u64;
        let mut saw_indexed_f = 0u64;
        let mut saw_fork = 0u64;
        for inst in 0..80u32 {
            let uni = if inst < 55 {
                2 + inst % 5
            } else {
                65 + (inst - 55) * 3
            };
            let fork = inst % 4 == 0;
            let l1 = shape_layer(&mut rng, uni, inst % 3 == 0);
            let t1 = Table::read(&l1, u64::MAX).unwrap();
            let (l2_opt, tables) = if fork {
                saw_fork += 1;
                let l2 = shape_layer(&mut rng, uni, inst % 2 == 0);
                let t2 = Table::read(&l2, u64::MAX).unwrap();
                (Some(l2), vec![t1, t2])
            } else {
                (None, vec![t1])
            };
            for t in &tables {
                for w in t.wide.iter().flatten() {
                    match w.out {
                        SetOut::Same => saw_same += 1,
                        SetOut::Any(r) if t.labels.is_set(r) => saw_any_set += 1,
                        _ => {}
                    }
                }
            }
            let mut labels = LabelTable::default();
            labels.begin_word(uni, None);
            let force_dense = inst % 2 == 0;
            let f_states = 3 + rng.below(3) as u32;
            let f = random_nfa(&mut rng, &mut labels, uni, f_states, force_dense);
            if f.row(0).len() >= F_INDEX_MIN_ROW {
                saw_indexed_f += 1;
            }
            let b_states = 2 + rng.below(3) as u32;
            let b = random_nfa(&mut rng, &mut labels, uni, b_states, false);
            let layer_refs: Vec<&dyn Layer> = match &l2_opt {
                Some(l2) => vec![&l1 as &dyn Layer, l2 as &dyn Layer],
                None => vec![&l1 as &dyn Layer],
            };
            assert_images_equal(
                &layer_refs,
                &tables,
                &f,
                &b,
                &labels,
                uni,
                &mut rng,
                &format!("inst={inst} uni={uni} fork={fork}"),
            );
        }
        assert!(
            saw_same > 0 && saw_any_set > 0 && saw_indexed_f > 0 && saw_fork > 0,
            "missing coverage: same={saw_same} any_set={saw_any_set} indexed_f={saw_indexed_f} fork={saw_fork}"
        );
    }

    #[test]
    fn vectorized_image_respects_stop_and_state_cap() {
        let uni = 8u32;
        let mut rng = Rng(0x1a6e_ca90);
        let l1: NfaLayer = shape_layer(&mut rng, uni, false);
        let t1 = Table::read(&l1, u64::MAX).unwrap();
        let mut labels = LabelTable::default();
        labels.begin_word(uni, None);
        let f = random_nfa(&mut rng, &mut labels, uni, 5, true);
        let b = random_nfa(&mut rng, &mut labels, uni, 5, true);

        let mut stopped_screen = Screen::new(&[&l1 as &dyn Layer], ScreenCaps::default());
        stopped_screen.scratch.labels = labels.clone();
        let mut steps = 0;
        let stop_res = stopped_screen.image(&[&t1], &f, &b, 0, &mut steps, &mut |_| true);
        assert!(matches!(stop_res, Err(Halt::Stopped)));

        let cap_caps = ScreenCaps {
            max_states: 1,
            max_bytes: u64::MAX,
            max_steps: u64::MAX,
        };
        let mut capped_screen = Screen::new(&[&l1 as &dyn Layer], cap_caps);
        capped_screen.scratch.labels = labels;
        let cap_res = capped_screen.image(&[&t1], &f, &b, 0, &mut steps, &mut |_| false);
        assert!(matches!(cap_res, Err(Halt::Reason(ScreenReason::StateCap))));
    }

    #[test]
    fn vectorized_image_meet_fast_heap_fallback() {
        // uni = 260 gives stride = 5 (> 4), exercising meet_fast's heap fallback.
        let uni = 260u32;
        let mut meter = crate::BuildMeter::default_limits();
        let mut b1 = NfaBuilder::new("wide", uni, &mut meter);
        let s0 = b1.add_state(false).unwrap();
        let s1 = b1.add_state(true).unwrap();
        let c_same = b1
            .add_set(TokenSet::from_tokens(uni, &[0, 64, 128, 192, 256, 259]))
            .unwrap();
        b1.add_arc(s0, Input::Class(c_same), Output::Same, s1, &[], 0, 0)
            .unwrap();
        let l1 = b1.finish();
        let t1 = Table::read(&l1, u64::MAX).unwrap();
        let mut labels = LabelTable::default();
        labels.begin_word(uni, None);
        let f_set = make_label(&mut labels, &[0, 64, 192, 256, 258, 259]);
        let b_set = make_label(&mut labels, &[0, 2, 64, 128, 256, 257, 259]);
        let f = build_nfa(vec![false, true], vec![vec![(f_set, 1)], vec![]]);
        let b = build_nfa(vec![false, true], vec![vec![(b_set, 1)], vec![]]);
        let mut rng = Rng(0x1a6e_0260);
        assert_images_equal(&[&l1], &[t1], &f, &b, &labels, uni, &mut rng, "uni260");
        let t1 = Table::read(&l1, u64::MAX).unwrap();
        let mut screen = Screen::new(&[&l1 as &dyn Layer], ScreenCaps::default());
        screen.scratch.labels = labels;
        let mut steps = 0u64;
        let got = screen
            .image(&[&t1], &f, &b, 0, &mut steps, &mut |_| false)
            .ok()
            .expect("uni260 image succeeds");
        for tok in [0u32, 64, 256, 259] {
            assert!(
                accepts(&got, &screen.scratch.labels, &[tok]),
                "missing [{tok}]"
            );
        }
        for tok in [2u32, 128, 192, 257, 258] {
            assert!(
                !accepts(&got, &screen.scratch.labels, &[tok]),
                "unexpected [{tok}]"
            );
        }
    }
}

mod best_first_tests {
    use std::sync::atomic::AtomicBool;

    use super::super::ball::Ball;
    use super::super::best_first::{
        BestFirstLimits, BestFirstStopReason, FlatEditCost, WeightedEditCost,
    };
    use crate::layer::Token;

    /// Exact weighted Optimal String Alignment (restricted Damerau-Levenshtein) DP oracle.
    fn brute_osa<C: WeightedEditCost>(q: &[Token], s: &[Token], cost: &C) -> Option<u64> {
        let (m, n) = (q.len(), s.len());
        let mut dp = vec![vec![None::<u64>; n + 1]; m + 1];
        dp[0][0] = Some(0);
        for i in 0..=m {
            for j in 0..=n {
                let Some(cur) = dp[i][j] else { continue };
                let update = |cell: &mut Option<u64>, val: u64| {
                    *cell = Some(cell.map_or(val, |prev| prev.min(val)));
                };
                if j < n {
                    if let Some(c) = cost.insert(s[j]) {
                        if let Some(v) = cur.checked_add(c) {
                            update(&mut dp[i][j + 1], v);
                        }
                    }
                }
                if i < m {
                    if let Some(c) = cost.delete(q[i]) {
                        if let Some(v) = cur.checked_add(c) {
                            update(&mut dp[i + 1][j], v);
                        }
                    }
                }
                if i < m && j < n {
                    let c = if q[i] == s[j] {
                        Some(0)
                    } else {
                        cost.substitute(q[i], s[j])
                    };
                    if let Some(c) = c {
                        if let Some(v) = cur.checked_add(c) {
                            update(&mut dp[i + 1][j + 1], v);
                        }
                    }
                }
                if i + 1 < m
                    && j + 1 < n
                    && q[i] != q[i + 1]
                    && s[j] == q[i + 1]
                    && s[j + 1] == q[i]
                {
                    if let Some(c) = cost.transpose(q[i], q[i + 1]) {
                        if let Some(v) = cur.checked_add(c) {
                            update(&mut dp[i + 2][j + 2], v);
                        }
                    }
                }
            }
        }
        dp[m][n]
    }

    /// Reference sorted list using `Ball::strings` + brute-force weighted OSA.
    fn brute_top_k<C: WeightedEditCost>(
        ball: &Ball,
        query: &[Token],
        cost: &C,
        max_len: usize,
        max_cost: u64,
    ) -> Vec<(Vec<Token>, u64)> {
        let mut all: Vec<(Vec<Token>, u64)> = ball
            .strings(50_000, max_len)
            .expect("small test ball enumerates")
            .into_iter()
            .filter_map(|s| {
                let c = brute_osa(query, &s, cost)?;
                (c <= max_cost).then_some((s, c))
            })
            .collect();
        all.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        all
    }

    struct NonUniformCost {
        allow_ins_zero: bool,
        ban_sub_zero: bool,
    }

    impl WeightedEditCost for NonUniformCost {
        fn insert(&self, tok: Token) -> Option<u64> {
            if self.allow_ins_zero && tok == 0 {
                return Some(0);
            }
            Some(10 + u64::from(tok) * 7)
        }

        fn delete(&self, q: Token) -> Option<u64> {
            Some(12 + u64::from(q) * 5)
        }

        fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
            if q == tok {
                return Some(0);
            }
            if self.ban_sub_zero && tok == 0 {
                return None;
            }
            // Tokens (1, 2) act as a zero-cost diacritic/case pair.
            if (q == 1 && tok == 2) || (q == 2 && tok == 1) {
                return Some(0);
            }
            Some(4 + u64::from(q.abs_diff(tok)) * 6)
        }

        fn transpose(&self, q0: Token, q1: Token) -> Option<u64> {
            Some(7 + u64::from((q0 + q1) % 3) * 4)
        }
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    #[test]
    fn best_first_does_not_prune_distinct_prefixes_sharing_ball_state_and_dedups_multipath() {
        // State 1 serves two distinct prefixes; state 2 creates a duplicate `"ab"` path.
        let ball = Ball {
            finals: vec![false, false, false, true],
            arcs: vec![
                vec![(0, 1), (2, 1), (0, 2)],
                vec![(1, 3)],
                vec![(1, 3)],
                vec![],
            ],
        };
        let cost = FlatEditCost {
            insert: 10,
            delete: 10,
            substitute: 15,
            transpose: 8,
        };
        let out = ball.best_first_strings(
            &[0, 1],
            &cost,
            BestFirstLimits {
                max_cost: 50,
                max_results: 10,
                max_pops: 10_000,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(out.stop, BestFirstStopReason::Complete);
        assert_eq!(out.results, vec![(vec![0, 1], 0), (vec![2, 1], 15)]);
    }

    #[test]
    fn best_first_matches_brute_force_osa_on_random_acyclic_nfas() {
        let mut rng = Rng(0x1946_A1B2_C3D4_E5F6);
        for case in 0..80 {
            let states = 2 + rng.below(6) as usize;
            let alpha = 4u32;
            let mut arcs = vec![Vec::new(); states];
            for (s, row) in arcs.iter_mut().enumerate().take(states - 1) {
                let edges = 1 + rng.below(5);
                for _ in 0..edges {
                    let to = (s + 1 + rng.below((states - s - 1) as u64) as usize) as u32;
                    row.push((rng.below(alpha.into()) as u32, to));
                }
            }
            let finals: Vec<bool> = (0..states)
                .map(|s| s == states - 1 || rng.below(4) == 0)
                .collect();
            let ball = Ball { finals, arcs };
            let q_len = rng.below(5) as usize;
            let query: Vec<Token> = (0..q_len).map(|_| rng.below(alpha.into()) as u32).collect();
            let cost = NonUniformCost {
                allow_ins_zero: case % 3 == 0,
                ban_sub_zero: case % 2 == 0,
            };
            let max_cost = 5 + rng.below(40);
            let want = brute_top_k(&ball, &query, &cost, states, max_cost);
            let got = ball.best_first_strings(
                &query,
                &cost,
                BestFirstLimits {
                    max_cost,
                    max_results: 50_000,
                    max_pops: 500_000,
                    interrupt: None,
                    composed_damerau2: false,
                },
            );
            assert_eq!(got.stop, BestFirstStopReason::Complete, "case={case}");
            assert_eq!(
                got.results, want,
                "case={case} query={query:?} max_cost={max_cost}"
            );

            // Check top-K early stop against the exact global prefix of `want`.
            if want.len() > 2 {
                let k = 1 + (rng.below((want.len() - 1) as u64) as usize);
                let topk = ball.best_first_strings(
                    &query,
                    &cost,
                    BestFirstLimits {
                        max_cost,
                        max_results: k,
                        max_pops: 500_000,
                        interrupt: None,
                        composed_damerau2: false,
                    },
                );
                assert_eq!(
                    topk.stop,
                    BestFirstStopReason::MaxResults,
                    "case={case} k={k}"
                );
                assert_eq!(topk.results, want[..k], "case={case} k={k}");
            }
        }
    }

    #[test]
    fn best_first_matches_brute_force_on_cyclic_ball_and_guards_zero_cost_cycle() {
        // Sigma* over {0, 1, 2}.
        let ball = Ball {
            finals: vec![true],
            arcs: vec![vec![(0, 0), (1, 0), (2, 0)]],
        };
        let query = [0, 1];
        let cost = NonUniformCost {
            allow_ins_zero: false,
            ban_sub_zero: false,
        };
        let max_cost = 30;
        let max_len = query.len() + (max_cost / 10) as usize + 1;
        // Enumerate all strings over {0, 1, 2} up to `max_len` (`Ball::strings` caps on cycles).
        let mut all_strings = vec![Vec::<Token>::new()];
        let mut cur_start = 0usize;
        for _ in 0..max_len {
            let cur_end = all_strings.len();
            for i in cur_start..cur_end {
                let base = all_strings[i].clone();
                for tok in 0..3u32 {
                    let mut next = base.clone();
                    next.push(tok);
                    all_strings.push(next);
                }
            }
            cur_start = cur_end;
        }
        let mut want: Vec<(Vec<Token>, u64)> = all_strings
            .into_iter()
            .filter_map(|s| {
                let c = brute_osa(&query, &s, &cost)?;
                (c <= max_cost).then_some((s, c))
            })
            .collect();
        want.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let got = ball.best_first_strings(
            &query,
            &cost,
            BestFirstLimits {
                max_cost,
                max_results: 50_000,
                max_pops: 500_000,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(got.stop, BestFirstStopReason::Complete);
        assert_eq!(got.results, want);

        // Zero-cost insertion on a live cycle must fail closed.
        let zero_ins = NonUniformCost {
            allow_ins_zero: true,
            ban_sub_zero: false,
        };
        let refused = ball.best_first_strings(
            &query,
            &zero_ins,
            BestFirstLimits {
                max_cost: 30,
                max_results: 10,
                max_pops: 10_000,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(refused.stop, BestFirstStopReason::ZeroCostCycle);
        assert!(refused.results.is_empty());

        // StepCap and Interrupt stop cooperatively.
        let capped = ball.best_first_strings(
            &query,
            &cost,
            BestFirstLimits {
                max_cost: 100,
                max_results: 10_000,
                max_pops: 5,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(capped.stop, BestFirstStopReason::StepCap);

        let flag = AtomicBool::new(true);
        let stopped = ball.best_first_strings(
            &query,
            &cost,
            BestFirstLimits {
                max_cost: 100,
                max_results: 10_000,
                max_pops: 10_000,
                interrupt: Some(&flag),
                composed_damerau2: false,
            },
        );
        assert_eq!(stopped.stop, BestFirstStopReason::Interrupted);
    }

    #[test]
    fn best_first_handles_empty_dead_and_disallowed_ops() {
        let empty = Ball {
            finals: Vec::new(),
            arcs: Vec::new(),
        };
        let flat = FlatEditCost {
            insert: 10,
            delete: 10,
            substitute: 10,
            transpose: 10,
        };
        let out = empty.best_first_strings(
            &[0],
            &flat,
            BestFirstLimits {
                max_cost: 50,
                max_results: 5,
                max_pops: 100,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(out.stop, BestFirstStopReason::Complete);
        assert!(out.results.is_empty());

        // Empty query vs ball accepting empty string.
        let eps = Ball {
            finals: vec![true],
            arcs: vec![vec![]],
        };
        let out_eps = eps.best_first_strings(
            &[],
            &flat,
            BestFirstLimits {
                max_cost: 0,
                max_results: 5,
                max_pops: 100,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(out_eps.stop, BestFirstStopReason::Complete);
        assert_eq!(out_eps.results, vec![(vec![], 0)]);

        // `max_results == 0` stops cleanly on a live ball.
        let zero_k = eps.best_first_strings(
            &[],
            &flat,
            BestFirstLimits {
                max_cost: 0,
                max_results: 0,
                max_pops: 100,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(zero_k.stop, BestFirstStopReason::MaxResults);
        assert!(zero_k.results.is_empty());

        // No inserts allowed and ball is strictly longer than query -> pruned immediately.
        struct NoIns;
        impl WeightedEditCost for NoIns {
            fn insert(&self, _: Token) -> Option<u64> {
                None
            }
            fn delete(&self, _: Token) -> Option<u64> {
                Some(10)
            }
            fn substitute(&self, q: Token, t: Token) -> Option<u64> {
                Some(if q == t { 0 } else { 10 })
            }
            fn transpose(&self, _: Token, _: Token) -> Option<u64> {
                None
            }
        }
        let len2 = Ball {
            finals: vec![false, false, true],
            arcs: vec![vec![(0, 1)], vec![(0, 2)], vec![]],
        };
        let pruned = len2.best_first_strings(
            &[0],
            &NoIns,
            BestFirstLimits {
                max_cost: 100,
                max_results: 5,
                max_pops: 100,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(pruned.stop, BestFirstStopReason::Complete);
        assert!(pruned.results.is_empty());
        assert_eq!(pruned.pops, 0);
    }

    #[test]
    fn best_first_extracts_top_20_from_million_survivor_ball_without_enumeration() {
        // Sigma^6 over alphabet 0..10 accepts 1,000,000 distinct strings (5x MAX_SURVIVORS = 200,000).
        let len = 6usize;
        let alpha = 10u32;
        let finals: Vec<bool> = (0..=len).map(|i| i == len).collect();
        let arcs: Vec<Vec<(Token, u32)>> = (0..=len)
            .map(|i| {
                if i < len {
                    (0..alpha).map(|t| (t, (i + 1) as u32)).collect()
                } else {
                    Vec::new()
                }
            })
            .collect();
        let ball = Ball { finals, arcs };
        let query = [0, 1, 2, 3, 4, 5];

        struct KeyboardLike;
        impl WeightedEditCost for KeyboardLike {
            fn insert(&self, _: Token) -> Option<u64> {
                Some(100)
            }
            fn delete(&self, _: Token) -> Option<u64> {
                Some(100)
            }
            fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
                if q == tok {
                    Some(0)
                } else if q.abs_diff(tok) == 1 {
                    Some(10)
                } else {
                    Some(50)
                }
            }
            fn transpose(&self, _: Token, _: Token) -> Option<u64> {
                Some(40)
            }
        }

        let started = std::time::Instant::now();
        let out = ball.best_first_strings(
            &query,
            &KeyboardLike,
            BestFirstLimits {
                max_cost: 200,
                max_results: 20,
                max_pops: 100_000,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "1M-survivor ball top-20: pops={} elapsed={elapsed_ms:.3}ms results={}",
            out.pops,
            out.results.len()
        );
        assert_eq!(out.stop, BestFirstStopReason::MaxResults);
        assert_eq!(out.results.len(), 20);
        // Exact match first (cost 0).
        assert_eq!(out.results[0], (query.to_vec(), 0));
        // Next 11 are all distance-1 neighbor substitutions (cost 10).
        let mut expected_10 = Vec::new();
        for pos in 0..len {
            for tok in 0..alpha {
                if query[pos].abs_diff(tok) == 1 {
                    let mut w = query.to_vec();
                    w[pos] = tok;
                    expected_10.push((w, 10u64));
                }
            }
        }
        expected_10.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(expected_10.len(), 11);
        assert_eq!(&out.results[1..12], expected_10.as_slice());
        // Remaining 8 have cost 20 (two adjacent-neighbor substitutions) and are sorted lexicographically.
        assert!(out.results[12..].iter().all(|(_, c)| *c == 20));
        for pair in out.results[12..].windows(2) {
            assert!(pair[0].0 < pair[1].0);
        }
        assert!(out.pops < 2_000, "too many pops on 1M ball: {}", out.pops);
    }

    #[test]
    fn best_first_zero_cost_cycle_uses_exact_tarjan_scc_over_zero_insert_arcs() {
        struct ZeroOnTok0;
        impl WeightedEditCost for ZeroOnTok0 {
            fn insert(&self, tok: Token) -> Option<u64> {
                Some(if tok == 0 { 0 } else { 10 })
            }
            fn delete(&self, _: Token) -> Option<u64> {
                Some(10)
            }
            fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
                Some(if q == tok { 0 } else { 10 })
            }
            fn transpose(&self, _: Token, _: Token) -> Option<u64> {
                Some(10)
            }
        }
        let limits = BestFirstLimits {
            max_cost: 20,
            max_results: 20,
            max_pops: 5_000,
            interrupt: None,
            composed_damerau2: false,
        };

        // Mixed cycle: `0 --(1, ins=10)--> 1 --(0, ins=0)--> 0` is strictly positive per cycle.
        let mixed = Ball {
            finals: vec![true, false],
            arcs: vec![vec![(1, 1)], vec![(0, 0)]],
        };
        let mixed_out = mixed.best_first_strings(&[], &ZeroOnTok0, limits);
        assert_eq!(mixed_out.stop, BestFirstStopReason::Complete);
        assert_eq!(
            mixed_out.results,
            vec![(vec![], 0), (vec![1, 0], 10), (vec![1, 0, 1, 0], 20)]
        );

        // Zero-cost bridge between two positive-cost cycles must NOT trigger `ZeroCostCycle`.
        let bridged = Ball {
            finals: vec![false, true],
            arcs: vec![vec![(1, 0), (0, 1)], vec![(1, 1)]],
        };
        let bridged_out = bridged.best_first_strings(&[], &ZeroOnTok0, limits);
        assert_eq!(bridged_out.stop, BestFirstStopReason::Complete);
        assert!(bridged_out.results.contains(&(vec![0], 0)));
        assert!(bridged_out.results.contains(&(vec![1, 0], 10)));

        // Pure 2-node zero-cost cycle `0 --(0)--> 1 --(0)--> 0` must fail closed.
        let pure_zero = Ball {
            finals: vec![true, false],
            arcs: vec![vec![(0, 1)], vec![(0, 0)]],
        };
        let refused = pure_zero.best_first_strings(&[], &ZeroOnTok0, limits);
        assert_eq!(refused.stop, BestFirstStopReason::ZeroCostCycle);
        assert!(refused.results.is_empty());
    }

    #[test]
    fn best_first_returns_complete_when_k_equals_survivors_with_leftover_dead_end_entry() {
        // State 2 stays in the heap at `f=10` (via `ins(9)=0`) but can only accept via `ins(2)=20 > 15`.
        struct ExpensiveTok2;
        impl WeightedEditCost for ExpensiveTok2 {
            fn insert(&self, tok: Token) -> Option<u64> {
                match tok {
                    9 => Some(0),
                    2 => Some(20),
                    _ => Some(10),
                }
            }
            fn delete(&self, _: Token) -> Option<u64> {
                Some(10)
            }
            fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
                Some(if q == tok { 0 } else { 10 })
            }
            fn transpose(&self, _: Token, _: Token) -> Option<u64> {
                Some(10)
            }
        }
        let ball = Ball {
            finals: vec![false, true, false, true, false, true],
            arcs: vec![
                vec![(0, 1), (1, 2)],
                vec![],
                vec![(2, 3), (9, 4)],
                vec![],
                vec![(2, 5)],
                vec![],
            ],
        };
        let out = ball.best_first_strings(
            &[0],
            &ExpensiveTok2,
            BestFirstLimits {
                max_cost: 15,
                max_results: 1,
                max_pops: 100,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(out.stop, BestFirstStopReason::Complete);
        assert_eq!(out.results, vec![(vec![0], 0)]);
        assert!(out.pops > 1, "leftover heap entry must have been explored");
    }

    #[test]
    fn best_first_covers_flat_ops_disallowed_delete_overflow_and_mid_tier_step_cap() {
        let flat = FlatEditCost {
            insert: 7,
            delete: 9,
            substitute: 11,
            transpose: 5,
        };
        // Covers exact match (0), transpose (5), insert (7), delete (9), substitute (11).
        let ball = Ball {
            finals: vec![false, true, true, true],
            arcs: vec![
                vec![(0, 1), (1, 1), (2, 1)],
                vec![(0, 2), (1, 2), (2, 2)],
                vec![(0, 3)],
                vec![],
            ],
        };
        let out = ball.best_first_strings(
            &[0, 1],
            &flat,
            BestFirstLimits {
                max_cost: 15,
                max_results: 50,
                max_pops: 1_000,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(out.stop, BestFirstStopReason::Complete);
        assert!(out.results.contains(&(vec![0, 1], 0)));
        assert!(out.results.contains(&(vec![1, 0], 5)));
        assert!(out.results.contains(&(vec![0, 1, 0], 7)));
        assert!(out.results.contains(&(vec![0], 9)));
        assert!(out.results.contains(&(vec![1], 9)));
        assert!(out.results.contains(&(vec![0, 2], 11)));

        // Disallowed delete prunes strictly shorter strings cleanly.
        struct NoDel;
        impl WeightedEditCost for NoDel {
            fn insert(&self, _: Token) -> Option<u64> {
                Some(10)
            }
            fn delete(&self, _: Token) -> Option<u64> {
                None
            }
            fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
                Some(if q == tok { 0 } else { 10 })
            }
            fn transpose(&self, _: Token, _: Token) -> Option<u64> {
                Some(10)
            }
        }
        let len1 = Ball {
            finals: vec![false, true],
            arcs: vec![vec![(0, 1)], vec![]],
        };
        let no_del = len1.best_first_strings(
            &[0, 1],
            &NoDel,
            BestFirstLimits {
                max_cost: 100,
                max_results: 5,
                max_pops: 100,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(no_del.stop, BestFirstStopReason::Complete);
        assert!(no_del.results.is_empty());

        // `u64::MAX` overflow never wraps to a small cost.
        struct HugeCost;
        impl WeightedEditCost for HugeCost {
            fn insert(&self, _: Token) -> Option<u64> {
                Some(u64::MAX - 1)
            }
            fn delete(&self, _: Token) -> Option<u64> {
                Some(10)
            }
            fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
                Some(if q == tok { 0 } else { u64::MAX - 1 })
            }
            fn transpose(&self, _: Token, _: Token) -> Option<u64> {
                Some(u64::MAX - 1)
            }
        }
        let len2 = Ball {
            finals: vec![false, false, true],
            arcs: vec![vec![(1, 1)], vec![(2, 2)], vec![]],
        };
        let ovf = len2.best_first_strings(
            &[0, 0],
            &HugeCost,
            BestFirstLimits {
                max_cost: u64::MAX,
                max_results: 10,
                max_pops: 100,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(ovf.stop, BestFirstStopReason::Complete);
        assert!(ovf.results.is_empty());

        // Mid-tier `StepCap` keeps the finished cost-0 tier and drops the incomplete cost-10 tier.
        let tiered = Ball {
            finals: vec![false, true],
            arcs: vec![vec![(0, 1), (1, 1), (2, 1), (3, 1)], vec![]],
        };
        let capped = tiered.best_first_strings(
            &[0],
            &FlatEditCost {
                insert: 10,
                delete: 10,
                substitute: 10,
                transpose: 10,
            },
            BestFirstLimits {
                max_cost: 20,
                max_results: 10,
                max_pops: 4,
                interrupt: None,
                composed_damerau2: false,
            },
        );
        assert_eq!(capped.stop, BestFirstStopReason::StepCap);
        assert_eq!(capped.results, vec![(vec![0], 0)]);
    }

    #[test]
    fn composed_damerau2_matches_oracle_on_ball_and_surface_nfa() {
        use std::collections::HashMap;

        use super::super::best_first::{
            BestFirstLimits, BestFirstStopReason, FlatEditCost, WeightedEditCost,
        };
        use super::super::surface_acceptor::SurfaceNfa;

        fn edit1_all<C: WeightedEditCost>(
            w: &[Token],
            alpha: &[Token],
            cost: &C,
        ) -> HashMap<Vec<Token>, u64> {
            let mut out: HashMap<Vec<Token>, u64> = HashMap::new();
            let mut put = |s: Vec<Token>, c: u64| {
                out.entry(s)
                    .and_modify(|prev| *prev = (*prev).min(c))
                    .or_insert(c);
            };
            for i in 0..w.len() {
                if let Some(c) = cost.delete(w[i]) {
                    let mut s = w.to_vec();
                    s.remove(i);
                    put(s, c);
                }
                for &tok in alpha {
                    if tok != w[i] {
                        if let Some(c) = cost.substitute(w[i], tok) {
                            let mut s = w.to_vec();
                            s[i] = tok;
                            put(s, c);
                        }
                    }
                }
            }
            for i in 0..=w.len() {
                for &tok in alpha {
                    if let Some(c) = cost.insert(tok) {
                        let mut s = w.to_vec();
                        s.insert(i, tok);
                        put(s, c);
                    }
                }
            }
            for i in 0..w.len().saturating_sub(1) {
                if w[i] != w[i + 1] {
                    if let Some(c) = cost.transpose(w[i], w[i + 1]) {
                        let mut s = w.to_vec();
                        s.swap(i, i + 1);
                        put(s, c);
                    }
                }
            }
            out
        }

        fn oracle<C: WeightedEditCost>(
            q: &[Token],
            alpha: &[Token],
            cost: &C,
            max_cost: u64,
        ) -> Vec<(Vec<Token>, u64)> {
            let mut best: HashMap<Vec<Token>, u64> = HashMap::new();
            best.insert(q.to_vec(), 0);
            let e1 = edit1_all(q, alpha, cost);
            for (s, c) in &e1 {
                best.entry(s.clone())
                    .and_modify(|p| *p = (*p).min(*c))
                    .or_insert(*c);
            }
            for (p, pc) in e1 {
                for (s, sc) in edit1_all(&p, alpha, cost) {
                    if let Some(total) = pc.checked_add(sc) {
                        best.entry(s)
                            .and_modify(|prev| *prev = (*prev).min(total))
                            .or_insert(total);
                    }
                }
            }
            let mut out: Vec<(Vec<Token>, u64)> =
                best.into_iter().filter(|(_, c)| *c <= max_cost).collect();
            out.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
            out
        }

        struct AsymTrans;
        impl WeightedEditCost for AsymTrans {
            fn insert(&self, _tok: Token) -> Option<u64> {
                Some(100)
            }
            fn delete(&self, _q: Token) -> Option<u64> {
                Some(100)
            }
            fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
                assert_ne!(q, tok);
                Some(if (q, tok) == (2, 3) { 90 } else { 100 })
            }
            fn transpose(&self, q0: Token, q1: Token) -> Option<u64> {
                Some(if q0 < q1 { 70 } else { 90 })
            }
        }

        let alpha = [0u32, 1, 2, 3, 4];
        let ball = Ball {
            finals: vec![true],
            arcs: vec![alpha.iter().map(|&t| (t, 0)).collect()],
        };
        let nfa = SurfaceNfa::from_raw_for_test(
            5,
            0,
            vec![true],
            &alpha.iter().map(|&t| (0, t, 0)).collect::<Vec<_>>(),
        );
        let flat = FlatEditCost {
            insert: 100,
            delete: 100,
            substitute: 100,
            transpose: 80,
        };
        let limits = BestFirstLimits {
            max_cost: 200,
            max_results: 2_000,
            max_pops: 500_000,
            interrupt: None,
            composed_damerau2: true,
        };
        // Explicit checks: ace->aed(1.8), ab->bxa(1.8), axb->ba(1.8), abc->bca/cab(1.6).
        for (q, check) in [
            (&[0u32, 2, 4][..], (&[0u32, 4, 3][..], 180u64)),
            (&[0u32, 1][..], (&[1u32, 4, 0][..], 180u64)),
            (&[0u32, 4, 1][..], (&[1u32, 0][..], 180u64)),
            (&[0u32, 1, 2][..], (&[1u32, 2, 0][..], 160u64)),
            (&[0u32, 1, 2][..], (&[2u32, 0, 1][..], 160u64)),
        ] {
            let want = oracle(q, &alpha, &flat, 200);
            assert!(
                want.iter().any(|(s, c)| s == check.0 && *c == check.1),
                "oracle missing {check:?} for q={q:?}"
            );
            let got_nfa = nfa.best_first_edit_strings(q, &flat, Some(2), limits);
            assert_eq!(got_nfa.stop, BestFirstStopReason::Complete);
            assert_eq!(got_nfa.results, want, "nfa flat q={q:?}");

            let want_asym = oracle(q, &alpha, &AsymTrans, 200);
            let got_nfa_asym = nfa.best_first_edit_strings(q, &AsymTrans, Some(2), limits);
            assert_eq!(got_nfa_asym.stop, BestFirstStopReason::Complete);
            assert_eq!(got_nfa_asym.results, want_asym, "nfa asym q={q:?}");

            // On Ball (bounded by exact edit-2 ball for this query).
            let q_units: Vec<Vec<Token>> = q.iter().map(|&t| vec![t]).collect();
            let a_units: Vec<Vec<Token>> = alpha.iter().map(|&t| vec![t]).collect();
            let eball = super::super::ball_build::edit_ball(&q_units, &a_units, 2, 1 << 20, &|u| {
                (u[0], true)
            })
            .unwrap();
            let got_ball = eball.best_first_strings(q, &flat, limits);
            assert_eq!(got_ball.stop, BestFirstStopReason::Complete);
            assert_eq!(got_ball.results, want, "ball flat q={q:?}");
            let got_ball_asym = eball.best_first_strings(q, &AsymTrans, limits);
            assert_eq!(got_ball_asym.stop, BestFirstStopReason::Complete);
            assert_eq!(got_ball_asym.results, want_asym, "ball asym q={q:?}");
        }
        let _ = ball;
    }
}
