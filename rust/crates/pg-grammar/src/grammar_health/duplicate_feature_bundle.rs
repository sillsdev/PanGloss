//! `hc-duplicate-feature-bundle`: two segments that share one feature bundle.

use super::code::GrammarHealthCode;
use super::diagnostic::GrammarHealthDiagnostic;
use super::subject_builders::{char_def_subject, first_representation, table_subject};
use crate::chardef::{CharDef, CharDefId, CharDefKind};
use crate::model::{Grammar, TableId};

/// Distinct-bundle segments only; skipped for a zero-feature grammar, where every bundle is the same empty struct by construction.
pub(super) fn check(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    diagnostics: &mut Vec<GrammarHealthDiagnostic>,
) -> Result<(), crate::GrammarError> {
    if grammar.phon_features.is_empty() {
        return Ok(());
    }
    for (table_idx, table) in grammar.char_tables.iter().enumerate() {
        let table_id = TableId(table_idx as u16);
        let mut segs: Vec<(CharDefId, &CharDef)> = table
            .iter()
            .filter(|(_, cd)| cd.kind() == CharDefKind::Segment)
            .collect();
        segs.sort_by(|(_, a), (_, b)| first_representation(a).cmp(first_representation(b)));

        let mut groups: Vec<Vec<(CharDefId, &CharDef)>> = Vec::new();
        for entry in segs {
            match groups
                .iter_mut()
                .find(|g| stripped_lanes(g[0].1) == stripped_lanes(entry.1))
            {
                Some(group) => group.push(entry),
                None => groups.push(vec![entry]),
            }
        }

        for group in groups {
            if group.len() < 2 {
                continue;
            }
            let names: Vec<&str> = group
                .iter()
                .map(|(_, cd)| first_representation(cd))
                .collect();
            let mut subjects = vec![table_subject(grammar, fieldworks_project, table_id, table)];
            subjects.extend(group.iter().map(|(id, cd)| {
                char_def_subject(grammar, fieldworks_project, table_id, *id, cd, table)
            }));
            let diagnostic = GrammarHealthDiagnostic::checked(
                GrammarHealthCode::DuplicateFeatureBundle,
                format!(
                    "Phonemes {} share the same feature values.",
                    names.join(", ")
                ),
                subjects,
            );
            diagnostics.push(diagnostic);
        }
    }
    Ok(())
}

// The `Type` lane is always appended last (`PhonFeatureSystem::from_raw`), so slicing it off is a bare truncation, not a search.
pub(super) fn stripped_lanes(cd: &CharDef) -> &[u64] {
    let lanes = cd.feature_lanes();
    &lanes[..lanes.len() - 1]
}

#[cfg(test)]
mod tests;
