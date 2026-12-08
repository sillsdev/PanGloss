//! Tests that compiling drops a natural class, rule node or allomorph naming a phoneme the grammar skipped.
use super::*;

/// HCLoader.cs `TryLoadNaturalClass` (2837-2870): a segment class whose member phoneme has no `m_charDefs` entry is not loaded at all; it keeps none of its other members.
fn snapshot_with_class_over_a_skipped_phoneme() -> Snapshot {
    let (mut snapshot, _) = fixture();
    snapshot
        .phonology
        .phonemes
        .push(phoneme("ph-k-duplicate", "k"));
    snapshot
        .phonology
        .natural_classes
        .push(SnapNaturalClass::Segments {
            guid: "nc-with-skipped".to_string(),
            name: "WithSkipped".to_string(),
            display_name: None,
            phonemes: vec![
                "ph-k".to_string(),
                "ph-k-duplicate".to_string(),
                "ph-k-duplicate".to_string(),
            ],
        });
    snapshot
        .phonology
        .natural_classes
        .push(SnapNaturalClass::Segments {
            guid: "nc-intact".to_string(),
            name: "Intact".to_string(),
            display_name: None,
            phonemes: vec!["ph-k".to_string()],
        });
    snapshot
}

fn rewrite_rule_over_class(guid: &str, class_guid: &str) -> PhonologicalRule {
    let context = || pg_snapshot::phonology::PhonContext::NaturalClass {
        natural_class: class_guid.to_string(),
        plus_variables: Vec::new(),
        minus_variables: Vec::new(),
    };
    PhonologicalRule::Rewrite(pg_snapshot::phonology::RewriteRule {
        guid: guid.to_string(),
        name: guid.to_string(),
        direction: RuleDirection::LeftToRight,
        structural_description: vec![context()],
        feature_constraint_variables: Vec::new(),
        right_hand_sides: vec![pg_snapshot::phonology::RewriteRhs {
            structural_change: vec![context()],
            ..pg_snapshot::phonology::RewriteRhs::default()
        }],
    })
}

#[test]
fn a_natural_class_with_a_skipped_phoneme_is_dropped_whole() {
    let snapshot = snapshot_with_class_over_a_skipped_phoneme();
    let output = compile_project_with(&snapshot, CompileOptions::default())
        .expect("a dropped class never fails the load");
    let ids: Vec<&str> = output
        .grammar
        .natural_classes
        .iter()
        .map(|c| c.xml_id.as_str())
        .collect();
    assert!(!ids.contains(&"nc-with-skipped"), "{ids:?}");
    assert!(ids.contains(&"nc-intact"), "{ids:?}");
}

#[test]
fn a_rule_naming_a_dropped_class_keeps_its_other_nodes_and_loses_only_that_node() {
    let mut snapshot = snapshot_with_class_over_a_skipped_phoneme();
    snapshot.phonology.rules.push(rewrite_rule_over_class(
        "prule-over-dropped",
        "nc-with-skipped",
    ));
    snapshot
        .phonology
        .rules
        .push(rewrite_rule_over_class("prule-over-intact", "nc-intact"));
    let output = compile_project_with(&snapshot, CompileOptions::default())
        .expect("a node lost to a dropped class never refuses the load");
    assert!(output.grammar.skipped_prules.is_empty());
    assert_eq!(output.grammar.prules.len(), 2);
    let crate::model::PhonRuleDef::Rewrite(rule) = &output.grammar.prules[0] else {
        panic!("rewrite rule expected");
    };
    assert_eq!(rule.xml_id, "prule-over-dropped");
    assert!(rule.lhs.nodes.is_empty());
    assert!(rule.subrules[0].rhs.nodes.is_empty());
}

#[test]
fn every_drop_gets_exactly_one_structured_warning() {
    let mut snapshot = snapshot_with_class_over_a_skipped_phoneme();
    snapshot.phonology.rules.push(rewrite_rule_over_class(
        "prule-over-dropped",
        "nc-with-skipped",
    ));
    let output = compile_project_with(&snapshot, CompileOptions::default()).unwrap();
    let count = |code: pg_snapshot::ImportWarningCode, guid: &str| {
        output
            .warnings
            .iter()
            .filter(|w| {
                w.code == code.wire() && w.subjects.iter().any(|s| s.guid.as_deref() == Some(guid))
            })
            .count()
    };
    use pg_snapshot::ImportWarningCode as C;
    assert_eq!(count(C::PhonemeNfdCollision, "ph-k-duplicate"), 1);
    assert_eq!(
        count(C::NatclassSegmentsMemberUnresolved, "nc-with-skipped"),
        1,
        "{:?}",
        output.warnings
    );
    // The class is named by the rule's input node and by its output node: two nodes, two published warnings.
    assert_eq!(
        count(C::RuleNodeDropped, "prule-over-dropped"),
        2,
        "{:?}",
        output.warnings
    );
    assert_eq!(count(C::RuleBuildFailed, "prule-over-dropped"), 0);
}

