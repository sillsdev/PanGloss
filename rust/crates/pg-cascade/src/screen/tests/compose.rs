//! Composed layer runs against the sequential layers; every stack starts with an identity top layer.

use super::*;
use crate::layer::{Input, LayerScratch, NfaBuilder, Output, Tag};
use std::collections::BTreeSet;

/// Every output of `l` on `word`, outputs of at most `cap` tokens, read through the `Layer` trait.
fn apply_layer(l: &dyn Layer, word: &[Token], cap: usize) -> BTreeSet<Vec<Token>> {
    let mut sc = LayerScratch::default();
    let mut out = BTreeSet::new();
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![(l.start(&mut sc), 0usize, Vec::<Token>::new())];
    while let Some((s, pos, o)) = stack.pop() {
        if !seen.insert((s, pos, o.clone())) {
            continue;
        }
        if pos == word.len() && l.is_final(&sc, s) {
            out.insert(o.clone());
        }
        let mut step = |adv: usize, a: Arc<'_>| {
            let mut p = o.clone();
            p.extend(a.output);
            if p.len() <= cap {
                stack.push((a.to, pos + adv, p));
            }
        };
        l.arcs_from(&mut sc, s, None, &mut |a| step(0, a));
        if pos < word.len() {
            l.arcs_from(&mut sc, s, Some(word[pos]), &mut |a| step(1, a));
        }
    }
    out
}

/// The relation of a stack read one layer after another.
fn apply_stack(layers: &[&dyn Layer], word: &[Token], cap: usize) -> BTreeSet<Vec<Token>> {
    let mut cur: BTreeSet<Vec<Token>> = [word.to_vec()].into();
    for l in layers {
        let mut next = BTreeSet::new();
        for w in &cur {
            next.extend(apply_layer(*l, w, cap));
        }
        cur = next;
    }
    cur
}

fn identity(uni: u32) -> NfaLayer {
    let arcs: Vec<_> = (0..uni).map(|t| (0, Some(t), Some(t), 0)).collect();
    nfa(uni, &[true], &arcs)
}

fn with_top(uni: u32, mut rest: Vec<NfaLayer>) -> Vec<NfaLayer> {
    rest.insert(0, identity(uni));
    rest
}

fn compose(layers: &[NfaLayer], caps: ReduceCaps) -> ScreenLayers<'_> {
    ScreenLayers::build(layers, caps)
}

#[derive(Default, Debug)]
struct ComposeTally {
    compared: u64,
    screen_mismatches: u64,
    relation_mismatches: u64,
    undecided: u64,
    runs: u64,
    layers_in: u64,
    layers_out: u64,
    first_mismatch: Option<String>,
}

impl Detects for ComposeTally {
    fn detected(&self) -> bool {
        self.screen_mismatches + self.relation_mismatches > 0
    }
}

const STACKS: u32 = 60;

fn compose_run_tally(
    mutation: Option<ReduceMutation>,
    caps: ReduceCaps,
    stacks: u32,
) -> ComposeTally {
    let mut rng = Rng(0x6c0d_a5e1_93bb_4417);
    let mut t = ComposeTally::default();
    for _ in 0..stacks {
        if mutation.is_some() && t.detected() {
            break;
        }
        let uni = 2 + rng.below(2) as u32;
        let nl = 2 + rng.below(5) as usize;
        let rest: Vec<NfaLayer> = (0..nl)
            .map(|_| {
                let n = 2 + rng.below(6) as u32;
                big_layer(&mut rng, uni, n)
            })
            .collect();
        tally_stack(&mut t, uni, with_top(uni, rest), mutation, caps);
    }
    t
}

