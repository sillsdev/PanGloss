//! The backward screen against the product probe on random layer stacks with repeated blocks, with mutations.

mod compose;

use super::*;
use crate::product::{Outcome, Product, ProductScratch, Request};
use crate::tests::{gen_instance, Lazy, RLayer, Rng};
use crate::{LayerScratch, NfaLayer};

/// What a planted-fault test asserts on a tally. A tally loop with a fault planted stops once this holds; with none planted it runs every case.
pub(super) trait Detects {
    fn detected(&self) -> bool;
}

/// The product's verdict, or `None` when the product itself hit a cap.
pub(super) fn try_probe(refs: &[&dyn Layer], word: &[Token]) -> Option<bool> {
    let product = Product::new(refs).unwrap();
    let mut scratch = ProductScratch::new(refs.len());
    match product.run(&mut scratch, &Request::new(word, 0)) {
        Outcome::Complete { graph, .. } => Some(graph.start.is_some()),
        Outcome::Incomplete { .. } => None,
    }
}

pub(super) fn probe(refs: &[&dyn Layer], word: &[Token]) -> bool {
    try_probe(refs, word).expect("probe incomplete")
}

fn words(rng: &mut Rng, uni: u32) -> Vec<Vec<Token>> {
    let mut out: Vec<Vec<Token>> = vec![Vec::new()];
    let mut frontier = out.clone();
    for _ in 0..3 {
        let mut next = Vec::new();
        for w in &frontier {
            for t in 0..uni {
                let mut x = w.clone();
                x.push(t);
                next.push(x);
            }
        }
        out.extend(next.iter().cloned());
        frontier = next;
    }
    for _ in 0..30 {
        let n = 4 + rng.below(4) as usize;
        out.push((0..n).map(|_| rng.below(uni as u64) as u32).collect());
    }
    out
}

#[derive(Default, Debug)]
struct Tally {
    compared: u64,
    yes: u64,
    /// Screen said yes where the probe said no, or no where the probe said yes.
    mismatches: u64,
    undecided: u64,
    cycle_skips: u64,
}

fn instance(rng: &mut Rng) -> (u32, Vec<RLayer>) {
    let uni = 3 + rng.below(3) as u32;
    let mut layers = gen_instance(rng, uni);
    // the screen is the edit-0 engine: edit arcs would make it refuse, so strip them
    for l in &mut layers {
        for a in &mut l.arcs {
            a.e = 0;
        }
    }
    (uni, layers)
}

/// A layer that rewrites each token by a random map, a permutation three times in four.
fn relabel_layer(rng: &mut Rng, uni: u32) -> NfaLayer {
    let mut map: Vec<u32> = (0..uni).collect();
    if rng.chance(75) {
        for i in (1..uni as usize).rev() {
            map.swap(i, rng.below(i as u64 + 1) as usize);
        }
    } else {
        for m in &mut map {
            *m = rng.below(uni as u64) as u32;
        }
    }
    let arcs: Vec<_> = map
        .iter()
        .enumerate()
        .map(|(i, &o)| (0, Some(i as u32), Some(o), 0))
        .collect();
    nfa(uni, &[true], &arcs)
}

/// Puts `copies` copies of a block of one or two relabelling layers under the top layer.
fn with_blocks(rng: &mut Rng, mut built: Vec<NfaLayer>, uni: u32, copies: usize) -> Vec<NfaLayer> {
    let block: Vec<NfaLayer> = (0..1 + rng.below(2))
        .map(|_| relabel_layer(rng, uni))
        .collect();
    for _ in 0..copies {
        for (o, l) in block.iter().enumerate() {
            built.insert(1 + o, l.clone());
        }
    }
    built
}

/// A random stack with repeated blocks under the top layer on every other instance, and its alphabet size.
pub(super) fn built_stack(rng: &mut Rng, inst: u32) -> (u32, Vec<NfaLayer>) {
    let (uni, layers) = instance(rng);
    let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
    let copies = if inst.is_multiple_of(2) {
        3 + rng.below(6) as usize
    } else {
        0
    };
    (uni, with_blocks(rng, built, uni, copies))
}

/// A word of two to four tokens.
pub(super) fn random_word(rng: &mut Rng, uni: u32) -> Vec<Token> {
    (0..2 + rng.below(3))
        .map(|_| rng.below(uni as u64) as u32)
        .collect()
}

fn run(instances: u32, mutation: Option<Mutation>, caps: ScreenCaps) -> Tally {
    let mut rng = Rng(0x0949_0949_5eed_0001);
    let mut t = Tally::default();
    for inst in 0..instances {
        let (uni, layers) = instance(&mut rng);
        let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
        let copies = if inst.is_multiple_of(2) {
            3 + rng.below(6) as usize
        } else {
            0
        };
        let built = with_blocks(&mut rng, built, uni, copies);
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let mut screen = Screen::new(&refs, caps);
        screen.mutation = mutation;
        for w in words(&mut rng, uni) {
            let expect = probe(&refs, &w);
            t.compared += 1;
            match screen.screen(&w) {
                Screened::Yes => {
                    t.yes += 1;
                    t.mismatches += u64::from(!expect);
                }
                Screened::No => t.mismatches += u64::from(expect),
                Screened::Undecided(_) => t.undecided += 1,
            }
        }
        t.cycle_skips += screen.stats().cycle_skips;
    }
    t
}

#[test]
fn screen_equals_probe_on_random_stacks_with_repeated_blocks() {
    let t = run(250, None, ScreenCaps::default());
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert_eq!(t.undecided, 0, "{t:?}");
    assert!(t.yes > 1000, "too few accepted words: {t:?}");
    assert!(t.cycle_skips > 100, "no block ever repeated: {t:?}");
}

#[test]
fn mutation_wrong_cycle_phase_goes_red() {
    let t = run(250, Some(Mutation::CycleWrongPhase), ScreenCaps::default());
    assert!(t.mismatches > 0, "{t:?}");
}

#[test]
fn mutation_bisimulation_ignoring_finals_goes_red() {
    let t = run(
        600,
        Some(Mutation::Reduce(ReduceMutation::NfaQuotientIgnoresFinals)),
        ScreenCaps::default(),
    );
    assert!(t.mismatches > 0, "{t:?}");
}

#[test]
fn mutation_epsilon_removal_losing_a_final_goes_red() {
    let t = run(
        600,
        Some(Mutation::Reduce(ReduceMutation::NfaEpsRemovalLosesFinal)),
        ScreenCaps::default(),
    );
    assert!(t.mismatches > 0, "{t:?}");
}

fn tiny_caps(max_states: usize, max_bytes: u64, max_steps: u64) -> ScreenCaps {
    ScreenCaps {
        max_states,
        max_bytes,
        max_steps,
    }
}

#[test]
fn every_cap_is_undecided_and_never_no() {
    for caps in [
        tiny_caps(2, u64::MAX, u64::MAX),
        tiny_caps(usize::MAX, 1, u64::MAX),
        tiny_caps(usize::MAX, u64::MAX, 5),
    ] {
        let t = run(60, None, caps);
        assert_eq!(t.mismatches, 0, "{caps:?} {t:?}");
        assert!(t.undecided > 50, "the cap never fired: {caps:?} {t:?}");
    }
}

#[test]
fn mutation_turning_a_cap_into_no_goes_red() {
    let t = run(
        60,
        Some(Mutation::CapAnswersNo),
        tiny_caps(2, u64::MAX, u64::MAX),
    );
    assert!(t.mismatches > 0, "{t:?}");
}