fn class_ctx(guid: &str) -> PhonContext {
    PhonContext::NaturalClass {
        natural_class: guid.to_string(),
        plus_variables: Vec::new(),
        minus_variables: Vec::new(),
    }
}

/// (b) HCLoader.cs 2363-2437, 2378-2396: a sequence survives while one member does, an iteration over a dropped member is dropped, a skipped boundary drops its node only.
#[test]
fn rewrite_node_drops_follow_sequence_iteration_and_boundary_rules() {
    let mut snapshot = snapshot_with_class_over_a_skipped_phoneme();
    snapshot
        .phonology
        .boundary_markers
        .push(boundary("bd-plus-duplicate", "+"));
    snapshot
        .phonology
        .rules
        .push(rewrite_rule_over_class("prule-shape", "nc-intact"));
    let PhonologicalRule::Rewrite(rule) = snapshot.phonology.rules.last_mut().unwrap() else {
        panic!("rewrite rule expected");
    };
    rule.structural_description = vec![PhonContext::Sequence {
        members: vec![class_ctx("nc-intact"), class_ctx("nc-with-skipped")],
    }];
    rule.right_hand_sides[0].structural_change = vec![PhonContext::Iteration {
        min: 0,
        max: -1,
        member: Box::new(class_ctx("nc-with-skipped")),
    }];
    rule.right_hand_sides[0].right_context = Some(PhonContext::Boundary {
        marker: "bd-plus-duplicate".to_string(),
    });
    let output = compile_project_with(&snapshot, CompileOptions::default()).unwrap();
    let crate::model::PhonRuleDef::Rewrite(rule) = &output.grammar.prules[0] else {
        panic!("rewrite rule expected");
    };
    assert_eq!(
        rule.lhs.nodes.len(),
        1,
        "a sequence keeps its surviving member"
    );
    assert!(
        rule.subrules[0].rhs.nodes.is_empty(),
        "the iteration is dropped"
    );
    assert!(rule.subrules[0]
        .right_env
        .as_ref()
        .unwrap()
        .nodes
        .is_empty());
    let dropped = output
        .warnings
        .iter()
        .filter(|w| {
            w.code == pg_snapshot::ImportWarningCode::RuleNodeDropped.wire()
                && w.subjects
                    .iter()
                    .any(|s| s.guid.as_deref() == Some("prule-shape"))
        })
        .count();
    assert_eq!(dropped, 3, "{:?}", output.warnings);
}

/// (c) A metathesis rule that loses a switch node is dropped whole with a warning (machine #665).
#[test]
fn a_metathesis_rule_losing_a_switch_node_is_dropped_whole() {
    let mut snapshot = snapshot_with_class_over_a_skipped_phoneme();
    snapshot.phonology.rules.push(PhonologicalRule::Metathesis(
        pg_snapshot::phonology::MetathesisRule {
            guid: "prule-meta".to_string(),
            name: "meta".to_string(),
            direction: RuleDirection::LeftToRight,
            structural_description: vec![class_ctx("nc-intact"), class_ctx("nc-with-skipped")],
            left_switch_index: 0,
            right_switch_index: 1,
        },
    ));
    let output = compile_project_with(&snapshot, CompileOptions::default())
        .expect("a rule lost to a dropped class never refuses the load");
    assert!(output.grammar.prules.is_empty());
    assert_eq!(output.grammar.skipped_prules[0].guid, "prule-meta");
    assert!(output.warnings.iter().any(|w| {
        w.code == pg_snapshot::ImportWarningCode::RuleBuildFailed.wire()
            && w.subjects
                .iter()
                .any(|s| s.guid.as_deref() == Some("prule-meta"))
    }));
    let about_rule = |code: pg_snapshot::ImportWarningCode| {
        output
            .warnings
            .iter()
            .filter(|w| {
                w.code == code.wire()
                    && w.subjects
                        .iter()
                        .any(|s| s.guid.as_deref() == Some("prule-meta"))
            })
            .count()
    };
    assert_eq!(
        about_rule(pg_snapshot::ImportWarningCode::RuleBuildFailed),
        1
    );
    assert_eq!(
        about_rule(pg_snapshot::ImportWarningCode::RuleNodeDropped),
        0,
        "a dropped rule is warned about once, not once more per lost node"
    );
}