/// Stacks of tag-writing layers with a repeating unit of one or two layers (two to five copies) in the middle.
fn tagged_repeat_tally(
    mutation: Option<ReduceMutation>,
    caps: ReduceCaps,
    stacks: u32,
    copies: std::ops::RangeInclusive<usize>,
) -> ComposeTally {
    let mut rng = Rng(0x7a99_ed05_11c3_8e21);
    let mut t = ComposeTally::default();
    for _ in 0..stacks {
        if mutation.is_some() && t.detected() {
            break;
        }
        let uni = 2 + rng.below(2) as u32;
        let layer = |rng: &mut Rng| {
            let n = 2 + rng.below(4) as u32;
            let tagged = rng.chance(60);
            fuzz_layer(rng, uni, n, tagged)
        };
        let unit: Vec<NfaLayer> = (0..1 + rng.below(2)).map(|_| layer(&mut rng)).collect();
        let reps = *copies.start() + rng.below((copies.end() - copies.start() + 1) as u64) as usize;
        let mut rest: Vec<NfaLayer> = (0..rng.below(2)).map(|_| layer(&mut rng)).collect();
        for _ in 0..reps {
            rest.extend(unit.iter().cloned());
        }
        rest.extend((0..rng.below(2)).map(|_| layer(&mut rng)));
        tally_stack(&mut t, uni, with_top(uni, rest), mutation, caps);
    }
    t
}

fn tally_stack(
    t: &mut ComposeTally,
    uni: u32,
    built: Vec<NfaLayer>,
    mutation: Option<ReduceMutation>,
    caps: ReduceCaps,
) {
    let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
    let composed = ScreenLayers::build_composed_mutated(&built, caps, mutation);
    t.runs += composed.composed_runs().len() as u64;
    t.layers_in += built.len() as u64;
    t.layers_out += composed.layers().len() as u64;
    let crefs = composed.refs();
    let mut a = Screen::new(&refs, ScreenCaps::default());
    let mut b = Screen::new(&crefs, ScreenCaps::default());
    for w in all_words(uni, 4) {
        t.compared += 1;
        match (a.screen(&w), b.screen(&w)) {
            (Screened::Yes, Screened::Yes) | (Screened::No, Screened::No) => {}
            (Screened::Undecided(_), _) | (_, Screened::Undecided(_)) => t.undecided += 1,
            _ => t.screen_mismatches += 1,
        }
        if w.len() <= 2 {
            let cap = w.len() + 5;
            let keep = |s: BTreeSet<Vec<Token>>| {
                s.into_iter()
                    .filter(|o| o.len() <= w.len() + 2)
                    .collect::<BTreeSet<_>>()
            };
            let differs = |cap: usize| {
                keep(apply_stack(&refs, &w, cap)) != keep(apply_stack(&crefs, &w, cap))
            };
            // a difference at the shallow cap may be a long intermediate cut off; a deeper cap decides
            let bad = differs(cap) && differs(cap + 6);
            t.relation_mismatches += u64::from(bad);
            if bad && t.first_mismatch.is_none() {
                t.first_mismatch = Some(format!("{built:?} word {w:?}"));
            }
        }
    }
}

#[test]
fn composed_runs_equal_the_sequential_layers_on_random_stacks() {
    let t = compose_run_tally(None, ReduceCaps::default(), STACKS);
    assert_eq!(
        t.screen_mismatches + t.relation_mismatches + t.undecided,
        0,
        "{t:?}"
    );
    assert!(
        t.runs > 30 && t.layers_out < t.layers_in,
        "composition never fired: {t:?}"
    );
}

#[test]
fn tag_writing_layers_and_short_repeated_blocks_compose_exactly() {
    let t = tagged_repeat_tally(None, ReduceCaps::default(), 40, 2..=3);
    assert_eq!(
        t.screen_mismatches + t.relation_mismatches + t.undecided,
        0,
        "{t:?}"
    );
    assert!(
        t.runs > 20 && t.layers_out < t.layers_in,
        "composition never fired: {t:?}"
    );
}

#[test]
fn a_long_repeated_block_stays_apart_and_the_answers_hold() {
    let t = tagged_repeat_tally(None, ReduceCaps::default(), 20, 4..=5);
    assert_eq!(
        t.screen_mismatches + t.relation_mismatches + t.undecided,
        0,
        "{t:?}"
    );
}

