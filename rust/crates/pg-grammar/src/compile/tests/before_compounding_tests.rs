//! A compound rule's before-compounding options reach the compiled rules (#905, divergence 143).
use super::*;

#[test]
fn a_snapshot_option_is_carried_onto_every_compiled_rule_of_either_rule_shape() {
    for (inflect, derive) in [(true, false), (false, true), (true, true)] {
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
            let (grammar, ..) = compile_recording_ok(&snapshot);
            let compiled: Vec<_> = grammar
                .mrules
                .iter()
                .filter_map(|r| match r {
                    crate::model::MorphRuleDef::Compounding(c)
                        if c.name.as_deref() == Some("Opt") =>
                    {
                        Some((c.inflect_before_compounding, c.derive_before_compounding))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(compiled.len(), if endo { 1 } else { 2 });
            assert!(
                compiled.iter().all(|&c| c == (inflect, derive)),
                "endo={endo}: {compiled:?}"
            );
        }
    }
}

#[test]
fn both_before_compounding_options_off_leave_every_output_unchanged() {
    let build = |entry: Option<pg_snapshot::CompoundRuleBeforeCompounding>| {
        let (mut snapshot, _f) = fixture();
        snapshot
            .morphology
            .compound_rules
            .push(endocentric_rule("cr-off", "Off"));
        if let Some(entry) = entry {
            snapshot
                .morphology
                .parser_parameters
                .compound_rule_before_compounding
                .push(entry);
        }
        snapshot
    };
    let plain = build(None);
    let explicit = build(Some(before_compounding_entry("cr-off", false, false)));
    // A default snapshot writes nothing for the new key, and the key takes part in the hash: the same snapshot with an option on hashes differently, so the off hash is not an artefact of the key being ignored.
    assert!(!plain.to_json().contains("compoundRuleBeforeCompounding"));
    let option_on = build(Some(before_compounding_entry("cr-off", true, false)));
    assert!(option_on
        .to_json()
        .contains("compoundRuleBeforeCompounding"));
    assert_ne!(plain.grammar_hash(), option_on.grammar_hash());
    // An entry with both options off compiles to the same grammar.
    let (grammar_plain, ..) = compile_recording_ok(&plain);
    let (grammar_explicit, ..) = compile_recording_ok(&explicit);
    assert_grammars_equal(&grammar_plain, &grammar_explicit);
    // The HC XML export of a snapshot without the key is unchanged by this work. The export refuses compound rules altogether (before this work too), so the check runs on the fixture without the rule and on the refusal the rule gives.
    let (bare, _f) = fixture();
    let xml = crate::export_hc_xml(&bare).expect("exports");
    assert!(!xml.contains("BeforeCompounding"));
    assert!(
        xml.contains("<HermitCrabInput"),
        "an export is an HC XML document: {xml}"
    );
    let refusal = crate::export_hc_xml(&plain).expect_err("compound rules are refused");
    assert_eq!(refusal.refusals.len(), 1, "{refusal}");
    assert_eq!(refusal.refusals[0].code, "compound_rules_unsupported");
}

fn before_compounding_entry(
    guid: &str,
    inflect: bool,
    derive: bool,
) -> pg_snapshot::CompoundRuleBeforeCompounding {
    pg_snapshot::CompoundRuleBeforeCompounding {
        compound_rule: guid.to_string(),
        inflect_before_compounding: inflect,
        derive_before_compounding: derive,
        require_affixed_non_head: false,
    }
}

#[test]
fn a_snapshot_that_sets_an_option_exports_without_it_as_hc_xml() {
    let (mut snapshot, _f) = fixture();
    snapshot
        .morphology
        .compound_rules
        .push(endocentric_rule("cr-exp", "Exp"));
    snapshot
        .morphology
        .parser_parameters
        .compound_rule_before_compounding
        .push(before_compounding_entry("cr-exp", true, false));
    let text = super::super::export_hc_xml(&snapshot)
        .expect_err("compound rules are refused for their own reason")
        .to_string();
    assert!(!text.contains("compoundRuleBeforeCompounding"), "{text}");
}
