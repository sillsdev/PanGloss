//! TEST 18: what `Meter::minimize` stops, and where; synthetic nets only.

use super::{AdmissionRefusal, Meter};
use foma::constructions::fsm_count;
use foma::determinize::fsm_determinize;
use foma::dynarray::{
    fsm_construct_add_arc, fsm_construct_done, fsm_construct_init, fsm_construct_set_final,
    fsm_construct_set_initial,
};
use foma::options::FomaOptions;
use foma::types::{Fsm, Tern};

/// Upper bound of the historical small-net bypass size exercised by these tests.
const SMALL: i32 = 2_000;

/// An eight-letter word over `c`, `d`, `e`, picked by `number`; padding that keeps the net past the size that goes to foma.
fn padding_word(number: usize) -> String {
    let letters = ['c', 'd', 'e'];
    (0..8)
        .map(|place| letters[(number / 3usize.pow(place % 6) + place as usize) % 3])
        .collect()
}

/// Which way the core net is hard to determinize.
#[derive(Clone, Copy, PartialEq)]
enum Core {
    /// Label `a` is `back` symbols from the end: the net determinizes to `2^back` states, its reverse to `back + 1`.
    FromEnd,
    /// As `FromEnd`, but every state accepts: the language is every text, its minimal net has one state, and the subsets still number `2^back`.
    AllFinal,
    /// Label `a` is `back` symbols from the start or from the end: neither direction is small.
    BothEnds,
}

/// A non-deterministic net over `a b` that determinizes large, with `padded` words over other letters on a start of their own when it must pass the size that goes to foma.
fn net(core: Core, back: usize, padded: bool) -> Fsm {
    let mut handle = fsm_construct_init("test18");
    let mut arc = |from: usize, label: &str, to: usize| {
        fsm_construct_add_arc(&mut handle, from as i32, to as i32, label, label)
    };
    arc(0, "a", 0);
    arc(0, "b", 0);
    arc(0, "a", 1);
    for state in 1..back {
        arc(state, "a", state + 1);
        arc(state, "b", state + 1);
    }
    let mut last = back;
    let mut finals = vec![back];
    if core == Core::AllFinal {
        finals = (0..=back).collect();
    }
    let mut starts = vec![0];
    if core == Core::BothEnds {
        let first = back + 1;
        starts.push(first);
        for state in first..first + back - 1 {
            arc(state, "a", state + 1);
            arc(state, "b", state + 1);
        }
        last = first + back;
        arc(last - 1, "a", last);
        arc(last, "a", last);
        arc(last, "b", last);
        finals.push(last);
    }
    if padded {
        let start = last + 1;
        starts.push(start);
        last = start;
        for number in 0..300 {
            let mut at = start;
            for letter in padding_word(number).chars() {
                last += 1;
                arc(at, &letter.to_string(), last);
                at = last;
            }
            finals.push(at);
        }
    }
    for start in starts {
        fsm_construct_set_initial(&mut handle, start as i32);
    }
    for end in finals {
        fsm_construct_set_final(&mut handle, end as i32);
    }
    let mut net = fsm_construct_done(handle);
    fsm_count(&mut net);
    assert_ne!(net.is_deterministic, Tern::Yes);
    net.is_deterministic = Tern::No;
    net.is_minimized = Tern::No;
    net
}

fn weight(net: &Fsm) -> u64 {
    (net.statecount + net.arccount) as u64
}

/// States plus arcs of the net foma's determinizing makes of `net`.
fn determinized_weight(net: &Fsm) -> u64 {
    let mut determinized = fsm_determinize(net.clone());
    fsm_count(&mut determinized);
    weight(&determinized)
}

fn minimal() -> FomaOptions {
    FomaOptions {
        minimal: true,
        ..FomaOptions::default()
    }
}

fn unminimal() -> FomaOptions {
    FomaOptions {
        minimal: false,
        ..FomaOptions::default()
    }
}

fn is_the_empty_net(net: &Fsm) -> bool {
    net.statecount == 1 && net.arccount == 0
}

#[test]
fn the_fixtures_are_large_nets_whose_determinized_net_is_far_larger() {
    let big = net(Core::BothEnds, 12, true);
    assert!(big.statecount + big.arccount > SMALL);
    assert!(determinized_weight(&big) > 5 * weight(&big));
    let small = net(Core::FromEnd, 14, false);
    assert!(small.statecount + small.arccount <= SMALL);
    assert!(determinized_weight(&small) > 20 * weight(&small));
}