#[test]
fn mutation_composed_finals_on_tagged_repeated_stacks_go_red() {
    let t = tagged_repeat_tally(
        Some(ReduceMutation::ComposeFinalsFromFirstOnly),
        ReduceCaps::default(),
        30,
        2..=3,
    );
    assert!(t.detected(), "not seen: {t:?}");
}

#[test]
fn mutation_epsilon_output_on_tagged_repeated_stacks_goes_red() {
    let t = tagged_repeat_tally(
        Some(ReduceMutation::ComposeSkipsEpsilonOutput),
        ReduceCaps::default(),
        30,
        2..=3,
    );
    assert!(t.detected(), "not seen: {t:?}");
}

#[test]
fn a_composition_cap_ends_the_run_and_keeps_the_answers() {
    let caps = ReduceCaps {
        max_compose_states: 5,
        ..ReduceCaps::default()
    };
    let t = compose_run_tally(None, caps, 20);
    assert_eq!(
        t.screen_mismatches + t.relation_mismatches + t.undecided,
        0,
        "{t:?}"
    );
    let full = compose_run_tally(None, ReduceCaps::default(), 20);
    assert!(
        t.layers_out > full.layers_out && t.layers_out < t.layers_in,
        "the cap cut nothing or everything: {t:?} against {full:?}"
    );
}

#[test]
fn an_arc_cap_ends_the_run_and_keeps_the_answers() {
    let caps = ReduceCaps {
        max_compose_arcs: 8,
        ..ReduceCaps::default()
    };
    let t = compose_run_tally(None, caps, 20);
    assert_eq!(
        t.screen_mismatches + t.relation_mismatches + t.undecided,
        0,
        "{t:?}"
    );
    let full = compose_run_tally(None, ReduceCaps::default(), 20);
    assert!(t.layers_out > full.layers_out, "{t:?} against {full:?}");
}

#[test]
fn zero_compose_caps_compose_nothing_and_keep_the_answers() {
    let caps = ReduceCaps {
        max_compose_states: 0,
        max_compose_arcs: 0,
        max_compose_work: 0,
        ..ReduceCaps::default()
    };
    let t = compose_run_tally(None, caps, 20);
    assert_eq!(
        t.screen_mismatches + t.relation_mismatches + t.undecided,
        0,
        "{t:?}"
    );
    assert_eq!(t.runs, 0, "{t:?}");
}

#[test]
fn a_work_cap_ends_the_run_and_keeps_the_answers() {
    let caps = ReduceCaps {
        max_compose_work: 40,
        ..ReduceCaps::default()
    };
    let t = compose_run_tally(None, caps, 20);
    assert_eq!(
        t.screen_mismatches + t.relation_mismatches + t.undecided,
        0,
        "{t:?}"
    );
    let full = compose_run_tally(None, ReduceCaps::default(), 20);
    assert!(
        t.layers_out > full.layers_out && t.layers_out <= t.layers_in,
        "{t:?}"
    );
}

#[test]
fn mutation_composed_finals_from_the_first_layer_go_red() {
    let t = compose_run_tally(
        Some(ReduceMutation::ComposeFinalsFromFirstOnly),
        ReduceCaps::default(),
        30,
    );
    assert!(t.detected(), "not seen: {t:?}");
}

#[test]
fn mutation_composition_skipping_epsilon_output_moves_goes_red() {
    let t = compose_run_tally(
        Some(ReduceMutation::ComposeSkipsEpsilonOutput),
        ReduceCaps::default(),
        30,
    );
    assert!(t.detected(), "not seen: {t:?}");
}

/// Deletion of `a` (0) before `c` (1), then insertion of `b` (2) before `c`: `ac -> bc`.
fn deletion_then_insertion() -> Vec<NfaLayer> {
    let del = nfa(
        3,
        &[false, false, true],
        &[(0, Some(0), None, 1), (1, Some(1), Some(1), 2)],
    );
    let ins = nfa(
        3,
        &[false, false, true],
        &[(0, None, Some(2), 1), (1, Some(1), Some(1), 2)],
    );
    vec![del, ins]
}

