//! Natural classes and feature constraints: authored rows, the compiler's effective members and why each is a member.

use std::collections::BTreeSet;

use pg_grammar::chardef::{CharDef, CharDefTable};
use pg_grammar::model::NaturalClassKind as CompiledNaturalClassKind;
use pg_snapshot::phonology::NaturalClass;
use pg_snapshot::Snapshot;
use rusqlite::{params, Transaction};

use super::guids::natural_class_guid;
use super::inventory::{segment_identity, SourceGuids};
use crate::features::FeatureStructureIds;
use crate::morphology::checked_guid;
use crate::FactsError;

pub(super) fn insert_natural_classes(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
    feature_structures: &FeatureStructureIds,
) -> Result<(), FactsError> {
    for class in &snapshot.phonology.natural_classes {
        let guid = checked_guid(natural_class_guid(class), "phonology.naturalClass.guid")?;
        match class {
            NaturalClass::Segments {
                name,
                display_name,
                phonemes,
                ..
            } => {
                crate::sql::execute(
                    tx,
                    "INSERT INTO natural_class(guid, kind, name, display_name, feature_structure_id) VALUES (?1, 'segments', ?2, ?3, NULL)",
                    params![guid, name, display_name],
                )?;
                for (ordinal, phoneme_guid) in phonemes.iter().enumerate() {
                    crate::sql::execute(
                        tx,
                        "INSERT INTO natural_class_member(natural_class_guid, ordinal, phoneme_guid) VALUES (?1, ?2, ?3)",
                        params![guid, ordinal as i64, phoneme_guid],
                    )?;
                }
            }
            NaturalClass::Features {
                name, display_name, ..
            } => {
                let fs_id = feature_structures
                    .get(&("naturalClass".into(), guid.clone(), "features".into()))
                    .copied()
                    .ok_or_else(|| {
                        FactsError::Serialization(format!(
                            "feature class {guid} has no feature-structure projection"
                        ))
                    })?;
                crate::sql::execute(
                    tx,
                    "INSERT INTO natural_class(guid, kind, name, display_name, feature_structure_id) VALUES (?1, 'features', ?2, ?3, ?4)",
                    params![guid, name, display_name, fs_id],
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn insert_feature_constraints(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
) -> Result<(), FactsError> {
    for constraint in &snapshot.phonology.feature_constraints {
        let guid = checked_guid(&constraint.guid, "phonology.featureConstraint.guid")?;
        crate::sql::execute(
            tx,
            "INSERT INTO feature_constraint(guid, feature_guid) VALUES (?1, ?2)",
            params![guid, constraint.feature],
        )?;
    }
    Ok(())
}

pub(super) fn natural_class_def(
    grammar: &pg_grammar::model::Grammar,
    class: pg_grammar::model::NatClassId,
) -> Result<&pg_grammar::model::NaturalClass, FactsError> {
    grammar
        .natural_classes
        .get(class.0 as usize)
        .ok_or_else(|| {
            FactsError::Serialization(format!("natural class index {} is not defined", class.0))
        })
}

/// The phonemes each feature-defined class matches in the compiler's character tables, with the class GUID.
pub(crate) fn feature_class_phonemes(
    snapshot: &Snapshot,
    grammar: Option<&pg_grammar::model::Grammar>,
) -> Result<Vec<(String, String)>, FactsError> {
    let Some(grammar) = grammar else {
        return Ok(Vec::new());
    };
    let authored: BTreeSet<_> = snapshot
        .phonology
        .natural_classes
        .iter()
        .map(natural_class_guid)
        .collect();
    let sources = SourceGuids::new(snapshot);
    let mut matched = Vec::new();
    for class in &grammar.natural_classes {
        if !authored.contains(class.xml_id.as_str()) || match_kind(class) != "features" {
            continue;
        }
        for table in &grammar.char_tables {
            let effective: BTreeSet<_> = pg_grammar::segment::nat_class_member_ids(table, class)
                .into_iter()
                .collect();
            for (char_id, definition) in table.iter() {
                if !effective.contains(&char_id) {
                    continue;
                }
                if let Some(phoneme) = segment_identity(definition, &sources)?.phoneme_guid {
                    matched.push((class.xml_id.clone(), phoneme));
                }
            }
        }
    }
    Ok(matched)
}

pub(super) fn insert_effective_members(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
    grammar: Option<&pg_grammar::model::Grammar>,
) -> Result<(), FactsError> {
    let Some(grammar) = grammar else {
        return Ok(());
    };
    let authored: BTreeSet<_> = snapshot
        .phonology
        .natural_classes
        .iter()
        .map(natural_class_guid)
        .collect();
    let sources = SourceGuids::new(snapshot);
    for class in &grammar.natural_classes {
        if !authored.contains(class.xml_id.as_str()) {
            continue;
        }
        for table in &grammar.char_tables {
            let effective_members: BTreeSet<_> =
                pg_grammar::segment::nat_class_member_ids(table, class)
                    .into_iter()
                    .collect();
            for (char_id, definition) in table.iter() {
                if !effective_members.contains(&char_id) {
                    continue;
                }
                let identity = segment_identity(definition, &sources)?;
                let identity_quality = if identity.member_kind == "synthetic" {
                    "synthetic"
                } else {
                    "sourceGuid"
                };
                crate::sql::execute(
                    tx,
                    "INSERT INTO natural_class_effective_member(natural_class_guid, table_key, member_key, phoneme_guid, identity_quality, match_kind, match_basis) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        class.xml_id,
                        table.xml_id(),
                        identity.member_key,
                        identity.phoneme_guid,
                        identity_quality,
                        match_kind(class),
                        match_basis(class, table, definition),
                    ],
                )?;
            }
        }
    }
    Ok(())
}

/// Why a member is in its class: listed by a segment list, specified by its features, or underspecified.
fn match_basis(
    class: &pg_grammar::model::NaturalClass,
    table: &CharDefTable,
    definition: &CharDef,
) -> &'static str {
    match &class.kind {
        CompiledNaturalClassKind::Segments(_) => "listed",
        CompiledNaturalClassKind::SharedFeatures { listed, .. }
            if listed
                .iter()
                .any(|&id| table.get(id).xml_id() == definition.xml_id()) =>
        {
            "listed"
        }
        CompiledNaturalClassKind::Feature(pairs)
        | CompiledNaturalClassKind::SharedFeatures { pairs, .. } => {
            let defaulted = pairs
                .iter()
                .any(|&(feature, _)| definition.feature_is_defaulted(feature));
            if defaulted {
                "underspecified"
            } else {
                "specified"
            }
        }
    }
}

pub(super) fn class_member_keys(
    table: &CharDefTable,
    grammar: &pg_grammar::model::Grammar,
    class: pg_grammar::model::NatClassId,
    sources: &SourceGuids,
) -> Result<Vec<String>, FactsError> {
    let definition = natural_class_def(grammar, class)?;
    let keys = pg_grammar::segment::nat_class_member_ids(table, definition)
        .into_iter()
        .map(|id| segment_identity(table.get(id), sources).map(|identity| identity.member_key))
        .collect::<Result<BTreeSet<_>, _>>()?;
    Ok(keys.into_iter().collect())
}

fn match_kind(class: &pg_grammar::model::NaturalClass) -> &'static str {
    match &class.kind {
        CompiledNaturalClassKind::Segments(_) | CompiledNaturalClassKind::SharedFeatures { .. } => {
            "segments"
        }
        CompiledNaturalClassKind::Feature(_) => "features",
    }
}
