//! The versioned grammar-health report: its envelope, validation and decoding.

use super::code::{diagnostic_advice, GrammarHealthCode};
use super::diagnostic::GrammarHealthDiagnostic;
use super::link::{FieldWorksLink, FieldWorksProject};
use super::render::registered_diagnostic_codes;
use super::subject::{is_internal_subject_label, subject_link};
use pg_snapshot::{DiagnosticLevel, FwClass, FwSubjectStatus};

/// The report's `schema` id.
pub const GRAMMAR_HEALTH_SCHEMA: &str = "pangloss.grammar-health";
pub const GRAMMAR_HEALTH_SCHEMA_VERSION: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrammarHealthReportErrorCode {
    MalformedJson,
    InvalidShape,
    MissingField,
    InvalidField,
    UnsupportedSchemaVersion,
    MissingSubjects,
    InvalidDiagnostic,
    Serialization,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrammarHealthReportError {
    pub code: GrammarHealthReportErrorCode,
    pub diagnostic_index: Option<usize>,
    pub field: Option<String>,
    pub message: String,
}

impl std::fmt::Display for GrammarHealthReportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for GrammarHealthReportError {}

impl std::fmt::Display for GrammarHealthReportErrorCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::MalformedJson => "malformed_json",
            Self::InvalidShape => "invalid_shape",
            Self::MissingField => "missing_field",
            Self::InvalidField => "invalid_field",
            Self::UnsupportedSchemaVersion => "unsupported_schema_version",
            Self::MissingSubjects => "missing_subjects",
            Self::InvalidDiagnostic => "invalid_diagnostic",
            Self::Serialization => "serialization",
        };
        formatter.write_str(name)
    }
}

/// The sole validated in-memory grammar-health report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrammarHealthReport {
    diagnostics: Vec<GrammarHealthDiagnostic>,
    fieldworks_project: FieldWorksProject,
    locale: String,
    fst_checked: bool,
    fst_check_error: Option<String>,
}

impl GrammarHealthReport {
    pub fn new(
        diagnostics: Vec<GrammarHealthDiagnostic>,
    ) -> Result<Self, GrammarHealthReportError> {
        let report = Self {
            diagnostics,
            fieldworks_project: FieldWorksProject::default(),
            locale: "en".to_string(),
            fst_checked: false,
            fst_check_error: None,
        }
        .with_fieldworks_project(FieldWorksProject::default());
        Self::validated(report.diagnostics, report.fieldworks_project)
    }

    fn validated(
        diagnostics: Vec<GrammarHealthDiagnostic>,
        fieldworks_project: FieldWorksProject,
    ) -> Result<Self, GrammarHealthReportError> {
        let mut metadata = std::collections::HashMap::new();
        for (diagnostic_index, diagnostic) in diagnostics.iter().enumerate() {
            validate_diagnostic(diagnostic, diagnostic_index)?;
            let details = (
                &diagnostic.group_name,
                diagnostic.blocks_fst,
                &diagnostic.fst_reason,
                diagnostic.level,
                diagnostic.origin,
                &diagnostic.explanation,
                &diagnostic.help_path,
                &diagnostic.help_body,
                &diagnostic.fieldworks_places,
            );
            if metadata
                .insert(diagnostic.code.wire(), details)
                .is_some_and(|previous| previous != details)
            {
                return Err(report_error(
                    GrammarHealthReportErrorCode::InvalidDiagnostic,
                    Some(diagnostic_index),
                    Some("code"),
                    "conflicting metadata for one code".to_string(),
                ));
            }
        }
        Ok(Self {
            diagnostics,
            fieldworks_project,
            locale: "en".to_string(),
            fst_checked: false,
            fst_check_error: None,
        })
    }

    pub fn with_fieldworks_project(mut self, fieldworks_project: FieldWorksProject) -> Self {
        let fieldworks_project = fieldworks_project.normalized();
        for diagnostic in &mut self.diagnostics {
            for subject in &mut diagnostic.subjects {
                subject.fieldworks = subject_link(
                    subject.status,
                    subject.kind,
                    subject.guid.as_deref(),
                    subject.opens_in.as_ref(),
                    fieldworks_project.name.as_deref(),
                );
            }
        }
        self.fieldworks_project = fieldworks_project;
        self
    }