fn with_top3(rest: Vec<NfaLayer>) -> Vec<NfaLayer> {
    with_top(3, rest)
}

#[test]
fn mutation_blocking_epsilon_input_after_epsilon_output_goes_red() {
    let layers = with_top3(deletion_then_insertion());
    let composed = ScreenLayers::build_composed_mutated(
        &layers,
        ReduceCaps::default(),
        Some(ReduceMutation::ComposeBlocksEpsilonInputAfterEpsilonOutput),
    );
    let refs = composed.refs();
    let want: BTreeSet<Vec<Token>> = [vec![2, 1]].into();
    assert_ne!(apply_layer(refs[1], &[0, 1], 8), want, "not seen");
}

#[test]
fn deletion_then_insertion_survives_composition() {
    let layers = with_top3(deletion_then_insertion());
    let composed = compose(&layers, ReduceCaps::default());
    assert_eq!(composed.composed_runs(), &[(1, 2)]);
    let refs = composed.refs();
    let want: BTreeSet<Vec<Token>> = [vec![2, 1]].into();
    assert_eq!(apply_layer(refs[1], &[0, 1], 8), want);
    let plain: Vec<&dyn Layer> = layers.iter().map(|l| l as &dyn Layer).collect();
    let (mut s, mut p) = (
        Screen::new(&refs, ScreenCaps::default()),
        Screen::new(&plain, ScreenCaps::default()),
    );
    for w in all_words(3, 3) {
        assert_eq!(s.screen(&w), p.screen(&w), "{w:?}");
    }
    assert_eq!(s.screen(&[2, 1]), Screened::Yes);
}

#[test]
fn insertion_then_deletion_and_both_orders_of_epsilon_moves_compose() {
    // A inserts `b` (epsilon input) then B deletes it, and B inserts `a` after A deletes `c`
    let ins = nfa(3, &[false, true], &[(0, None, Some(2), 1)]);
    let del = nfa(3, &[false, true], &[(0, Some(2), None, 1)]);
    let both = with_top3(vec![ins, del]);
    let composed = compose(&both, ReduceCaps::default());
    let refs = composed.refs();
    let want: BTreeSet<Vec<Token>> = [Vec::new()].into();
    assert_eq!(apply_layer(refs[1], &[], 4), want);
    let layers = deletion_then_insertion();
    let swapped = with_top3(vec![layers[1].clone(), layers[0].clone()]);
    let composed = compose(&swapped, ReduceCaps::default());
    let sw: Vec<&dyn Layer> = swapped.iter().map(|l| l as &dyn Layer).collect();
    let crefs = composed.refs();
    for w in all_words(3, 3) {
        assert_eq!(apply_stack(&sw, &w, 8), apply_stack(&crefs, &w, 8), "{w:?}");
    }
}

#[test]
fn an_empty_relation_in_a_run_composes_to_the_empty_relation() {
    let empty = nfa(2, &[false, false], &[(0, Some(0), Some(0), 1)]);
    let layers = vec![plain_identity(), drop_zero(), empty, swap_to_zero()];
    let composed = compose(&layers, ReduceCaps::default());
    assert_eq!(composed.layers().len(), 2);
    let refs = composed.refs();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0]), Screened::No);
    assert_eq!(s.screen(&[]), Screened::No);
}

fn tagged_swap() -> NfaLayer {
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("tagged", 2, &mut meter);
    b.add_state(true).unwrap();
    for t in 0..2 {
        b.add_arc(
            0,
            Input::Tok(t),
            Output::Tok(1 - t),
            0,
            &[Tag::rule(1)],
            0,
            0,
        )
        .unwrap();
    }
    b.finish()
}

fn edit_identity() -> NfaLayer {
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("edit", 2, &mut meter);
    b.add_state(true).unwrap();
    b.add_arc(0, Input::Tok(0), Output::Tok(0), 0, &[], 0, 1)
        .unwrap();
    b.finish()
}

/// A layer that deletes `0`, distinct from the identity and from `swap_to_zero`.
fn drop_zero() -> NfaLayer {
    nfa(
        2,
        &[true],
        &[(0, Some(0), None, 0), (0, Some(1), Some(1), 0)],
    )
}