#[test]
fn each_cap_names_its_own_reason() {
    let layers = swap_stack(5);
    let refs: Vec<&dyn Layer> = layers.iter().map(|b| b as &dyn Layer).collect();
    let tables = Screen::new(&refs, ScreenCaps::default())
        .stats()
        .table_bytes;
    let reason = |caps| match Screen::new(&refs, caps).screen(&[1, 0]) {
        Screened::Undecided(r) => r,
        other => panic!("expected undecided, got {other:?}"),
    };
    assert_eq!(
        reason(tiny_caps(1, u64::MAX, u64::MAX)),
        ScreenReason::StateCap
    );
    assert_eq!(
        reason(tiny_caps(usize::MAX, tables - 1, u64::MAX)),
        ScreenReason::ByteCap
    );
    assert_eq!(
        reason(tiny_caps(usize::MAX, tables, u64::MAX)),
        ScreenReason::ByteCap
    );
    assert_eq!(
        reason(tiny_caps(usize::MAX, u64::MAX, 1)),
        ScreenReason::StepCap
    );
}

pub(super) fn nfa(
    uni: u32,
    finals: &[bool],
    arcs: &[(u32, Option<u32>, Option<u32>, u32)],
) -> NfaLayer {
    use crate::layer::{Input, NfaBuilder, Output};
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("edge", uni, &mut meter);
    for &f in finals {
        b.add_state(f).unwrap();
    }
    for &(from, i, o, to) in arcs {
        let input = i.map_or(Input::Eps, Input::Tok);
        let output = o.map_or(Output::Eps, Output::Tok);
        b.add_arc(from, input, output, to, &[], 0, 0).unwrap();
    }
    b.finish()
}

/// Reads one token and writes the other of `{0, 1}`.
fn nfa_swap() -> NfaLayer {
    nfa(
        2,
        &[true],
        &[(0, Some(0), Some(1), 0), (0, Some(1), Some(0), 0)],
    )
}

/// The top layer: writes exactly `0 1` (reading nothing).
fn lex_ab() -> NfaLayer {
    nfa(
        2,
        &[false, false, true],
        &[(0, None, Some(0), 1), (1, None, Some(1), 2)],
    )
}

/// Each copy swaps the word, so the automaton alternates: a cycle of period 2, no fixpoint.
fn swap_stack(copies: usize) -> Vec<NfaLayer> {
    let mut layers = vec![lex_ab()];
    layers.extend((0..copies).map(|_| nfa_swap()));
    layers
}

#[test]
fn a_cycle_of_period_two_lands_on_the_right_phase() {
    for copies in 1..=9usize {
        let layers = swap_stack(copies);
        let refs: Vec<&dyn Layer> = layers.iter().map(|b| b as &dyn Layer).collect();
        let odd = copies % 2 == 1;
        let mut screen = Screen::new(&refs, ScreenCaps::default());
        assert_eq!(probe(&refs, &[1, 0]), odd);
        let (a, b) = (screen.screen(&[1, 0]), screen.screen(&[0, 1]));
        let yes_no = |yes| if yes { Screened::Yes } else { Screened::No };
        assert_eq!(a, yes_no(odd), "{copies} copies, word 1 0");
        assert_eq!(b, yes_no(!odd), "{copies} copies, word 0 1");
        // the copy next to the top is searched with the top, so the block that can repeat has one copy fewer
        if copies >= 4 {
            assert!(
                screen.stats().cycle_skips >= 2,
                "{copies} copies never skipped"
            );
        }
        let mut wrong =
            Screen::new(&refs, ScreenCaps::default()).with_mutation(Mutation::CycleWrongPhase);
        if copies >= 4 {
            assert_ne!(wrong.screen(&[1, 0]), yes_no(odd), "{copies} copies");
        }
    }
}

#[test]
fn an_interleaved_unit_of_two_layers_skips_and_agrees_with_the_probe() {
    let mut rng = Rng(0x949);
    for copies in [2usize, 5, 8] {
        let (a, b) = (relabel_layer(&mut rng, 3), relabel_layer(&mut rng, 3));
        let mut layers = vec![nfa(
            3,
            &[true],
            &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
        )];
        for _ in 0..copies {
            layers.extend([a.clone(), b.clone()]);
        }
        let refs: Vec<&dyn Layer> = layers.iter().map(|l| l as &dyn Layer).collect();
        let mut screen = Screen::new(&refs, ScreenCaps::default());
        for w in [vec![0, 1], vec![1, 1, 0], vec![2], vec![]] {
            let want = if probe(&refs, &w) {
                Screened::Yes
            } else {
                Screened::No
            };
            assert_eq!(screen.screen(&w), want, "{copies} copies, word {w:?}");
        }
        assert!(
            copies < 5 || screen.stats().cycle_skips > 0,
            "{copies} copies never skipped"
        );
    }
}

#[test]
fn a_fixpoint_block_skips_the_remaining_copies() {
    let mut layers = vec![lex_ab()];
    let identity = nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    );
    layers.extend((0..40).map(|_| identity.clone()));
    let refs: Vec<&dyn Layer> = layers.iter().map(|b| b as &dyn Layer).collect();
    let mut screen = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(screen.screen(&[0, 1]), Screened::Yes);
    assert_eq!(screen.screen(&[1, 0]), Screened::No);
    assert!(screen.stats().preimages < 10, "{:?}", screen.stats());
}

#[test]
fn unsupported_layers_are_undecided_with_a_named_reason() {
    let a = nfa(2, &[true], &[(0, Some(0), Some(0), 0)]);
    let reason = |layers: &[&dyn Layer]| Screen::new(layers, ScreenCaps::default()).screen(&[0]);
    assert_eq!(reason(&[]), Screened::Undecided(ScreenReason::NoLayers));
    let wide = nfa(3, &[true], &[(0, Some(0), Some(0), 0)]);
    assert_eq!(
        reason(&[&a, &wide]),
        Screened::Undecided(ScreenReason::AlphabetMismatch)
    );
    let edits = {
        let (uni, mut rl) = instance(&mut Rng(0x77));
        rl[0].arcs[0].e = 1;
        (rl[0].build(uni), uni)
    };
    let (edits, edit_uni) = edits;
    let a = nfa(edit_uni, &[true], &[(0, Some(0), Some(0), 0)]);
    assert_eq!(
        reason(&[&a, &edits]),
        Screened::Undecided(ScreenReason::EditLayer)
    );
    assert_eq!(
        Screen::new(&[&a], ScreenCaps::default()).screen(&[7]),
        Screened::Undecided(ScreenReason::TokenOutsideAlphabet)
    );
}

#[test]
fn a_lazy_layer_is_undecided() {
    let (uni, layers) = instance(&mut Rng(0x1a2b));
    let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
    let lazy = Lazy(&built[0]);
    let mut refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
    refs[0] = &lazy;
    assert_eq!(
        Screen::new(&refs, ScreenCaps::default()).screen(&[0]),
        Screened::Undecided(ScreenReason::LazyLayer)
    );
}

// ---------------------------------------------------------------- reduced layers (#662)

use crate::layer::{Arc, ReduceCaps, ReduceMutation, Reduction, ScreenLayers};

#[derive(Default, Debug)]
struct ReducedTally {
    compared: u64,
    yes: u64,
    /// The screen over reduced layers and the screen over raw layers disagreed on yes/no.
    mismatches: u64,
    /// The reduced layer accepted other pair strings than the raw one (layer-level oracle).
    layer_mismatches: u64,
    undecided: u64,
    minimal: u64,
    quotient: u64,
    raw: u64,
    states_saved: u64,
}

impl Detects for ReducedTally {
    fn detected(&self) -> bool {
        self.mismatches > 0 && self.layer_mismatches > 0
    }
}

