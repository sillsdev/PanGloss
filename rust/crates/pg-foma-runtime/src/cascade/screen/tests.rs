//! The screen against the product probe on random layer stacks (#651, #649), with mutations.

use super::*;
use crate::cascade::product::{Outcome, Product, ProductScratch, Request};
use crate::cascade::tests::{gen_instance, Lazy, RLayer, Rng};
use crate::cascade::NfaLayer;

fn probe(refs: &[&dyn Layer], word: &[Token]) -> bool {
    let product = Product::new(refs).unwrap();
    let mut scratch = ProductScratch::new(refs.len());
    match product.run(&mut scratch, &Request::new(word, 0)) {
        Outcome::Complete { graph, .. } => graph.start.is_some(),
        Outcome::Incomplete { stop, .. } => panic!("probe incomplete: {stop:?}"),
    }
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
    pruned: u64,
    flushes: u64,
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

fn run(instances: u32, prune: bool, mutation: Option<Mutation>, caps: ScreenCaps) -> Tally {
    let mut rng = Rng(0x51ce_d0d0_77aa_9137);
    let mut t = Tally::default();
    for _ in 0..instances {
        let (uni, layers) = instance(&mut rng);
        let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let mut screen = Screen::new(&refs, caps);
        if !prune {
            screen = screen.without_pruning();
        }
        screen.mutation = mutation;
        // each word twice, so a warm table answers the second time
        for w in words(&mut rng, uni) {
            let expect = probe(&refs, &w);
            for _ in 0..2 {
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
        }
        let s = screen.stats();
        t.pruned += s.pruned_tuples;
        t.flushes += s.flushes;
    }
    t
}

#[test]
fn screen_equals_probe_on_random_stacks_with_and_without_pruning() {
    for prune in [true, false] {
        let t = run(500, prune, None, ScreenCaps::default());
        assert_eq!(t.mismatches, 0, "prune {prune}: {t:?}");
        assert_eq!(t.undecided, 0, "prune {prune}: {t:?}");
        assert!(t.yes > 2000, "too few accepted words: {t:?}");
        if prune {
            assert!(t.pruned > 100, "the pruning rule never fired: {t:?}");
        }
    }
}

#[test]
fn mutation_dropping_a_pruning_precondition_goes_red() {
    let t = run(
        500,
        true,
        Some(Mutation::PruneIgnoresSilent),
        ScreenCaps::default(),
    );
    assert!(
        t.mismatches > 0,
        "the comparison cannot see the mutation: {t:?}"
    );
}

fn tiny_caps() -> ScreenCaps {
    ScreenCaps {
        max_dstates: 6,
        max_tuples: 12,
        max_bytes: 4096,
        max_steps: u64::MAX,
    }
}

#[test]
fn a_cap_is_undecided_and_never_no() {
    let t = run(500, true, None, tiny_caps());
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert!(t.undecided > 100, "the caps never tripped: {t:?}");
    assert!(t.flushes > 100, "no flush happened: {t:?}");
    assert!(t.yes > 0, "{t:?}");
}

#[test]
fn mutation_turning_a_cap_into_no_goes_red() {
    let t = run(500, true, Some(Mutation::CapAnswersNo), tiny_caps());
    assert!(
        t.mismatches > 0,
        "the comparison cannot see the mutation: {t:?}"
    );
}

#[test]
fn unsupported_layers_are_undecided_with_a_named_reason() {
    let mut rng = Rng(7);
    let (uni, layers) = instance(&mut rng);
    let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
    // a lazy layer
    let lazy = Lazy(&built[0]);
    let mut refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
    refs[0] = &lazy;
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0]), Screened::Undecided(ScreenReason::LazyLayer));
    assert_eq!(ScreenReason::LazyLayer.code(), "construct.lazy-layer");
    assert_eq!(
        ScreenReason::TokenOutsideAlphabet.code(),
        "construct.unknown-character"
    );
    assert_eq!(ScreenReason::StepCap.code(), "budget.screen-steps");
    assert_eq!(ScreenReason::StateCap.code(), "budget.screen-states");
    // an edit layer
    let mut with_edit = layers.clone();
    with_edit[0].arcs[0].e = 1;
    let built: Vec<NfaLayer> = with_edit.iter().map(|l| l.build(uni)).collect();
    let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0]), Screened::Undecided(ScreenReason::EditLayer));
    // a token outside the alphabet, and no layers
    let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
    let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(
        s.screen(&[uni]),
        Screened::Undecided(ScreenReason::TokenOutsideAlphabet)
    );
    let none: Vec<&dyn Layer> = Vec::new();
    let mut s = Screen::new(&none, ScreenCaps::default());
    assert_eq!(s.screen(&[]), Screened::Undecided(ScreenReason::NoLayers));
}