/// (d1) HCLoader.cs 1234-1320: an environment naming a dropped class is dropped whole; the allomorph gets a blank environment.
#[test]
fn an_environment_naming_a_dropped_class_is_dropped_whole() {
    let mut snapshot = snapshot_with_class_over_a_skipped_phoneme();
    snapshot
        .phonology
        .environments
        .push(pg_snapshot::phonology::Environment {
            guid: "env-dropped".into(),
            name: String::new(),
            representation: "/ _ [WithSkipped]".into(),
        });
    snapshot.lexicon.entries[1].allomorphs[0].environments = vec!["env-dropped".into()];
    let out = compile_project_with(&snapshot, CompileOptions::default())
        .expect("a dropped environment never refuses the load");
    assert!(out
        .issues
        .iter()
        .any(|i| i.code == pg_snapshot::ImportWarningCode::EnvironmentInvalid && !i.fatal));
    let affix = out
        .grammar
        .mrules
        .iter()
        .find_map(|rule| match rule {
            MorphRuleDef::AffixProcess(definition) => Some(definition),
            _ => None,
        })
        .unwrap();
    assert!(affix.allomorphs.iter().all(|a| a.environments.is_empty()));
}

/// (d2) HCLoader.cs 1397-1409, 1153: an affix-process input node naming a dropped class drops the allomorph.
#[test]
fn an_affix_process_input_naming_a_dropped_class_drops_the_allomorph() {
    let mut snapshot = snapshot_with_class_over_a_skipped_phoneme();
    snapshot.lexicon.entries[1].allomorphs[0].process = Some(AffixProcess {
        input: vec![PhonContext::Variable, class_ctx("nc-with-skipped")],
        output: vec![
            RuleMapping::CopyFromInput { part: 1 },
            RuleMapping::CopyFromInput { part: 2 },
        ],
    });
    let out = compile_project_with(&snapshot, CompileOptions::default())
        .expect("a dropped allomorph never refuses the load");
    assert!(
        out.issues
            .iter()
            .any(|i| i.source.as_ref().is_some_and(|s| s.id == "allo-suffix") && !i.fatal),
        "{:?}",
        out.issues
    );
}

/// (d3) HCLoader.cs 1419-1424, 1460-1465: an output step naming a dropped class drops the allomorph.
#[test]
fn an_affix_process_output_naming_a_dropped_class_drops_the_allomorph() {
    let mut snapshot = snapshot_with_class_over_a_skipped_phoneme();
    snapshot.lexicon.entries[1].allomorphs[0].process = Some(AffixProcess {
        input: vec![PhonContext::Variable],
        output: vec![
            RuleMapping::CopyFromInput { part: 1 },
            RuleMapping::InsertNaturalClass {
                natural_class: "nc-with-skipped".to_string(),
            },
        ],
    });
    let out = compile_project_with(&snapshot, CompileOptions::default())
        .expect("a dropped allomorph never refuses the load");
    assert!(out
        .issues
        .iter()
        .any(|i| i.source.as_ref().is_some_and(|s| s.id == "allo-suffix") && !i.fatal));
}

/// HCLoader.cs 2744-2756, 2415-2421: a phoneme with no representation has no `m_charDefs` entry, so a rule naming it loses only that node, whatever the cause; the load never refuses.
#[test]
fn a_rule_naming_a_phoneme_with_no_representation_loses_only_that_node() {
    let (mut snapshot, _) = fixture();
    snapshot.phonology.phonemes.push(Phoneme {
        guid: "ph-blank".to_string(),
        name: "blank".to_string(),
        representations: Vec::new(),
        features: None,
        basic_ipa_symbol: None,
    });
    snapshot
        .phonology
        .natural_classes
        .push(SnapNaturalClass::Segments {
            guid: "nc-blank".to_string(),
            name: "Blank".to_string(),
            display_name: None,
            phonemes: vec!["ph-k".to_string(), "ph-blank".to_string()],
        });
    snapshot
        .phonology
        .rules
        .push(rewrite_rule_over_class("prule-blank-class", "nc-blank"));
    snapshot
        .phonology
        .rules
        .push(rewrite_rule_over_class("prule-blank-phoneme", "nc-blank"));
    let PhonologicalRule::Rewrite(rule) = snapshot.phonology.rules.last_mut().unwrap() else {
        panic!("rewrite rule expected");
    };
    rule.structural_description = vec![PhonContext::Sequence {
        members: vec![
            PhonContext::Segment {
                phoneme: "ph-blank".to_string(),
            },
            PhonContext::Segment {
                phoneme: "ph-k".to_string(),
            },
        ],
    }];
    let output = compile_project_with(&snapshot, CompileOptions::default())
        .expect("a phoneme with no representation never refuses the load");
    assert_eq!(output.grammar.prules.len(), 2);
    let crate::model::PhonRuleDef::Rewrite(rule) = &output.grammar.prules[1] else {
        panic!("rewrite rule expected");
    };
    assert_eq!(rule.lhs.nodes.len(), 1, "the other member survives");
}