fn swap_to_zero() -> NfaLayer {
    nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(0), 0)],
    )
}

#[test]
fn a_tagged_layer_joins_a_run_and_an_edit_layer_never_does() {
    let (p, q, t) = (drop_zero(), swap_to_zero(), tagged_swap());
    let layers = vec![
        plain_identity(),
        p.clone(),
        q.clone(),
        t,
        p.clone(),
        q.clone(),
        edit_identity(),
        p,
        q,
    ];
    let composed = ScreenLayers::build_per_layer(&layers, ReduceCaps::default());
    assert_eq!(composed.layers().len(), layers.len());
    let composed = compose(&layers, ReduceCaps::default());
    assert_eq!(composed.composed_runs(), &[(1, 5), (7, 8)]);
    assert_eq!(composed.layers().len(), 4);
}

#[test]
fn a_pinned_tagged_layer_stays_apart() {
    let (p, q, t) = (drop_zero(), swap_to_zero(), tagged_swap());
    let layers = vec![plain_identity(), p, t, q];
    let built =
        ScreenLayers::build_pinned(&layers, ReduceCaps::default(), &[false, false, true, false]);
    assert!(built.composed_runs().is_empty());
    assert_eq!(built.position(3), 3);
}

#[test]
fn the_top_layer_never_joins_a_run() {
    let layers = vec![drop_zero(), swap_to_zero(), drop_zero()];
    let composed = compose(&layers, ReduceCaps::default());
    assert_eq!(composed.composed_runs(), &[(1, 2)]);
    assert_eq!(composed.layers().len(), 2);
}

#[test]
fn up_to_three_copies_compose_and_a_longer_block_stays_apart() {
    let copies = |n: usize| {
        let mut l = vec![plain_identity()];
        l.extend((0..n).map(|_| drop_zero()));
        l.push(swap_to_zero());
        l
    };
    // two and three copies and their neighbour make one run
    assert_eq!(
        compose(&copies(2), ReduceCaps::default()).composed_runs(),
        &[(1, 3)]
    );
    assert_eq!(
        compose(&copies(3), ReduceCaps::default()).composed_runs(),
        &[(1, 4)]
    );
    // four copies repeat too often: the block stays apart and no neighbour joins it
    assert!(compose(&copies(4), ReduceCaps::default())
        .composed_runs()
        .is_empty());
    // a repeating unit of two layers is a block too
    let (a, b) = (drop_zero(), swap_to_zero());
    let unit = |n: usize| {
        let mut l = vec![plain_identity()];
        for _ in 0..n {
            l.push(a.clone());
            l.push(b.clone());
        }
        l
    };
    assert_eq!(
        compose(&unit(3), ReduceCaps::default()).composed_runs(),
        &[(1, 6)]
    );
    assert!(compose(&unit(4), ReduceCaps::default())
        .composed_runs()
        .is_empty());
}

#[test]
fn a_composition_past_the_keep_multiple_is_not_kept() {
    // a one per cent keep multiple refuses the composition and the default keeps it
    let layers = vec![plain_identity(), blow_up_layer(2), blow_up_layer(3)];
    let strict = ReduceCaps {
        compose_keep_percent: 1,
        ..ReduceCaps::default()
    };
    let kept = compose(&layers, strict);
    assert!(
        kept.composed_runs().is_empty(),
        "{:?}",
        kept.composed_runs()
    );
    let loose = compose(&layers, ReduceCaps::default());
    assert_eq!(loose.composed_runs(), &[(1, 2)]);
    let refs = kept.refs();
    let plain: Vec<&dyn Layer> = layers.iter().map(|l| l as &dyn Layer).collect();
    let (mut s, mut p) = (
        Screen::new(&refs, ScreenCaps::default()),
        Screen::new(&plain, ScreenCaps::default()),
    );
    for w in all_words(2, 5) {
        assert_eq!(s.screen(&w), p.screen(&w), "{w:?}");
    }
}

