//! A compound rule that sets a before-compounding option loads with a warning until the engine honours it (#905, divergence 143).
use super::*;

#[test]
fn a_set_before_compounding_option_loads_with_a_warning_for_either_shape() {
    for (inflect, derive, own, other) in [
        (
            true,
            false,
            "inflectBeforeCompounding",
            "deriveBeforeCompounding",
        ),
        (
            false,
            true,
            "deriveBeforeCompounding",
            "inflectBeforeCompounding",
        ),
    ] {
        for endo in [true, false] {
            let (mut snapshot, f) = fixture();
            snapshot.morphology.compound_rules.push(if endo {
                endocentric_rule("cr-opt", "Opt")
            } else {
                CompoundRule::Exocentric {
                    guid: "cr-opt".to_string(),
                    name: "Opt".to_string(),
                    disabled: false,
                    left: CompoundConstituentRequirement::default(),
                    right: CompoundConstituentRequirement::default(),
                    to: CompoundOutcome {
                        part_of_speech: Some(f.noun_pos),
                        ..CompoundOutcome::default()
                    },
                }
            });
            snapshot
                .morphology
                .parser_parameters
                .compound_rule_before_compounding
                .push(before_compounding_entry("cr-opt", inflect, derive));
            let (grammar, warnings) = compile_grammar(&snapshot).expect("still loads");
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert_eq!(
                warnings[0].code,
                "grammar.compound-rule.before-compounding-not-honoured"
            );
            let text = warnings[0].message.clone();
            assert!(text.contains("Opt") && text.contains(own), "{text}");
            let (mut plain, _f) = fixture();
            plain.morphology.compound_rules = snapshot.morphology.compound_rules.clone();
            let (baseline, quiet) = compile_grammar(&plain).expect("compiles");
            assert_eq!(quiet.len(), 0, "{quiet:?}");
            assert_grammars_equal(&grammar, &baseline);
            assert!(!text.contains(other), "{text}");
            assert!(
                text.contains("#905") && text.contains("divergence 143"),
                "{text}"
            );
        }
    }
}
