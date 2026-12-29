//! `compute_self_opaquing` across the rule shapes C# `AnalysisRewriteRule` dispatches on, on an invented two-feature system.

use pg_featstruct::SymbolBits;

use super::*;
use crate::chardef::{CharDefKind, CharDefTable, RawCharDef, RawFeatureValue};
use crate::featsys::RawFeature;
use crate::model::{AlphaVar, NatClassId, SegmentedText, SimpleContext};
use crate::segment::segment;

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
        Inventory {
            phon: &phon,
            tables: std::slice::from_ref(&table),
            table: TableId(0),
            natural_classes: &classes(),
            spelling: SpellingFeature::NoFeaturesDeclared,
        },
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

const T: u32 = 0;
const K: u32 = 1;
const PLUS: u32 = 2;
/// `p` declares voicing; the other segments declare nothing.
const P: u32 = 3;

/// Classes 0 = {t}, 1 = {k}, 2 = {t, k}, 3 = {t, p}, 4 = every segment by features (no feature listed), 5 = an empty segment list.
fn segment_classes() -> Vec<NaturalClass> {
    let listed = |name: &str, members: &[u32]| NaturalClass {
        xml_id: name.to_string(),
        name: Some(name.to_string()),
        full_name: None,
        kind: NaturalClassKind::Segments(members.iter().map(|&m| CharDefId(m)).collect()),
    };
    vec![
        listed("T", &[T]),
        listed("K", &[K]),
        listed("TK", &[T, K]),
        listed("TP", &[T, P]),
        NaturalClass {
            xml_id: "any".to_string(),
            name: Some("any".to_string()),
            full_name: None,
            kind: NaturalClassKind::Feature(Vec::new()),
        },
        listed("none", &[]),
    ]
}

fn inventory_table(phon: &PhonFeatureSystem) -> CharDefTable {
    let definition = |rep: &str, kind: CharDefKind, voicing: Option<&str>| RawCharDef {
        xml_id: rep.to_string(),
        source_guid: None,
        kind,
        representations: vec![rep.to_string()],
        feature_values: voicing
            .into_iter()
            .map(|symbol| RawFeatureValue {
                feature_xml_id: "voi".to_string(),
                symbol_xml_ids: vec![symbol.to_string()],
            })
            .collect(),
    };
    let p_voicing = (!phon.is_empty()).then_some("voi-");
    CharDefTable::from_raw(
        "t".to_string(),
        None,
        vec![
            definition("t", CharDefKind::Segment, None),
            definition("k", CharDefKind::Segment, None),
            definition("+", CharDefKind::Boundary, None),
            definition("p", CharDefKind::Segment, p_voicing),
        ],
        phon,
    )
    .unwrap()
}

fn lit(cd: u32) -> PatternNode {
    PatternNode::CharDef(CharDefId(cd))
}

/// Whether `lhs -> output / left _` over the segment inventory is self-opaquing; `declared` says whether the grammar declares features.
fn opaque(
    spelling: SpellingFeature,
    declared: bool,
    output: PatternNode,
    left: PatternNode,
) -> bool {
    let features = if declared {
        vec![feature("cons"), feature("voi")]
    } else {
        Vec::new()
    };
    let phon = PhonFeatureSystem::from_raw(features).unwrap();
    let table = inventory_table(&phon);
    let side = |node| Pattern { nodes: vec![node] };
    compute_self_opaquing(
        Inventory {
            phon: &phon,
            tables: std::slice::from_ref(&table),
            table: TableId(0),
            natural_classes: &segment_classes(),
            spelling,
        },
        RewriteMode::Simultaneous,
        &side(lit(K)),
        &side(output),
        Some(&side(left)),
        None,
    )
}

/// The same question for a grammar that declares no features, where both loaders agree.
fn featureless(output: PatternNode, left: PatternNode) -> bool {
    let xml = opaque(
        SpellingFeature::NoFeaturesDeclared,
        false,
        output.clone(),
        left.clone(),
    );
    let fieldworks = opaque(SpellingFeature::FeaturelessSegments, false, output, left);
    assert_eq!(xml, fieldworks);
    xml
}

