//! The fused last-layer search against the unfused pipeline and the product probe; each planted fault must turn a comparison red.

use super::fused::FusedMutation;
use super::set_arc_tests::shape_layer;
use super::tests::{all_words, probe, random_word};
use super::*;
use crate::tests::Rng;
use crate::NfaLayer;

#[derive(Default, Debug)]
struct Tally {
    compared: u64,
    yes: u64,
    /// The answer differs from the unfused pipeline's.
    vs_unfused: u64,
    /// A `Yes` or `No` differs from the product probe.
    vs_probe: u64,
    undecided: u64,
    /// Pre-images the unfused screens built beyond the fused ones.
    saved: u64,
}

fn refs(layers: &[NfaLayer]) -> Vec<&dyn Layer> {
    layers.iter().map(|l| l as &dyn Layer).collect()
}

/// Random stacks of two to four layers with every arc shape, compared word by word.
fn tally(instances: u32, fault: Option<FusedMutation>, caps: ScreenCaps) -> Tally {
    let mut rng = Rng(0x1025_f05e_0001);
    let mut t = Tally::default();
    for inst in 0..instances {
        let uni = 2 + inst % 3;
        let n = 2 + rng.below(3) as usize;
        let layers: Vec<NfaLayer> = (0..n).map(|_| shape_layer(&mut rng, uni, false)).collect();
        let refs = refs(&layers);
        let mut fused = Screen::new(&refs, caps);
        fused.mutation = fault.map(Mutation::Fused);
        let mut plain = Screen::new(&refs, caps).with_mutation(Mutation::Unfused);
        let mut words = all_words(uni, 3);
        words.extend((0..20).map(|_| random_word(&mut rng, uni)));
        for w in words {
            t.compared += 1;
            let (f, p) = (fused.screen(&w), plain.screen(&w));
            t.vs_unfused += u64::from(f != p);
            match f {
                Screened::Yes => {
                    t.yes += 1;
                    t.vs_probe += u64::from(!probe(&refs, &w));
                }
                Screened::No => t.vs_probe += u64::from(probe(&refs, &w)),
                Screened::Undecided(_) => t.undecided += 1,
            }
        }
        t.saved += plain.stats().preimages - fused.stats().preimages;
    }
    t
}

#[test]
fn the_fused_search_equals_the_unfused_pipeline_and_the_probe_on_random_stacks() {
    let t = tally(400, None, ScreenCaps::default());
    assert_eq!((t.vs_unfused, t.vs_probe, t.undecided), (0, 0, 0), "{t:?}");
    assert!(t.yes > 500 && t.yes < t.compared - 500, "{t:?}");
    assert!(t.saved > 1000, "the fused search never ran: {t:?}");
}

fn red(m: FusedMutation) {
    let t = tally(400, Some(m), ScreenCaps::default());
    assert!(
        t.vs_unfused > 0 && t.vs_probe > 0,
        "{m:?} stayed green: {t:?}"
    );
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
