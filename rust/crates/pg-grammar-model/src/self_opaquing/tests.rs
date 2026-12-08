//! `compute_self_opaquing` across the rule shapes C# `AnalysisRewriteRule` dispatches on, on an invented two-feature system.

use pg_featstruct::SymbolBits;

use super::*;
use crate::chardef::CharDefTable;
use crate::featsys::RawFeature;
use crate::model::{NatClassId, SimpleContext};

const CONS: FlatIndex = FlatIndex(0);
const VOI: FlatIndex = FlatIndex(1);

fn feature(id: &str) -> RawFeature {
    RawFeature {
        xml_id: id.to_string(),
        name: id.to_string(),
        symbols: vec![
            (format!("{id}+"), "+".to_string()),
            (format!("{id}-"), "-".to_string()),
        ],
        default_symbol: None,
    }
}

/// Natural classes 0 = [+cons], 1 = [+voi], 2 = [-voi].
fn classes() -> Vec<NaturalClass> {
    let class = |name: &str, f: FlatIndex, bit: u32| NaturalClass {
        xml_id: name.to_string(),
        name: Some(name.to_string()),
        full_name: None,
        kind: NaturalClassKind::Feature(vec![(f, SymbolBits::single(bit))]),
    };
    vec![
        class("stop", CONS, 0),
        class("voiced", VOI, 0),
        class("voiceless", VOI, 1),
    ]
}

fn ctx(class: u32) -> PatternNode {
    PatternNode::Context(SimpleContext {
        nat_class: NatClassId(class),
        vars: Vec::new(),
    })
}

fn pattern(classes: &[u32]) -> Pattern {
    Pattern {
        nodes: classes.iter().map(|&c| ctx(c)).collect(),
    }
}

/// Runs the computation for `lhs -> rhs / left _ right`, each side a list of class ids.
fn run(
    mode: RewriteMode,
    lhs: &[u32],
    rhs: &[u32],
    left: Option<&[u32]>,
    right: Option<&[u32]>,
) -> bool {
    let phon = PhonFeatureSystem::from_raw(vec![feature("cons"), feature("voi")]).unwrap();
    let table = CharDefTable::from_raw("t".to_string(), None, Vec::new(), &phon).unwrap();
    compute_self_opaquing(
        &phon,
        &table,
        &classes(),
        mode,
        &pattern(lhs),
        &pattern(rhs),
        left.map(pattern).as_ref(),
        right.map(pattern).as_ref(),
    )
}

#[test]
fn a_simultaneous_feature_change_whose_environment_contradicts_its_output_is_self_opaquing() {
    // stop -> voiced / _ voiceless: the output [+voi] cannot unify with the [-voi] right environment.
    assert!(run(RewriteMode::Simultaneous, &[0], &[1], None, Some(&[2])));
    // The same contradiction on the left environment.
    assert!(run(RewriteMode::Simultaneous, &[0], &[1], Some(&[2]), None));
}

#[test]
fn a_simultaneous_feature_change_whose_environment_agrees_with_its_output_is_not() {
    // stop -> voiced / _ voiced
    assert!(!run(
        RewriteMode::Simultaneous,
        &[0],
        &[1],
        None,
        Some(&[1])
    ));
    // Unrelated feature in the environment: no pinned feature in common, so unifiable.
    assert!(!run(
        RewriteMode::Simultaneous,
        &[0],
        &[1],
        None,
        Some(&[0])
    ));
    // No environment at all is vacuously unifiable.
    assert!(!run(RewriteMode::Simultaneous, &[0], &[1], None, None));
}

#[test]
fn an_iterative_rule_is_never_self_opaquing() {
    assert!(!run(RewriteMode::Iterative, &[0], &[1], None, Some(&[2])));
    assert!(!run(RewriteMode::Iterative, &[], &[1], None, None));
}

#[test]
fn a_simultaneous_epenthesis_is_unconditionally_self_opaquing() {
    assert!(run(RewriteMode::Simultaneous, &[], &[1], None, None));
}

#[test]
fn a_simultaneous_rule_that_changes_the_segment_count_is_not() {
    assert!(!run(
        RewriteMode::Simultaneous,
        &[0, 0],
        &[1],
        None,
        Some(&[2])
    ));
    assert!(!run(RewriteMode::Simultaneous, &[0], &[], None, Some(&[2])));
}

#[test]
fn a_simultaneous_rule_with_empty_sides_is_a_feature_rule_not_an_epenthesis() {
    // C# AnalysisRewriteRule.cs:47 takes the equal-count branch for 0 == 0; with no rhs constraint nothing is self-opaquing.
    assert!(!run(RewriteMode::Simultaneous, &[], &[], None, Some(&[2])));
}
