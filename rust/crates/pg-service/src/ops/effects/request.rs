//! Request types for the `effects` op.

use serde::{Deserialize, Serialize};

use crate::envelope::OpRequest;

pub(super) const ROOTS_PER_ENVIRONMENT_MAX: usize = 50;

/// Which end of the morpheme a rule is read against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum Edge {
    Left,
    Right,
}

/// The morpheme to scan, addressed by its authored FieldWorks identity.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MorphemeRef {
    /// The lexical entry's GUID in lowercase textual form.
    pub entry_guid: String,
    /// The morphosyntactic analysis's GUID in lowercase textual form.
    pub msa_guid: String,
    /// The compiled allomorph id `generate` reports; absent or `null` is every allomorph of the morpheme.
    #[serde(default)]
    pub allomorph_id: Option<u32>,
}

/// An `effects` request: which phonological rules can change one morpheme.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EffectsRequest {
    pub morpheme: MorphemeRef,
    /// Which edges to scan; absent is both. At least one when present.
    #[serde(default)]
    pub edges: Option<Vec<Edge>>,
    /// Echoed in `limits` and used for nothing else yet; 1 to 50, default 3.
    #[serde(default)]
    pub roots_per_environment: Option<u64>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for EffectsRequest {
    fn validate(&self) -> Result<(), String> {
        if self.morpheme.entry_guid.is_empty() || self.morpheme.msa_guid.is_empty() {
            return Err("\"morpheme\" needs string \"entryGuid\" and \"msaGuid\"".into());
        }
        if self.edges.as_ref().is_some_and(Vec::is_empty) {
            return Err("\"edges\" must name at least one edge".into());
        }
        match self.roots_per_environment {
            Some(n) if n < 1 || n as usize > ROOTS_PER_ENVIRONMENT_MAX => Err(format!(
                "\"rootsPerEnvironment\" must be an integer from 1 to {ROOTS_PER_ENVIRONMENT_MAX}"
            )),
            _ => Ok(()),
        }
    }
}
