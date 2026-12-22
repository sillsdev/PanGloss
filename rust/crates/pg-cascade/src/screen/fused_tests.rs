//! The fused last-layer search against the unfused pipeline and the product probe; each planted fault must turn a comparison red.

use super::fused::FusedMutation;
use super::set_arc_tests::shape_layer;
use super::tests::{all_words, random_word, try_probe, Detects};
use super::*;
use crate::tests::Rng;
use crate::NfaLayer;

#[derive(Default, Debug)]
struct Tally {
    compared: u64,
    yes: u64,
    /// Both pipelines decided and the answers differ.
    vs_unfused: u64,
    /// A `Yes` or `No` differs from the product probe.
    vs_probe: u64,
    undecided: u64,
    /// Instances where the two pipelines counted different steps, so the fused search ran.
    paths_differ: u64,
}

impl Detects for Tally {
    fn detected(&self) -> bool {
        self.vs_unfused > 0 && self.vs_probe > 0
    }
}

fn refs(layers: &[NfaLayer]) -> Vec<&dyn Layer> {
    layers.iter().map(|l| l as &dyn Layer).collect()
}

/// Even instances are plain stacks of two to four layers; odd ones put a repeated block of one to three layers under the top and one more layer below it.
pub(super) fn stack(rng: &mut Rng, inst: u32, uni: u32) -> Vec<NfaLayer> {
    if inst.is_multiple_of(2) {
        let n = 2 + rng.below(3) as usize;
        return (0..n).map(|_| shape_layer(rng, uni, false)).collect();
    }
    let mut layers = vec![shape_layer(rng, uni, false)];
    let unit: Vec<NfaLayer> = (0..1 + rng.below(3))
        .map(|_| shape_layer(rng, uni, false))
        .collect();
    for _ in 0..1 + rng.below(4) {
        layers.extend(unit.iter().cloned());
    }
    layers.push(shape_layer(rng, uni, false));
    layers
}

/// Random stacks with every arc shape, compared word by word; the product probe only checks stacks of four layers or fewer, for its cost.
fn tally(instances: u32, fault: Option<FusedMutation>, caps: ScreenCaps) -> Tally {
    let mut rng = Rng(0x1025_f05e_0001);
    let mut t = Tally::default();
    for inst in 0..instances {
        if fault.is_some() && t.detected() {
            break;
        }
        let uni = 2 + inst % 3;
        let layers = stack(&mut rng, inst, uni);
        let refs = refs(&layers);
        let probed = refs.len() <= 4;
        let mut fused = Screen::new(&refs, caps);
        fused.mutation = fault.map(Mutation::Fused);
        let mut plain = Screen::new(&refs, caps).with_mutation(Mutation::Unfused);
        let mut words = all_words(uni, 3);
        words.extend((0..20).map(|_| random_word(&mut rng, uni)));
        words.extend((0..5).map(|_| {
            let len = 6 + rng.below(5);
            (0..len).map(|_| rng.below(uni as u64) as u32).collect()
        }));
        for w in words {
            t.compared += 1;
            let (f, p) = (fused.screen(&w), plain.screen(&w));
            let both = !matches!(f, Screened::Undecided(_)) && !matches!(p, Screened::Undecided(_));
            t.vs_unfused += u64::from(both && f != p);
            t.undecided += u64::from(!both);
            match f {
                Screened::Yes => {
                    t.yes += 1;
                    t.vs_probe += u64::from(probed && try_probe(&refs, &w) == Some(false));
                }
                Screened::No => {
                    t.vs_probe += u64::from(probed && try_probe(&refs, &w) == Some(true))
                }
                Screened::Undecided(_) => {}
            }
        }
        t.paths_differ += u64::from(plain.stats().steps != fused.stats().steps);
    }
    t
}

#[test]
fn the_fused_search_equals_the_unfused_pipeline_and_the_probe_on_random_stacks() {
    let t = tally(400, None, ScreenCaps::default());
    assert_eq!((t.vs_unfused, t.vs_probe), (0, 0), "{t:?}");
    assert!(t.undecided * 100 < t.compared, "too many caps: {t:?}");
    assert!(t.yes > 500 && t.yes < t.compared - 500, "{t:?}");
    assert!(t.paths_differ > 100, "the fused search never ran: {t:?}");
}

fn red(m: FusedMutation) {
    let t = tally(400, Some(m), ScreenCaps::default());
    assert!(t.detected(), "{m:?} stayed green: {t:?}");
}

#[test]
fn mutation_dropping_the_top_layers_quiet_moves_goes_red() {
    red(FusedMutation::DropsTopQuiet);
}

#[test]
fn mutation_dropping_the_last_layers_quiet_moves_goes_red() {
    red(FusedMutation::DropsLastQuiet);
}

#[test]
fn mutation_dropping_the_last_layers_epsilon_input_moves_goes_red() {
    red(FusedMutation::DropsLastEpsilonInput);
}

#[test]
fn mutation_ignoring_the_top_final_goes_red() {
    red(FusedMutation::IgnoresTopFinal);
}

#[test]
fn mutation_ignoring_the_last_layers_final_goes_red() {
    red(FusedMutation::IgnoresLastFinal);
}

#[test]
fn mutation_ignoring_the_word_final_goes_red() {
    red(FusedMutation::IgnoresWordFinal);
}

#[test]
fn mutation_reading_a_set_label_as_one_token_goes_red() {
    red(FusedMutation::SetLabelAsToken);
}

#[test]
fn mutation_a_seen_set_that_forgets_the_top_state_goes_red() {
    red(FusedMutation::SeenIgnoresTop);
}

#[test]
fn a_cap_in_the_fused_search_is_undecided_and_never_no() {
    for caps in [
        ScreenCaps {
            max_states: usize::MAX,
            max_bytes: u64::MAX,
            max_steps: 3,
        },
        ScreenCaps {
            max_states: usize::MAX,
            max_bytes: 1,
            max_steps: u64::MAX,
        },
    ] {
        let t = tally(60, None, caps);
        assert_eq!(t.vs_probe, 0, "{caps:?} {t:?}");
        assert!(t.undecided > 100, "the cap never fired: {caps:?} {t:?}");
    }
}

#[test]
fn mutation_turning_a_cap_into_no_goes_red_on_the_fused_path() {
    let layers = [identity_layer(), identity_layer()];
    let caps = ScreenCaps {
        max_states: usize::MAX,
        max_bytes: u64::MAX,
        max_steps: 2,
    };
    let word = [0, 1, 0, 1];
    let mut capped = Screen::new(&refs(&layers), caps);
    assert!(matches!(capped.screen(&word), Screened::Undecided(_)));
    let mut wrong = Screen::new(&refs(&layers), caps).with_mutation(Mutation::CapAnswersNo);
    assert_eq!(wrong.screen(&word), Screened::No);
}

fn identity_layer() -> NfaLayer {
    super::tests::nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    )
}

#[test]
fn a_stack_of_identity_layers_accepts_every_word() {
    for n in 2..5 {
        let layers: Vec<NfaLayer> = (0..n).map(|_| identity_layer()).collect();
        let mut screen = Screen::new(&refs(&layers), ScreenCaps::default());
        for w in all_words(2, 5) {
            assert_eq!(screen.screen(&w), Screened::Yes, "{n} layers, {w:?}");
        }
    }
}
