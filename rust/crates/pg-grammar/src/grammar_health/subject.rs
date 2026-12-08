//! The structured item a grammar-health diagnostic references.

use super::link::{FieldWorksLink, FieldWorksUnavailableReason};
use crate::grammar_health_presentation::fieldworks_link;
use pg_snapshot::{FwClass, FwObjectRef, FwOpenTarget, FwSubjectStatus};

/// One structured item a grammar-health diagnostic references. `title` is the only identity a human
/// report should display; `internal_id` is retained solely for tooling and navigation joins.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GrammarHealthSubject {
    pub kind: FwClass,
    pub status: FwSubjectStatus,
    pub field: Option<String>,
    pub source_class: Option<String>,
    pub title: String,
    pub subtitle: Option<String>,
    pub guid: Option<String>,
    pub internal_id: Option<String>,
    /// Where FieldWorks opens this subject when its kind alone cannot say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens_in: Option<FwOpenTarget>,
    pub fieldworks: FieldWorksLink,
}

/// Only the `prefix#N` forms this crate mints as internal ids; authored names are never rejected.
pub(super) fn is_internal_subject_label(title: &str) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    let Some((prefix, suffix)) = lower.split_once('#') else {
        return false;
    };
    let digit_count = suffix.bytes().take_while(u8::is_ascii_digit).count();
    ["char_def", "lex_entry", "mrule", "morph_rule", "table"].contains(&prefix)
        && digit_count > 0
        && (digit_count == suffix.len() || suffix[digit_count..].starts_with(':'))
}

impl GrammarHealthSubject {
    pub(super) fn from_source(mut source: FwObjectRef) -> Self {
        if source.status == FwSubjectStatus::Object && source.opens_in.is_none() {
            source.opens_in = crate::grammar_health_presentation::open_target_for_raw_class(
                source.source_class.as_deref(),
                source.guid.as_deref(),
            );
        }
        let title = source
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map_or_else(|| unnamed_subject_title(source.class), str::to_string);
        let guid = source.guid;
        let fieldworks = subject_link(
            source.status,
            source.class,
            guid.as_deref(),
            source.opens_in.as_ref(),
            None,
        );
        Self {
            kind: source.class,
            status: source.status,
            field: source.field,
            source_class: source.source_class,
            title,
            subtitle: None,
            fieldworks,
            guid,
            internal_id: None,
            opens_in: source.opens_in,
        }
    }

    pub(super) fn render_location(&self, include_guid: bool) -> String {
        let mut text = self.title.clone();
        if let Some(subtitle) = self.subtitle.as_deref().filter(|text| !text.is_empty()) {
            text.push_str(" (");
            text.push_str(subtitle);
            text.push(')');
        }
        if include_guid {
            match self.fieldworks.guid() {
                Some(guid) => {
                    text.push_str(" [guid ");
                    text.push_str(guid);
                    text.push(']');
                }
                None => text.push_str(" [guid unavailable]"),
            }
        }
        match &self.fieldworks {
            FieldWorksLink::Available { url, .. } => {
                text.push_str(" [");
                text.push_str(url);
                text.push(']');
            }
            FieldWorksLink::Unavailable { reason, .. } => {
                text.push_str(" [FieldWorks link unavailable: ");
                text.push_str(reason.message());
                text.push(']');
            }
        }
        text
    }
}

pub(super) fn subject_link(
    status: FwSubjectStatus,
    class: FwClass,
    guid: Option<&str>,
    target: Option<&FwOpenTarget>,
    project: Option<&str>,
) -> FieldWorksLink {
    match status {
        FwSubjectStatus::Object => fieldworks_link(class, guid, target, project),
        FwSubjectStatus::UnresolvedReference => FieldWorksLink::Unavailable {
            reason: FieldWorksUnavailableReason::UnresolvedReference,
            guid: guid.map(str::to_string),
        },
        FwSubjectStatus::ProjectSettings => FieldWorksLink::Unavailable {
            reason: FieldWorksUnavailableReason::ProjectSettings,
            guid: None,
        },
    }
}

/// A FieldWorks item left unnamed there is still reported, as "Unnamed affix template" etc.
fn unnamed_subject_title(kind: FwClass) -> String {
    format!(
        "Unnamed {}",
        crate::grammar_health::import_catalog::fieldworks_subject_kind_label(kind)
    )
}

#[cfg(test)]
mod tests;