#[test]
fn a_dense_layer_is_not_composed() {
    // one arc per state is dense for a limit of zero, so nothing composes; the default composes
    let layers = with_top(2, vec![drop_zero(), swap_to_zero(), drop_zero()]);
    let sparse = ReduceCaps {
        compose_max_arcs_per_state: 0,
        ..ReduceCaps::default()
    };
    assert!(compose(&layers, sparse).composed_runs().is_empty());
    assert!(!compose(&layers, ReduceCaps::default())
        .composed_runs()
        .is_empty());
}

#[test]
fn composition_adds_no_per_word_state() {
    let layers = with_top(2, vec![drop_zero(), swap_to_zero(), drop_zero()]);
    let composed = compose(&layers, ReduceCaps::default());
    let refs = composed.refs();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    let first: Vec<Screened> = all_words(2, 4).iter().map(|w| s.screen(w)).collect();
    let again: Vec<Screened> = all_words(2, 4).iter().map(|w| s.screen(w)).collect();
    assert_eq!(first, again);
}

// ---- slower fuzz: wider layers than big_layer, run with --ignored

fn fuzz_layer(rng: &mut Rng, uni: u32, n: u32, tagged: bool) -> NfaLayer {
    use crate::TokenSet;
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("fuzz", uni, &mut meter);
    for _ in 0..n {
        let f = rng.chance(40);
        b.add_state(f).unwrap();
    }
    if rng.chance(30) {
        b.set_start(rng.below(u64::from(n)) as u32);
    }
    let arcs = u64::from(n) + rng.below(3 * u64::from(n));
    for _ in 0..arcs {
        let from = rng.below(u64::from(n)) as u32;
        let to = rng.below(u64::from(n)) as u32;
        let t1 = rng.below(u64::from(uni)) as u32;
        let t2 = rng.below(u64::from(uni)) as u32;
        let (i, o) = match rng.below(10) {
            0 => (Input::Eps, Output::Eps),
            1 => (Input::Eps, Output::Tok(t1)),
            2 => (Input::Tok(t1), Output::Same),
            3 => (Input::Tok(t1), Output::Eps),
            4 | 5 => {
                let m: Vec<u32> = (0..uni).filter(|_| rng.chance(60)).collect();
                let s = b.add_set(TokenSet::from_tokens(uni, &m)).unwrap();
                let o = match rng.below(4) {
                    0 => Output::Same,
                    1 => Output::Eps,
                    2 => {
                        let img: Vec<u32> =
                            (0..uni).map(|_| rng.below(u64::from(uni)) as u32).collect();
                        Output::Image(b.add_image(img).unwrap())
                    }
                    _ => Output::Tok(t2),
                };
                (Input::Class(s), o)
            }
            6 => {
                let m: Vec<u32> = (0..uni).filter(|_| rng.chance(50)).collect();
                let s = b.add_set(TokenSet::from_tokens(uni, &m)).unwrap();
                let img: Vec<u32> = (0..uni).map(|_| rng.below(u64::from(uni)) as u32).collect();
                (Input::Class(s), Output::Image(b.add_image(img).unwrap()))
            }
            _ => (Input::Tok(t1), Output::Tok(t2)),
        };
        let tags: Vec<Tag> = if tagged && rng.chance(30) {
            vec![Tag::rule(1)]
        } else {
            vec![]
        };
        let w = if rng.chance(20) {
            1 + rng.below(3) as u32
        } else {
            0
        };
        b.add_arc(from, i, o, to, &tags, w, 0).unwrap();
    }
    b.finish()
}

fn fuzz_caps(rng: &mut Rng) -> ReduceCaps {
    let d = ReduceCaps::default();
    match rng.below(8) {
        0 | 1 => d,
        2 => ReduceCaps {
            max_compose_states: 1 + rng.below(40) as usize,
            ..d
        },
        3 => ReduceCaps {
            max_compose_arcs: 1 + rng.below(80) as usize,
            ..d
        },
        4 => ReduceCaps {
            max_compose_work: 1 + rng.below(300),
            ..d
        },
        5 => ReduceCaps {
            compose_keep_percent: 50 + rng.below(200) as usize,
            ..d
        },
        6 => ReduceCaps {
            max_states: 1 + rng.below(12) as usize,
            ..d
        },
        _ => ReduceCaps {
            max_subset_work: 1 + rng.below(200),
            max_arcs: 1 + rng.below(100) as usize,
            ..d
        },
    }
}

