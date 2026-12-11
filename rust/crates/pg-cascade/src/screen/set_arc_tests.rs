//! Set-level arcs of a layer equal their pair expansion (#1025 slice 2); each planted mutation must turn the comparison red.

use super::*;
use crate::layer::reduce::{SetArc, SetOut, NO_INPUT};
use crate::layer::{Input, NfaBuilder, NfaLayer, Output, ReduceCaps, Reduction};
use crate::tests::Rng;
use crate::TokenSet;
use std::collections::BTreeSet;

type Pairs = BTreeSet<(u32, u32, u32)>;

/// A random layer with every arc shape, images included; `holes` lets an image leave a member unmapped.
pub(super) fn shape_layer(rng: &mut Rng, uni: u32, holes: bool) -> NfaLayer {
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("shapes", uni, &mut meter);
    let n = 2 + rng.below(5) as u32;
    for _ in 0..n {
        b.add_state(rng.chance(40)).unwrap();
    }
    for _ in 0..(u64::from(n) + rng.below(3 * u64::from(n))) {
        let from = rng.below(u64::from(n)) as u32;
        let to = rng.below(u64::from(n)) as u32;
        let t1 = rng.below(u64::from(uni)) as u32;
        let t2 = rng.below(u64::from(uni)) as u32;
        let members: Vec<u32> = (0..uni).filter(|_| rng.chance(60)).collect();
        let (i, o) = match rng.below(9) {
            0 => (Input::Eps, Output::Eps),
            1 => (Input::Eps, Output::Tok(t1)),
            2 => (Input::Tok(t1), Output::Same),
            3 => (Input::Tok(t1), Output::Eps),
            4 => (Input::Tok(t1), Output::Tok(t2)),
            5 | 6 => {
                let s = b.add_set(TokenSet::from_tokens(uni, &members)).unwrap();
                let o = match rng.below(3) {
                    0 => Output::Same,
                    1 => Output::Eps,
                    _ => Output::Tok(t2),
                };
                if let Output::Tok(x) = o {
                    // a second writer of the same class to the same state: the arcs merge to one that writes a set
                    let y = (x + 1 + rng.below(u64::from(uni - 1).max(1)) as u32) % uni;
                    if rng.chance(50) && y != x {
                        b.add_arc(from, Input::Class(s), Output::Tok(y), to, &[], 0, 0)
                            .unwrap();
                    }
                }
                (Input::Class(s), o)
            }
            _ => {
                let s = b.add_set(TokenSet::from_tokens(uni, &members)).unwrap();
                let image: Vec<u32> = (0..uni)
                    .map(|t| {
                        if members.contains(&t) && !(holes && rng.chance(10)) {
                            rng.below(u64::from(uni.min(2))) as u32
                        } else {
                            NfaBuilder::no_image()
                        }
                    })
                    .collect();
                (Input::Class(s), Output::Image(b.add_image(image).unwrap()))
            }
        };
        b.add_arc(from, i, o, to, &[], 0, 0).unwrap();
    }
    b.finish()
}

/// The pairs `(input or NOSYM, output or NOSYM, to)` a row of set-level arcs stands for.
pub(super) fn expand(v: &[SetArc], labels: &LabelTable) -> Pairs {
    let mut out = Pairs::new();
    for a in v {
        let ins: Vec<u32> = if a.input == NO_INPUT {
            vec![u32::MAX]
        } else {
            labels.members(a.input).collect()
        };
        for x in ins {
            match a.out {
                SetOut::Eps => out.insert((x, u32::MAX, a.to)),
                SetOut::Same => out.insert((x, x, a.to)),
                SetOut::Any(l) => {
                    for y in labels.members(l) {
                        out.insert((x, y, a.to));
                    }
                    true
                }
            };
        }
    }
    out
}

/// `(rows compared, rows that differ)` over random layers, with `fault` planted.
fn tally(fault: Option<ReduceMutation>) -> (u64, u64) {
    let mut rng = Rng(0x5eed_1025);
    let (mut compared, mut bad) = (0, 0);
    for inst in 0..600u32 {
        let uni = 2 + (inst % 5);
        let l = shape_layer(&mut rng, uni, inst % 3 == 0);
        let mut labels = LabelTable::default();
        labels.begin_word(uni, fault);
        for i in 0..l.state_count() {
            let mut v = Vec::new();
            let mapped = l.state_set_arcs(i, &mut labels, &mut v);
            let want = l.pair_arcs(i);
            compared += 1;
            if mapped != want.is_some() {
                bad += 1;
                continue;
            }
            let Some(want) = want else { continue };
            labels.merge_set_arcs(&mut v, 0, &mut 0);
            let want: Pairs = want.into_iter().collect();
            bad += u64::from(expand(&v, &labels) != want);
        }
    }
    (compared, bad)
}

#[test]
fn set_arcs_expand_to_exactly_the_pair_arcs() {
    let (compared, bad) = tally(None);
    assert!(compared > 2000);
    assert_eq!(bad, 0);
}

#[test]
fn mutation_set_union_dropping_a_token_goes_red() {
    assert!(tally(Some(ReduceMutation::SetUnionDropsToken)).1 > 0);
}

#[test]
fn mutation_set_intern_collision_goes_red() {
    assert!(tally(Some(ReduceMutation::SetInternCollision)).1 > 0);
}

#[test]
fn mutation_set_arcs_merging_across_targets_goes_red() {
    assert!(tally(Some(ReduceMutation::SetPiecesMergeIgnoresTarget)).1 > 0);
}

#[test]
fn mutation_image_group_dropping_a_member_goes_red() {
    assert!(tally(Some(ReduceMutation::SetImageGroupDropsMember)).1 > 0);
}

#[test]
fn a_class_to_class_layer_quotients_without_expanding_its_classes() {
    // one state with `any -> any-of-each-output` arcs over a wide alphabet: the pair expansion is huge
    let uni = 4096u32;
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("wide", uni, &mut meter);
    for i in 0..4 {
        b.add_state(i == 3).unwrap();
    }
    let all = b.add_set(TokenSet::full(uni)).unwrap();
    for (from, to) in [(0, 1), (0, 2), (1, 3), (2, 3)] {
        for o in 0..300u32 {
            b.add_arc(from, Input::Class(all), Output::Tok(o), to, &[], 0, 0)
                .unwrap();
        }
    }
    let l = b.finish();
    assert!(l.pair_expansion() > ReduceCaps::default().max_pair_expansion);
    let reduced = l.reduced(ReduceCaps::default());
    assert_eq!(reduced.reduction(), Reduction::Quotient);
    assert_eq!(reduced.state_count(), 3);
}
