//! The early `Yes` and `Table::identity_complete`, with a planted fault that must turn the comparison red.

use super::tests::{built_stack, nfa, probe, random_word};
use super::*;
use crate::layer::{Input, NfaBuilder, NfaLayer, Output};
use crate::tests::Rng;
use crate::TokenSet;

/// A layer over `uni` tokens whose states are `finals`; `build` adds the arcs.
fn layer(
    uni: u32,
    finals: &[bool],
    build: impl FnOnce(&mut NfaBuilder<'_>) -> Vec<(u32, Input, Output, u32)>,
) -> NfaLayer {
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("witness", uni, &mut meter);
    for &f in finals {
        b.add_state(f).unwrap();
    }
    for (from, i, o, to) in build(&mut b) {
        b.add_arc(from, i, o, to, &[], 0, 0).unwrap();
    }
    b.finish()
}

fn complete(l: &NfaLayer) -> bool {
    Table::read(l, u64::MAX)
        .unwrap()
        .identity_complete(crate::Layer::universe(l))
}

fn id_arcs(tokens: &[u32], from: u32, to: u32) -> Vec<(u32, Input, Output, u32)> {
    tokens
        .iter()
        .map(|&t| (from, Input::Tok(t), Output::Tok(t), to))
        .collect()
}

#[test]
fn one_final_state_with_every_identity_arc_contains_the_identity() {
    assert!(complete(&layer(3, &[true], |_| id_arcs(&[0, 1, 2], 0, 0))));
}

#[test]
fn a_class_of_all_tokens_read_and_written_the_same_contains_the_identity() {
    let l = layer(4, &[true], |b| {
        let all = b.add_set(TokenSet::from_tokens(4, &[0, 1, 2, 3])).unwrap();
        vec![(0, Input::Class(all), Output::Same, 0)]
    });
    assert!(complete(&l));
}

#[test]
fn classes_that_together_cover_every_token_contain_the_identity() {
    let l = layer(4, &[true], |b| {
        let lo = b.add_set(TokenSet::from_tokens(4, &[0, 1])).unwrap();
        let hi = b.add_set(TokenSet::from_tokens(4, &[2, 3])).unwrap();
        vec![
            (0, Input::Class(lo), Output::Same, 0),
            (0, Input::Class(hi), Output::Same, 0),
        ]
    });
    assert!(complete(&l));
}

#[test]
fn identity_through_two_final_states_that_lead_into_each_other_contains_it() {
    let l = layer(2, &[true, true], |_| {
        let mut v = id_arcs(&[0], 0, 1);
        v.extend(id_arcs(&[1], 0, 0));
        v.extend(id_arcs(&[0, 1], 1, 0));
        v
    });
    assert!(complete(&l));
}

#[test]
fn a_layer_with_extra_arcs_besides_the_identity_still_contains_it() {
    let l = layer(3, &[true, false], |_| {
        let mut v = id_arcs(&[0, 1, 2], 0, 0);
        v.push((0, Input::Tok(0), Output::Tok(1), 1));
        v.push((0, Input::Eps, Output::Tok(2), 1));
        v
    });
    assert!(complete(&l));
}

#[test]
fn a_missing_token_arc_is_not_the_identity() {
    for missing in 0..3u32 {
        let toks: Vec<u32> = (0..3).filter(|&t| t != missing).collect();
        assert!(!complete(&layer(3, &[true], |_| id_arcs(&toks, 0, 0))));
    }
}

#[test]
fn a_class_short_of_one_token_is_not_the_identity() {
    let l = layer(4, &[true], |b| {
        let some = b.add_set(TokenSet::from_tokens(4, &[0, 1, 3])).unwrap();
        vec![(0, Input::Class(some), Output::Same, 0)]
    });
    assert!(!complete(&l));
}

#[test]
fn identity_arcs_into_a_state_that_is_not_final_are_not_the_identity() {
    let l = layer(2, &[true, false], |_| {
        let mut v = id_arcs(&[0], 0, 0);
        v.extend(id_arcs(&[1], 0, 1));
        v.extend(id_arcs(&[0, 1], 1, 1));
        v
    });
    assert!(!complete(&l));
}

#[test]
fn a_non_final_start_is_not_the_identity() {
    assert!(!complete(&layer(2, &[false], |_| id_arcs(&[0, 1], 0, 0))));
}

#[test]
fn identity_arcs_into_a_state_that_lacks_one_are_not_the_identity() {
    let l = layer(2, &[true, true], |_| {
        let mut v = id_arcs(&[0, 1], 0, 1);
        v.extend(id_arcs(&[0], 1, 1));
        v
    });
    assert!(!complete(&l));
}

#[test]
fn a_swap_and_an_epsilon_only_layer_are_not_the_identity() {
    let swap = layer(2, &[true], |_| {
        vec![
            (0, Input::Tok(0), Output::Tok(1), 0),
            (0, Input::Tok(1), Output::Tok(0), 0),
        ]
    });
    assert!(!complete(&swap));
    assert!(!complete(&layer(2, &[true], |_| vec![(
        0,
        Input::Eps,
        Output::Eps,
        0
    )])));
    assert!(!complete(&layer(2, &[true], |_| Vec::new())));
}

/// A layer that reads and writes every token unchanged and then also does other things: extra states, rewrites, epsilon moves.
fn identity_plus(rng: &mut Rng, uni: u32) -> NfaLayer {
    layer(uni, &[true, rng.chance(50), rng.chance(50)], |_| {
        let all: Vec<u32> = (0..uni).collect();
        let mut v = id_arcs(&all, 0, 0);
        for _ in 0..1 + rng.below(6) {
            let from = rng.below(3) as u32;
            let to = rng.below(3) as u32;
            let t = rng.below(u64::from(uni)) as u32;
            v.push(match rng.below(3) {
                0 => (
                    from,
                    Input::Tok(t),
                    Output::Tok(rng.below(u64::from(uni)) as u32),
                    to,
                ),
                1 => (from, Input::Eps, Output::Tok(t), to),
                _ => (from, Input::Tok(t), Output::Eps, to),
            });
        }
        v
    })
}

/// A permutation of the tokens that moves at least one of them.
fn permutation(rng: &mut Rng, uni: u32) -> NfaLayer {
    let mut map: Vec<u32> = (0..uni).collect();
    for i in (1..uni as usize).rev() {
        map.swap(i, rng.below(i as u64 + 1) as usize);
    }
    if map.iter().enumerate().all(|(i, &m)| i as u32 == m) {
        map.swap(0, 1);
    }
    let arcs: Vec<_> = map
        .iter()
        .enumerate()
        .map(|(i, &o)| (0, Some(i as u32), Some(o), 0))
        .collect();
    nfa(uni, &[true], &arcs)
}

#[derive(Default, Debug)]
struct Tally {
    compared: u64,
    yes: u64,
    mismatches: u64,
    hits: u64,
}

/// The screen with the early test on every automaton against the product probe, on stacks mixing identity layers and permutations.
fn run(instances: u32, mutation: Option<Mutation>) -> Tally {
    let mut rng = Rng(0x1137_0001_5eed_0002);
    let mut t = Tally::default();
    for inst in 0..instances {
        let (uni, mut built) = built_stack(&mut rng, inst);
        built.truncate(1 + rng.below(2) as usize);
        for _ in 0..1 + rng.below(5) {
            let l = if rng.chance(70) {
                identity_plus(&mut rng, uni)
            } else {
                permutation(&mut rng, uni)
            };
            let at = 1 + rng.below(built.len() as u64) as usize;
            built.insert(at, l);
        }
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let mut screen = Screen::new(&refs, ScreenCaps::default());
        screen.witness_min = 0;
        screen.mutation = mutation;
        for _ in 0..40 {
            let w = random_word(&mut rng, uni);
            let expect = probe(&refs, &w);
            t.compared += 1;
            match screen.screen(&w) {
                Screened::Yes => {
                    t.yes += 1;
                    t.mismatches += u64::from(!expect);
                }
                Screened::No => t.mismatches += u64::from(expect),
                Screened::Undecided(r) => panic!("undecided {r:?}"),
            }
        }
        t.hits += screen.witness_hits;
    }
    t
}

#[test]
fn the_early_yes_never_disagrees_with_the_full_pipeline() {
    let t = run(300, None);
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert!(t.hits > 200, "the early test rarely answered: {t:?}");
    assert!(t.yes > t.hits, "no word needed the full pipeline: {t:?}");
}

#[test]
fn with_the_early_test_off_the_answers_are_the_same_and_no_hit_is_counted() {
    let t = run(300, Some(Mutation::NoWitness));
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert_eq!(t.hits, 0, "{t:?}");
}

/// The top writes `0 1`, a swap sits above the identity layer, so the word `0 1` is not accepted.
fn swap_under_top() -> Vec<NfaLayer> {
    let ident = layer(2, &[true], |_| id_arcs(&[0, 1], 0, 0));
    vec![
        nfa(
            2,
            &[false, false, true],
            &[(0, None, Some(0), 1), (1, None, Some(1), 2)],
        ),
        nfa(
            2,
            &[true],
            &[(0, Some(0), Some(1), 0), (0, Some(1), Some(0), 0)],
        ),
        ident,
    ]
}

fn screen_swap_under_top(word: &[u32], mutation: Option<Mutation>) -> (Screened, u64) {
    let built = swap_under_top();
    let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
    assert!(!probe(&refs, word));
    let mut screen = Screen::new(&refs, ScreenCaps::default());
    screen.witness_min = 0;
    screen.mutation = mutation;
    (screen.screen(word), screen.witness_hits)
}

#[test]
fn a_non_identity_layer_above_the_pass_stops_the_early_test() {
    assert_eq!(screen_swap_under_top(&[0, 1], None), (Screened::No, 0));
}

#[test]
fn mutation_every_table_contains_the_identity_goes_red() {
    let (answer, hits) = screen_swap_under_top(&[0, 1], Some(Mutation::IdentityAlways));
    assert_eq!((answer, hits), (Screened::Yes, 1));
}
