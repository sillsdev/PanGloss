//! One grammar-health diagnostic, its construction from checks and import warnings, and its JSON and log forms.

use super::code::{check_guidance, diagnostic_advice, diagnostic_help_path, GrammarHealthCode};
use super::import_catalog::FieldWorksPlace;
use super::link::DiagnosticOrigin;
use super::subject::GrammarHealthSubject;
use super::subject_builders::{lex_entry_subject, morph_rule_subject};
use crate::model::{Grammar, LexEntryId, MRuleId};
use pg_snapshot::{DiagnosticLevel, FwObjectRef, FwSubjectStatus, ImportWarningCode, Warning};

/// One grammar-health diagnostic. JSON uses `description` for its human-readable message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrammarHealthDiagnostic {
    pub level: DiagnosticLevel,
    pub blocks_fst: bool,
    pub fst_reason: Option<String>,
    pub code: GrammarHealthCode,
    pub group_name: String,
    pub origin: DiagnosticOrigin,
    pub message: String,
    pub guidance: Option<String>,
    pub explanation: Option<String>,
    pub help_path: Option<String>,
    pub help_body: Option<String>,
    pub fieldworks_places: Vec<FieldWorksPlace>,
    pub subjects: Vec<GrammarHealthSubject>,
}

impl serde::Serialize for GrammarHealthDiagnostic {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        #[derive(serde::Serialize)]
        struct Wire<'a> {
            level: DiagnosticLevel,
            blocks_fst: bool,
            fst_reason: &'a Option<String>,
            code: GrammarHealthCode,
            group_name: &'a str,
            origin: DiagnosticOrigin,
            description: &'a str,
            guidance: &'a Option<String>,
            title: &'a str,
            explanation: &'a Option<String>,
            help_path: &'a Option<String>,
            help_body: &'a Option<String>,
            fieldworks_places: &'a [FieldWorksPlace],
            scope: &'static str,
            #[serde(borrow)]
            subjects: &'a [GrammarHealthSubject],
        }

        Wire {
            title: &self.group_name,
            explanation: &self.explanation,
            help_path: &self.help_path,
            help_body: &self.help_body,
            fieldworks_places: &self.fieldworks_places,
            scope: self.scope(),
            level: self.level,
            blocks_fst: self.blocks_fst,
            fst_reason: &self.fst_reason,
            code: self.code.clone(),
            group_name: &self.group_name,
            origin: self.origin,
            description: &self.message,
            guidance: &self.guidance,
            subjects: &self.subjects,
        }
        .serialize(serializer)
    }
}

impl GrammarHealthDiagnostic {
    pub(super) fn scope(&self) -> &'static str {
        if self
            .subjects
            .iter()
            .any(|subject| subject.status == FwSubjectStatus::Object)
        {
            "object"
        } else if self
            .subjects
            .iter()
            .any(|subject| subject.status == FwSubjectStatus::UnresolvedReference)
        {
            "unresolved_reference"
        } else {
            "project_settings"
        }
    }

    pub fn from_import_warning(warning: &Warning) -> Self {
        let import_code = ImportWarningCode::from_wire_or_unregistered(&warning.code);
        let metadata = crate::grammar_health::import_catalog::import_warning_metadata(import_code);
        let code = GrammarHealthCode::ImportWarning(warning.code.to_owned());
        let group_name = metadata.group_name.to_string();
        let advice = diagnostic_advice(&code);
        Self {
            explanation: advice.as_ref().map(|advice| advice.explanation.to_string()),
            help_path: diagnostic_help_path(&code),
            help_body: advice
                .as_ref()
                .and_then(|advice| advice.help_body)
                .map(str::to_string),
            fieldworks_places: advice.map_or_else(Vec::new, |advice| advice.fieldworks_places),
            level: metadata.level,
            blocks_fst: code.fst_reason().is_some(),
            fst_reason: code.fst_reason().map(str::to_string),
            code,
            group_name,
            origin: DiagnosticOrigin::Import,
            message: warning.message.clone(),
            guidance: metadata.guidance_for_subject(
                warning
                    .subjects
                    .first()
                    .and_then(|subject| subject.name.as_deref()),
                warning.subjects.first().map(|subject| subject.class),
            ),
            subjects: warning
                .subjects
                .iter()
                .cloned()
                .map(GrammarHealthSubject::from_source)
                .collect(),
        }
    }

    /// Builds a check finding from FieldWorks source subjects using the registered diagnostic metadata.
    pub fn from_check(
        code: GrammarHealthCode,
        message: impl Into<String>,
        sources: Vec<FwObjectRef>,
    ) -> Self {
        let subjects = sources
            .into_iter()
            .map(GrammarHealthSubject::from_source)
            .collect();
        Self::checked(code, message.into(), subjects)
    }

    /// Builds a finding using the grammar's canonical lexical-entry identity and navigation.
    pub fn for_lexical_entry(
        grammar: &Grammar,
        id: LexEntryId,
        code: GrammarHealthCode,
        message: impl Into<String>,
    ) -> Result<Self, crate::GrammarError> {
        Ok(Self::checked(
            code,
            message.into(),
            vec![lex_entry_subject(grammar, None, id)?],
        ))
    }

    /// Builds a finding using the grammar's canonical morphological-rule identity and navigation.
    pub fn for_morph_rule(
        grammar: &Grammar,
        id: MRuleId,
        code: GrammarHealthCode,
        message: impl Into<String>,
    ) -> Result<Self, crate::GrammarError> {
        Ok(Self::checked(
            code,
            message.into(),
            vec![morph_rule_subject(grammar, None, id)?],
        ))
    }

    pub(super) fn checked(
        code: GrammarHealthCode,
        message: String,
        subjects: Vec<GrammarHealthSubject>,
    ) -> Self {
        let advice = diagnostic_advice(&code);
        Self {
            explanation: advice.as_ref().map(|advice| advice.explanation.to_string()),
            help_path: diagnostic_help_path(&code),
            help_body: advice
                .as_ref()
                .and_then(|advice| advice.help_body)
                .map(str::to_string),
            fieldworks_places: advice.map_or_else(Vec::new, |advice| advice.fieldworks_places),
            blocks_fst: code.fst_reason().is_some(),
            fst_reason: code.fst_reason().map(str::to_string),
            level: code.level(),
            group_name: code.group_name(),
            guidance: check_guidance(&code, &subjects),
            code,
            origin: DiagnosticOrigin::Check,
            message,
            subjects,
        }
    }

    pub(super) fn log_line(&self, include_guids: bool) -> String {
        let kinds = self
            .subjects
            .iter()
            .map(|subject| {
                crate::grammar_health::import_catalog::fieldworks_subject_kind_label(subject.kind)
            })
            .collect::<Vec<_>>();
        let titles = self
            .subjects
            .iter()
            .map(|subject| subject.render_location(include_guids))
            .collect::<Vec<_>>();
        format!(
            "{}{} [{}] {}: {} - {}",
            self.level.wire(),
            if self.blocks_fst { " [blocks FST]" } else { "" },
            self.group_name,
            kinds.join(", "),
            titles.join(", "),
            self.message.trim()
        )
    }
}

#[cfg(test)]
mod tests;