fn reduced_run(instances: u32, mutation: Option<ReduceMutation>, caps: ReduceCaps) -> ReducedTally {
    reduced_run_over(0..instances, mutation, caps)
}

/// The instances of `part` out of the one seeded stream, so a sweep split into parts screens the same instances as one run.
fn reduced_run_over(
    part: std::ops::Range<u32>,
    mutation: Option<ReduceMutation>,
    caps: ReduceCaps,
) -> ReducedTally {
    let mut rng = Rng(0x7ed0_c3d1_55a9_0b13);
    let mut t = ReducedTally::default();
    for i in 0..part.end {
        if mutation.is_some() && t.detected() {
            break;
        }
        let (uni, layers) = instance(&mut rng);
        if i < part.start {
            // Draw what the instance would have drawn, without screening it.
            let _ = words(&mut rng, uni);
            continue;
        }
        let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let reduced = ScreenLayers::build_mutated(&built, caps, mutation);
        for (raw, red) in built.iter().zip(reduced.layers()) {
            match red.reduction() {
                Reduction::Minimal => t.minimal += 1,
                Reduction::Quotient => t.quotient += 1,
                Reduction::Raw => t.raw += 1,
            }
            t.states_saved += (raw.state_count() - red.state_count().min(raw.state_count())) as u64;
            let want = raw.reduced(raw_caps());
            let bad = want.pair_strings(5) != red.pair_strings(5);
            t.layer_mismatches += u64::from(bad);
        }
        let rrefs = reduced.refs();
        let mut raw_screen = Screen::new(&refs, ScreenCaps::default());
        let mut red_screen = Screen::new(&rrefs, ScreenCaps::default());
        for w in words(&mut rng, uni) {
            for _ in 0..2 {
                t.compared += 1;
                let (a, b) = (raw_screen.screen(&w), red_screen.screen(&w));
                match (a, b) {
                    (Screened::Yes, Screened::Yes) => t.yes += 1,
                    (Screened::No, Screened::No) => {}
                    (Screened::Undecided(_), _) | (_, Screened::Undecided(_)) => t.undecided += 1,
                    _ => t.mismatches += 1,
                }
            }
        }
    }
    t
}

/// Subset construction over a one-state budget: every layer that needs a second state falls back.
fn quotient_caps() -> ReduceCaps {
    ReduceCaps {
        max_states: 1,
        ..ReduceCaps::default()
    }
}

/// Nothing fits: every layer is handed over raw.
fn raw_caps() -> ReduceCaps {
    ReduceCaps {
        max_states: 1,
        max_arcs: 0,
        max_work: 0,
        max_subset_work: 0,
        ..ReduceCaps::default()
    }
}

// Each sweep runs as parts of 100 instances: one test of the whole sweep passed nextest's 600 s kill on a loaded machine.

fn minimal_part(part: std::ops::Range<u32>, yes: u64) {
    let t = reduced_run_over(part, None, ReduceCaps::default());
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert_eq!(t.layer_mismatches, 0, "{t:?}");
    assert_eq!(t.undecided, 0, "{t:?}");
    assert!(t.yes > yes, "too few accepted words: {t:?}");
    assert!(
        t.minimal > 300 && t.states_saved > 60,
        "the reduction never fired: {t:?}"
    );
}

#[test]
fn screen_over_minimal_layers_equals_screen_over_raw_layers_000_099() {
    minimal_part(0..100, 800);
}

#[test]
fn screen_over_minimal_layers_equals_screen_over_raw_layers_100_199() {
    minimal_part(100..200, 800);
}

#[test]
fn screen_over_minimal_layers_equals_screen_over_raw_layers_200_299() {
    minimal_part(200..300, 150);
}

#[test]
fn screen_over_minimal_layers_equals_screen_over_raw_layers_300_399() {
    minimal_part(300..400, 300);
}

#[test]
fn screen_over_minimal_layers_equals_screen_over_raw_layers_400_499() {
    minimal_part(400..500, 500);
}

fn quotient_part(part: std::ops::Range<u32>, yes: u64, quotient: u64) {
    let t = reduced_run_over(part, None, quotient_caps());
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert_eq!(t.layer_mismatches, 0, "{t:?}");
    assert_eq!(t.undecided, 0, "{t:?}");
    assert!(
        t.quotient >= quotient,
        "the quotient fallback never ran: {t:?}"
    );
    assert!(t.yes > yes, "{t:?}");
}

#[test]
fn fallback_to_the_quotient_past_the_subset_cap_keeps_the_answers_000_099() {
    quotient_part(0..100, 800, 2);
}

#[test]
fn fallback_to_the_quotient_past_the_subset_cap_keeps_the_answers_100_199() {
    quotient_part(100..200, 800, 2);
}

#[test]
fn fallback_to_the_quotient_past_the_subset_cap_keeps_the_answers_200_299() {
    quotient_part(200..300, 150, 1);
}

#[test]
fn fallback_to_the_quotient_past_the_subset_cap_keeps_the_answers_300_399() {
    quotient_part(300..400, 300, 2);
}

#[test]
fn fallback_to_the_quotient_past_the_subset_cap_keeps_the_answers_400_499() {
    quotient_part(400..500, 500, 1);
}

fn raw_part(part: std::ops::Range<u32>, yes: u64) {
    let t = reduced_run_over(part, None, raw_caps());
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert_eq!(t.layer_mismatches, 0, "{t:?}");
    assert_eq!(
        t.minimal + t.quotient,
        0,
        "a reduction slipped past a zero cap: {t:?}"
    );
    assert!(t.raw > 300 && t.yes > yes, "{t:?}");
}

#[test]
fn fallback_to_the_raw_layer_past_every_cap_keeps_the_answers_000_099() {
    raw_part(0..100, 800);
}

#[test]
fn fallback_to_the_raw_layer_past_every_cap_keeps_the_answers_100_199() {
    raw_part(100..200, 800);
}

#[test]
fn fallback_to_the_raw_layer_past_every_cap_keeps_the_answers_200_299() {
    raw_part(200..300, 150);
}

#[test]
fn a_layer_with_edit_arcs_stays_raw_so_the_screen_still_refuses() {
    let mut rng = Rng(7);
    let (uni, mut layers) = instance(&mut rng);
    layers[0].arcs[0].e = 1;
    let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
    let reduced = ScreenLayers::build_per_layer(&built, ReduceCaps::default());
    assert_eq!(reduced.layers()[0].reduction(), Reduction::Raw);
    let refs = reduced.refs();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0]), Screened::Undecided(ScreenReason::EditLayer));
}

#[test]
fn an_empty_relation_and_epsilon_pairs_reduce_exactly() {
    // layer 0 reaches no final state: the empty relation; layer 1 only has an epsilon-pair loop
    let empty = nfa(2, &[false, false], &[(0, Some(0), Some(0), 1)]);
    let eps = nfa(2, &[true], &[(0, None, None, 0), (0, Some(0), Some(0), 0)]);
    let layers = vec![empty, eps];
    let reduced = ScreenLayers::build_per_layer(&layers, ReduceCaps::default());
    assert_eq!(reduced.layers()[0].state_count(), 1);
    let refs = reduced.refs();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0]), Screened::No);
    assert_eq!(s.screen(&[]), Screened::No);
    // epsilon pairs survive: the one-state loop with an epsilon arc and a token arc stays equal
    let just_eps = vec![layers[1].clone()];
    let red = ScreenLayers::build_per_layer(&just_eps, ReduceCaps::default());
    assert_eq!(
        red.layers()[0].pair_strings(4),
        just_eps[0].reduced(raw_caps()).pair_strings(4)
    );
}

