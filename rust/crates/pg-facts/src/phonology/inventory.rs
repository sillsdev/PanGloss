//! Phoneme and boundary rows, and how a compiled character definition maps back to its source.

use std::collections::BTreeSet;

use pg_grammar::chardef::{CharDef, CharDefKind};
use pg_snapshot::Snapshot;
use rusqlite::{params, Transaction};

use crate::features::FeatureStructureIds;
use crate::morphology::checked_guid;
use crate::FactsError;

pub(super) fn insert_phoneme_set(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
) -> Result<(), FactsError> {
    let guid = snapshot
        .phonology
        .phoneme_set
        .as_deref()
        .map(|value| checked_guid(value, "phonology.phonemeSet"))
        .transpose()?;
    crate::sql::execute(
        tx,
        "INSERT INTO phoneme_set(singleton, guid) VALUES (1, ?1)",
        [guid],
    )?;
    Ok(())
}

pub(super) fn insert_phonemes(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
    feature_structures: &FeatureStructureIds,
) -> Result<(), FactsError> {
    for phoneme in &snapshot.phonology.phonemes {
        let guid = checked_guid(&phoneme.guid, "phonology.phoneme.guid")?;
        let fs_id = feature_structures
            .get(&("phoneme".into(), guid.clone(), "features".into()))
            .copied();
        crate::sql::execute(
            tx,
            "INSERT INTO phoneme(guid, feature_structure_id, name, basic_ipa_symbol) VALUES (?1, ?2, ?3, ?4)",
            params![guid, fs_id, phoneme.name, phoneme.basic_ipa_symbol],
        )?;
        for (ordinal, form) in phoneme.representations.iter().enumerate() {
            crate::sql::execute(
                tx,
                "INSERT INTO phoneme_grapheme(phoneme_guid, ordinal, writing_system, grapheme) VALUES (?1, ?2, ?3, ?4)",
                params![guid, ordinal as i64, form.ws, form.form],
            )?;
        }
    }
    Ok(())
}

pub(super) fn insert_boundaries(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
) -> Result<(), FactsError> {
    for boundary in &snapshot.phonology.boundary_markers {
        let guid = checked_guid(&boundary.guid, "phonology.boundaryMarker.guid")?;
        crate::sql::execute(
            tx,
            "INSERT INTO boundary_marker(guid, name) VALUES (?1, ?2)",
            params![guid, boundary.name],
        )?;
        for (ordinal, form) in boundary.representations.iter().enumerate() {
            crate::sql::execute(
                tx,
                "INSERT INTO boundary_grapheme(boundary_guid, ordinal, writing_system, grapheme) VALUES (?1, ?2, ?3, ?4)",
                params![guid, ordinal as i64, form.ws, form.form],
            )?;
        }
    }
    Ok(())
}

/// Canonical source GUIDs of the phonemes and boundary markers, to match a definition to its source.
pub(crate) struct SourceGuids {
    phonemes: BTreeSet<String>,
    boundaries: BTreeSet<String>,
}

impl SourceGuids {
    pub(crate) fn new(snapshot: &Snapshot) -> Self {
        Self {
            phonemes: snapshot
                .phonology
                .phonemes
                .iter()
                .map(|phoneme| canonical_key(&phoneme.guid))
                .collect(),
            boundaries: snapshot
                .phonology
                .boundary_markers
                .iter()
                .map(|boundary| canonical_key(&boundary.guid))
                .collect(),
        }
    }
}

/// How one character definition is keyed: its kind and the member key shared across tables.
pub(crate) struct SegmentIdentity {
    pub(crate) member_kind: &'static str,
    pub(crate) member_key: String,
    pub(crate) phoneme_guid: Option<String>,
    pub(crate) boundary_guid: Option<String>,
}

impl SegmentIdentity {
    pub(super) fn word_boundary() -> Result<Self, FactsError> {
        Ok(Self {
            member_kind: "boundary",
            member_key: serde_json::to_string(&serde_json::json!({"kind":"word_boundary"}))
                .map_err(|error| FactsError::Serialization(error.to_string()))?,
            phoneme_guid: None,
            boundary_guid: None,
        })
    }
}

pub(crate) fn segment_identity(
    definition: &CharDef,
    sources: &SourceGuids,
) -> Result<SegmentIdentity, FactsError> {
    if let Some(guid) = definition.source_guid().map(canonical_key) {
        match definition.kind() {
            CharDefKind::Segment if sources.phonemes.contains(&guid) => {
                return Ok(SegmentIdentity {
                    member_kind: "phoneme",
                    member_key: object_identity(&guid)?,
                    phoneme_guid: Some(guid),
                    boundary_guid: None,
                })
            }
            CharDefKind::Boundary if sources.boundaries.contains(&guid) => {
                return Ok(SegmentIdentity {
                    member_kind: "boundary",
                    member_key: object_identity(&guid)?,
                    phoneme_guid: None,
                    boundary_guid: Some(guid),
                })
            }
            _ => {}
        }
    }
    Ok(SegmentIdentity {
        member_kind: "synthetic",
        member_key: synthetic_identity(definition.xml_id())?,
        phoneme_guid: None,
        boundary_guid: None,
    })
}

fn object_identity(guid: &str) -> Result<String, FactsError> {
    serde_json::to_string(&serde_json::json!({"kind":"object", "guid":guid}))
        .map_err(|error| FactsError::Serialization(error.to_string()))
}

fn synthetic_identity(key: &str) -> Result<String, FactsError> {
    serde_json::to_string(&serde_json::json!({"kind":"synthetic", "key":key}))
        .map_err(|error| FactsError::Serialization(error.to_string()))
}

/// Map keys are canonical GUIDs, because lookups use `checked_guid`'s lowercase form.
pub(crate) fn canonical_key(raw: &str) -> String {
    pg_snapshot::canonical_guid(raw).unwrap_or_else(|| raw.to_string())
}