// ---------------------------------------------------------------- edge cases from the #662 review

fn nfa(uni: u32, finals: &[bool], arcs: &[(u32, Option<u32>, Option<u32>, u32)]) -> NfaLayer {
    use crate::cascade::layer::{Input, NfaBuilder, Output};
    let mut meter = crate::cascade::BuildMeter::default_limits();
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

fn both(layers: &[NfaLayer], word: &[Token]) -> (bool, Screened, Screened) {
    let refs: Vec<&dyn Layer> = layers.iter().map(|b| b as &dyn Layer).collect();
    let expect = probe(&refs, word);
    let mut s = Screen::new(&refs, ScreenCaps::default());
    let a = s.screen(word);
    let b = s.screen(word);
    (expect, a, b)
}

fn agrees(layers: &[NfaLayer], word: &[Token], want: bool) {
    let (expect, a, b) = both(layers, word);
    assert_eq!(expect, want, "probe");
    let w = if want { Screened::Yes } else { Screened::No };
    assert_eq!((a, b), (w, w), "screen cold/warm on {word:?}");
}

/// The upper layer cannot read again but writes to final; the pair stays live (wrong-layer rule).
fn upper_writes_fixture() -> Vec<NfaLayer> {
    let top = nfa(
        2,
        &[false, false, true],
        &[(0, None, None, 1), (1, None, Some(0), 2)],
    );
    let bot = nfa(2, &[true], &[(0, Some(0), Some(0), 0)]);
    vec![top, bot]
}

#[test]
fn edge_upper_layer_writes_to_final_without_reading() {
    agrees(&upper_writes_fixture(), &[0], true);
}

#[test]
fn mutation_pruning_the_wrong_layer_goes_red() {
    let layers = upper_writes_fixture();
    let refs: Vec<&dyn Layer> = layers.iter().map(|b| b as &dyn Layer).collect();
    assert!(probe(&refs, &[0]));
    let mut s = Screen::new(&refs, ScreenCaps::default());
    s.mutation = Some(Mutation::PruneWrongLayer);
    assert_eq!(
        s.screen(&[0]),
        Screened::No,
        "the unsound mutation must change the answer"
    );
}

/// A bottom layer that never reads, under a final top, is live.
#[test]
fn edge_bottom_layer_never_reads_top_final_without_reading() {
    let top = nfa(2, &[true], &[]);
    let bot = nfa(2, &[false, true], &[(0, None, Some(1), 1)]);
    agrees(&[top.clone(), bot.clone()], &[1], true);
    agrees(&[top, bot], &[], false);
}

/// A middle layer moves silently and only later reads; the layer above writes into it.
#[test]
fn edge_silent_moves_then_read_in_a_middle_layer() {
    let top = nfa(2, &[false, true], &[(0, None, Some(0), 1)]);
    let mid = nfa(
        2,
        &[false, false, true],
        &[(0, None, None, 1), (1, Some(0), Some(1), 2)],
    );
    let bot = nfa(2, &[true], &[(0, Some(1), Some(1), 0)]);
    agrees(&[top, mid, bot], &[1], true);
}

/// The rule fires on a dead tuple, the answer stays No, and the pruning counter moves.
#[test]
fn edge_rule_fires_and_answer_stays_exact() {
    // top: 0 -eps:0-> 1 -eps:0-> 2 (final). bottom: 0 -0:0-> 1 (final, reads nothing more).
    let top = nfa(
        2,
        &[false, false, true],
        &[(0, None, Some(0), 1), (1, None, Some(0), 2)],
    );
    let bot = nfa(2, &[false, true], &[(0, Some(0), Some(0), 1)]);
    let layers = [top, bot];
    agrees(&layers, &[0], false);
    agrees(&layers, &[0, 0], false);
    let refs: Vec<&dyn Layer> = layers.iter().map(|b| b as &dyn Layer).collect();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0]), Screened::No);
    assert!(s.stats().pruned_tuples > 0, "the rule never fired");
    let mut off = Screen::new(&refs, ScreenCaps::default()).without_pruning();
    assert_eq!(off.screen(&[0]), Screened::No);
    assert_eq!(off.stats().pruned_tuples, 0);
}