fn fuzz_stack(rng: &mut Rng, uni: u32, nl: usize) -> Vec<NfaLayer> {
    let rest: Vec<NfaLayer> = (0..nl)
        .map(|_| {
            let n = 1 + rng.below(6) as u32;
            let tagged = rng.chance(15);
            fuzz_layer(rng, uni, n, tagged)
        })
        .collect();
    let top_states = 1 + rng.below(4) as u32;
    let mut built = vec![fuzz_layer(rng, uni, top_states, false)];
    built.extend(rest);
    built
}

/// The composed screen against the product probe on the raw stack (ground truth).
#[test]
#[ignore = "runner: cargo nextest run -p pg-cascade --cargo-profile pg-test-opt --run-ignored only -E 'test(composed_screen_equals_)'"]
fn composed_screen_equals_the_product_probe_on_raw_stacks_with_random_caps() {
    let mut rng = Rng(0x5eed_0703_0703_5eed);
    let (mut cmp, mut bad, mut und) = (0u64, 0u64, 0u64);
    for _ in 0..300 {
        let uni = 2 + rng.below(2) as u32;
        let nl = 2 + rng.below(5) as usize;
        let built = fuzz_stack(&mut rng, uni, nl);
        let caps = fuzz_caps(&mut rng);
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let composed = ScreenLayers::build(&built, caps);
        let crefs = composed.refs();
        let mut b = Screen::new(&crefs, ScreenCaps::default());
        for w in all_words(uni, 4) {
            let product = Product::new(&refs).unwrap();
            let mut scratch = ProductScratch::new(refs.len());
            let expect = match product.run(&mut scratch, &Request::new(&w, 0)) {
                Outcome::Complete { graph, .. } => graph.start.is_some(),
                Outcome::Incomplete { .. } => continue,
            };
            cmp += 1;
            match b.screen(&w) {
                Screened::Yes if expect => {}
                Screened::No if !expect => {}
                Screened::Undecided(_) => und += 1,
                other => {
                    bad += 1;
                    if bad < 3 {
                        eprintln!(
                            "MISMATCH probe {expect} screen {other:?} word {w:?} runs {:?}",
                            composed.composed_runs()
                        );
                    }
                }
            }
        }
    }
    eprintln!("probe compared {cmp} bad {bad} undecided {und}");
    assert_eq!(bad, 0);
}

/// The composed screen against the per-layer screen on wide stacks with random caps.
#[test]
#[ignore = "runner: cargo nextest run -p pg-cascade --cargo-profile pg-test-opt --run-ignored only -E 'test(composed_screen_equals_)'"]
fn composed_screen_equals_the_per_layer_screen_on_wide_random_stacks_with_random_caps() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let mut bad = 0u64;
    for _ in 0..400 {
        let uni = 2 + rng.below(2) as u32;
        let nl = 2 + rng.below(6) as usize;
        let built = fuzz_stack(&mut rng, uni, nl);
        let caps = fuzz_caps(&mut rng);
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let composed = ScreenLayers::build(&built, caps);
        // the runs tile a sub-sequence of layers with no overlap
        let mut prev_end: Option<usize> = None;
        for &(a, b) in composed.composed_runs() {
            assert!(0 < a && a < b && b < built.len());
            assert!(prev_end.is_none_or(|p| a > p));
            prev_end = Some(b);
        }
        let covered: usize = composed.composed_runs().iter().map(|&(a, b)| b - a).sum();
        assert_eq!(composed.layers().len() + covered, built.len());
        let crefs = composed.refs();
        let sc = ScreenCaps {
            max_states: 20_000,
            max_bytes: 32 << 20,
            max_steps: 200_000,
        };
        let mut a = Screen::new(&refs, sc);
        let mut b = Screen::new(&crefs, sc);
        for w in all_words(uni, 5) {
            match (a.screen(&w), b.screen(&w)) {
                (Screened::Yes, Screened::Yes) | (Screened::No, Screened::No) => {}
                (Screened::Undecided(_), _) | (_, Screened::Undecided(_)) => {}
                _ => bad += 1,
            }
        }
    }
    assert_eq!(bad, 0);
}

