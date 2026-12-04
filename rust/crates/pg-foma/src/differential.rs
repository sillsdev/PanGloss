//! Occurrence-preserving identity multisets, compared against HC (the cascade fuzz gates read them).
use std::collections::BTreeMap;

use pg_grammar::model::Grammar;
use pg_parse::identity::AnalysisIdentity;
use pg_parse::WordAnalysis;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityMultiplicity {
    pub identity: AnalysisIdentity,
    pub count: usize,
}

pub fn multiset(
    analyses: &[WordAnalysis],
    grammar: &Grammar,
) -> Result<Vec<IdentityMultiplicity>, String> {
    let mut counts = BTreeMap::new();
    for analysis in analyses {
        let identity =
            AnalysisIdentity::project(analysis, grammar).map_err(|error| error.to_string())?;
        *counts.entry(identity).or_insert(0) += 1;
    }
    Ok(counts
        .into_iter()
        .map(|(identity, count)| IdentityMultiplicity { identity, count })
        .collect())
}

/// No set-only parity shortcut: multiplicity changes are observable even with full proposal recall.
pub fn compare_multisets(
    oracle: &[IdentityMultiplicity],
    confirmed: &[IdentityMultiplicity],
) -> bool {
    oracle == confirmed
}
