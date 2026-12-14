//! Authored environments, allomorph attachments, and the usage rows with the compiler's outcome per edge.

use std::collections::{BTreeMap, BTreeSet};

use pg_grammar::compile::{EnvironmentResolution, EnvironmentResolutionStatus};
use pg_snapshot::conversion::LoadPipelineStage;
use pg_snapshot::{InventoryKey, InventoryKind, LoadDecision, LoadDisposition, Snapshot};
use rusqlite::{params, Transaction};

use crate::lexicon::reads_positions;
use crate::load::subject_key;
use crate::morphology::checked_guid;
use crate::owner_loads::OwnerLoads;
use crate::FactsError;

const COMPILE_CONTEXT: &str = "production";

pub(super) fn insert_environments(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
    resolutions: &[EnvironmentResolution],
) -> Result<(), FactsError> {
    let by_guid: BTreeMap<_, _> = resolutions
        .iter()
        .map(|resolution| (resolution.environment_guid.as_str(), resolution))
        .collect();
    for environment in &snapshot.phonology.environments {
        let guid = checked_guid(&environment.guid, "phonology.environment.guid")?;
        let resolution = by_guid.get(guid.as_str()).copied();
        let status = resolution
            .map(|value| match value.status {
                EnvironmentResolutionStatus::Valid => "valid",
                EnvironmentResolutionStatus::Invalid => "invalid",
            })
            .unwrap_or("not_attempted");
        let error = resolution.and_then(|value| value.error.as_deref());
        let error_code = resolution.and_then(|value| value.error_code.as_deref());
        crate::sql::execute(
            tx,
            "INSERT INTO environment(guid, name, representation, parse_status, parse_error_code, parse_error_text) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                guid,
                environment.name,
                environment.representation,
                status,
                error_code,
                error
            ],
        )?;
        if let Some(resolution) = resolution {
            for token in &resolution.class_tokens {
                let result = if token.natural_class_guid.is_some() {
                    "resolved"
                } else {
                    "unresolved"
                };
                crate::sql::execute(
                    tx,
                    "INSERT INTO environment_natural_class(environment_guid, compile_context_key, side, token_path, token_text, source_start, source_end, natural_class_guid, result) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        guid,
                        COMPILE_CONTEXT,
                        token.side,
                        token.token_path,
                        token.token_text,
                        token.source_start as i64,
                        token.source_end as i64,
                        token.natural_class_guid,
                        result
                    ],
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn insert_allomorph_environments(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
) -> Result<(), FactsError> {
    for entry in &snapshot.lexicon.entries {
        for allomorph in &entry.allomorphs {
            let allomorph_guid = checked_guid(&allomorph.guid, "allomorph.guid")?;
            for (role, environments) in [
                ("phone", &allomorph.environments),
                ("position", &allomorph.positions),
            ] {
                for (ordinal, environment_guid) in environments.iter().enumerate() {
                    crate::sql::execute(
                        tx,
                        "INSERT INTO allomorph_environment(allomorph_guid, role, ordinal, environment_guid) VALUES (?1, ?2, ?3, ?4)",
                        params![allomorph_guid, role, ordinal as i64, environment_guid],
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn insert_environment_usage(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
    resolutions: &[EnvironmentResolution],
    decisions: &[LoadDecision],
    owner_loads: &OwnerLoads<'_>,
) -> Result<(), FactsError> {
    let edges = EnvironmentEdges::new(snapshot, resolutions);
    for entry in &snapshot.lexicon.entries {
        for allomorph in &entry.allomorphs {
            for (role, guids) in [
                ("phone", &allomorph.environments),
                ("position", &allomorph.positions),
            ] {
                let consumed = role == "phone" || reads_positions(allomorph);
                for (ordinal, environment_guid) in guids.iter().enumerate() {
                    let edge = edges.outcome(
                        &allomorph.guid,
                        environment_guid,
                        consumed,
                        decisions,
                        owner_loads,
                    )?;
                    let link = edge.decision.map(load_decision_link).transpose()?;
                    crate::sql::execute(
                        tx,
                        "INSERT INTO environment_usage(allomorph_guid, role, ordinal, compile_context_key, environment_guid, resolved_environment_guid, compiled, result, load_subject_kind, load_subject_key, load_pipeline_stage, load_context_key, load_decision_ordinal) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                        params![
                            allomorph.guid,
                            role,
                            ordinal as i64,
                            COMPILE_CONTEXT,
                            environment_guid,
                            if edges.exists(environment_guid) {
                                Some(environment_guid.as_str())
                            } else {
                                None
                            },
                            if edge.compiled { 1_i64 } else { 0_i64 },
                            edge.result,
                            link.as_ref().map(|value| value.0.as_str()),
                            link.as_ref().map(|value| value.1.as_str()),
                            link.as_ref().map(|value| value.2.as_str()),
                            link.as_ref().map(|value| value.3.as_str()),
                            link.as_ref().map(|value| value.4),
                        ],
                    )?;
                }
            }
        }
    }
    Ok(())
}

/// The compiler's outcome for each allomorph edge, read by both the usage table and the reference index.
pub(crate) struct EnvironmentEdges<'a> {
    environments: BTreeSet<&'a str>,
    resolved: BTreeMap<&'a str, &'a EnvironmentResolution>,
}

/// One edge's outcome; `decision` is the attachment's compiler decision when one was recorded.
pub(crate) struct EdgeOutcome<'a> {
    pub(crate) result: &'static str,
    pub(crate) compiled: bool,
    pub(crate) decision: Option<&'a LoadDecision>,
}

impl<'a> EnvironmentEdges<'a> {
    pub(crate) fn new(snapshot: &'a Snapshot, resolutions: &'a [EnvironmentResolution]) -> Self {
        Self {
            environments: snapshot
                .phonology
                .environments
                .iter()
                .map(|environment| environment.guid.as_str())
                .collect(),
            resolved: resolutions
                .iter()
                .map(|resolution| (resolution.environment_guid.as_str(), resolution))
                .collect(),
        }
    }

    /// Whether the Snapshot authors an environment with this GUID.
    pub(crate) fn exists(&self, environment_guid: &str) -> bool {
        self.environments.contains(environment_guid)
    }

    /// `consumed` is false when the owner's compiler path never reads this role.
    pub(crate) fn outcome(
        &self,
        allomorph_guid: &str,
        environment_guid: &str,
        consumed: bool,
        decisions: &'a [LoadDecision],
        owner_loads: &OwnerLoads<'_>,
    ) -> Result<EdgeOutcome<'a>, FactsError> {
        let attachment = InventoryKey::attachment(
            InventoryKind::Environment,
            allomorph_guid.to_string(),
            environment_guid.to_string(),
            "environment",
        );
        let decision = latest_decision(decisions, &attachment);
        let owner_key = InventoryKey::object(InventoryKind::Allomorph, allomorph_guid.to_string());
        let owner_decision = latest_decision(decisions, &owner_key);
        let owner_loaded = owner_decision
            .and_then(|value| value.loaded)
            .or_else(|| owner_loads.loaded(&owner_key));
        let outcome = environment_usage_outcome(
            self.exists(environment_guid),
            self.resolved.get(environment_guid).copied(),
            decision,
            owner_loaded,
            consumed,
        )?;
        Ok(EdgeOutcome {
            result: outcome.result,
            compiled: outcome.compiled,
            decision,
        })
    }
}

struct EnvironmentUsageOutcome {
    result: &'static str,
    compiled: bool,
}

fn environment_usage_outcome(
    environment_exists: bool,
    resolution: Option<&EnvironmentResolution>,
    decision: Option<&LoadDecision>,
    owner_loaded: Option<bool>,
    consumed: bool,
) -> Result<EnvironmentUsageOutcome, FactsError> {
    if decision.is_none() && owner_loaded == Some(false) {
        return Ok(EnvironmentUsageOutcome {
            result: "owner_not_loaded",
            compiled: false,
        });
    }
    if decision.is_none() && !consumed {
        return Ok(EnvironmentUsageOutcome {
            result: "not_attempted",
            compiled: false,
        });
    }
    if !environment_exists {
        return Ok(EnvironmentUsageOutcome {
            result: if decision.is_some() {
                "unresolved"
            } else {
                "not_attempted"
            },
            compiled: false,
        });
    }
    if resolution.is_some_and(|value| value.status == EnvironmentResolutionStatus::Invalid) {
        return match decision.map(|value| value.disposition) {
            Some(LoadDisposition::Rejected) => Ok(EnvironmentUsageOutcome {
                result: "invalid",
                compiled: false,
            }),
            Some(disposition) => Err(FactsError::Integrity(format!(
                "environment {} parsed invalid but compiler decision was {}",
                resolution.map_or("<missing>", |value| value.environment_guid.as_str()),
                disposition.as_str()
            ))),
            None => Err(FactsError::Integrity(format!(
                "environment {} parsed invalid without a compiler rejection decision",
                resolution.map_or("<missing>", |value| value.environment_guid.as_str())
            ))),
        };
    }
    match decision.map(|value| value.disposition) {
        Some(LoadDisposition::Rejected) => Ok(EnvironmentUsageOutcome {
            result: "invalid",
            compiled: false,
        }),
        Some(LoadDisposition::Represented) if owner_loaded != Some(false) => {
            Ok(EnvironmentUsageOutcome {
                result: "represented",
                compiled: true,
            })
        }
        Some(_) if owner_loaded == Some(false) => Ok(EnvironmentUsageOutcome {
            result: "owner_not_loaded",
            compiled: false,
        }),
        Some(_) => Ok(EnvironmentUsageOutcome {
            result: "not_attempted",
            compiled: false,
        }),
        None => Ok(EnvironmentUsageOutcome {
            result: "not_attempted",
            compiled: false,
        }),
    }
}

fn latest_decision<'a>(
    decisions: &'a [LoadDecision],
    subject: &InventoryKey,
) -> Option<&'a LoadDecision> {
    decisions
        .iter()
        .filter(|decision| {
            decision.subject == *subject && decision.pipeline_stage == LoadPipelineStage::Compile
        })
        .max_by_key(|decision| decision.decision_ordinal)
}

type LoadDecisionLink = (String, String, String, String, i64);

fn load_decision_link(decision: &LoadDecision) -> Result<LoadDecisionLink, FactsError> {
    let (kind, key, _) = subject_key(&decision.subject)?;
    Ok((
        kind,
        key,
        "compile".into(),
        decision.context_key.clone(),
        i64::from(decision.decision_ordinal),
    ))
}

#[cfg(test)]
mod tests {
    use pg_grammar::compile::{EnvironmentResolution, EnvironmentResolutionStatus};
    use pg_grammar::model::TableId;

    use super::environment_usage_outcome;

    fn invalid_resolution() -> EnvironmentResolution {
        EnvironmentResolution {
            environment_guid: "environment".into(),
            table: TableId(0),
            status: EnvironmentResolutionStatus::Invalid,
            error: Some("unknown class".into()),
            error_code: Some("invalid_environment".into()),
            left_text: None,
            right_text: None,
            left: None,
            right: None,
            class_tokens: Vec::new(),
        }
    }

    /// An attempted invalid edge with no decision fails integrity; an unconsumed one is excused.
    #[test]
    fn attempted_invalid_edge_without_a_decision_is_an_integrity_error() {
        let resolution = invalid_resolution();
        let attempted = environment_usage_outcome(true, Some(&resolution), None, Some(true), true);
        assert!(attempted.is_err());
        let unattempted =
            environment_usage_outcome(true, Some(&resolution), None, Some(true), false)
                .expect("an unconsumed invalid edge is not attempted");
        assert_eq!(unattempted.result, "not_attempted");
        assert!(!unattempted.compiled);
    }
}
