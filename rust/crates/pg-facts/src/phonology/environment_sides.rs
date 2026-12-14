//! Valid environment sides: member rows, literal segments and the shape of each side.

use std::collections::BTreeMap;

use pg_grammar::chardef::{CharDefKind, CharDefTable};
use pg_grammar::compile::{
    environment_side_elements, EnvironmentResolution, EnvironmentResolutionStatus,
    EnvironmentSideElement,
};
use pg_snapshot::Snapshot;
use rusqlite::{params, Transaction};

use super::classes::{class_member_keys, natural_class_def};
use super::inventory::{segment_identity, SegmentIdentity, SourceGuids};
use crate::morphology::checked_guid;
use crate::FactsError;

/// One row per valid environment side. A refused compile has no grammar, so it publishes none.
pub(super) fn insert_environment_sides(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
    resolutions: &[EnvironmentResolution],
    grammar: Option<&pg_grammar::model::Grammar>,
) -> Result<(), FactsError> {
    let Some(grammar) = grammar else {
        return Ok(());
    };
    let sources = SourceGuids::new(snapshot);
    for resolution in resolutions
        .iter()
        .filter(|resolution| resolution.status == EnvironmentResolutionStatus::Valid)
    {
        let environment = checked_guid(&resolution.environment_guid, "phonology.environment.guid")?;
        let table = grammar
            .char_tables
            .get(resolution.table.0 as usize)
            .ok_or_else(|| {
                FactsError::Serialization(format!(
                    "environment {environment} resolves against a missing character table"
                ))
            })?;
        for (side, pattern) in [("left", &resolution.left), ("right", &resolution.right)] {
            let elements = environment_side_elements(pattern.as_ref());
            let tokens = elements
                .iter()
                .map(|element| side_token(element, table, grammar, &sources))
                .collect::<Result<Vec<_>, _>>()?;
            let encoded = serde_json::to_string(&tokens)
                .map_err(|error| FactsError::Serialization(error.to_string()))?;
            let shape = side_shape(&elements);
            crate::sql::execute(
                tx,
                "INSERT INTO environment_side(environment_guid, side, canonical_key, shape) VALUES (?1, ?2, ?3, ?4)",
                params![
                    environment,
                    side,
                    pg_assess::sha256_bytes(encoded.as_bytes()).trim_start_matches("sha256:"),
                    shape,
                ],
            )?;
            if matches!(shape, "single_segment" | "word_boundary") {
                for member in side_members(&elements, table, grammar, &sources)? {
                    crate::sql::execute(
                        tx,
                        "INSERT INTO environment_side_member(environment_guid, side, member_kind, member_key, phoneme_guid, boundary_guid) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            environment,
                            side,
                            member.member_kind,
                            member.member_key,
                            member.phoneme_guid,
                            member.boundary_guid,
                        ],
                    )?;
                }
            }
        }
    }
    Ok(())
}

/// A phoneme or boundary a resolved environment side names literally; a class or `#` is not one.
pub(crate) struct EnvironmentLiteral {
    pub(crate) environment: String,
    pub(crate) valid: bool,
    pub(crate) phoneme: Option<String>,
    pub(crate) boundary: Option<String>,
}

/// Every literal segment of every resolved environment side, read from the compiler's side elements.
pub(crate) fn environment_literals(
    snapshot: &Snapshot,
    resolutions: &[EnvironmentResolution],
    grammar: Option<&pg_grammar::model::Grammar>,
) -> Result<Vec<EnvironmentLiteral>, FactsError> {
    let Some(grammar) = grammar else {
        return Ok(Vec::new());
    };
    let sources = SourceGuids::new(snapshot);
    let mut literals = Vec::new();
    for resolution in resolutions {
        let Some(table) = grammar.char_tables.get(resolution.table.0 as usize) else {
            continue;
        };
        let valid = resolution.status == EnvironmentResolutionStatus::Valid;
        for pattern in [&resolution.left, &resolution.right] {
            let elements = environment_side_elements(pattern.as_ref());
            push_literals(
                &elements,
                table,
                &sources,
                &resolution.environment_guid,
                valid,
                &mut literals,
            )?;
        }
    }
    Ok(literals)
}

