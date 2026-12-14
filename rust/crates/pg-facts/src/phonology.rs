//! The authored phonology rows of a facts database, one concept per submodule.

pub(crate) mod classes;
pub(crate) mod environment_sides;
pub(crate) mod environments;
pub(crate) mod guids;
pub(crate) mod inventory;
pub(crate) mod patterns;
pub(crate) mod rules;

use pg_grammar::compile::EnvironmentResolution;
use pg_snapshot::{LoadDecision, Snapshot};
use rusqlite::Transaction;

use self::classes::{insert_effective_members, insert_feature_constraints, insert_natural_classes};
use self::environment_sides::insert_environment_sides;
use self::environments::{
    insert_allomorph_environments, insert_environment_usage, insert_environments,
};
use self::inventory::{insert_boundaries, insert_phoneme_set, insert_phonemes};
use self::patterns::{insert_environment_patterns, insert_rule_patterns};
use self::rules::insert_phonological_rules;
use crate::features::FeatureStructureIds;
use crate::owner_loads::OwnerLoads;
use crate::FactsError;

pub(crate) fn insert_authored(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
    feature_structures: &FeatureStructureIds,
    environment_resolutions: &[EnvironmentResolution],
    decisions: &[LoadDecision],
    owner_loads: &OwnerLoads<'_>,
    grammar: Option<&pg_grammar::model::Grammar>,
) -> Result<(), FactsError> {
    insert_phoneme_set(tx, snapshot)?;
    insert_phonemes(tx, snapshot, feature_structures)?;
    insert_boundaries(tx, snapshot)?;
    insert_natural_classes(tx, snapshot, feature_structures)?;
    insert_feature_constraints(tx, snapshot)?;
    insert_environments(tx, snapshot, environment_resolutions)?;
    insert_allomorph_environments(tx, snapshot)?;
    insert_environment_usage(
        tx,
        snapshot,
        environment_resolutions,
        decisions,
        owner_loads,
    )?;
    insert_effective_members(tx, snapshot, grammar)?;
    insert_environment_sides(tx, snapshot, environment_resolutions, grammar)?;
    insert_phonological_rules(tx, snapshot, grammar)?;
    insert_environment_patterns(tx, environment_resolutions, grammar)?;
    insert_rule_patterns(tx, snapshot)?;
    Ok(())
}
