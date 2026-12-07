//! The `project` snapshot section: identifying metadata that isn't part of the
//! phonology/morphology/lexicon proper.

use serde::{Deserialize, Serialize};

/// The `project` snapshot section.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    /// ← `LcmCache.ProjectId.Name` (`HCLoader.LoadLanguage`, HCLoader.cs:166,
    /// `m_language = new Language { Name = m_cache.ProjectId.Name }`).
    pub name: String,
    /// Vernacular writing system tags (ICU locale ids, e.g. `"sen"`), default first.
    /// ← `LangProject.CurrentVernacularWritingSystems` (the `VernacularDefaultWritingSystem`
    /// that `HCLoader` reads throughout, e.g. HCLoader.cs:542/584/811, is this list's first
    /// entry). Every writing-system tag used as a key in a `crate::common::WsForm` elsewhere
    /// in this snapshot is expected to appear in this list or `analysis_writing_systems`.
    pub vernacular_writing_systems: Vec<String>,
    /// Analysis writing system tags, default first. ← `LangProject.
    /// CurrentAnalysisWritingSystems` (the `BestAnalysisAlternative` that `HCLoader` reads for
    /// names/glosses/abbreviations throughout is resolved against this list).
    pub analysis_writing_systems: Vec<String>,
    /// Word-forming text elements of the default vernacular writing system, from the LDML
    /// `characters/exemplarCharacters` main set when the input was a `.fwbackup` (a bare `.fwdata`
    /// carries no LDML). Each entry is one text element (`a`, `ch`, `a\u{0303}`), NFD, as written.
    /// Empty means "unknown", never "none".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exemplar_characters: Vec<String>,
    /// LDML-derived display settings for the writing systems in the two lists above, one entry per tag whose
    /// `WritingSystemStore/<tag>.ldml` was read (a `.fwbackup`'s embedded copy or a `.fwdata`'s sibling store).
    /// A tag with no LDML has no entry; an entry's own fields are absent when its LDML says nothing. Display
    /// data for hosts only: it is not part of [`crate::Snapshot::grammar_hash`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writing_systems: Vec<WritingSystem>,
}

/// Script direction of a writing system, `WritingSystemDefinition.RightToLeftScript` in LibPalaso.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Ltr,
    Rtl,
}

/// One writing system's LDML-derived display settings. Every field but `tag` is absent when the LDML does not state it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WritingSystem {
    pub tag: String,
    /// The language's own name for itself: `localeDisplayNames/languages/language[@type=<language subtag>]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `layout/orientation/characterOrder`: `left-to-right` or `right-to-left`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    /// The first `special/sil:external-resources/sil:font` whose `types` include `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_font: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_without_exemplars_deserializes_to_empty() {
        let old =
            r#"{"name":"P","vernacularWritingSystems":["xx"],"analysisWritingSystems":["en"]}"#;
        let p: Project = serde_json::from_str(old).unwrap();
        assert!(p.exemplar_characters.is_empty());
    }
}
