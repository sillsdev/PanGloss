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
        max_compose_states: 0,
        max_compose_arcs: 0,
        max_compose_work: 0,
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

fn big_layer(rng: &mut Rng, uni: u32, n: u32) -> NfaLayer {
    use crate::cascade::layer::{Input, NfaBuilder, Output};
    use crate::cascade::TokenSet;
    let mut meter = crate::cascade::BuildMeter::default_limits();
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

fn all_words(uni: u32, max: usize) -> Vec<Vec<Token>> {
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
        let caps = if inst % 2 == 0 {
            ReduceCaps::default()
        } else {
            quotient_caps()
        };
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
fn mutation_quotient_final_from_block_id_goes_red() {
    let t = big_run(Some(ReduceMutation::QuotientFinalFromBlockId));
    assert!(
        t.mismatches > 0 && t.layer_mismatches > 0,
        "not seen: {t:?}"
    );
}

/// `(a|b)* a (a|b)^k`: the subset construction needs 2^(k+1) states.
fn blow_up_layer(k: u32) -> NfaLayer {
    use crate::cascade::layer::{Input, NfaBuilder, Output};
    use crate::cascade::TokenSet;
    let mut meter = crate::cascade::BuildMeter::default_limits();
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
    use crate::cascade::layer::{Input, NfaBuilder, Output};
    use crate::cascade::TokenSet;
    let mut meter = crate::cascade::BuildMeter::default_limits();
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
    let reduced = ScreenLayers::build(&layers, ReduceCaps::default());
    assert_eq!(reduced.layers()[0].reduction(), Reduction::Minimal);
    assert_eq!(reduced.layers()[0].state_count(), 8);
}

#[test]
fn a_minimal_layer_far_larger_than_the_raw_one_falls_back() {
    let layers = vec![blow_up_layer(9)]; // 11 raw states, 1,024 minimal
    let reduced = ScreenLayers::build(&layers, ReduceCaps::default());
    assert_ne!(reduced.layers()[0].reduction(), Reduction::Minimal);
}

// ---------------------------------------------------------------- composed runs of untagged layers

/// Every output of `l` on `word`, outputs of at most `cap` tokens, read through the `Layer` trait.
fn apply_layer(
    l: &dyn Layer,
    word: &[Token],
    cap: usize,
) -> std::collections::BTreeSet<Vec<Token>> {
    let mut sc = LayerScratch::default();
    let mut out = std::collections::BTreeSet::new();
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
fn apply_stack(
    layers: &[&dyn Layer],
    word: &[Token],
    cap: usize,
) -> std::collections::BTreeSet<Vec<Token>> {
    let mut cur: std::collections::BTreeSet<Vec<Token>> = [word.to_vec()].into();
    for l in layers {
        let mut next = std::collections::BTreeSet::new();
        for w in &cur {
            next.extend(apply_layer(*l, w, cap));
        }
        cur = next;
    }
    cur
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

const STACKS: u32 = 60;

fn compose_run_tally(
    mutation: Option<ReduceMutation>,
    caps: ReduceCaps,
    stacks: u32,
) -> ComposeTally {
    let mut rng = Rng(0x6c0d_a5e1_93bb_4417);
    let mut t = ComposeTally::default();
    for _ in 0..stacks {
        let uni = 2 + rng.below(2) as u32;
        let nl = 2 + rng.below(5) as usize;
        let built: Vec<NfaLayer> = (0..nl)
            .map(|_| {
                let n = 2 + rng.below(6) as u32;
                big_layer(&mut rng, uni, n)
            })
            .collect();
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let composed = ScreenLayers::build_composed_mutated(&built, caps, mutation);
        t.runs += composed.composed_runs().len() as u64;
        t.layers_in += nl as u64;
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
                let keep = |s: std::collections::BTreeSet<Vec<Token>>| {
                    s.into_iter()
                        .filter(|o| o.len() <= w.len() + 2)
                        .collect::<std::collections::BTreeSet<_>>()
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
    t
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
fn zero_compose_caps_compose_nothing_and_keep_the_answers() {
    let t = compose_run_tally(None, raw_caps(), 20);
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
    assert!(
        t.screen_mismatches + t.relation_mismatches > 0,
        "not seen: {t:?}"
    );
}

#[test]
fn mutation_composition_skipping_epsilon_output_moves_goes_red() {
    let t = compose_run_tally(
        Some(ReduceMutation::ComposeSkipsEpsilonOutput),
        ReduceCaps::default(),
        30,
    );
    assert!(
        t.screen_mismatches + t.relation_mismatches > 0,
        "not seen: {t:?}"
    );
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

#[test]
fn mutation_blocking_epsilon_input_after_epsilon_output_goes_red() {
    let layers = deletion_then_insertion();
    let composed = ScreenLayers::build_composed_mutated(
        &layers,
        ReduceCaps::default(),
        Some(ReduceMutation::ComposeBlocksEpsilonInputAfterEpsilonOutput),
    );
    let refs = composed.refs();
    let want: std::collections::BTreeSet<Vec<Token>> = [vec![2, 1]].into();
    assert_ne!(apply_layer(refs[0], &[0, 1], 8), want, "not seen");
}

#[test]
fn deletion_then_insertion_survives_composition() {
    let layers = deletion_then_insertion();
    let composed = ScreenLayers::build(&layers, ReduceCaps::default());
    assert_eq!(composed.composed_runs(), &[(0, 1)]);
    let refs = composed.refs();
    let want: std::collections::BTreeSet<Vec<Token>> = [vec![2, 1]].into();
    assert_eq!(apply_layer(refs[0], &[0, 1], 8), want);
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
    let both = vec![ins, del];
    let composed = ScreenLayers::build(&both, ReduceCaps::default());
    let refs = composed.refs();
    let want: std::collections::BTreeSet<Vec<Token>> = [Vec::new()].into();
    assert_eq!(apply_layer(refs[0], &[], 4), want);
    let layers = deletion_then_insertion();
    let swapped = vec![layers[1].clone(), layers[0].clone()];
    let composed = ScreenLayers::build(&swapped, ReduceCaps::default());
    let sw: Vec<&dyn Layer> = swapped.iter().map(|l| l as &dyn Layer).collect();
    let crefs = composed.refs();
    for w in all_words(3, 3) {
        assert_eq!(apply_stack(&sw, &w, 8), apply_stack(&crefs, &w, 8), "{w:?}");
    }
}

#[test]
fn an_empty_relation_in_a_run_composes_to_the_empty_relation() {
    let empty = nfa(2, &[false, false], &[(0, Some(0), Some(0), 1)]);
    let ident = nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    );
    let layers = vec![ident.clone(), empty, ident];
    let composed = ScreenLayers::build(&layers, ReduceCaps::default());
    assert_eq!(composed.layers().len(), 1);
    let refs = composed.refs();
    let mut s = Screen::new(&refs, ScreenCaps::default());
    assert_eq!(s.screen(&[0]), Screened::No);
    assert_eq!(s.screen(&[]), Screened::No);
}

#[test]
fn a_layer_past_the_size_allowance_still_joins_a_run() {
    let grow = blow_up_layer(9); // 11 raw states, 1,024 minimal: past the allowance
    let layers = vec![plain_identity(), grow, plain_identity()];
    let alone = ScreenLayers::build_per_layer(&layers, ReduceCaps::default());
    assert_ne!(alone.layers()[1].reduction(), Reduction::Minimal);
    let composed = ScreenLayers::build(&layers, ReduceCaps::default());
    assert_eq!(composed.composed_runs(), &[(0, 2)]);
    let plain: Vec<&dyn Layer> = layers.iter().map(|l| l as &dyn Layer).collect();
    let crefs = composed.refs();
    for w in all_words(2, 5) {
        assert_eq!(
            apply_stack(&plain, &w, 8),
            apply_stack(&crefs, &w, 8),
            "{w:?}"
        );
    }
}

fn tagged_identity() -> NfaLayer {
    use crate::cascade::layer::{Input, NfaBuilder, Output, Tag};
    let mut meter = crate::cascade::BuildMeter::default_limits();
    let mut b = NfaBuilder::new("tagged", 2, &mut meter);
    b.add_state(true).unwrap();
    for t in 0..2 {
        b.add_arc(0, Input::Tok(t), Output::Tok(t), 0, &[Tag::rule(1)], 0, 0)
            .unwrap();
    }
    b.finish()
}

fn plain_identity() -> NfaLayer {
    nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    )
}

#[test]
fn a_tagged_layer_or_an_edit_layer_never_joins_a_run() {
    let (p, t) = (plain_identity(), tagged_identity());
    let edit = {
        use crate::cascade::layer::{Input, NfaBuilder, Output};
        let mut meter = crate::cascade::BuildMeter::default_limits();
        let mut b = NfaBuilder::new("edit", 2, &mut meter);
        b.add_state(true).unwrap();
        b.add_arc(0, Input::Tok(0), Output::Tok(0), 0, &[], 0, 1)
            .unwrap();
        b.finish()
    };
    let layers = vec![
        p.clone(),
        p.clone(),
        t.clone(),
        p.clone(),
        p.clone(),
        edit,
        p.clone(),
        p,
    ];
    let composed = ScreenLayers::build(&layers, ReduceCaps::default());
    assert_eq!(composed.composed_runs(), &[(0, 1), (3, 4), (6, 7)]);
    assert_eq!(composed.layers().len(), 5);
}

#[test]
fn mutation_admitting_a_tagged_layer_into_a_run_goes_red() {
    let (p, t) = (plain_identity(), tagged_identity());
    let layers = vec![p.clone(), t, p];
    let composed = ScreenLayers::build_composed_mutated(
        &layers,
        ReduceCaps::default(),
        Some(ReduceMutation::ComposeAdmitsTaggedLayer),
    );
    assert_eq!(composed.layers().len(), 1, "the mutation admitted nothing");
    let honest = ScreenLayers::build(&layers, ReduceCaps::default());
    assert_eq!(honest.layers().len(), 3);
}

// ---- slower fuzz: wider layers than big_layer, run with --ignored

fn fuzz_layer(rng: &mut Rng, uni: u32, n: u32, tagged: bool) -> NfaLayer {
    use crate::cascade::layer::{Input, NfaBuilder, Output, Tag};
    use crate::cascade::TokenSet;
    let mut meter = crate::cascade::BuildMeter::default_limits();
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

#[derive(Default, Debug)]
struct FuzzTally {
    stacks: u64,
    compared: u64,
    screen_mismatch: u64,
    composed_no_raw_yes: u64,
    composed_yes_raw_no: u64,
    undecided_raw: u64,
    undecided_composed: u64,
    rel_checked: u64,
    rel_mismatch: u64,
    runs: u64,
    layers_in: u64,
    layers_out: u64,
    capped_stacks: u64,
    first: Vec<String>,
}

fn fuzz_caps(rng: &mut Rng) -> (ReduceCaps, &'static str) {
    let d = ReduceCaps::default();
    match rng.below(7) {
        0 | 1 => (d, "default"),
        2 => (
            ReduceCaps {
                max_compose_states: 1 + rng.below(40) as usize,
                ..d
            },
            "states",
        ),
        3 => (
            ReduceCaps {
                max_compose_arcs: 1 + rng.below(80) as usize,
                ..d
            },
            "arcs",
        ),
        4 => (
            ReduceCaps {
                max_compose_work: 1 + rng.below(300),
                ..d
            },
            "work",
        ),
        5 => (
            ReduceCaps {
                max_states: 1 + rng.below(12) as usize,
                ..d
            },
            "minstates",
        ),
        _ => (
            ReduceCaps {
                max_subset_work: 1 + rng.below(200),
                max_arcs: 1 + rng.below(100) as usize,
                ..d
            },
            "subset",
        ),
    }
}

fn fuzz_stacks(seed: u64, stacks: u32) -> FuzzTally {
    let mut rng = Rng(seed);
    let mut t = FuzzTally::default();
    for _ in 0..stacks {
        let uni = 2 + rng.below(2) as u32;
        let nl = 2 + rng.below(6) as usize;
        let built: Vec<NfaLayer> = (0..nl)
            .map(|_| {
                let n = 1 + rng.below(6) as u32;
                let tagged = rng.chance(15);
                fuzz_layer(&mut rng, uni, n, tagged)
            })
            .collect();
        let (caps, kind) = fuzz_caps(&mut rng);
        let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
        let composed = ScreenLayers::build(&built, caps);
        let full = ScreenLayers::build(&built, ReduceCaps::default());
        t.stacks += 1;
        t.runs += composed.composed_runs().len() as u64;
        t.layers_in += nl as u64;
        t.layers_out += composed.layers().len() as u64;
        if composed.layers().len() != full.layers().len() {
            t.capped_stacks += 1;
        }
        // the composed runs must tile a sub-sequence of layers with no overlap
        let mut prev_end: Option<usize> = None;
        for &(a, b) in composed.composed_runs() {
            assert!(a < b && b < nl, "{:?}", composed.composed_runs());
            if let Some(p) = prev_end {
                assert!(a > p);
            }
            prev_end = Some(b);
        }
        let covered: usize = composed.composed_runs().iter().map(|&(a, b)| b - a).sum();
        assert_eq!(
            composed.layers().len() + covered,
            nl,
            "layer count mismatch"
        );
        let crefs = composed.refs();
        let sc = ScreenCaps {
            max_dstates: 20_000,
            max_tuples: 100_000,
            max_bytes: 32 << 20,
            max_steps: 200_000,
        };
        let mut a = Screen::new(&refs, sc);
        let mut b = Screen::new(&crefs, sc);
        for w in all_words(uni, 5) {
            t.compared += 1;
            match (a.screen(&w), b.screen(&w)) {
                (Screened::Yes, Screened::Yes) | (Screened::No, Screened::No) => {}
                (Screened::Undecided(_), _) => t.undecided_raw += 1,
                (_, Screened::Undecided(_)) => t.undecided_composed += 1,
                (Screened::Yes, Screened::No) => {
                    t.composed_no_raw_yes += 1;
                    t.screen_mismatch += 1;
                    if t.first.len() < 3 {
                        t.first.push(format!(
                            "caps {kind} {caps:?} runs {:?} word {w:?} layers {built:?}",
                            composed.composed_runs()
                        ));
                    }
                }
                _ => {
                    t.composed_yes_raw_no += 1;
                    t.screen_mismatch += 1;
                }
            }
            if w.len() <= 2 && nl <= 5 {
                t.rel_checked += 1;
                let keep = |s: std::collections::BTreeSet<Vec<Token>>| {
                    s.into_iter()
                        .filter(|o| o.len() <= w.len() + 2)
                        .collect::<std::collections::BTreeSet<_>>()
                };
                let differs = |cap: usize| {
                    keep(apply_stack(&refs, &w, cap)) != keep(apply_stack(&crefs, &w, cap))
                };
                let bad = differs(w.len() + 4) && differs(w.len() + 8);
                if bad {
                    t.rel_mismatch += 1;
                    if t.first.len() < 3 {
                        t.first.push(format!(
                            "REL caps {kind} runs {:?} word {w:?}",
                            composed.composed_runs()
                        ));
                    }
                }
            }
        }
    }
    t
}

#[test]
#[ignore = "runner: cargo nextest run -p pg-foma-runtime --cargo-profile pg-test-opt --run-ignored only -E 'test(composed_screen_equals_)'"]
fn composed_screen_equals_raw_screen_on_wide_random_stacks_with_random_caps() {
    let stacks: u32 = 400;
    let mut total_bad = 0;
    for seed in [
        0x1234_5678_9abc_def1u64,
        0x0bad_cafe_dead_beef,
        0x7777_1111_3333_5555,
        0x9e37_79b9_7f4a_7c15,
    ] {
        let t = fuzz_stacks(seed, stacks);
        eprintln!("seed {seed:x}: {t:?}");
        assert!(t.first.is_empty(), "{:?}", t.first);
        total_bad += t.screen_mismatch + t.rel_mismatch;
    }
    assert_eq!(total_bad, 0);
}

/// Composed screen against the product probe on the raw stack (ground truth, not the raw screen).
#[test]
#[ignore = "runner: cargo nextest run -p pg-foma-runtime --cargo-profile pg-test-opt --run-ignored only -E 'test(composed_screen_equals_)'"]
fn composed_screen_equals_the_product_probe_on_raw_stacks_with_random_caps() {
    let mut rng = Rng(0x5eed_0703_0703_5eed);
    let (mut cmp, mut bad, mut und) = (0u64, 0u64, 0u64);
    for _ in 0..300 {
        let uni = 2 + rng.below(2) as u32;
        let nl = 2 + rng.below(5) as usize;
        let built: Vec<NfaLayer> = (0..nl)
            .map(|_| {
                let n = 1 + rng.below(5) as u32;
                fuzz_layer(&mut rng, uni, n, false)
            })
            .collect();
        let (caps, _) = fuzz_caps(&mut rng);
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

fn minimal_runs() -> u64 {
    crate::cascade::layer::MINIMAL_RUNS.with(std::cell::Cell::get)
}

#[test]
fn a_layer_that_hit_a_cap_is_determinised_once() {
    let layers = vec![plain_identity(), plain_identity(), plain_identity()];
    // the subset cap stops every determinisation: nothing may retry it to find a run member
    let capped = ReduceCaps {
        max_subset_work: 0,
        ..ReduceCaps::default()
    };
    let before = minimal_runs();
    let built = ScreenLayers::build(&layers, capped);
    assert_eq!(
        minimal_runs() - before,
        3,
        "a capped layer was determinised again"
    );
    assert!(built.composed_runs().is_empty());
}

#[test]
fn every_layer_is_determinised_once_whatever_the_caps() {
    let mut rng = Rng(0x0dd5_eed5_1234_9876);
    for _ in 0..40 {
        let uni = 2 + rng.below(2) as u32;
        let nl = 2 + rng.below(6) as usize;
        let built: Vec<NfaLayer> = (0..nl)
            .map(|_| {
                let n = 1 + rng.below(6) as u32;
                let tagged = rng.chance(15);
                fuzz_layer(&mut rng, uni, n, tagged)
            })
            .collect();
        let (caps, _) = fuzz_caps(&mut rng);
        let before = minimal_runs();
        let _ = ScreenLayers::build(&built, caps);
        assert_eq!(minimal_runs() - before, nl as u64);
    }
}