#[test]
fn mutation_final_from_first_member_goes_red() {
    let t = reduced_run(
        500,
        Some(ReduceMutation::FinalFromFirstMember),
        ReduceCaps::default(),
    );
    assert!(t.detected(), "not seen: {t:?}");
}

#[test]
fn mutation_stopping_refinement_early_goes_red() {
    let t = reduced_run(
        500,
        Some(ReduceMutation::StopRefinementEarly),
        ReduceCaps::default(),
    );
    assert!(t.detected(), "not seen: {t:?}");
}

#[test]
fn mutation_dropping_epsilon_input_pairs_goes_red() {
    let t = reduced_run(
        500,
        Some(ReduceMutation::DropEpsilonInput),
        ReduceCaps::default(),
    );
    assert!(t.detected(), "not seen: {t:?}");
}

#[test]
fn mutation_quotient_ignoring_outputs_goes_red() {
    let t = reduced_run(
        500,
        Some(ReduceMutation::QuotientIgnoresOutput),
        quotient_caps(),
    );
    assert!(t.detected(), "not seen: {t:?}");
}

#[test]
fn a_split_of_a_single_initial_block_is_refined_to_the_fixpoint() {
    // every state final, so the first partition is one block; the chain's states differ in depth
    let chain = nfa(
        1,
        &[true, true, true],
        &[(0, Some(0), Some(0), 1), (1, Some(0), Some(0), 2)],
    );
    for caps in [ReduceCaps::default(), quotient_caps()] {
        let red = chain.reduced(caps);
        assert_eq!(
            red.pair_strings(6),
            chain.reduced(raw_caps()).pair_strings(6)
        );
    }
    let reduced =
        ScreenLayers::build_per_layer(std::slice::from_ref(&chain), ReduceCaps::default());
    let refs = reduced.refs();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0, 0]), Screened::Yes);
    assert_eq!(s.screen(&[0, 0, 0]), Screened::No);
}

// ---------------------------------------------------------------- caps, quotient layer, bigger layers

/// Accepted pair strings up to `max_len`, read only through the `Layer` trait as the screen sees it.
fn layer_pair_strings(
    l: &dyn Layer,
    uni: u32,
    max_len: usize,
) -> std::collections::BTreeSet<Vec<(Option<Token>, Option<Token>)>> {
    let mut sc = LayerScratch::default();
    let mut out = std::collections::BTreeSet::new();
    let mut frontier = vec![(l.start(&mut sc), Vec::new())];
    for _ in 0..=max_len {
        let mut next = Vec::new();
        for (s, path) in frontier {
            if l.is_final(&sc, s) {
                out.insert(path.clone());
            }
            let mut step = |i: Option<Token>, a: Arc<'_>| {
                let mut p = path.clone();
                p.push((i, a.output));
                next.push((a.to, p));
            };
            l.arcs_from(&mut sc, s, None, &mut |a| step(None, a));
            for t in 0..uni {
                l.arcs_from(&mut sc, s, Some(t), &mut |a| step(Some(t), a));
            }
        }
        frontier = next;
    }
    out
}

pub(super) fn big_layer(rng: &mut Rng, uni: u32, n: u32) -> NfaLayer {
    use crate::layer::{Input, NfaBuilder, Output};
    use crate::TokenSet;
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("big", uni, &mut meter);
    for _ in 0..n {
        let f = rng.chance(40);
        b.add_state(f).unwrap();
    }
    let arcs = u64::from(n) + rng.below(3 * u64::from(n));
    for _ in 0..arcs {
        let from = rng.below(u64::from(n)) as u32;
        let to = rng.below(u64::from(n)) as u32;
        let t1 = rng.below(u64::from(uni)) as u32;
        let t2 = rng.below(u64::from(uni)) as u32;
        let (i, o) = match rng.below(8) {
            0 => (Input::Eps, Output::Eps),
            1 => (Input::Eps, Output::Tok(t1)),
            2 => (Input::Tok(t1), Output::Same),
            3 => (Input::Tok(t1), Output::Eps),
            4 | 5 => {
                let m: Vec<u32> = (0..uni).filter(|_| rng.chance(60)).collect();
                let s = b.add_set(TokenSet::from_tokens(uni, &m)).unwrap();
                let o = match rng.below(3) {
                    0 => Output::Same,
                    1 => Output::Eps,
                    _ => Output::Tok(t2),
                };
                (Input::Class(s), o)
            }
            _ => (Input::Tok(t1), Output::Tok(t2)),
        };
        b.add_arc(from, i, o, to, &[], 0, 0).unwrap();
    }
    b.finish()
}

pub(super) fn all_words(uni: u32, max: usize) -> Vec<Vec<Token>> {
    let mut out: Vec<Vec<Token>> = vec![Vec::new()];
    let mut frontier = out.clone();
    for _ in 0..max {
        let mut next = Vec::new();
        for w in &frontier {
            for t in 0..uni {
                let mut x = w.clone();
                x.push(t);
                next.push(x);
            }
        }
        out.extend(next.iter().cloned());
        frontier = next;
    }
    out
}

#[derive(Default, Debug)]
struct BigTally {
    compared: u64,
    mismatches: u64,
    layer_mismatches: u64,
    undecided: u64,
    kinds: [u64; 3],
}

fn big_run(mutation: Option<ReduceMutation>) -> BigTally {
    big_run_with(mutation, None)
}

/// [`big_run`] with every layer reduced under `forced` caps when given.
fn big_run_with(mutation: Option<ReduceMutation>, forced: Option<ReduceCaps>) -> BigTally {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut t = BigTally::default();
    for inst in 0..400u32 {
        let uni = 2 + rng.below(3) as u32;
        let nl = 1 + rng.below(3) as usize;
        let built: Vec<NfaLayer> = (0..nl)
            .map(|_| {
                let n = 3 + rng.below(9) as u32;
                big_layer(&mut rng, uni, n)
            })
            .collect();
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let caps = forced.unwrap_or(if inst.is_multiple_of(2) {
            ReduceCaps::default()
        } else {
            quotient_caps()
        });
        let reduced = ScreenLayers::build_mutated(&built, caps, mutation);
        for (raw, red) in built.iter().zip(reduced.layers()) {
            t.kinds[red.reduction() as usize] += 1;
            let bad = layer_pair_strings(red, uni, 4) != layer_pair_strings(raw, uni, 4);
            t.layer_mismatches += u64::from(bad);
        }
        let rrefs = reduced.refs();
        let mut a = Screen::new(&refs, ScreenCaps::default());
        let mut b = Screen::new(&rrefs, ScreenCaps::default());
        for w in all_words(uni, 5) {
            t.compared += 1;
            match (a.screen(&w), b.screen(&w)) {
                (Screened::Yes, Screened::Yes) | (Screened::No, Screened::No) => {}
                (Screened::Undecided(_), _) | (_, Screened::Undecided(_)) => t.undecided += 1,
                _ => t.mismatches += 1,
            }
        }
    }
    t
}

#[test]
fn bigger_layers_reduce_exactly_through_the_layer_trait() {
    let t = big_run(None);
    assert_eq!(t.mismatches + t.layer_mismatches + t.undecided, 0, "{t:?}");
    assert!(
        t.kinds[0] > 100 && t.kinds[1] > 10,
        "a rung never ran: {t:?}"
    );
}

#[test]
fn a_pair_expansion_cap_of_zero_routes_every_layer_to_the_quotient_exactly() {
    let caps = ReduceCaps {
        max_pair_expansion: 0,
        ..ReduceCaps::default()
    };
    let t = big_run_with(None, Some(caps));
    assert_eq!(t.kinds[0], 0, "a layer still took the subset rung: {t:?}");
    assert!(t.kinds[1] > 100, "the quotient rung never ran: {t:?}");
    assert_eq!(t.mismatches + t.layer_mismatches + t.undecided, 0, "{t:?}");
}

