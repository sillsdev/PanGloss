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
    assert_eq!(ScreenReason::LazyLayer.code(), "screen.lazy-layer");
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