    /// Marks a report whose caller has also run FST capability analysis.
    pub fn with_fst_checked(mut self) -> Self {
        self.fst_checked = true;
        self.fst_check_error = None;
        self
    }

    /// Retains why an attempted FST check could not finish, without losing author findings.
    pub fn with_fst_check_error(mut self, reason: String) -> Self {
        self.fst_checked = false;
        self.fst_check_error = Some(reason);
        self
    }

    pub fn fst_checked(&self) -> bool {
        self.fst_checked
    }

    pub fn fst_blocking_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.blocks_fst)
            .count()
    }

    pub fn diagnostics(&self) -> &[GrammarHealthDiagnostic] {
        &self.diagnostics
    }

    pub fn len(&self) -> usize {
        self.diagnostics.len()
    }

    pub fn is_empty(&self) -> bool {
        self.diagnostics.is_empty()
    }

    pub fn to_json(&self) -> Result<String, GrammarHealthReportError> {
        serde_json::to_string_pretty(self).map_err(|error| GrammarHealthReportError {
            code: GrammarHealthReportErrorCode::Serialization,
            diagnostic_index: None,
            field: None,
            message: error.to_string(),
        })
    }

    pub fn from_json(json: &str) -> Result<Self, GrammarHealthReportError> {
        let value: serde_json::Value = serde_json::from_str(json).map_err(|error| {
            report_error(
                GrammarHealthReportErrorCode::MalformedJson,
                None,
                None,
                error.to_string(),
            )
        })?;
        let object = value.as_object().ok_or_else(|| {
            report_error(
                GrammarHealthReportErrorCode::InvalidShape,
                None,
                None,
                "grammar-health report must be an object".to_string(),
            )
        })?;
        let schema = required_field::<String>(object, "schema", None)?;
        if schema != GRAMMAR_HEALTH_SCHEMA {
            return Err(report_error(
                GrammarHealthReportErrorCode::InvalidShape,
                None,
                Some("schema"),
                format!("unexpected schema {schema}; expected {GRAMMAR_HEALTH_SCHEMA}"),
            ));
        }
        let schema_version = required_field::<u32>(object, "schemaVersion", None)?;
        if schema_version != GRAMMAR_HEALTH_SCHEMA_VERSION {
            return Err(report_error(
                GrammarHealthReportErrorCode::UnsupportedSchemaVersion,
                None,
                Some("schemaVersion"),
                format!(
                    "unsupported grammar-health schema version {schema_version}; expected {GRAMMAR_HEALTH_SCHEMA_VERSION}"
                ),
            ));
        }
        let fieldworks_project = required_field(object, "fieldworks_project", None)?;
        let diagnostic_values =
            required_field::<Vec<serde_json::Value>>(object, "diagnostics", None)?;
        let mut diagnostics = Vec::with_capacity(diagnostic_values.len());
        for (diagnostic_index, value) in diagnostic_values.into_iter().enumerate() {
            diagnostics.push(decode_diagnostic(value, diagnostic_index)?);
        }
        let locale = required_field::<String>(object, "locale", None)?;
        if locale.trim().is_empty() {
            return Err(report_error(
                GrammarHealthReportErrorCode::InvalidField,
                None,
                Some("locale"),
                "missing advice locale".to_string(),
            ));
        }
        let summary: Vec<GrammarHealthSummaryRow> = required_field(object, "summary", None)?;
        let mut report = Self::validated(diagnostics, fieldworks_project)?;
        report.locale = locale;
        report.fst_checked = required_field(object, "fst_checked", None)?;
        report.fst_check_error = required_field(object, "fst_check_error", None)?;
        if report.fst_checked && report.fst_check_error.is_some()
            || report
                .fst_check_error
                .as_deref()
                .is_some_and(|reason| reason.trim().is_empty())
        {
            return Err(report_error(
                GrammarHealthReportErrorCode::InvalidField,
                None,
                Some("fst_check_error"),
                "inconsistent FST check status".to_string(),
            ));
        }
        if report.fieldworks_project.clone().normalized() != report.fieldworks_project {
            return Err(report_error(
                GrammarHealthReportErrorCode::InvalidField,
                None,
                Some("fieldworks_project"),
                "inconsistent project identity".to_string(),
            ));
        }
        if summary != report.summary() {
            return Err(report_error(
                GrammarHealthReportErrorCode::InvalidField,
                None,
                Some("summary"),
                "summary does not agree with diagnostics".to_string(),
            ));
        }
        for (index, diagnostic) in report.diagnostics.iter().enumerate() {
            for subject in &diagnostic.subjects {
                if subject.fieldworks
                    != subject_link(
                        subject.status,
                        subject.kind,
                        subject.guid.as_deref(),
                        subject.opens_in.as_ref(),
                        report.fieldworks_project.name.as_deref(),
                    )
                {
                    return Err(report_error(
                        GrammarHealthReportErrorCode::InvalidDiagnostic,
                        Some(index),
                        Some("fieldworks"),
                        "navigation does not agree with subject and project".to_string(),
                    ));
                }
            }
        }
        Ok(report)
    }

    fn summary(&self) -> Vec<GrammarHealthSummaryRow> {
        let mut rows = std::collections::BTreeMap::<String, GrammarHealthSummaryRow>::new();
        for diagnostic in &self.diagnostics {
            rows.entry(diagnostic.code.wire().to_string())
                .and_modify(|row| row.count += 1)
                .or_insert_with(|| GrammarHealthSummaryRow {
                    code: diagnostic.code.wire().to_string(),
                    group_name: diagnostic.group_name.clone(),
                    level: diagnostic.level,
                    blocks_fst: diagnostic.blocks_fst,
                    fst_reason: diagnostic.fst_reason.clone(),
                    count: 1,
                });
        }
        rows.into_values().collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GrammarHealthSummaryRow {
    pub code: String,
    pub group_name: String,
    pub level: DiagnosticLevel,
    pub count: usize,
    pub blocks_fst: bool,
    pub fst_reason: Option<String>,
}

impl std::ops::Deref for GrammarHealthReport {
    type Target = [GrammarHealthDiagnostic];

    fn deref(&self) -> &Self::Target {
        self.diagnostics()
    }
}

impl serde::Serialize for GrammarHealthReport {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        #[derive(serde::Serialize)]
        struct Wire<'a> {
            schema: &'static str,
            #[serde(rename = "schemaVersion")]
            schema_version: u32,
            fst_checked: bool,
            fst_check_error: &'a Option<String>,
            locale: &'a str,
            fieldworks_project: &'a FieldWorksProject,
            summary: Vec<GrammarHealthSummaryRow>,
            diagnostics: &'a [GrammarHealthDiagnostic],
        }

        Wire {
            schema: GRAMMAR_HEALTH_SCHEMA,
            schema_version: GRAMMAR_HEALTH_SCHEMA_VERSION,
            fst_checked: self.fst_checked,
            fst_check_error: &self.fst_check_error,
            locale: &self.locale,
            fieldworks_project: &self.fieldworks_project,
            summary: self.summary(),
            diagnostics: &self.diagnostics,
        }
        .serialize(serializer)
    }
}

