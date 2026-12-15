//! The co-reachability table against a forward fixpoint over the tables' own move functions, and the fused search with and without it.

use super::coreach::CoReach;
use super::fused_tests::stack as block_stack;
use super::set_arc_tests::shape_layer;
use super::tests::{all_words, random_word};
use super::*;
use crate::budget::{BuildStop, Interrupt, InterruptReason};
use crate::layer::{ReduceCaps, ScreenLayers};
use crate::tests::Rng;
use crate::NfaLayer;

fn refs(layers: &[NfaLayer]) -> Vec<&dyn Layer> {
    layers.iter().map(|l| l as &dyn Layer).collect()
}

fn stack(rng: &mut Rng, uni: u32) -> Vec<NfaLayer> {
    let n = 2 + rng.below(3) as usize;
    (0..n).map(|_| shape_layer(rng, uni, false)).collect()
}

/// The pairs from which some word lets the fused search reach two final states, by iterating every move to a fixpoint.
fn reference(top: &Table, last: &Table) -> Vec<Vec<bool>> {
    let (n0, n1) = (top.finals.len(), last.finals.len());
    let mut live: Vec<Vec<bool>> = (0..n0)
        .map(|a| (0..n1).map(|b| top.finals[a] && last.finals[b]).collect())
        .collect();
    loop {
        let mut changed = false;
        for q0 in 0..n0 {
            for q1 in 0..n1 {
                if live[q0][q1] {
                    continue;
                }
                let mut hit = false;
                top.each_quiet_to(q0 as u32, |to| hit |= live[to as usize][q1]);
                let mut arcs: Vec<(u32, u32)> = last.quiet[q1].clone();
                arcs.extend(last.narrow[q1].iter().map(|&(_, inp, to)| (inp, to)));
                arcs.extend(
                    last.wide[q1]
                        .iter()
                        .filter(|w| !matches!(w.out, crate::layer::SetOut::Eps))
                        .map(|w| (w.input, w.to)),
                );
                for (inp, to) in arcs {
                    if inp == EPS {
                        hit |= live[q0][to as usize];
                    } else {
                        for x in last.labels.members(inp) {
                            top.each_writing(q0 as u32, x, |_, to0| {
                                hit |= live[to0 as usize][to as usize]
                            });
                        }
                    }
                }
                if hit {
                    live[q0][q1] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            return live;
        }
    }
}

fn pair(screen: &Screen) -> (&Table, &Table) {
    let last = *screen.plan.last().and_then(|b| b.unit.last()).unwrap();
    (&screen.tables[screen.ids[0]], &screen.tables[last])
}

#[test]
fn the_table_equals_a_forward_fixpoint_over_random_stacks() {
    let mut rng = Rng(0x1170_c0ea_0001);
    let (mut live, mut dead) = (0u64, 0u64);
    for inst in 0..300u32 {
        let layers = stack(&mut rng, 2 + inst % 3);
        let screen = Screen::new(&refs(&layers), ScreenCaps::default());
        if screen.refusal().is_some() || screen.ids.len() < 2 {
            continue;
        }
        let (top, last) = pair(&screen);
        let table = CoReach::build(top, last, &mut BuildMeter::default_limits()).unwrap();
        let want = reference(top, last);
        for (a, b, got) in table.pairs(top.finals.len()) {
            assert_eq!(
                got, want[a as usize][b as usize],
                "inst {inst} pair {a},{b}"
            );
            live += u64::from(got);
            dead += u64::from(!got);
        }
    }
    assert!(
        live > 200 && dead > 200,
        "the sweep is one-sided: {live} live, {dead} dead"
    );
}

#[test]
fn the_pruned_search_answers_every_word_as_the_unpruned_one_and_never_takes_more_steps() {
    let mut rng = Rng(0x1170_c0ea_0002);
    let (mut compared, mut cheaper, mut yes) = (0u64, 0u64, 0u64);
    for inst in 0..300u32 {
        let uni = 2 + inst % 3;
        let layers = stack(&mut rng, uni);
        let refs = refs(&layers);
        let mut plain = Screen::new(&refs, ScreenCaps::default());
        let mut pruned = Screen::new(&refs, ScreenCaps::default());
        pruned
            .add_coreach(&mut BuildMeter::default_limits())
            .unwrap();
        let mut words = all_words(uni, 3);
        words.extend((0..20).map(|_| random_word(&mut rng, uni)));
        for w in words {
            compared += 1;
            let (a, b) = (plain.screen(&w), pruned.screen(&w));
            assert_eq!(a, b, "inst {inst} word {w:?}");
            yes += u64::from(a == Screened::Yes);
        }
        assert!(pruned.stats().steps <= plain.stats().steps, "inst {inst}");
        cheaper += u64::from(pruned.stats().steps < plain.stats().steps);
    }
    assert!(yes > 500 && yes < compared - 500, "{yes} of {compared}");
    assert!(cheaper > 30, "the table never pruned: {cheaper}");
}

#[test]
fn a_table_that_drops_every_pair_turns_the_comparison_red() {
    let mut rng = Rng(0x1170_c0ea_0003);
    let mut differ = 0u64;
    for inst in 0..100u32 {
        let uni = 2 + inst % 3;
        let layers = stack(&mut rng, uni);
        let refs = refs(&layers);
        let mut plain = Screen::new(&refs, ScreenCaps::default());
        let mut broken = Screen::new(&refs, ScreenCaps::default());
        if broken.refusal().is_some() || broken.ids.len() < 2 {
            continue;
        }
        let (n0, n1) = {
            let (t, l) = pair(&broken);
            (t.finals.len(), l.finals.len())
        };
        broken.coreach = Arc::new(Some(CoReach::all_dead(n0, n1)));
        for w in all_words(uni, 3) {
            differ += u64::from(plain.screen(&w) != broken.screen(&w));
        }
    }
    assert!(differ > 0, "an all-dead table changed no answer");
}

#[test]
fn a_refused_or_interrupted_build_leaves_no_table_and_the_same_answers() {
    let mut rng = Rng(0x1170_c0ea_0004);
    let layers = stack(&mut rng, 3);
    let refs = refs(&layers);
    let mut screen = Screen::new(&refs, ScreenCaps::default());
    assert!(screen.refusal().is_none());
    let refused = screen
        .add_coreach(&mut BuildMeter::new(0, u64::MAX))
        .unwrap_err();
    assert_eq!(refused.dim, BuildStop::BuildBytes);
    let refused = screen
        .add_coreach(&mut BuildMeter::new(u64::MAX, 0))
        .unwrap_err();
    assert_eq!(refused.dim, BuildStop::BuildSteps);
    let stop = Interrupt::from_poll(|| Some(InterruptReason::Cancelled));
    let refused = screen
        .add_coreach(&mut BuildMeter::default_limits().with_interrupt(stop))
        .unwrap_err();
    assert!(refused.dim.is_interrupt());
    assert!(screen.coreach.is_none());
    let mut plain = Screen::new(&refs, ScreenCaps::default());
    for w in all_words(3, 3) {
        assert_eq!(screen.screen(&w), plain.screen(&w), "{w:?}");
    }
}

/// Pruned against unpruned under `caps`: returns (words the cap left undecided unpruned, of those decided pruned).
fn compare_under(layers: &[&dyn Layer], caps: ScreenCaps, rng: &mut Rng, uni: u32) -> (u64, u64) {
    let mut truth = Screen::new(layers, ScreenCaps::default());
    let mut plain = Screen::new(layers, caps);
    let mut pruned = Screen::new(layers, caps);
    pruned
        .add_coreach(&mut BuildMeter::default_limits())
        .unwrap();
    let mut words = all_words(uni, 3);
    words.extend((0..10).map(|_| random_word(rng, uni)));
    let (mut capped, mut rescued) = (0, 0);
    for w in words {
        let t = truth.screen(&w);
        if matches!(t, Screened::Undecided(_)) {
            continue;
        }
        let (a, b) = (plain.screen(&w), pruned.screen(&w));
        for got in [&a, &b] {
            assert!(
                matches!(got, Screened::Undecided(_)) || *got == t,
                "{caps:?} {w:?}: {got:?} against {t:?}"
            );
        }
        if matches!(a, Screened::Undecided(_)) {
            capped += 1;
            rescued += u64::from(!matches!(b, Screened::Undecided(_)));
        } else {
            assert!(!matches!(b, Screened::Undecided(_)), "{caps:?} {w:?}");
        }
    }
    (capped, rescued)
}

#[test]
fn under_tight_caps_the_pruned_search_never_flips_an_answer_and_decides_what_the_unpruned_one_decides(
) {
    let mut rng = Rng(0x1170_c0ea_0005);
    let (mut capped, mut rescued) = (0, 0);
    for inst in 0..150u32 {
        let uni = 2 + inst % 3;
        let layers = stack(&mut rng, uni);
        let refs = refs(&layers);
        for caps in [
            ScreenCaps {
                max_states: usize::MAX,
                max_bytes: u64::MAX,
                max_steps: 30,
            },
            ScreenCaps {
                max_states: usize::MAX,
                max_bytes: u64::MAX,
                max_steps: 120,
            },
            ScreenCaps {
                max_states: usize::MAX,
                max_bytes: 400,
                max_steps: u64::MAX,
            },
        ] {
            let (c, r) = compare_under(&refs, caps, &mut rng, uni);
            capped += c;
            rescued += r;
        }
    }
    assert!(capped > 100, "the caps never fired: {capped}");
    assert!(
        rescued > 0,
        "the table never saved a capped word: {rescued}"
    );
}

#[test]
fn over_reduced_layers_and_repeated_blocks_the_pruned_search_equals_the_unpruned_one() {
    let mut rng = Rng(0x1170_c0ea_0006);
    let (mut repeated, mut compared) = (0u64, 0u64);
    for inst in 0..200u32 {
        let uni = 2 + inst % 3;
        let layers = block_stack(&mut rng, inst, uni);
        let reduced = ScreenLayers::build_mutated(&layers, ReduceCaps::default(), None);
        let rrefs = reduced.refs();
        let mut plain = Screen::new(&rrefs, ScreenCaps::default());
        let mut pruned = Screen::new(&rrefs, ScreenCaps::default());
        if plain.refusal().is_some() {
            continue;
        }
        repeated += u64::from(plain.plan.iter().any(|b| b.reps > 1));
        pruned
            .add_coreach(&mut BuildMeter::default_limits())
            .unwrap();
        let mut words = all_words(uni, 3);
        words.extend((0..20).map(|_| random_word(&mut rng, uni)));
        for w in words {
            compared += 1;
            assert_eq!(
                plain.screen(&w),
                pruned.screen(&w),
                "inst {inst} word {w:?}"
            );
        }
    }
    assert!(repeated > 20, "no plan block repeated: {repeated}");
    assert!(compared > 5000, "{compared}");
}