#[test]
fn every_layer_is_determinised_once_whatever_the_caps() {
    let mut rng = Rng(0x0dd5_eed5_1234_9876);
    for _ in 0..40 {
        let uni = 2 + rng.below(2) as u32;
        let nl = 2 + rng.below(6) as usize;
        let built = fuzz_stack(&mut rng, uni, nl);
        let caps = fuzz_caps(&mut rng);
        let before = crate::layer::MINIMAL_RUNS.with(std::cell::Cell::get);
        let _ = ScreenLayers::build(&built, caps);
        let after = crate::layer::MINIMAL_RUNS.with(std::cell::Cell::get);
        assert_eq!(after - before, built.len() as u64);
    }
}

#[test]
fn a_composed_run_shared_by_two_orders_is_one_pool_layer() {
    // Two carrier-like orders share the run drop_zero, swap_to_zero and differ only in the top layer's neighbour.
    let (a, b) = (drop_zero(), swap_to_zero());
    let top = plain_identity();
    let other_top = nfa(
        2,
        &[true],
        &[(0, Some(0), Some(1), 0), (0, Some(1), Some(0), 0)],
    );
    let mut pool = crate::layer::LayerPool::new(ReduceCaps::default());
    let ids = [
        pool.intern(&top),
        pool.intern(&other_top),
        pool.intern(&a),
        pool.intern(&b),
    ];
    let first = pool
        .compose_order(&[ids[0], ids[2], ids[3]], &[], &crate::Interrupt::never())
        .unwrap();
    let second = pool
        .compose_order(&[ids[1], ids[2], ids[3]], &[], &crate::Interrupt::never())
        .unwrap();
    assert_eq!(first.1, &[(1, 2)]);
    assert_eq!(first.0.len(), 2);
    // The run is one pool id in both orders, and the source layers stay shared.
    assert_eq!(first.0[1], second.0[1]);
    assert_eq!(pool.distinct(), 4);
}

#[test]
fn a_stopped_interrupt_stops_composition_before_the_first_join() {
    let layers = with_top(2, vec![drop_zero(), swap_to_zero(), drop_zero()]);
    let stop = crate::Interrupt::from_poll(|| Some(crate::InterruptReason::Cancelled));
    let mut pool = crate::layer::LayerPool::new(ReduceCaps::default());
    let order: Vec<usize> = layers.iter().map(|l| pool.intern(l)).collect();
    assert_eq!(
        pool.compose_order(&order, &[], &stop).unwrap_err(),
        crate::InterruptReason::Cancelled
    );
    assert!(pool
        .compose_order(&order, &[], &crate::Interrupt::never())
        .is_ok());
}

#[test]
fn a_deadline_that_fires_after_the_layers_are_reduced_stops_the_build_in_composition() {
    let layers = with_top(2, vec![drop_zero(), swap_to_zero(), drop_zero()]);
    // the build asks once per layer and once after them; the next ask is composition's
    let asks = std::sync::atomic::AtomicUsize::new(0);
    let asks = std::sync::Arc::new(asks);
    let seen = std::sync::Arc::clone(&asks);
    let n = layers.len();
    let stop = crate::Interrupt::from_poll(move || {
        let k = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (k > n).then_some(crate::InterruptReason::Deadline)
    });
    let err = ScreenLayers::build_until(&layers, ReduceCaps::default(), &stop).unwrap_err();
    assert_eq!(err, crate::InterruptReason::Deadline);
    assert!(asks.load(std::sync::atomic::Ordering::SeqCst) > n + 1);
}