#[test]
fn segments_without_features_differ_by_their_spelling() {
    assert!(featureless(lit(T), lit(K)));
    assert!(!featureless(lit(T), lit(T)));
}

#[test]
fn a_segment_class_carries_every_members_spelling() {
    assert!(featureless(lit(T), ctx(1)), "t against {{k}}");
    assert!(
        !featureless(lit(T), ctx(0)),
        "a one-member class is its member"
    );
    assert!(!featureless(lit(T), ctx(2)), "t is one of {{t, k}}");
    assert!(featureless(ctx(0), lit(K)), "{{t}} against k");
    assert!(!featureless(ctx(2), lit(K)), "{{t, k}} shares k");
    assert!(featureless(ctx(0), ctx(1)));
}

#[test]
fn a_feature_class_and_an_empty_class_have_no_spelling() {
    assert!(!featureless(lit(T), ctx(4)));
    assert!(!featureless(ctx(4), lit(K)));
    assert!(!featureless(ctx(5), lit(K)));
    assert!(!featureless(lit(T), ctx(5)));
}

#[test]
fn a_boundary_is_not_a_segment_constraint() {
    for declared in [false, true] {
        let spelling = SpellingFeature::NoFeaturesDeclared;
        assert!(!opaque(spelling, declared, lit(T), lit(PLUS)));
        assert!(!opaque(spelling, declared, lit(PLUS), lit(K)));
    }
}

#[test]
fn a_context_inside_a_quantifier_or_a_segments_string_is_compared() {
    let repeated = PatternNode::Quantifier {
        min: 0,
        max: None,
        children: vec![lit(K)],
    };
    assert!(featureless(lit(T), repeated));
    let phon = PhonFeatureSystem::from_raw(Vec::new()).unwrap();
    let string = |text: &str| PatternNode::Segments {
        table: TableId(0),
        shape: SegmentedText {
            text: text.to_string(),
            shape: segment(&inventory_table(&phon), text).unwrap(),
        },
    };
    assert!(featureless(lit(T), string("t+k")));
    assert!(!featureless(lit(T), string("t+t")));
}

#[test]
fn a_grammar_that_declares_features_spells_no_segment_in_xml_and_each_featureless_one_in_fieldworks(
) {
    let xml = SpellingFeature::NoFeaturesDeclared;
    let fieldworks = SpellingFeature::FeaturelessSegments;
    // t and k declare nothing.
    assert!(!opaque(xml, true, lit(T), lit(K)));
    assert!(opaque(fieldworks, true, lit(T), lit(K)));
    // p declares voicing, so it has no spelling to differ by.
    assert!(!opaque(fieldworks, true, lit(T), lit(P)));
    assert!(!opaque(fieldworks, true, lit(P), lit(K)));
    // A class with one featured member has no spelling either.
    assert!(!opaque(fieldworks, true, ctx(3), lit(K)));
    assert!(!opaque(fieldworks, true, ctx(2), ctx(2)));
}

#[test]
fn alpha_variables_clash_only_with_a_variable_of_another_name_or_polarity() {
    let bound = |var: u16, plus: bool| {
        PatternNode::Context(SimpleContext {
            nat_class: NatClassId(4),
            vars: vec![AlphaVar {
                feature: VOI,
                var: VarId(var),
                plus,
            }],
        })
    };
    let xml = SpellingFeature::NoFeaturesDeclared;
    assert!(!opaque(xml, true, bound(0, true), bound(0, true)));
    assert!(opaque(xml, true, bound(0, true), bound(0, false)));
    assert!(opaque(xml, true, bound(0, true), bound(1, true)));
    // p's voicing is a fixed value, which a variable unifies with.
    assert!(!opaque(xml, true, bound(0, true), lit(P)));
    assert!(!opaque(xml, true, lit(P), bound(0, true)));
}
