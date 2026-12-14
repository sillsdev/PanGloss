//! Shape checks on every authored GUID, and the GUID accessors for authored phonology items.

use pg_snapshot::phonology::{NaturalClass, PhonologicalRule};
use pg_snapshot::Snapshot;

use crate::morphology::checked_guid;
use crate::FactsError;

pub(crate) fn validate_authored_guids(snapshot: &Snapshot) -> Result<(), FactsError> {
    if let Some(guid) = &snapshot.phonology.phoneme_set {
        checked_guid(guid, "phonology.phonemeSet")?;
    }
    for phoneme in &snapshot.phonology.phonemes {
        checked_guid(&phoneme.guid, "phonology.phoneme.guid")?;
    }
    for boundary in &snapshot.phonology.boundary_markers {
        checked_guid(&boundary.guid, "phonology.boundaryMarker.guid")?;
    }
    for class in &snapshot.phonology.natural_classes {
        checked_guid(natural_class_guid(class), "phonology.naturalClass.guid")?;
    }
    for environment in &snapshot.phonology.environments {
        checked_guid(&environment.guid, "phonology.environment.guid")?;
    }
    for constraint in &snapshot.phonology.feature_constraints {
        checked_guid(&constraint.guid, "phonology.featureConstraint.guid")?;
    }
    for rule in &snapshot.phonology.rules {
        checked_guid(phonological_rule_guid(rule), "phonology.rule.guid")?;
    }
    for system in [
        &snapshot.feature_systems.phonological,
        &snapshot.feature_systems.morphosyntactic,
    ] {
        for feature in &system.closed_features {
            checked_guid(&feature.guid, "feature.guid")?;
            for value in &feature.values {
                checked_guid(&value.guid, "featureValue.guid")?;
            }
        }
        for feature in &system.complex_features {
            checked_guid(&feature.guid, "feature.guid")?;
        }
    }
    Ok(())
}

pub(crate) fn natural_class_guid(class: &NaturalClass) -> &str {
    match class {
        NaturalClass::Segments { guid, .. } | NaturalClass::Features { guid, .. } => guid,
    }
}

pub(super) fn phonological_rule_guid(rule: &PhonologicalRule) -> &str {
    match rule {
        PhonologicalRule::Rewrite(rule) => &rule.guid,
        PhonologicalRule::Metathesis(rule) => &rule.guid,
    }
}
