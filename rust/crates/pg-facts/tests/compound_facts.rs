use pg_snapshot::feature::FeatureStructure;
use pg_snapshot::morphology::{
    CompoundConstituentRequirement, CompoundOutcome, CompoundRule, CompoundRuleMaxApplications,
};
use pg_snapshot::Snapshot;

mod common;
use common::base::*;
use common::gate::*;
use common::rules::*;

type CompoundRuleRow = (String, String, String, i64, Option<i64>, Option<i64>);

type CompoundSideRow = (String, String, Option<String>, Option<String>);

#[test]
fn compound_rules_publish_sides_and_head() {
    let mut source = snapshot();
    source.morphology.compound_rules = vec![
        CompoundRule::Endocentric {
            guid: COMPOUND_ENDO.into(),
            name: "Endo rule".into(),
            disabled: false,
            head_last: true,
            left: CompoundConstituentRequirement {
                part_of_speech: Some(POS.into()),
                exception_features: vec![COMPOUND_EXCEPTION.into()],
                features: None,
            },
            right: CompoundConstituentRequirement {
                part_of_speech: Some(POS_VERB.into()),
                exception_features: Vec::new(),
                features: None,
            },
            overriding: CompoundOutcome {
                part_of_speech: Some(POS_VERB.into()),
                inflection_class: Some(INFL_CLASS.into()),
            },
        },
        CompoundRule::Exocentric {
            guid: COMPOUND_EXO.into(),
            name: "Exo rule".into(),
            disabled: true,
            left: Default::default(),
            right: Default::default(),
            to: CompoundOutcome {
                part_of_speech: Some(POS.into()),
                inflection_class: None,
            },
        },
    ];
    source
        .morphology
        .parser_parameters
        .compound_rule_max_applications = vec![CompoundRuleMaxApplications {
        compound_rule: COMPOUND_ENDO.into(),
        max_applications: 3,
    }];
    let db = publish_gates(&source, "compound-rules.sqlite");
    let rules: Vec<CompoundRuleRow> = db
        .prepare("SELECT guid, kind, name, disabled, head_last, max_applications FROM compound_rule ORDER BY guid")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rules,
        vec![
            (
                COMPOUND_ENDO.into(),
                "endocentric".into(),
                "Endo rule".into(),
                0,
                Some(1),
                Some(3)
            ),
            (
                COMPOUND_EXO.into(),
                "exocentric".into(),
                "Exo rule".into(),
                1,
                None,
                None
            ),
        ]
    );
    let sides: Vec<CompoundSideRow> = db
        .prepare("SELECT rule_guid, side, category_guid, inflection_class_guid FROM compound_rule_side ORDER BY rule_guid, side")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let endo = |side: &str, category: Option<&str>, class: Option<&str>| {
        (
            COMPOUND_ENDO.to_string(),
            side.to_string(),
            category.map(str::to_owned),
            class.map(str::to_owned),
        )
    };
    let exo = |side: &str, category: Option<&str>| {
        (
            COMPOUND_EXO.to_string(),
            side.to_string(),
            category.map(str::to_owned),
            None,
        )
    };
    assert_eq!(
        sides,
        vec![
            endo("left", Some(POS), None),
            endo("outcome", Some(POS_VERB), Some(INFL_CLASS)),
            endo("right", Some(POS_VERB), None),
            exo("left", None),
            exo("outcome", Some(POS)),
            exo("right", None),
        ]
    );
    let exceptions: Vec<(String, String, i64, String)> = db
        .prepare("SELECT rule_guid, side, ordinal, target_guid FROM compound_rule_exception_feature ORDER BY rule_guid, side, ordinal")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        exceptions,
        vec![(
            COMPOUND_ENDO.into(),
            "left".into(),
            0,
            COMPOUND_EXCEPTION.into()
        )]
    );
}

/// A compound rule's member features are references like any other (#969): the non-head's stated form applies, a head's or an exocentric side's is ignored (HCLoader.cs:1891-2035).
#[test]
fn member_features_are_published_as_references_with_their_effect() {
    let db = publish_gates(
        &member_feature_snapshot(),
        "compound-member-references.sqlite",
    );
    let references: Vec<(String, String, String, String, String)> = db
        .prepare("SELECT referrer_guid, role, target_kind, target_guid, parser_effect FROM statement_reference WHERE referrer_kind = 'compoundRule' AND role IN ('left_required_features', 'right_required_features') ORDER BY referrer_guid, role, target_kind")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let row = |rule: &str, role: &str, kind: &str, target: &str, effect: &str| {
        (
            rule.to_string(),
            role.to_string(),
            kind.to_string(),
            target.to_string(),
            effect.to_string(),
        )
    };
    assert_eq!(
        references,
        vec![
            row(
                COMPOUND_ENDO,
                "left_required_features",
                "feature",
                MS_NUMBER,
                "applied"
            ),
            row(
                COMPOUND_ENDO,
                "left_required_features",
                "featureValue",
                MS_PLURAL,
                "applied"
            ),
            row(
                COMPOUND_ENDO,
                "right_required_features",
                "feature",
                MS_NUMBER,
                "ignored"
            ),
            row(
                COMPOUND_ENDO,
                "right_required_features",
                "featureValue",
                MS_PLURAL,
                "ignored"
            ),
            row(
                COMPOUND_EXO,
                "left_required_features",
                "feature",
                MS_NUMBER,
                "ignored"
            ),
            row(
                COMPOUND_EXO,
                "left_required_features",
                "featureValue",
                MS_PLURAL,
                "ignored"
            ),
        ]
    );
}

#[test]
fn member_features_are_published_as_structures_owned_by_the_rule() {
    let db = publish_gates(
        &member_feature_snapshot(),
        "compound-member-structures.sqlite",
    );
    let structures: Vec<(String, String)> = db
        .prepare("SELECT owner_guid, role FROM feature_structure WHERE owner_kind = 'compoundRule' ORDER BY owner_guid, role")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        structures,
        vec![
            (COMPOUND_ENDO.into(), "left_features".into()),
            (COMPOUND_ENDO.into(), "right_features".into()),
            (COMPOUND_EXO.into(), "left_features".into()),
        ]
    );
}

/// An endocentric rule (head last) and an exocentric one, each stating a plural for its left member.
fn member_feature_snapshot() -> Snapshot {
    let side = |features: Option<FeatureStructure>| CompoundConstituentRequirement {
        part_of_speech: Some(POS.into()),
        exception_features: Vec::new(),
        features,
    };
    let mut source = gate_snapshot();
    source.morphology.compound_rules = vec![
        CompoundRule::Endocentric {
            guid: COMPOUND_ENDO.into(),
            name: "Endo rule".into(),
            disabled: false,
            head_last: true,
            left: side(Some(plural_number())),
            right: side(Some(plural_number())),
            overriding: CompoundOutcome::default(),
        },
        CompoundRule::Exocentric {
            guid: COMPOUND_EXO.into(),
            name: "Exo rule".into(),
            disabled: false,
            left: side(Some(plural_number())),
            right: side(None),
            to: CompoundOutcome::default(),
        },
    ];
    source
}
