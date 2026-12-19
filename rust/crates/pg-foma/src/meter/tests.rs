//! Meter budgets and the cascade build they bound.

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
    probe.symbol("a").expect("fits");
    let symbol = probe.units();
    let meter = Meter::within(4 * symbol - 1);
    let (a, b) = (
        meter.symbol("a").expect("fits"),
        meter.symbol("b").expect("fits"),
    );
    assert_eq!(meter.units(), 2 * symbol);
    let both = meter.union(&opts, a, b);
    assert!(
        matches!(both, Err(AdmissionRefusal::ConstructionBudget { .. })),
        "a refused union returns Err immediately instead of an empty net"
    );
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
    assert!(matches!(
        c,
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    let probe_c = probe.symbol("c").expect("fits");
    assert!(matches!(
        meter.star(&opts, probe_c.clone()),
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    assert!(matches!(
        meter.equivalent(&opts, &probe_c, &probe_c),
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    assert_eq!(meter.units(), 2 * symbol);
    assert!(!meter.allows(0));
}

#[test]
fn an_operation_whose_output_passes_the_budget_returns_err_immediately_and_charges_output() {
    let opts = FomaOptions::default();
    let probe = Meter::default();
    let a = probe.symbol("a").expect("fits");
    let symbol = probe.units();
    let budget = 4 * symbol;
    let meter = Meter::within(budget);
    let (ma, mb) = (
        meter.symbol("a").expect("fits"),
        meter.symbol("b").expect("fits"),
    );
    assert_eq!(meter.units(), 2 * symbol);
    // Input charge (2 * symbol) fits within 4 * symbol; the output union pushes past the budget.
    let result = meter.union(&opts, ma, mb);
    match result {
        Err(AdmissionRefusal::ConstructionBudget { spent, budget: b }) => {
            assert_eq!(b, budget);
            assert!(spent > budget, "output growth charged: {spent} of {budget}");
            assert_eq!(meter.units(), spent);
        }
        other => panic!("expected ConstructionBudget from output growth, got {other:?}"),
    }
    assert!(meter.refused());
    assert!(
        meter.stopped_by().is_some(),
        "output-growth refusal records a reason"
    );
    assert!(matches!(
        meter.star(&opts, a),
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
}

#[test]
fn an_operation_charged_over_the_per_operation_cap_is_refused_before_it_runs_and_says_so() {
    let opts = FomaOptions::default();
    let probe = Meter::default();
    probe.symbol("a").expect("fits");
    let symbol = probe.units();
    let meter = Meter::default().with_caps(symbol, u64::MAX);
    let (a, b) = (
        meter.symbol("a").expect("fits"),
        meter.symbol("b").expect("fits"),
    );
    let both = meter.union(&opts, a, b);
    assert!(
        matches!(both, Err(AdmissionRefusal::ConstructionBudget { .. })),
        "the union was not made"
    );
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
    let (a, b) = (
        meter.symbol("a").expect("fits"),
        meter.symbol("b").expect("fits"),
    );
    let both = meter.union(&opts, a, b);
    assert!(
        matches!(both, Err(AdmissionRefusal::ConstructionBudget { .. })),
        "the oversized net is refused immediately"
    );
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
    let (a, b) = (
        meter.symbol("a").expect("fits"),
        meter.symbol("b").expect("fits"),
    );
    let before = meter.units();
    let both = meter.union(&opts, a, b).expect("fits");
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
    let partial = CascadeParts::build_within(&opts, &g, &prules, &tight);
    assert!(matches!(
        partial,
        Err(PhonologyLoweringError::BudgetRefused { .. })
    ));
    assert!(matches!(
        tight.check(0),
        Err(AdmissionRefusal::ConstructionBudget { .. })
    ));
    assert!(
        tight.units() < spent,
        "the build stopped before its last operation"
    );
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
    let net = meter.regex(&opts, rule);
    assert!(
        matches!(net, Err(AdmissionRefusal::ConstructionBudget { .. })),
        "a refused parse returns Err immediately"
    );
    assert_eq!(meter.units(), 0, "a parse that did not run is not counted");
    assert!(meter.check(0).is_err());
    let fits = Meter::within(regex_units(rule) + 1000);
    let net = fits
        .regex(&opts, rule)
        .expect("not refused")
        .expect("parses");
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
    let a = meter.symbol("a").expect("fits");
    assert!(meter.interrupted().is_none());
    assert!(meter.allows(1));
    fired.store(true, Relaxed);
    let star = meter.star(&opts, a);
    assert!(
        matches!(star, Err(AdmissionRefusal::ConstructionBudget { .. })),
        "the operation was not run"
    );
    assert_eq!(meter.interrupted(), Some(InterruptReason::Deadline));
    assert!(meter.refused());
    assert!(meter.stopped_by().unwrap().contains("stopped"));
}