#[test]
fn mutation_quotient_final_from_block_id_goes_red() {
    let t = big_run(Some(ReduceMutation::QuotientFinalFromBlockId));
    assert!(
        t.mismatches > 0 && t.layer_mismatches > 0,
        "not seen: {t:?}"
    );
}

/// `(a|b)* a (a|b)^k`: the subset construction needs 2^(k+1) states.
fn blow_up_layer(k: u32) -> NfaLayer {
    use crate::layer::{Input, NfaBuilder, Output};
    use crate::TokenSet;
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("blowup", 2, &mut meter);
    for i in 0..=k + 1 {
        b.add_state(i == k + 1).unwrap();
    }
    let any = b.add_set(TokenSet::from_tokens(2, &[0, 1])).unwrap();
    b.add_arc(0, Input::Class(any), Output::Same, 0, &[], 0, 0)
        .unwrap();
    b.add_arc(0, Input::Tok(0), Output::Same, 1, &[], 0, 0)
        .unwrap();
    for i in 1..=k {
        b.add_arc(i, Input::Class(any), Output::Same, i + 1, &[], 0, 0)
            .unwrap();
    }
    b.finish()
}

#[test]
fn a_blow_up_layer_stops_at_the_subset_work_cap_and_the_answers_stay_sound() {
    let k = 40; // 2^41 subsets: only the work cap can stop it
    let layers = vec![blow_up_layer(k)];
    let caps = ReduceCaps {
        max_states: usize::MAX,
        max_arcs: usize::MAX,
        max_subset_work: 200_000,
        ..ReduceCaps::default()
    };
    let started = std::time::Instant::now();
    let reduced = ScreenLayers::build_per_layer(&layers, caps);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "the cap did not bound the work"
    );
    assert_ne!(reduced.layers()[0].reduction(), Reduction::Minimal);
    let refs = reduced.refs();
    let raw: Vec<&dyn Layer> = layers.iter().map(|l| l as &dyn Layer).collect();
    let mut a = Screen::new(&raw, ScreenCaps::default());
    let mut b = Screen::new(&refs, ScreenCaps::default());
    let mut rng = Rng(11);
    for len in [0usize, 3, 41, 42, 43, 60] {
        for _ in 0..20 {
            let w: Vec<Token> = (0..len).map(|_| rng.below(2) as Token).collect();
            let want = len > k as usize && w[len - 1 - k as usize] == 0;
            let (x, y) = (a.screen(&w), b.screen(&w));
            assert_eq!(x, y);
            assert_eq!(x == Screened::Yes, want, "{w:?}");
        }
    }
}

#[test]
fn an_unmapped_image_keeps_the_layer_raw() {
    use crate::layer::{Input, NfaBuilder, Output};
    use crate::TokenSet;
    let mut meter = crate::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("img", 2, &mut meter);
    b.add_state(false).unwrap();
    b.add_state(true).unwrap();
    let set = b.add_set(TokenSet::from_tokens(2, &[0, 1])).unwrap();
    let image = b.add_image(vec![1, NfaBuilder::no_image()]).unwrap();
    b.add_arc(0, Input::Class(set), Output::Image(image), 1, &[], 0, 0)
        .unwrap();
    let layers = vec![b.finish()];
    let reduced = ScreenLayers::build_per_layer(&layers, ReduceCaps::default());
    assert_eq!(reduced.layers()[0].reduction(), Reduction::Raw);
}

#[test]
fn a_minimal_layer_a_few_states_larger_than_the_raw_one_stays_minimal() {
    let layers = vec![blow_up_layer(2)]; // "the third symbol from the end is a": 4 raw states, 8 minimal
    assert_eq!(layers[0].state_count(), 4);
    let reduced = ScreenLayers::build_per_layer(&layers, ReduceCaps::default());
    assert_eq!(reduced.layers()[0].reduction(), Reduction::Minimal);
    assert_eq!(reduced.layers()[0].state_count(), 8);
}

#[test]
fn a_minimal_layer_far_larger_than_the_raw_one_falls_back() {
    let layers = vec![blow_up_layer(9)]; // 11 raw states, 1,024 minimal
    let reduced = ScreenLayers::build_per_layer(&layers, ReduceCaps::default());
    assert_ne!(reduced.layers()[0].reduction(), Reduction::Minimal);
}

fn plain_identity() -> NfaLayer {
    nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    )
}

fn minimal_runs() -> u64 {
    crate::layer::MINIMAL_RUNS.with(std::cell::Cell::get)
}

#[test]
fn a_layer_that_hit_a_cap_is_determinised_once() {
    let layers = vec![plain_identity(), nfa_swap(), lex_ab()];
    // the subset cap stops every determinisation: nothing may retry it to find a run member
    let capped = ReduceCaps {
        max_subset_work: 0,
        ..ReduceCaps::default()
    };
    let before = minimal_runs();
    let _ = ScreenLayers::build_per_layer(&layers, capped);
    assert_eq!(
        minimal_runs() - before,
        3,
        "a capped layer was determinised again"
    );
}

#[test]
fn equal_layers_are_reduced_once_and_read_once() {
    let layers = swap_stack(9);
    let before = minimal_runs();
    let reduced = ScreenLayers::build_per_layer(&layers, ReduceCaps::default());
    assert_eq!(minimal_runs() - before, 2, "one run per distinct layer");
    assert_eq!(reduced.distinct(), 2);
    assert_eq!(reduced.layers().len(), layers.len());
    let refs = reduced.refs();
    let raw: Vec<&dyn Layer> = layers.iter().map(|l| l as &dyn Layer).collect();
    let (mut shared, mut plain) = (
        Screen::new(&refs, ScreenCaps::default()),
        Screen::new(&raw, ScreenCaps::default()),
    );
    for w in [vec![0, 1], vec![1, 0], vec![0, 0], vec![1]] {
        assert_eq!(shared.screen(&w), plain.screen(&w), "{w:?}");
    }
    assert_eq!(shared.stats().table_bytes, plain.stats().table_bytes);
}

/// The one chain against one whole screen per carrier, on random stacks with one to twenty carriers (#1023).
mod chain {
    use super::*;
    use crate::screen::chain::CarrierLayers;

    #[derive(Default, Debug)]
    struct Tally {
        compared: u64,
        maybe: u64,
        no: u64,
        mismatches: u64,
        undecided: u64,
        shared_blocks: u64,
        sites: u64,
        max_carriers: usize,
        /// Words the plain stack already refuses.
        plain_no: u64,
    }

    impl Detects for Tally {
        fn detected(&self) -> bool {
            self.mismatches > 0
        }
    }

    /// Whether `mutation` plants a fault rather than naming a reference pipeline.
    fn is_planted_fault(mutation: Option<Mutation>) -> bool {
        match mutation {
            None | Some(Mutation::NoMarkedSkip | Mutation::NoWitness | Mutation::Unfused) => false,
            Some(
                Mutation::CycleWrongPhase
                | Mutation::CapAnswersNo
                | Mutation::Reduce(_)
                | Mutation::ChainDropsMarked
                | Mutation::BallWrongPhase
                | Mutation::BallSkipsForward
                | Mutation::BallDeterminiseLosesFinal
                | Mutation::BallForwardCapIsNo
                | Mutation::Fused(_)
                | Mutation::IdentityAlways
                | Mutation::SkipExtraTop
                | Mutation::ExtraTopUsesCoreach
                | Mutation::SkipExtraTopMarked
                | Mutation::SkipExtraMark,
            ) => true,
        }
    }

