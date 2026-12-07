//! Every FST entry point refuses, by rule and option name, a grammar whose compound rule lets its non-head carry affixes (PanGloss #905, docs/divergences/143): the FST proposes bare-root non-heads only, so answering would be silently wrong. Forms are invented.

use pg_foma::cascade_intersect::{build_cascade, check_all};
use pg_foma_runtime::cascade::BuildMeter;

const GRAMMAR: &str =
    include_str!("../../pg-parse/tests/data/compound-affixed-nonhead/grammar.xml");

fn with(attrs: &str) -> pg_grammar::model::Grammar {
    let xml = GRAMMAR.replace(
        r#"<CompoundingRule id="cr1""#,
        &format!(r#"<CompoundingRule id="cr1" {attrs}"#),
    );
    pg_grammar::load(&xml).expect("load")
}

const OPTIONS: [(&str, &str); 2] = [
    (
        "inflectBeforeCompounding",
        r#"inflectBeforeCompounding="true""#,
    ),
    (
        "deriveBeforeCompounding",
        r#"deriveBeforeCompounding="true""#,
    ),
];

#[test]
fn the_cascade_check_names_the_rule_and_the_option() {
    for (name, attrs) in OPTIONS {
        let refusals = check_all(&with(attrs), false);
        let first = refusals.first().expect("refused").text();
        assert!(
            first.starts_with("not modelled: before-compounding compound-rule option"),
            "{name}: {first}"
        );
        assert!(
            first.contains(name) && first.contains("NN"),
            "{name}: {first}"
        );
    }
    let off = check_all(&with(""), false);
    assert!(
        off.iter().all(|r| !r.text().contains("before-compounding")),
        "an unflagged rule is not refused for this construct"
    );
}

#[test]
fn building_the_cascade_is_refused() {
    for (name, attrs) in OPTIONS {
        let mut meter = BuildMeter::default_limits();
        let error = build_cascade(&with(attrs), false, &mut meter)
            .err()
            .unwrap_or_else(|| panic!("{name}: the cascade built"));
        assert!(error.text().contains(name), "{name}: {}", error.text());
    }
}

#[cfg(feature = "old-fst")]
#[test]
fn the_foma_analyzer_refuses_to_compile() {
    for (name, attrs) in OPTIONS {
        let error = pg_foma::analyzer::compile_proposer(&with(attrs))
            .err()
            .unwrap_or_else(|| panic!("{name}: the proposer compiled"));
        assert!(format!("{error:#}").contains(name), "{name}: {error:#}");
    }
}
