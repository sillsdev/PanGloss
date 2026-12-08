//! FieldWorks project and navigation-link types a diagnostic carries.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticOrigin {
    Check,
    Import,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldWorksProjectSource {
    Argument,
    FwdataPath,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FieldWorksProject {
    pub name: Option<String>,
    pub source: Option<FieldWorksProjectSource>,
}

impl FieldWorksProject {
    pub(super) fn normalized(self) -> Self {
        let name = self
            .name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty());
        let source = name
            .as_ref()
            .map(|_| self.source.unwrap_or(FieldWorksProjectSource::Argument));
        Self { name, source }
    }
}

/// Why a subject cannot be opened in FieldWorks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldWorksUnavailableReason {
    MissingProject,
    GuidNotRecorded,
    InvalidGuid,
    UnsupportedKind,
    UnresolvedReference,
    ProjectSettings,
}

impl FieldWorksUnavailableReason {
    pub const fn message(self) -> &'static str {
        match self {
            Self::MissingProject => "no FieldWorks project name supplied",
            Self::GuidNotRecorded => "source item has no FieldWorks GUID",
            Self::InvalidGuid => "source item has an invalid FieldWorks GUID",
            Self::UnsupportedKind => "source item has no verified FieldWorks tool",
            Self::UnresolvedReference => {
                "referenced item is absent or not usable as the expected class"
            }
            Self::ProjectSettings => "project-wide setting has no individual FieldWorks object",
        }
    }
}

/// Complete FieldWorks navigation state, resolved once while the subject is built.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FieldWorksLink {
    Available {
        guid: String,
        tool: String,
        url: String,
    },
    Unavailable {
        reason: FieldWorksUnavailableReason,
        guid: Option<String>,
    },
}

impl FieldWorksLink {
    pub fn guid(&self) -> Option<&str> {
        match self {
            Self::Available { guid, .. } => Some(guid),
            Self::Unavailable { guid, .. } => guid.as_deref(),
        }
    }
}

#[cfg(test)]
mod tests;