    /// What the per-carrier screens say: `Maybe` if any carrier's stack accepts, `Undecided` if none does and one is undecided.
    fn per_carrier(
        built: &[NfaLayer],
        carriers: &[(usize, NfaLayer, Option<NfaLayer>)],
        word: &[Token],
        caps: ScreenCaps,
    ) -> Screened {
        let mut undecided = None;
        for (li, marked, sites) in carriers {
            let mut stack = built.to_vec();
            stack[*li] = marked.clone();
            if let Some(s) = sites {
                stack.insert(*li, s.clone());
            }
            let refs: Vec<&dyn Layer> = stack.iter().map(|b| b as &dyn Layer).collect();
            match Screen::new(&refs, caps).screen(word) {
                Screened::Yes => return Screened::Yes,
                Screened::No => {}
                Screened::Undecided(r) => undecided = Some(r),
            }
        }
        undecided.map_or(Screened::No, Screened::Undecided)
    }

    fn run(instances: u32, mutation: Option<Mutation>, caps: ScreenCaps) -> Tally {
        let mut rng = Rng(0x1023_1023_5eed_0002);
        let mut t = Tally::default();
        let stop_on_fault = is_planted_fault(mutation);
        for inst in 0..instances {
            if stop_on_fault && t.detected() {
                break;
            }
            let (uni, layers) = instance(&mut rng);
            let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
            let copies = if inst % 2 == 0 {
                3 + rng.below(8) as usize
            } else {
                0
            };
            let built = with_blocks(&mut rng, built, uni, copies);
            // a small pool, so copies in a block often share one marked table
            let pool: Vec<NfaLayer> = (0..3).map(|_| relabel_layer(&mut rng, uni)).collect();
            let sites_pool: Vec<NfaLayer> = (0..2).map(|_| relabel_layer(&mut rng, uni)).collect();
            let mut carriers: Vec<(usize, NfaLayer, Option<NfaLayer>)> = Vec::new();
            let every = 1 + rng.below(3);
            for li in 0..built.len() {
                if rng.below(every + 1) == 0 && carriers.len() < 20 {
                    let sites = rng
                        .chance(25)
                        .then(|| sites_pool[rng.below(2) as usize].clone());
                    t.sites += u64::from(sites.is_some());
                    carriers.push((li, pool[rng.below(3) as usize].clone(), sites));
                }
            }
            if carriers.is_empty() {
                carriers.push((built.len() / 2, pool[0].clone(), None));
            }
            t.max_carriers = t.max_carriers.max(carriers.len());
            let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
            let cl: Vec<CarrierLayers<'_>> = carriers
                .iter()
                .map(|(li, m, s)| CarrierLayers {
                    layer: *li,
                    marked: m,
                    sites: s.as_ref().map(|s| s as &dyn Layer),
                })
                .collect();
            let mut chain = Screen::with_carriers(&refs, &cl, caps);
            chain.mutation = mutation;
            let mut plain = Screen::new(&refs, caps);
            let depth = chain.first_carrier().expect("a chain with a carrier");
            for w in words(&mut rng, uni) {
                if stop_on_fault && t.detected() {
                    break;
                }
                t.compared += 1;
                let want = per_carrier(&built, &carriers, &w, caps);
                let trace = plain.trace(&w, depth);
                match (chain.query(&w, &trace), want) {
                    (Screened::Yes, Screened::Yes) => t.maybe += 1,
                    (Screened::No, Screened::No) => t.no += 1,
                    (Screened::No, Screened::Undecided(_)) => t.mismatches += 1,
                    (Screened::Undecided(_), _) | (_, Screened::Undecided(_)) => t.undecided += 1,
                    _ => t.mismatches += 1,
                }
            }
            t.shared_blocks += chain.stats().cycle_skips;
        }
        t
    }

    #[test]
    fn the_one_chain_equals_one_screen_per_carrier_on_random_stacks() {
        let t = run(300, None, ScreenCaps::default());
        assert_eq!(t.mismatches, 0, "{t:?}");
        assert_eq!(t.undecided, 0, "{t:?}");
        assert!(t.maybe > 500 && t.no > 500, "answers are not mixed: {t:?}");
        assert!(t.max_carriers >= 10 && t.sites > 20, "{t:?}");
        assert!(
            t.shared_blocks > 50,
            "no block of carriers ever repeated: {t:?}"
        );
    }

    /// The first `layers` layers of random stacks with a carrier at each of `at`, against one screen per carrier.
    fn edge(
        layers: usize,
        at: &[usize],
        with_sites: bool,
        mutation: Option<Mutation>,
        caps: ScreenCaps,
    ) -> Tally {
        let mut rng = Rng(0x1547_1547_5eed_0004 ^ layers as u64);
        let mut t = Tally::default();
        for _ in 0..200 {
            let (uni, ls) = instance(&mut rng);
            let mut built: Vec<NfaLayer> = ls.iter().map(|l| l.build(uni)).collect();
            while built.len() < layers {
                built.push(relabel_layer(&mut rng, uni));
            }
            built.truncate(layers);
            let carriers: Vec<(usize, NfaLayer, Option<NfaLayer>)> = at
                .iter()
                .map(|&li| {
                    (
                        li,
                        relabel_layer(&mut rng, uni),
                        with_sites.then(|| relabel_layer(&mut rng, uni)),
                    )
                })
                .collect();
            let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
            let cl: Vec<CarrierLayers<'_>> = carriers
                .iter()
                .map(|(li, m, s)| CarrierLayers {
                    layer: *li,
                    marked: m,
                    sites: s.as_ref().map(|s| s as &dyn Layer),
                })
                .collect();
            let mut chain = Screen::with_carriers(&refs, &cl, caps);
            chain.mutation = mutation;
            let mut plain = Screen::new(&refs, caps);
            let depth = chain.first_carrier().expect("a carrier");
            for w in words(&mut rng, uni) {
                t.compared += 1;
                t.plain_no += u64::from(plain.screen(&w) == Screened::No);
                let want = per_carrier(&built, &carriers, &w, caps);
                let trace = plain.trace(&w, depth);
                match (chain.query(&w, &trace), want) {
                    (Screened::Yes, Screened::Yes) => t.maybe += 1,
                    (Screened::No, Screened::No) => t.no += 1,
                    (Screened::No, Screened::Undecided(_)) => t.mismatches += 1,
                    (Screened::Undecided(_), _) | (_, Screened::Undecided(_)) => t.undecided += 1,
                    _ => t.mismatches += 1,
                }
            }
        }
        t
    }

    #[test]
    fn edge_stacks_answer_as_one_screen_per_carrier() {
        use crate::screen::fused::FusedMutation;
        // (layers, carriers): one layer; carrier at the top only (M empty at layer 1); carrier at layer 1 (built path); carrier above layer 1
        for (layers, at) in [
            (1, vec![0]),
            (2, vec![0]),
            (2, vec![1]),
            (3, vec![0]),
            (3, vec![1]),
            (3, vec![2]),
            (3, vec![0, 2]),
            (4, vec![1, 3]),
        ] {
            for sites in [false, true] {
                let t = edge(layers, &at, sites, None, ScreenCaps::default());
                assert_eq!(t.mismatches, 0, "{layers} {at:?} {sites}: {t:?}");
                assert_eq!(t.undecided, 0, "{layers} {at:?} {sites}: {t:?}");
                assert!(t.maybe > 20 && t.no > 20, "{layers} {at:?}: {t:?}");
                // a word the plain stack refuses is still compared (a mark may read it)
                assert!(t.plain_no > 20, "{layers} {at:?}: {t:?}");
            }
        }
        // the fused path is what a stack with M above layer 1 and no carrier at 1 uses, and only that one
        let fault = Some(Mutation::Fused(FusedMutation::IgnoresWordFinal));
        let used = edge(3, &[2], false, fault, ScreenCaps::default());
        assert!(used.mismatches > 0, "fused path not taken: {used:?}");
        // a layer-0 mark with sites answers Maybe where the fused search above it found nothing
        let before = crate::screen::chain::FUSED_MARKED.with(std::cell::Cell::get);
        let t = edge(3, &[0], true, None, ScreenCaps::default());
        let after = crate::screen::chain::FUSED_MARKED.with(std::cell::Cell::get);
        assert_eq!(t.mismatches, 0, "{t:?}");
        assert!(t.maybe > 20, "{t:?}");
        assert!(
            after[1] > before[1],
            "the fused search never came back empty"
        );
        let unused = edge(3, &[1], false, fault, ScreenCaps::default());
        assert_eq!(
            unused.mismatches, 0,
            "carrier at 1 must keep the built path: {unused:?}"
        );
    }