#[test]
fn a_large_net_over_budget_is_refused_by_the_subset_path_before_its_determinization_is_counted() {
    let big = net(Core::BothEnds, 12, true);
    let budget = 4 * weight(&big);
    let meter = Meter::within(budget);
    let result = meter.minimize(&minimal(), big.clone());
    assert!(matches!(
        result,
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    assert!(meter.refused());
    assert!(
        meter.units() <= budget,
        "the subset path never spends past the budget: {} of {budget}",
        meter.units()
    );
    assert!(
        meter.check(0).is_err(),
        "the wrapper's check turns the refusal into ConstructionBudget"
    );
    // Once refused, every later operation returns Err immediately.
    let after = meter.minimize(&minimal(), big);
    assert!(matches!(
        after,
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    assert!(meter.units() <= budget);
}

#[test]
fn the_same_net_without_minimal_is_determinized_whole_before_the_meter_looks() {
    let big = net(Core::BothEnds, 12, true);
    let determinized = determinized_weight(&big);
    let budget = 4 * weight(&big);
    assert!(determinized > budget);
    let meter = Meter::within(budget);
    let result = meter.minimize(&unminimal(), big);
    assert!(matches!(
        result,
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    assert!(meter.refused());
    assert!(
        meter.units() >= determinized,
        "foma built the whole determinized net ({determinized}) before it was charged: {}",
        meter.units()
    );
}

#[test]
fn a_net_whose_reverse_is_small_is_minimized_within_a_budget_below_its_determinized_size() {
    let big = net(Core::AllFinal, 15, true);
    let determinized = determinized_weight(&big);
    let budget = 8 * weight(&big);
    assert!(determinized > budget, "{determinized} against {budget}");
    let meter = Meter::within(budget);
    let result = meter.minimize(&minimal(), big.clone()).expect("fits");
    assert!(!meter.refused());
    assert!(!is_the_empty_net(&result));
    assert!(meter.units() <= budget);
    assert!(
        meter.units() < determinized,
        "the determinized net is never made: {} of {determinized}",
        meter.units()
    );
    assert_eq!(result.is_deterministic, Tern::Yes);
    assert!(
        weight(&result) < 400,
        "the padding words and the one-state core"
    );
    let opts = FomaOptions::default();
    // foma's own minimal net is the reference; equivalence is checked against it, not against the raw nondeterministic fixture.
    let theirs = foma::minimize::fsm_minimize(&opts, big.clone());
    assert_eq!(
        (result.statecount, result.arccount),
        (theirs.statecount, theirs.arccount)
    );
    assert!(foma::constructions::fsm_equivalent(&opts, result, theirs));
    // A meter built without the minimal option refuses the same budget.
    let plain = Meter::within(budget);
    assert!(matches!(
        plain.minimize(&unminimal(), big),
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    assert!(plain.refused());
}

#[test]
fn the_forward_construction_stops_promptly_at_the_budget() {
    let big = net(Core::BothEnds, 14, true);
    let determinized = determinized_weight(&big);
    // Past the head start and the reverse try, well inside what the forward construction needs.
    let mut gaps = Vec::new();
    for share in [3, 5, 8] {
        let budget = determinized / share;
        let meter = Meter::within(budget);
        let result = meter.minimize(&minimal(), big.clone());
        assert!(
            matches!(result, Err(AdmissionRefusal::ConstructionBudget { .. })),
            "budget {budget} of {determinized}"
        );
        assert!(meter.refused());
        assert!(meter.units() <= budget);
        gaps.push(budget - meter.units());
    }
    // Over a two-letter alphabet one expanded state adds at most two arcs and two new target subsets (4 units).
    assert!(
        gaps.iter().all(|gap| *gap < 4),
        "refused per expanded state without leaving unspent budget: {gaps:?}"
    );
}

#[test]
fn a_small_net_is_metered_and_stopped_before_determinizing_whole() {
    let small = net(Core::FromEnd, 14, false);
    let determinized = determinized_weight(&small);
    assert!(small.statecount + small.arccount <= SMALL);
    let budget = 1_000;
    assert!(determinized > 10 * budget);
    let meter = Meter::within(budget);
    let result = meter.minimize(&minimal(), small);
    assert!(matches!(
        result,
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    assert!(meter.refused());
    assert!(
        meter.units() <= budget,
        "stopped within budget instead of building the full determinized net ({determinized}): {}",
        meter.units()
    );
    assert!(
        budget - meter.units() < 4,
        "stopped promptly at the budget boundary: {} of {budget}",
        meter.units()
    );
}

#[test]
fn small_tiny_and_no_final_nets_match_foma_minimize_when_budget_is_ample() {
    let opts = FomaOptions::default();

    // Small non-deterministic net.
    let small = net(Core::FromEnd, 6, false);
    assert!(small.statecount + small.arccount <= SMALL);
    let expected = foma::minimize::fsm_minimize(&opts, small.clone());
    let meter = Meter::default();
    let got = meter.minimize(&minimal(), small).expect("fits");
    assert_eq!(
        (got.statecount, got.arccount, got.finalcount),
        (expected.statecount, expected.arccount, expected.finalcount)
    );
    assert_eq!(got.is_deterministic, Tern::Yes);
    assert!(foma::constructions::fsm_equivalent(&opts, got, expected));

    // Tiny non-deterministic net accepting only the empty string.
    let mut handle = fsm_construct_init("tiny_eps");
    fsm_construct_set_initial(&mut handle, 0);
    fsm_construct_add_arc(
        &mut handle,
        0,
        1,
        "@_EPSILON_SYMBOL_@",
        "@_EPSILON_SYMBOL_@",
    );
    fsm_construct_set_final(&mut handle, 1);
    let mut tiny = fsm_construct_done(handle);
    fsm_count(&mut tiny);
    tiny.is_deterministic = Tern::No;
    tiny.is_minimized = Tern::No;
    let expected_tiny = foma::minimize::fsm_minimize(&opts, tiny.clone());
    let got_tiny = Meter::default().minimize(&minimal(), tiny).expect("fits");
    assert_eq!(
        (got_tiny.statecount, got_tiny.arccount),
        (expected_tiny.statecount, expected_tiny.arccount)
    );
    assert!(foma::constructions::fsm_equivalent(
        &opts,
        got_tiny,
        expected_tiny
    ));

    // Exponential-shape net with no final states: clear finals after construction so fsm_construct_done keeps all states/arcs.
    let mut handle = fsm_construct_init("no_final");
    fsm_construct_add_arc(&mut handle, 0, 0, "a", "a");
    fsm_construct_add_arc(&mut handle, 0, 0, "b", "b");
    fsm_construct_add_arc(&mut handle, 0, 1, "a", "a");
    for state in 1..14i32 {
        fsm_construct_add_arc(&mut handle, state, state + 1, "a", "a");
        fsm_construct_add_arc(&mut handle, state, state + 1, "b", "b");
    }
    fsm_construct_set_initial(&mut handle, 0);
    fsm_construct_set_final(&mut handle, 14);
    let mut no_final = fsm_construct_done(handle);
    {
        let mut rows = no_final.states.rows_mut();
        for row in rows.iter_mut() {
            if row.state_no == -1 {
                break;
            }
            row.final_state = 0;
        }
    }
    fsm_count(&mut no_final);
    assert!(no_final.statecount == 15 && no_final.arccount > 0);
    assert_eq!(no_final.finalcount, 0);
    no_final.is_deterministic = Tern::No;
    no_final.is_minimized = Tern::No;
    let budget = weight(&no_final) + 1;
    let no_final_meter = Meter::within(budget);
    let got_empty = no_final_meter
        .minimize(&minimal(), no_final.clone())
        .expect("empty language returns immediately");
    assert!(is_the_empty_net(&got_empty));
    assert_eq!(got_empty.finalcount, 0);
    assert_eq!(no_final_meter.units(), budget);
    let expected_empty = foma::minimize::fsm_minimize(&opts, no_final);
    assert!(foma::constructions::fsm_equivalent(
        &opts,
        got_empty,
        expected_empty
    ));
}

#[test]
fn small_and_empty_transducers_match_foma_minimize() {
    let opts = FomaOptions::default();

    // Small non-deterministic transducer (arity 2).
    let mut handle = fsm_construct_init("small_transducer");
    fsm_construct_set_initial(&mut handle, 0);
    fsm_construct_add_arc(&mut handle, 0, 1, "a", "x");
    fsm_construct_add_arc(&mut handle, 0, 2, "a", "y");
    fsm_construct_add_arc(&mut handle, 1, 3, "b", "b");
    fsm_construct_add_arc(&mut handle, 2, 3, "b", "b");
    fsm_construct_add_arc(&mut handle, 0, 3, "a", "x");
    fsm_construct_set_final(&mut handle, 3);
    let mut fst = fsm_construct_done(handle);
    fsm_count(&mut fst);
    assert_eq!(fst.arity, 2);
    assert!(fst.statecount + fst.arccount <= SMALL);
    fst.is_deterministic = Tern::No;
    fst.is_minimized = Tern::No;
    let expected = foma::minimize::fsm_minimize(&opts, fst.clone());
    let meter = Meter::default();
    let got = meter.minimize(&minimal(), fst).expect("fits");
    assert_eq!(
        (got.statecount, got.arccount, got.arity),
        (expected.statecount, expected.arccount, expected.arity)
    );
    assert!(foma::constructions::fsm_equivalent(&opts, got, expected));

    // Empty transducer (arity 2, finalcount == 0): clear final_state after construction so fsm_construct_done keeps all arcs.
    let mut handle = fsm_construct_init("empty_transducer");
    fsm_construct_set_initial(&mut handle, 0);
    fsm_construct_add_arc(&mut handle, 0, 1, "a", "x");
    fsm_construct_add_arc(&mut handle, 1, 0, "b", "y");
    fsm_construct_set_final(&mut handle, 1);
    let mut empty_fst = fsm_construct_done(handle);
    {
        let mut rows = empty_fst.states.rows_mut();
        for row in rows.iter_mut() {
            if row.state_no == -1 {
                break;
            }
            row.final_state = 0;
        }
    }
    fsm_count(&mut empty_fst);
    assert!(empty_fst.statecount == 2 && empty_fst.arccount == 2);
    assert_eq!(empty_fst.arity, 2);
    assert_eq!(empty_fst.finalcount, 0);
    empty_fst.is_deterministic = Tern::No;
    empty_fst.is_minimized = Tern::No;
    let expected_empty = foma::minimize::fsm_minimize(&opts, empty_fst.clone());
    let got_empty = Meter::within(weight(&empty_fst) + 1)
        .minimize(&minimal(), empty_fst)
        .expect("empty transducer returns immediately");
    assert!(is_the_empty_net(&got_empty));
    assert_eq!(got_empty.finalcount, 0);
    assert!(foma::constructions::fsm_equivalent(
        &opts,
        got_empty,
        expected_empty
    ));
}

#[test]
fn reverse_try_stops_per_state_and_flushes_respect_op_cap() {
    // Budget lands inside the reverse try (past the head start and reversed-net charge).
    let both = net(Core::BothEnds, 12, false);
    let n = weight(&both);
    let budget = n + 4 * n + n + 40;
    let meter = Meter::within(budget);
    let result = meter.minimize(&minimal(), both);
    assert!(matches!(
        result,
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    assert!(meter.refused());
    assert!(meter.units() <= budget);
    assert!(
        budget - meter.units() < 4,
        "reverse try refused promptly at budget boundary: {} of {budget}",
        meter.units()
    );

    // Without op_cap-bounded flushing, 64 states (~192 units) would exceed op_cap (~31) even though each state adds <= 4 units.
    let small = net(Core::FromEnd, 8, false);
    let op_cap = weight(&small) + 5;
    let capped = Meter::default().with_caps(op_cap, u64::MAX);
    let got = capped
        .minimize(&minimal(), small.clone())
        .expect("flush_limit keeps each batch within op_cap");
    let opts = FomaOptions::default();
    let expected = foma::minimize::fsm_minimize(&opts, small);
    assert!(foma::constructions::fsm_equivalent(&opts, got, expected));
}

#[test]
fn a_deterministic_net_goes_straight_to_foma_and_is_charged_for_itself_only() {
    let mut dfa = fsm_determinize(net(Core::FromEnd, 6, false));
    fsm_count(&mut dfa);
    assert_eq!(dfa.is_deterministic, Tern::Yes);
    let before = weight(&dfa);
    let meter = Meter::default();
    let result = meter.minimize(&minimal(), dfa).expect("fits");
    assert!(!meter.refused());
    assert!(meter.units() >= before);
    assert!(meter.units() <= before + weight(&result) + 1);
}
