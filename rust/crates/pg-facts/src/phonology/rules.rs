//! Phonological rules and their strata, and what a rule feature targets.

use std::collections::BTreeMap;

use pg_grammar::model::PhonRuleDef;
use pg_snapshot::phonology::{PhonologicalRule, RuleDirection};
use pg_snapshot::Snapshot;
use rusqlite::{params, Transaction};

use super::guids::phonological_rule_guid;
use super::inventory::canonical_key;
use crate::morphology::checked_guid;
use crate::FactsError;

pub(super) fn insert_phonological_rules(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
    grammar: Option<&pg_grammar::model::Grammar>,
) -> Result<(), FactsError> {
    let strata = grammar.map(effective_strata).unwrap_or_default();
    if let Some(grammar) = grammar {
        for (stratum_ordinal, stratum) in grammar.strata.iter().enumerate() {
            let key = stratum_key(stratum_ordinal);
            crate::sql::execute(
                tx,
                "INSERT INTO stratum(stratum_key, ordinal, name, table_key) VALUES (?1, ?2, ?3, ?4)",
                params![key, stratum_ordinal as i64, stratum.name, format!("table#{}", stratum.table.0)],
            )?;
        }
    }
    for (ordinal, rule) in snapshot.phonology.rules.iter().enumerate() {
        let guid = checked_guid(phonological_rule_guid(rule), "phonology.rule.guid")?;
        let (kind, direction) = match rule {
            PhonologicalRule::Rewrite(rule) => ("rewrite", direction(rule.direction)),
            PhonologicalRule::Metathesis(rule) => ("metathesis", direction(rule.direction)),
        };
        let stratum = strata.get(&guid);
        let name = match rule {
            PhonologicalRule::Rewrite(rule) => &rule.name,
            PhonologicalRule::Metathesis(rule) => &rule.name,
        };
        crate::sql::execute(
            tx,
            "INSERT INTO phonological_rule(guid, name, kind, direction, order_index, effective_stratum_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![guid, name, kind, direction, ordinal as i64, stratum],
        )?;
        if let PhonologicalRule::Rewrite(rewrite) = rule {
            for (variable_ordinal, feature_constraint_guid) in
                rewrite.feature_constraint_variables.iter().enumerate()
            {
                crate::sql::execute(
                    tx,
                    "INSERT INTO phonological_rule_variable(rule_guid, ordinal, feature_constraint_guid) VALUES (?1, ?2, ?3)",
                    params![guid, variable_ordinal as i64, feature_constraint_guid],
                )?;
            }
            for (rhs_ordinal, rhs) in rewrite.right_hand_sides.iter().enumerate() {
                crate::sql::execute(
                    tx,
                    "INSERT INTO rewrite_rhs(rule_guid, ordinal) VALUES (?1, ?2)",
                    params![guid, rhs_ordinal as i64],
                )?;
                for (pos_ordinal, pos_guid) in rhs.required_parts_of_speech.iter().enumerate() {
                    crate::sql::execute(
                        tx,
                        "INSERT INTO rewrite_rhs_pos(rule_guid, rhs_ordinal, ordinal, category_guid) VALUES (?1, ?2, ?3, ?4)",
                        params![guid, rhs_ordinal as i64, pos_ordinal as i64, pos_guid],
                    )?;
                }
                for (polarity, targets) in [
                    ("required", &rhs.required_rule_features),
                    ("excluded", &rhs.excluded_rule_features),
                ] {
                    for (target_ordinal, target_guid) in targets.iter().enumerate() {
                        crate::sql::execute(
                            tx,
                            "INSERT INTO rewrite_rhs_rule_feature(rule_guid, rhs_ordinal, polarity, ordinal, target_guid, target_kind) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![
                                guid,
                                rhs_ordinal as i64,
                                polarity,
                                target_ordinal as i64,
                                target_guid,
                                rule_feature_target_kind(snapshot, target_guid)
                            ],
                        )?;
                    }
                }
            }
        }
    }
    if let Some(grammar) = grammar {
        for (stratum_ordinal, stratum) in grammar.strata.iter().enumerate() {
            let key = stratum_key(stratum_ordinal);
            for (rule_ordinal, id) in stratum.prules.iter().enumerate() {
                let Some(PhonRuleDef::Rewrite(compiled)) = grammar.prules.get(id.0 as usize) else {
                    continue;
                };
                crate::sql::execute(
                    tx,
                    "INSERT INTO rule_stratum(rule_guid, stratum_key, ordinal) VALUES (?1, ?2, ?3)",
                    params![canonical_key(&compiled.xml_id), key, rule_ordinal as i64],
                )?;
            }
        }
    }
    Ok(())
}

fn effective_strata(grammar: &pg_grammar::model::Grammar) -> BTreeMap<String, String> {
    let mut strata = BTreeMap::new();
    for (stratum_ordinal, stratum) in grammar.strata.iter().enumerate() {
        let key = stratum_key(stratum_ordinal);
        for id in &stratum.prules {
            if let Some(PhonRuleDef::Rewrite(rule)) = grammar.prules.get(id.0 as usize) {
                strata.insert(canonical_key(&rule.xml_id), key.clone());
            }
        }
    }
    strata
}

fn stratum_key(ordinal: usize) -> String {
    format!("stratum#{ordinal}")
}

pub(crate) fn rule_feature_target_kind(snapshot: &Snapshot, target_guid: &str) -> &'static str {
    if has_inflection_class(&snapshot.morphology.parts_of_speech, target_guid) {
        return "inflectionClass";
    }
    if snapshot
        .morphology
        .exception_features
        .iter()
        .any(|feature| feature.guid == target_guid)
    {
        return "exceptionFeature";
    }
    if snapshot
        .feature_systems
        .phonological
        .closed_features
        .iter()
        .flat_map(|feature| &feature.values)
        .chain(
            snapshot
                .feature_systems
                .morphosyntactic
                .closed_features
                .iter()
                .flat_map(|feature| &feature.values),
        )
        .any(|value| value.guid == target_guid)
    {
        return "featureValue";
    }
    "unresolved"
}

fn has_inflection_class(
    categories: &[pg_snapshot::morphology::PartOfSpeech],
    target_guid: &str,
) -> bool {
    categories.iter().any(|category| {
        category
            .inflection_classes
            .iter()
            .any(|class| has_class(class, target_guid))
            || has_inflection_class(&category.children, target_guid)
    })
}

fn has_class(class: &pg_snapshot::morphology::InflectionClass, target_guid: &str) -> bool {
    class.guid == target_guid
        || class
            .children
            .iter()
            .any(|child| has_class(child, target_guid))
}

fn direction(direction: RuleDirection) -> &'static str {
    match direction {
        RuleDirection::LeftToRight => "leftToRight",
        RuleDirection::RightToLeft => "rightToLeft",
        RuleDirection::Simultaneous => "simultaneous",
    }
}