    #[test]
    fn the_fused_marked_last_with_coreach_answers_alike_in_no_more_steps() {
        let mut rng = Rng(0x2112_c0ea_c400_0001);
        let (mut maybe, mut no, mut saved) = (0, 0, 0);
        let before = crate::screen::chain::FUSED_MARKED.with(std::cell::Cell::get);
        for _ in 0..300 {
            let (uni, ls) = instance(&mut rng);
            let mut built: Vec<NfaLayer> = ls.iter().map(|l| l.build(uni)).collect();
            while built.len() < 3 {
                built.push(relabel_layer(&mut rng, uni));
            }
            let marked = relabel_layer(&mut rng, uni);
            let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
            let cl = [CarrierLayers {
                layer: 2,
                marked: &marked,
                sites: None,
            }];
            let mut bare = Screen::with_carriers(&refs, &cl, ScreenCaps::default());
            let mut pruned = bare.fork();
            pruned
                .add_coreach(&mut crate::BuildMeter::default_limits())
                .unwrap();
            assert!(pruned.has_coreach());
            let mut plain = Screen::new(&refs, ScreenCaps::default());
            let depth = bare.first_carrier().expect("a carrier");
            for w in words(&mut rng, uni) {
                let trace = plain.trace(&w, depth);
                let (a, b) = (bare.stats().steps, pruned.stats().steps);
                let want = bare.query(&w, &trace);
                assert_eq!(pruned.query(&w, &trace), want, "{w:?}");
                let (a, b) = (bare.stats().steps - a, pruned.stats().steps - b);
                assert!(b <= a, "{w:?}: coreach took {b} steps, without {a}");
                saved += a - b;
                maybe += u64::from(want == Screened::Yes);
                no += u64::from(want == Screened::No);
            }
        }
        let after = crate::screen::chain::FUSED_MARKED.with(std::cell::Cell::get);
        assert!(after[0] > before[0], "the fused marked search never ran");
        assert!(maybe > 100 && no > 100 && saved > 0, "{maybe} {no} {saved}");
    }

    #[test]
    fn a_cap_inside_the_fused_search_is_undecided_never_no() {
        let (mut hits, mut bad_no) = (0, 0);
        for steps in [4, 8, 12, 20, 30, 50, 80, 150] {
            let caps = tiny_caps(usize::MAX, u64::MAX, steps);
            let before = crate::screen::chain::FUSED_MARKED.with(std::cell::Cell::get);
            let t = edge(3, &[2], false, None, caps);
            let after = crate::screen::chain::FUSED_MARKED.with(std::cell::Cell::get);
            hits += after[2] - before[2];
            assert_eq!(t.mismatches, 0, "{caps:?} {t:?}");
            bad_no += edge(3, &[2], false, Some(Mutation::CapAnswersNo), caps).mismatches;
        }
        assert!(hits > 0, "the fused search never hit a cap");
        assert!(bad_no > 0, "a cap answered No and nothing noticed");
    }

    #[test]
    fn the_fused_last_layer_answers_as_the_built_one_and_a_planted_fault_in_it_goes_red() {
        use crate::screen::fused::FusedMutation;
        let built = run(300, Some(Mutation::Unfused), ScreenCaps::default());
        assert_eq!(built.mismatches, 0, "{built:?}");
        let fused = run(300, None, ScreenCaps::default());
        assert_eq!((fused.maybe, fused.no), (built.maybe, built.no));
        for fault in [
            FusedMutation::DropsLastQuiet,
            FusedMutation::IgnoresWordFinal,
            FusedMutation::DropsTopQuiet,
        ] {
            let t = run(300, Some(Mutation::Fused(fault)), ScreenCaps::default());
            assert!(t.detected(), "{fault:?} stayed green: {t:?}");
        }
    }

    #[test]
    fn a_cap_in_the_fused_last_layer_is_undecided_never_no() {
        let caps = tiny_caps(usize::MAX, u64::MAX, 3);
        let t = run(60, None, caps);
        assert_eq!(t.mismatches, 0, "{t:?}");
        assert!(t.undecided > 0, "{t:?}");
    }

    #[test]
    fn a_chain_that_forgets_the_marked_term_goes_red() {
        let t = run(100, Some(Mutation::ChainDropsMarked), ScreenCaps::default());
        assert!(t.detected(), "{t:?}");
    }

    #[test]
    fn a_cycle_skip_one_copy_early_goes_red_on_the_pair() {
        let t = run(300, Some(Mutation::CycleWrongPhase), ScreenCaps::default());
        assert!(t.detected(), "{t:?}");
    }

    #[test]
    fn a_repeated_unit_headed_by_an_unmarked_layer_skips_and_answers_exactly() {
        let mut rng = Rng(0x1567_1567_5eed_0005);
        let (mut maybe, mut no, mut skips) = (0, 0, 0);
        for inst in 0..200 {
            let (uni, ls) = instance(&mut rng);
            let base = ls[0].build(uni);
            // highest layer of a unit first: unmarked, then 1 to 3 more with at least one marked
            let len = 2 + rng.below(3) as usize;
            let unit: Vec<NfaLayer> = (0..len).map(|_| relabel_layer(&mut rng, uni)).collect();
            let marked: Vec<Option<NfaLayer>> = (0..len)
                .map(|j| {
                    (j == 1 || (j > 1 && rng.chance(50))).then(|| relabel_layer(&mut rng, uni))
                })
                .collect();
            let reps = 3 + rng.below(8) as usize;
            let mut built = vec![base];
            let mut carriers = Vec::new();
            for _ in 0..reps {
                for j in (0..len).rev() {
                    if let Some(m) = &marked[j] {
                        carriers.push((built.len(), m));
                    }
                    built.push(unit[j].clone());
                }
            }
            let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
            let cl: Vec<CarrierLayers<'_>> = carriers
                .iter()
                .map(|&(layer, m)| CarrierLayers {
                    layer,
                    marked: m,
                    sites: None,
                })
                .collect();
            let mut positions = vec![None; built.len()];
            for &(li, _) in &carriers {
                positions[li] = Some(li);
            }
            let positions: std::sync::Arc<[Option<usize>]> = positions.into();
            let mut skipping = Screen::with_carriers(&refs, &cl, ScreenCaps::default());
            let mut every_copy = Screen::with_carriers(&refs, &cl, ScreenCaps::default());
            every_copy.mutation = Some(Mutation::NoMarkedSkip);
            let mut plain = Screen::new(&refs, ScreenCaps::default());
            let depth = skipping.first_carrier().expect("a carrier");
            for w in words(&mut rng, uni) {
                let mut trace = plain.trace(&w, depth);
                trace.by_source(std::sync::Arc::clone(&positions));
                let want = every_copy.query(&w, &trace);
                assert_eq!(
                    skipping.query(&w, &trace),
                    want,
                    "instance {inst}, word {w:?}"
                );
                maybe += u64::from(want == Screened::Yes);
                no += u64::from(want == Screened::No);
            }
            skips += skipping.stats().cycle_skips;
            assert_eq!(every_copy.stats().cycle_skips, 0);
        }
        assert!(maybe > 500 && no > 500, "{maybe} {no}");
        assert!(skips > 500, "{skips}");
    }