fn report_error(
    code: GrammarHealthReportErrorCode,
    diagnostic_index: Option<usize>,
    field: Option<&str>,
    message: String,
) -> GrammarHealthReportError {
    GrammarHealthReportError {
        code,
        diagnostic_index,
        field: field.map(str::to_string),
        message,
    }
}

fn required_field<T: serde::de::DeserializeOwned>(
    object: &serde_json::Map<String, serde_json::Value>,
    field: &str,
    diagnostic_index: Option<usize>,
) -> Result<T, GrammarHealthReportError> {
    let value = object.get(field).ok_or_else(|| {
        report_error(
            GrammarHealthReportErrorCode::MissingField,
            diagnostic_index,
            Some(field),
            format!("missing field {field}"),
        )
    })?;
    serde_json::from_value(value.clone()).map_err(|error| {
        report_error(
            GrammarHealthReportErrorCode::InvalidField,
            diagnostic_index,
            Some(field),
            error.to_string(),
        )
    })
}

fn decode_diagnostic(
    value: serde_json::Value,
    diagnostic_index: usize,
) -> Result<GrammarHealthDiagnostic, GrammarHealthReportError> {
    let object = value.as_object().ok_or_else(|| {
        report_error(
            GrammarHealthReportErrorCode::InvalidShape,
            Some(diagnostic_index),
            None,
            "diagnostic must be an object".to_string(),
        )
    })?;
    let level: DiagnosticLevel = required_field(object, "level", Some(diagnostic_index))?;
    let code: GrammarHealthCode = required_field(object, "code", Some(diagnostic_index))?;
    let group_name = required_field(object, "group_name", Some(diagnostic_index))?;
    let origin = required_field(object, "origin", Some(diagnostic_index))?;
    let message = required_field(object, "description", Some(diagnostic_index))?;
    let guidance = required_field(object, "guidance", Some(diagnostic_index))?;
    let subject_values: Vec<serde_json::Value> =
        required_field(object, "subjects", Some(diagnostic_index))?;
    for subject in &subject_values {
        let kind = subject
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if kind
            != serde_json::to_value(FwClass::from_wire(kind))
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default()
        {
            return Err(report_error(
                GrammarHealthReportErrorCode::InvalidField,
                Some(diagnostic_index),
                Some("subjects.kind"),
                "unsupported subject kind".to_string(),
            ));
        }
    }
    let subjects =
        serde_json::from_value(serde_json::Value::Array(subject_values)).map_err(|error| {
            report_error(
                GrammarHealthReportErrorCode::InvalidField,
                Some(diagnostic_index),
                Some("subjects"),
                error.to_string(),
            )
        })?;
    let explanation = required_field(object, "explanation", Some(diagnostic_index))?;
    let help_path = required_field(object, "help_path", Some(diagnostic_index))?;
    let help_body = required_field(object, "help_body", Some(diagnostic_index))?;
    let fieldworks_places = required_field(object, "fieldworks_places", Some(diagnostic_index))?;
    let title: String = required_field(object, "title", Some(diagnostic_index))?;
    let diagnostic = GrammarHealthDiagnostic {
        blocks_fst: required_field(object, "blocks_fst", Some(diagnostic_index))?,
        fst_reason: required_field(object, "fst_reason", Some(diagnostic_index))?,
        level,
        code,
        group_name,
        origin,
        message,
        guidance,
        explanation,
        help_path,
        help_body,
        fieldworks_places,
        subjects,
    };
    let scope: String = required_field(object, "scope", Some(diagnostic_index))?;
    if title != diagnostic.group_name || scope != diagnostic.scope() {
        return Err(report_error(
            GrammarHealthReportErrorCode::InvalidDiagnostic,
            Some(diagnostic_index),
            Some("scope/title"),
            "scope or title does not agree with diagnostic".to_string(),
        ));
    }
    Ok(diagnostic)
}