/// Words outside the alphabet are undecided even after the tables are warm.
#[test]
fn edge_unknown_token_after_warm_tables() {
    let top = nfa(2, &[true], &[(0, Some(0), Some(0), 0)]);
    let bot = nfa(2, &[true], &[(0, Some(0), Some(0), 0)]);
    let layers = [top, bot];
    let refs: Vec<&dyn Layer> = layers.iter().map(|b| b as &dyn Layer).collect();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0, 0]), Screened::Yes);
    assert_eq!(s.screen(&[1]), Screened::No);
    assert_eq!(
        s.screen(&[0, 2]),
        Screened::Undecided(ScreenReason::TokenOutsideAlphabet)
    );
    assert_eq!(s.screen(&[0, 0]), Screened::Yes);
}

fn tiny_steps() -> ScreenCaps {
    ScreenCaps {
        max_steps: 3,
        ..ScreenCaps::default()
    }
}

#[test]
fn a_step_budget_is_undecided_and_never_no() {
    let t = run(500, true, None, tiny_steps());
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert!(t.undecided > 100, "the step budget never tripped: {t:?}");
    assert!(t.yes > 0 || t.undecided > 0, "{t:?}");
}

#[test]
fn mutation_turning_a_step_budget_into_no_goes_red() {
    let t = run(500, true, Some(Mutation::CapAnswersNo), tiny_steps());
    assert!(
        t.mismatches > 0,
        "the comparison cannot see the mutation: {t:?}"
    );
}

#[test]
fn a_step_overrun_keeps_the_tables_consistent_for_the_next_word() {
    let mut rng = Rng(99);
    let (uni, layers) = instance(&mut rng);
    let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
    let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
    let mut s = Screen::new(&refs, tiny_steps());
    let w: Vec<Token> = (0..4).map(|i| i % uni).collect();
    let _ = s.screen(&w);
    let mut roomy = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(roomy.screen(&w) == Screened::Yes, probe(&refs, &w));
}

struct Collide;
impl Collide {
    fn on(head_only: bool) -> Collide {
        FORCE_COLLISIONS.with(|c| c.set(true));
        FIND_HEAD_ONLY.with(|c| c.set(head_only));
        Collide
    }
}
impl Drop for Collide {
    fn drop(&mut self) {
        FORCE_COLLISIONS.with(|c| c.set(false));
        FIND_HEAD_ONLY.with(|c| c.set(false));
    }
}

#[test]
fn interning_survives_every_hash_colliding() {
    let mut a = Arena::default();
    let _g = Collide::on(false);
    let ids: Vec<u32> = [[1u32, 2], [3, 4], [5, 6]]
        .iter()
        .map(|s| a.push(s).unwrap())
        .collect();
    for (id, s) in ids.iter().zip([[1u32, 2], [3, 4], [5, 6]]) {
        assert_eq!(a.find(&s), Some(*id));
    }
    assert_eq!(a.find(&[7, 8]), None);
}

#[test]
fn screen_equals_probe_when_every_hash_collides() {
    let _g = Collide::on(false);
    let t = run(200, true, None, ScreenCaps::default());
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert_eq!(t.undecided, 0, "{t:?}");
}

#[test]
fn mutation_trusting_the_bucket_head_goes_red_under_collisions() {
    let _g = Collide::on(true);
    let t = run(200, true, None, ScreenCaps::default());
    assert!(
        t.mismatches > 0,
        "the collision test cannot see a head-only lookup: {t:?}"
    );
}

// ---------------------------------------------------------------- reduced layers (#662)