    #[test]
    fn a_cap_on_either_automaton_is_undecided_never_no() {
        let t = run(
            60,
            Some(Mutation::CapAnswersNo),
            tiny_caps(usize::MAX, u64::MAX, 3),
        );
        assert!(t.detected(), "the planted cap-as-no must disagree: {t:?}");
        let t = run(60, None, tiny_caps(usize::MAX, u64::MAX, 3));
        assert_eq!(t.mismatches, 0, "{t:?}");
        assert!(t.undecided > 0, "{t:?}");
    }

    /// How the groups' trace is made: shared by the whole set, read to the lowest carrier of any group.
    #[derive(Clone, Copy, PartialEq)]
    enum Trace {
        Shared,
        /// Planted defect: the chain of the word before is reused.
        PreviousWord,
    }

    /// The carriers split into groups; each group's answers with a shared trace against the group alone (#1078).
    fn grouped(instances: u32, how: Trace, caps: ScreenCaps) -> (u64, u64, u64) {
        let (compared, mismatches, maybe, _, _) = grouped_capped(instances, how, caps);
        (compared, mismatches, maybe)
    }

    /// `(compared, mismatches, maybe, undecided, wrong_no)`: `wrong_no` counts a shared answer `No` where the uncapped screen says otherwise.
    fn grouped_capped(instances: u32, how: Trace, caps: ScreenCaps) -> (u64, u64, u64, u64, u64) {
        let mut rng = Rng(0x1078_1078_5eed_0003);
        let (mut compared, mut mismatches, mut maybe) = (0, 0, 0);
        let (mut undecided, mut wrong_no) = (0, 0);
        for inst in 0..instances {
            let (uni, layers) = instance(&mut rng);
            let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
            let copies = if inst % 2 == 0 {
                3 + rng.below(8) as usize
            } else {
                0
            };
            let built = with_blocks(&mut rng, built, uni, copies);
            let pool: Vec<NfaLayer> = (0..3).map(|_| relabel_layer(&mut rng, uni)).collect();
            let sites_pool: Vec<NfaLayer> = (0..2).map(|_| relabel_layer(&mut rng, uni)).collect();
            let groups = 2 + rng.below(3) as usize;
            let mut carriers: Vec<Vec<(usize, NfaLayer, Option<NfaLayer>)>> =
                vec![Vec::new(); groups];
            for li in 0..built.len() {
                if rng.below(3) == 0 {
                    let sites = rng
                        .chance(25)
                        .then(|| sites_pool[rng.below(2) as usize].clone());
                    let g = rng.below(groups as u64) as usize;
                    carriers[g].push((li, pool[rng.below(3) as usize].clone(), sites));
                }
            }
            carriers.retain(|c| !c.is_empty());
            if carriers.len() < 2 {
                continue;
            }
            let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
            let build = |caps: ScreenCaps| -> Vec<Screen> {
                carriers
                    .iter()
                    .map(|group| {
                        let cl: Vec<CarrierLayers<'_>> = group
                            .iter()
                            .map(|(li, m, s)| CarrierLayers {
                                layer: *li,
                                marked: m,
                                sites: s.as_ref().map(|s| s as &dyn Layer),
                            })
                            .collect();
                        Screen::with_carriers(&refs, &cl, caps)
                    })
                    .collect()
            };
            let chains = build(caps);
            let mut truth = build(ScreenCaps::default());
            let mut truth_plain = Screen::new(&refs, ScreenCaps::default());
            let mut together = chains.iter().map(Screen::fork).collect::<Vec<_>>();
            let mut alone = chains;
            let shallow = together
                .iter()
                .filter_map(Screen::first_carrier)
                .min()
                .unwrap();
            let mut plain = Screen::new(&refs, caps);
            let mut previous: Option<crate::screen::trace::UTrace> = None;
            for w in words(&mut rng, uni) {
                let current = plain.trace(&w, shallow);
                let shared = if how == Trace::PreviousWord {
                    match previous.replace(current) {
                        Some(old) => old,
                        None => plain.trace(&w, shallow),
                    }
                } else {
                    current
                };
                for (idx, (a, t)) in alone.iter_mut().zip(together.iter_mut()).enumerate() {
                    let own = plain.trace(&w, a.first_carrier().unwrap());
                    let want = a.query(&w, &own);
                    let got = t.query(&w, &shared);
                    compared += 1;
                    maybe += u64::from(want == Screened::Yes);
                    mismatches += u64::from(want != got);
                    let own = truth_plain.trace(&w, a.first_carrier().unwrap());
                    let exact = truth[idx].query(&w, &own);
                    undecided += u64::from(matches!(got, Screened::Undecided(_)));
                    wrong_no += u64::from(got == Screened::No && exact != Screened::No);
                }
            }
        }
        (compared, mismatches, maybe, undecided, wrong_no)
    }

    #[test]
    fn queries_over_one_trace_give_the_answers_each_gives_alone() {
        let (compared, mismatches, maybe) = grouped(300, Trace::Shared, ScreenCaps::default());
        assert_eq!(mismatches, 0);
        assert!(compared > 3000 && maybe > 300, "{compared} {maybe}");
    }

    #[test]
    fn a_trace_reused_for_the_next_word_goes_red() {
        let (_, mismatches, _) = grouped(300, Trace::PreviousWord, ScreenCaps::default());
        assert!(mismatches > 0);
    }

    #[test]
    fn a_cap_in_the_shared_trace_is_undecided_below_the_stop_and_never_no() {
        let caps = tiny_caps(usize::MAX, u64::MAX, 40);
        let (compared, _, _, undecided, wrong_no) = grouped_capped(200, Trace::Shared, caps);
        assert_eq!(wrong_no, 0, "a cap answered no");
        assert!(
            undecided > 20 && undecided < compared,
            "{undecided} of {compared}"
        );
        let caps = tiny_caps(usize::MAX, 2_000, u64::MAX);
        let (_, _, _, undecided, wrong_no) = grouped_capped(200, Trace::Shared, caps);
        assert_eq!(wrong_no, 0, "a byte cap answered no");
        assert!(undecided > 0);
    }

    #[test]
    fn scratch_trim_excess_shrinks_oversized_label_table() {
        let mut scratch = Scratch::default();
        let oversized = SOFT_BUF_ELEMS * 2;
        scratch.labels_mut().grow_for_test(oversized);
        let (words_before, heads_before, chain_before, acc_before) =
            scratch.labels_mut().buffer_capacities();
        assert!(words_before >= oversized);
        assert!(heads_before >= oversized);
        assert!(chain_before >= oversized);
        assert!(acc_before >= oversized);

        scratch.trim_excess(256 << 20);
        let (words_after, heads_after, chain_after, acc_after) =
            scratch.labels_mut().buffer_capacities();
        assert!(
            words_after < words_before,
            "{words_after} >= {words_before}"
        );
        assert!(
            heads_after < heads_before,
            "{heads_after} >= {heads_before}"
        );
        assert!(
            chain_after < chain_before,
            "{chain_after} >= {chain_before}"
        );
        assert!(acc_after < acc_before, "{acc_after} >= {acc_before}");
        assert_eq!(scratch.labels_mut().bytes(), 0);
    }
}