fn validate_diagnostic(
    diagnostic: &GrammarHealthDiagnostic,
    diagnostic_index: usize,
) -> Result<(), GrammarHealthReportError> {
    let prefix = format!(
        "grammar-health diagnostic {diagnostic_index} ({})",
        diagnostic.code.wire()
    );
    let missing = |field: &'static str, message: String| {
        Err(report_error(
            GrammarHealthReportErrorCode::InvalidDiagnostic,
            Some(diagnostic_index),
            Some(field),
            message,
        ))
    };
    let code = diagnostic.code.wire();
    if code.is_empty()
        || code.contains("..")
        || !code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return missing("code", format!("{prefix}: invalid diagnostic code"));
    }
    if diagnostic.blocks_fst != diagnostic.fst_reason.is_some()
        || diagnostic
            .fst_reason
            .as_deref()
            .is_some_and(|reason| reason.trim().is_empty())
        || (registered_diagnostic_codes().any(|known| known == diagnostic.code)
            && diagnostic.blocks_fst != diagnostic.code.fst_reason().is_some())
    {
        return missing(
            "blocks_fst/fst_reason",
            format!("{prefix}: inconsistent FST label"),
        );
    }
    if diagnostic.message.trim().is_empty() {
        return missing("description", format!("{prefix}: missing description"));
    }
    if diagnostic.group_name.trim().is_empty() {
        return missing("group_name", format!("{prefix}: missing group_name"));
    }
    if diagnostic.subjects.is_empty() {
        return missing("subjects", format!("{prefix}: no structured subject"));
    }
    let advice_presence = [
        diagnostic.explanation.is_some(),
        diagnostic.guidance.is_some(),
        diagnostic.help_path.is_some(),
    ];
    if (advice_presence.iter().any(|present| *present)
        || diagnostic.help_body.is_some()
        || !diagnostic.fieldworks_places.is_empty())
        && !advice_presence.iter().all(|present| *present)
    {
        return missing(
            "advice",
            format!("{prefix}: incomplete owned diagnostic advice"),
        );
    }
    if diagnostic_advice(&diagnostic.code).is_some()
        && (diagnostic.explanation.is_none()
            || diagnostic.guidance.is_none()
            || diagnostic.help_path.is_none())
    {
        return missing(
            "advice",
            format!("{prefix}: missing owned diagnostic advice"),
        );
    }
    for (field, text) in [
        ("explanation", &diagnostic.explanation),
        ("guidance", &diagnostic.guidance),
        ("help_body", &diagnostic.help_body),
    ] {
        if text.as_deref().is_some_and(|text| text.trim().is_empty()) {
            return missing(field, format!("{prefix}: blank {field}"));
        }
    }
    if let Some(path) = &diagnostic.help_path {
        if path != &format!("docs/diagnostics/{code}.md") {
            return missing(
                "help_path",
                format!("{prefix}: help path does not identify its code page"),
            );
        }
    }
    if diagnostic
        .fieldworks_places
        .iter()
        .any(|place| place.tool.trim().is_empty())
    {
        return missing(
            "fieldworks_places",
            format!("{prefix}: missing FieldWorks tool"),
        );
    }
    for (subject_index, subject) in diagnostic.subjects.iter().enumerate() {
        if (subject.kind == FwClass::Project)
            != (subject.status == FwSubjectStatus::ProjectSettings)
            || (subject.status == FwSubjectStatus::ProjectSettings
                && (subject.guid.is_some() || subject.opens_in.is_some()))
            || (subject.status == FwSubjectStatus::UnresolvedReference
                && (subject.opens_in.is_some()
                    || subject
                        .guid
                        .as_deref()
                        .is_none_or(|id| id.trim().is_empty())))
        {
            return missing("status", format!("{prefix}: inconsistent subject status"));
        }
        let subject_prefix = format!("{prefix} subject {subject_index}");
        if subject
            .opens_in
            .as_ref()
            .is_some_and(|target| target.tool.trim().is_empty())
        {
            return missing("opens_in.tool", format!("{subject_prefix}: missing tool"));
        }
        if subject.title.trim().is_empty() {
            return missing("title", format!("{subject_prefix}: missing title"));
        }
        if subject
            .internal_id
            .as_deref()
            .is_some_and(|internal_id| internal_id.trim().is_empty())
        {
            return missing(
                "internal_id",
                format!("{subject_prefix}: missing internal_id"),
            );
        }
        match &subject.fieldworks {
            FieldWorksLink::Available { guid, tool, url } => {
                if pg_snapshot::canonical_guid(guid).is_none() {
                    return missing("fieldworks.guid", format!("{subject_prefix}: invalid GUID"));
                }
                if tool.trim().is_empty() {
                    return missing("fieldworks.tool", format!("{subject_prefix}: missing tool"));
                }
                if url.trim().is_empty() {
                    return missing("fieldworks.url", format!("{subject_prefix}: missing URL"));
                }
            }
            FieldWorksLink::Unavailable { .. } => {}
        }
        if is_internal_subject_label(&subject.title) {
            return missing(
                "title",
                format!("{subject_prefix}: title must be a human-readable subject name"),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