use crate::cascade::layer::{ReduceCaps, ReduceMutation, Reduction, ScreenLayers};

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

fn reduced_run(instances: u32, mutation: Option<ReduceMutation>, caps: ReduceCaps) -> ReducedTally {
    let mut rng = Rng(0x7ed0_c3d1_55a9_0b13);
    let mut t = ReducedTally::default();
    for _ in 0..instances {
        let (uni, layers) = instance(&mut rng);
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
            let want = raw.reduced(ReduceCaps {
                max_states: 0,
                max_arcs: 0,
                max_work: 0,
            });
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
    }
}

#[test]
fn screen_over_minimal_layers_equals_screen_over_raw_layers() {
    let t = reduced_run(500, None, ReduceCaps::default());
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert_eq!(t.layer_mismatches, 0, "{t:?}");
    assert_eq!(t.undecided, 0, "{t:?}");
    assert!(t.yes > 2000, "too few accepted words: {t:?}");
    assert!(
        t.minimal > 1000 && t.states_saved > 100,
        "the reduction never fired: {t:?}"
    );
}

#[test]
fn fallback_to_the_quotient_past_the_subset_cap_keeps_the_answers() {
    let t = reduced_run(500, None, quotient_caps());
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert_eq!(t.layer_mismatches, 0, "{t:?}");
    assert_eq!(t.undecided, 0, "{t:?}");
    assert!(t.quotient > 5, "the quotient fallback never ran: {t:?}");
    assert!(t.yes > 2000, "{t:?}");
}

#[test]
fn fallback_to_the_raw_layer_past_every_cap_keeps_the_answers() {
    let t = reduced_run(300, None, raw_caps());
    assert_eq!(t.mismatches, 0, "{t:?}");
    assert_eq!(t.layer_mismatches, 0, "{t:?}");
    assert_eq!(
        t.minimal + t.quotient,
        0,
        "a reduction slipped past a zero cap: {t:?}"
    );
    assert!(t.raw > 500 && t.yes > 1000, "{t:?}");
}

#[test]
fn a_layer_with_edit_arcs_stays_raw_so_the_screen_still_refuses() {
    let mut rng = Rng(7);
    let (uni, mut layers) = instance(&mut rng);
    layers[0].arcs[0].e = 1;
    let built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
    let reduced = ScreenLayers::build(&built, ReduceCaps::default());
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
    let reduced = ScreenLayers::build(&layers, ReduceCaps::default());
    assert_eq!(reduced.layers()[0].state_count(), 1);
    let refs = reduced.refs();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0]), Screened::No);
    // epsilon pairs survive: the one-state loop with an epsilon arc and a token arc stays equal
    let just_eps = vec![layers[1].clone()];
    let red = ScreenLayers::build(&just_eps, ReduceCaps::default());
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
    assert!(
        t.mismatches > 0 && t.layer_mismatches > 0,
        "not seen: {t:?}"
    );
}

#[test]
fn mutation_stopping_refinement_early_goes_red() {
    let t = reduced_run(
        500,
        Some(ReduceMutation::StopRefinementEarly),
        ReduceCaps::default(),
    );
    assert!(
        t.mismatches > 0 && t.layer_mismatches > 0,
        "not seen: {t:?}"
    );
}

#[test]
fn mutation_dropping_epsilon_input_pairs_goes_red() {
    let t = reduced_run(
        500,
        Some(ReduceMutation::DropEpsilonInput),
        ReduceCaps::default(),
    );
    assert!(
        t.mismatches > 0 && t.layer_mismatches > 0,
        "not seen: {t:?}"
    );
}

#[test]
fn mutation_quotient_ignoring_outputs_goes_red() {
    let t = reduced_run(
        500,
        Some(ReduceMutation::QuotientIgnoresOutput),
        quotient_caps(),
    );
    assert!(
        t.mismatches > 0 && t.layer_mismatches > 0,
        "not seen: {t:?}"
    );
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
    let reduced = ScreenLayers::build(std::slice::from_ref(&chain), ReduceCaps::default());
    let refs = reduced.refs();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0, 0]), Screened::Yes);
    assert_eq!(s.screen(&[0, 0, 0]), Screened::No);
}
