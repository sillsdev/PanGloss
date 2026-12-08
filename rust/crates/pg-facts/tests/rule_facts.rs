use pg_snapshot::phonology::{
    PhonContext, PhonologicalRule, RewriteRhs, RewriteRule, RuleDirection,
};
use pg_snapshot::Snapshot;

mod common;
use common::base::*;
use common::environment::*;
use common::gate::*;

fn rewrite_snapshot() -> Snapshot {
    let mut source = snapshot();
    source.phonology.rules = vec![PhonologicalRule::Rewrite(RewriteRule {
        guid: RULE_REWRITE.into(),
        name: "k to m before V".into(),
        direction: RuleDirection::LeftToRight,
        structural_description: vec![PhonContext::Segment {
            phoneme: PHONEME_K.into(),
        }],
        feature_constraint_variables: Vec::new(),
        right_hand_sides: vec![RewriteRhs {
            structural_change: vec![PhonContext::Segment {
                phoneme: PHONEME_M.into(),
            }],
            left_context: Some(PhonContext::Segment {
                phoneme: PHONEME_K.into(),
            }),
            right_context: Some(PhonContext::Boundary {
                marker: BOUNDARY_PLUS.into(),
            }),
            required_parts_of_speech: Vec::new(),
            required_rule_features: Vec::new(),
            excluded_rule_features: Vec::new(),
        }],
    })];
    source
}

#[test]
fn rewrite_rhs_links_its_change_and_context_roots() {
    let db = publish_gates(&rewrite_snapshot(), "rewrite-roots.sqlite");
    let roots: (Option<i64>, Option<i64>, Option<i64>) = db
        .query_row(
            "SELECT change_root_id, left_context_root_id, right_context_root_id FROM rewrite_rhs WHERE rule_guid = ?1 AND ordinal = 0",
            [RULE_REWRITE],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    let role_of = |root: Option<i64>| -> Option<(String, String, String, i64)> {
        root.map(|id| {
            db.query_row(
                "SELECT owner_kind, owner_guid, role, ordinal FROM pattern_root WHERE root_id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap()
        })
    };
    let owner = |role: &str| {
        Some((
            "phonologicalRule".to_string(),
            RULE_REWRITE.to_string(),
            role.to_string(),
            0,
        ))
    };
    assert_eq!(
        (role_of(roots.0), role_of(roots.1), role_of(roots.2)),
        (
            owner("rewrite_sc"),
            owner("rewrite_left_context"),
            owner("rewrite_right_context")
        )
    );
}

#[test]
fn phonological_rules_have_names() {
    let db = publish_gates(&rewrite_snapshot(), "rule-names.sqlite");
    let name: String = db
        .query_row(
            "SELECT name FROM phonological_rule WHERE guid = ?1",
            [RULE_REWRITE],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(name, "k to m before V");
}
