//! Meter budgets and the cascade build they bound; shared by the cascade, so these run without `old-fst`.

use super::*;
use crate::cascade_parts::CascadeParts;

fn ordered_prules(g: &pg_grammar::model::Grammar) -> Vec<&pg_grammar::model::PhonRuleDef> {
    g.strata
        .iter()
        .flat_map(|stratum| &stratum.prules)
        .map(|id| &g.prules[id.0 as usize])
        .collect()
}

fn self_opaquing_grammar() -> pg_grammar::model::Grammar {
    pg_grammar::load(include_str!("self_opaquing_simultaneous.xml")).expect("loads")
}

#[test]
fn an_operation_that_does_not_fit_is_not_run_and_ends_the_build() {
    let opts = FomaOptions::default();
    let probe = Meter::default();
    probe.symbol("a");
    let symbol = probe.units();
    let meter = Meter::within(4 * symbol - 1);
    let (a, b) = (meter.symbol("a"), meter.symbol("b"));
    assert_eq!(meter.units(), 2 * symbol);
    let both = meter.union(&opts, a, b);
    assert_eq!(both.arccount, 0, "the union was not made");
    assert_eq!(
        meter.units(),
        2 * symbol,
        "an operation that did not run is not counted"
    );
    assert!(matches!(
        meter.check(0),
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    let c = meter.symbol("c");
    let more = meter.star(&opts, c);
    assert_eq!(more.arccount, 0);
    assert!(!meter.equivalent(&opts, &more, &more));
    assert_eq!(meter.units(), 2 * symbol);
    assert!(!meter.allows(0));
}

#[test]
fn an_operation_charged_over_the_per_operation_cap_is_refused_before_it_runs_and_says_so() {
    let opts = FomaOptions::default();
    let probe = Meter::default();
    probe.symbol("a");
    let symbol = probe.units();
    let meter = Meter::default().with_caps(symbol, u64::MAX);
    let (a, b) = (meter.symbol("a"), meter.symbol("b"));
    let both = meter.union(&opts, a, b);
    assert_eq!(both.arccount, 0, "the union was not made");
    assert!(meter.refused());
    let why = meter.stopped_by().expect("a reason");
    assert!(
        why.contains("per-operation cap") && why.contains("MB"),
        "{why}"
    );
    assert!(matches!(
        meter.check(0),
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
}

#[test]
fn a_net_over_the_arc_cap_ends_the_build_and_the_reason_names_its_size() {
    let opts = FomaOptions::default();
    let meter = Meter::default().with_caps(u64::MAX, 1);
    let (a, b) = (meter.symbol("a"), meter.symbol("b"));
    let both = meter.union(&opts, a, b);
    assert_eq!(both.arccount, 0, "the oversized net is dropped");
    assert!(meter.refused());
    let why = meter.stopped_by().expect("a reason");
    assert!(
        why.contains("arcs") && why.contains("cap of 1 arcs"),
        "{why}"
    );
}

#[test]
fn an_operation_that_fits_runs_and_counts_its_operands_and_result() {
    let opts = FomaOptions::default();
    let meter = Meter::default();
    let (a, b) = (meter.symbol("a"), meter.symbol("b"));
    let before = meter.units();
    let both = meter.union(&opts, a, b);
    assert!(both.arccount >= 2);
    assert!(meter.units() > before);
    assert!(meter.check(0).is_ok() && meter.allows(u64::MAX / 2));
}

#[test]
fn a_cascade_build_counts_its_operations_and_stops_when_refused() {
    let opts = FomaOptions::default();
    let g = self_opaquing_grammar();
    let prules = ordered_prules(&g);
    let counted = Meter::default();
    let whole = CascadeParts::build_within(&opts, &g, &prules, &counted).expect("parts");
    let spent = counted.units();
    assert!(!whole.rules.is_empty());
    assert!(
        spent
            > whole
                .rules
                .iter()
                .map(|part| part.net.arccount as u64)
                .sum::<u64>(),
        "the operations behind the rules are counted, not only the rules"
    );
    let plain = CascadeParts::build(&opts, &g, &prules).expect("parts");
    assert_eq!(plain.rules.len(), whole.rules.len());
    for (a, b) in plain.rules.iter().zip(&whole.rules) {
        assert_eq!(
            (a.net.statecount, a.net.arccount),
            (b.net.statecount, b.net.arccount)
        );
    }
    let tight = Meter::within(spent / 2);
    let partial = CascadeParts::build_within(&opts, &g, &prules, &tight).expect("parts");
    assert!(matches!(
        tight.check(0),
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    assert!(
        tight.units() < spent,
        "the build stopped before its last operation"
    );
    assert!(partial.rules.len() < whole.rules.len() || partial.spelling.arccount == 0);
    assert!(Meter::within(spent).check(0).is_ok());
}

#[test]
fn a_rule_is_charged_before_foma_parses_it_and_not_run_when_it_does_not_fit() {
    let opts = FomaOptions::default();
    let rule = "a -> b || c _ d";
    let plain = "[a | b | c]*";
    assert!(
        regex_units(rule) > 100 * regex_units(plain),
        "a replace rule costs far more than a union of the same length"
    );
    let meter = Meter::within(regex_units(rule) - 1);
    let net = meter
        .regex(&opts, rule)
        .expect("a refused parse returns the empty net");
    assert_eq!(net.arccount, 0);
    assert_eq!(meter.units(), 0, "a parse that did not run is not counted");
    assert!(meter.check(0).is_err());
    let fits = Meter::within(regex_units(rule) + 1000);
    let net = fits.regex(&opts, rule).expect("parses");
    assert!(net.arccount > 0);
    assert!(fits.units() >= regex_units(rule));
    assert!(fits.check(0).is_ok());
}

#[test]
fn a_self_opaquing_one_token_simultaneous_rule_builds_for_the_cascade() {
    let g = self_opaquing_grammar();
    let flagged = g.prules.iter().any(|p| match p {
        pg_grammar::model::PhonRuleDef::Rewrite(r) => r.subrules.iter().any(|s| s.self_opaquing),
        _ => false,
    });
    assert!(flagged, "the loader did not mark the subrule self-opaquing");
    let prules = ordered_prules(&g);
    let built = CascadeParts::build_within(&FomaOptions::default(), &g, &prules, &Meter::default());
    assert!(built.is_ok(), "{:?}", built.err());
}

#[test]
fn an_interrupt_refuses_the_next_operation_and_names_the_reason() {
    let opts = FomaOptions::default();
    let fired = std::sync::Arc::new(AtomicBool::new(false));
    let flag = std::sync::Arc::clone(&fired);
    let meter = Meter::default().with_interrupt(Interrupt::from_poll(move || {
        flag.load(Relaxed).then_some(InterruptReason::Deadline)
    }));
    let a = meter.symbol("a");
    assert!(meter.interrupted().is_none());
    assert!(meter.allows(1));
    fired.store(true, Relaxed);
    let star = meter.star(&opts, a);
    assert_eq!(star.arccount, 0, "the operation was not run");
    assert_eq!(meter.interrupted(), Some(InterruptReason::Deadline));
    assert!(meter.refused());
    assert!(meter.stopped_by().unwrap().contains("stopped"));
}