fn push_literals(
    elements: &[EnvironmentSideElement],
    table: &CharDefTable,
    sources: &SourceGuids,
    environment: &str,
    valid: bool,
    out: &mut Vec<EnvironmentLiteral>,
) -> Result<(), FactsError> {
    for element in elements {
        match element {
            EnvironmentSideElement::Segment(id) => {
                let identity = segment_identity(table.get(*id), sources)?;
                if identity.phoneme_guid.is_some() || identity.boundary_guid.is_some() {
                    out.push(EnvironmentLiteral {
                        environment: environment.to_string(),
                        valid,
                        phoneme: identity.phoneme_guid,
                        boundary: identity.boundary_guid,
                    });
                }
            }
            EnvironmentSideElement::Optional { children, .. } => {
                push_literals(children, table, sources, environment, valid, out)?;
            }
            EnvironmentSideElement::WordBoundary | EnvironmentSideElement::NaturalClass(_) => {}
        }
    }
    Ok(())
}

/// The canonical token for one resolved element; a class is its sorted member keys, never its name.
fn side_token(
    element: &EnvironmentSideElement,
    table: &CharDefTable,
    grammar: &pg_grammar::model::Grammar,
    sources: &SourceGuids,
) -> Result<serde_json::Value, FactsError> {
    Ok(match element {
        EnvironmentSideElement::WordBoundary => serde_json::json!("word_boundary"),
        EnvironmentSideElement::Segment(id) => {
            let definition = table.get(*id);
            let key = segment_identity(definition, sources)?.member_key;
            match definition.kind() {
                CharDefKind::Boundary => serde_json::json!({ "boundary": key }),
                CharDefKind::Segment => serde_json::json!({ "segment": key }),
            }
        }
        EnvironmentSideElement::NaturalClass(class) => {
            let keys = class_member_keys(table, grammar, *class, sources)?;
            serde_json::json!({ "class": keys })
        }
        EnvironmentSideElement::Optional { min, max, children } => {
            let children = children
                .iter()
                .map(|child| side_token(child, table, grammar, sources))
                .collect::<Result<Vec<_>, _>>()?;
            serde_json::json!({ "optional": { "min": min, "max": max, "children": children } })
        }
    })
}

/// `single_segment`: one phoneme or class with at most one `#`; `word_boundary`: a lone `#`.
fn side_shape(elements: &[EnvironmentSideElement]) -> &'static str {
    if elements.is_empty() {
        return "empty";
    }
    let boundaries = elements
        .iter()
        .filter(|element| **element == EnvironmentSideElement::WordBoundary)
        .count();
    if boundaries == elements.len() {
        return if boundaries == 1 {
            "word_boundary"
        } else {
            "complex"
        };
    }
    let phonemic: Vec<_> = elements
        .iter()
        .filter(|element| **element != EnvironmentSideElement::WordBoundary)
        .collect();
    match phonemic.as_slice() {
        [EnvironmentSideElement::Segment(_) | EnvironmentSideElement::NaturalClass(_)]
            if boundaries <= 1 =>
        {
            "single_segment"
        }
        _ => "complex",
    }
}

/// The member rows of a `single_segment` or `word_boundary` side; a side's `#` is a member too.
fn side_members(
    elements: &[EnvironmentSideElement],
    table: &CharDefTable,
    grammar: &pg_grammar::model::Grammar,
    sources: &SourceGuids,
) -> Result<Vec<SegmentIdentity>, FactsError> {
    let mut members = BTreeMap::new();
    for element in elements {
        let identities = match element {
            EnvironmentSideElement::WordBoundary => vec![SegmentIdentity::word_boundary()?],
            EnvironmentSideElement::Segment(id) => vec![segment_identity(table.get(*id), sources)?],
            EnvironmentSideElement::NaturalClass(class) => {
                let definition = natural_class_def(grammar, *class)?;
                pg_grammar::segment::nat_class_member_ids(table, definition)
                    .into_iter()
                    .map(|id| segment_identity(table.get(id), sources))
                    .collect::<Result<Vec<_>, _>>()?
            }
            EnvironmentSideElement::Optional { .. } => Vec::new(),
        };
        for identity in identities {
            members.insert(identity.member_key.clone(), identity);
        }
    }
    Ok(members.into_values().collect())
}
