//! Grammar-author findings, retained-construct FST labels, versioned reports and owned advice.
//! Labels describe the converted Grammar and never change parsing.
//!
//! One concept per submodule: [`code`], [`link`], [`subject`], [`diagnostic`], [`report`], [`render`], the shared [`import_catalog`], and one module per check.

use crate::model::Grammar;
use diagnostic::GrammarHealthDiagnostic;
use link::{FieldWorksProject, FieldWorksProjectSource};
use report::GrammarHealthReport;

pub mod code;
pub mod diagnostic;
mod duplicate_feature_bundle;
pub mod import_catalog;
mod lazy_subject;
pub mod link;
mod loose_deletion;
mod partial_morpheme;
mod provisional_phoneme_features;
pub mod render;
pub mod report;
pub mod subject;
mod subject_builders;
mod undeclared_segment;

/// Runs every registered check against grammar. `fieldworks_project` is caller-supplied because
/// the project/database name is not part of the compiled grammar.
pub fn check_grammar_health(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
) -> Result<GrammarHealthReport, crate::GrammarError> {
    let name = fieldworks_project.map(str::to_string);
    check_grammar_health_with_project(
        grammar,
        FieldWorksProject {
            source: name.as_ref().map(|_| FieldWorksProjectSource::Argument),
            name,
        },
    )
}

/// Runs every registered check with the caller's project name and its source.
pub fn check_grammar_health_with_project(
    grammar: &Grammar,
    fieldworks_project: FieldWorksProject,
) -> Result<GrammarHealthReport, crate::GrammarError> {
    let diagnostics = check_grammar_health_diagnostics(grammar)?;
    let report = GrammarHealthReport::new(diagnostics)
        .map_err(|error| crate::GrammarError::Semantic(error.to_string()))?
        .with_fieldworks_project(fieldworks_project);
    Ok(report)
}

/// Runs every registered check and returns the diagnostics without assembling a report.
/// Callers that combine check diagnostics with import diagnostics can build one report after merging.
pub fn check_grammar_health_diagnostics(
    grammar: &Grammar,
) -> Result<Vec<GrammarHealthDiagnostic>, crate::GrammarError> {
    let partial_facts = grammar.partial_morpheme_facts()?;
    let mut diagnostics = Vec::new();
    duplicate_feature_bundle::check(grammar, None, &mut diagnostics)?;
    undeclared_segment::check(grammar, None, &mut diagnostics)?;
    loose_deletion::check(grammar, None, &mut diagnostics);
    partial_morpheme::check(grammar, None, &partial_facts, &mut diagnostics)?;
    provisional_phoneme_features::check(grammar, &mut diagnostics);
    Ok(diagnostics)
}
#[cfg(test)]
pub(crate) mod test_support;
