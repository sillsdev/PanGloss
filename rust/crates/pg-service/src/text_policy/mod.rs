//! Language text-policy (`pangloss-text-policy/v1`): schema types, 3-layer sparse merge, and equivalence rewriting.

pub mod merge;
pub mod parse;
mod parse_values;
pub mod patch;
pub mod rewrite;
pub(crate) mod segment;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use serde::Serialize;

use crate::non_word_rules::NonWordRules;
pub use pg_analyzer::rewrite::{EquivalenceRule, PolicyCasePolicy, UnicodeNormalizationPolicy};

/// The `format` string required by every `pangloss-text-policy/v1` document.
pub const TEXT_POLICY_FORMAT: &str = "pangloss-text-policy/v1";
/// Maximum raw TOML size accepted for a text-policy document (`256 KiB`).
pub const MAX_TEXT_POLICY_BYTES: usize = 256 * 1024;
/// Maximum number of equivalence rules allowed in a document or effective policy.
pub const MAX_EQUIVALENCES: usize = 256;
/// Maximum number of entries allowed in a single policy list field.
pub const MAX_LIST_ENTRIES: usize = 1_024;

/// Layer that supplied the effective value for a policy field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum PolicyOrigin {
    #[default]
    Default,
    Pgpack,
    Workspace,
    Request,
}

/// Informational `[pack]` provenance metadata (PanGloss never fetches URLs).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PackPolicyInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Effective `[normalization]` settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct NormalizationPolicy {
    pub unicode: UnicodeNormalizationPolicy,
    pub case_policy: PolicyCasePolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_locale: Option<String>,
    #[serde(default)]
    pub equivalences: Vec<EquivalenceRule>,
}

/// Effective `[segmentation]` settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SegmentationPolicy {
    #[serde(default)]
    pub joiners: Vec<String>,
    #[serde(default)]
    pub strippable_edge_chars: Vec<String>,
}

impl SegmentationPolicy {
    fn has_scalar(list: &[String], ch: char) -> bool {
        list.iter().any(|entry| {
            let mut chars = entry.chars();
            chars.next() == Some(ch) && chars.next().is_none()
        })
    }

    /// Whether `ch` is listed as a single-scalar joiner in this policy.
    pub(crate) fn has_joiner(&self, ch: char) -> bool {
        Self::has_scalar(&self.joiners, ch)
    }

    /// Whether `ch` is listed as a single-scalar strippable edge character in this policy.
    pub(crate) fn has_strippable_edge_char(&self, ch: char) -> bool {
        Self::has_scalar(&self.strippable_edge_chars, ch)
    }
}

/// Effective `[contact_languages]` settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ContactLanguagesPolicy {
    #[serde(default)]
    pub ordered: Vec<String>,
}

/// Complete merged text policy after applying Layer 1 (default), Layer 2 (pgpack), and Layer 3 (workspace).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct EffectiveTextPolicy {
    pub format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub pack: PackPolicyInfo,
    pub normalization: NormalizationPolicy,
    pub segmentation: SegmentationPolicy,
    pub non_word_rules: NonWordRules,
    pub contact_languages: ContactLanguagesPolicy,
}

impl Default for EffectiveTextPolicy {
    fn default() -> Self {
        Self {
            format: TEXT_POLICY_FORMAT.to_string(),
            language: None,
            pack: PackPolicyInfo::default(),
            normalization: NormalizationPolicy::default(),
            segmentation: SegmentationPolicy::default(),
            non_word_rules: NonWordRules::text_policy_default(),
            contact_languages: ContactLanguagesPolicy::default(),
        }
    }
}

impl EffectiveTextPolicy {
    /// Canonical lowercase hex SHA-256 over the deterministic JSON serialization of this effective policy.
    #[inline(never)]
    pub fn canonical_sha256(&self) -> String {
        let bytes = serde_json::to_vec(self).expect("EffectiveTextPolicy serializes");
        crate::session_slot::sha256_hex(&bytes)
    }

    /// Whether every field equals the Layer-1 built-in default.
    #[inline(never)]
    pub fn is_default(&self) -> bool {
        self.format == TEXT_POLICY_FORMAT
            && self.language.is_none()
            && self.pack.url.is_none()
            && self.pack.sha256.is_none()
            && self.normalization.unicode == UnicodeNormalizationPolicy::Nfc
            && self.normalization.case_policy == PolicyCasePolicy::Preserve
            && self.normalization.case_locale.is_none()
            && self.normalization.equivalences.is_empty()
            && self.segmentation.joiners.is_empty()
            && self.segmentation.strippable_edge_chars.is_empty()
            && self.non_word_rules == NonWordRules::text_policy_default()
            && self.contact_languages.ordered.is_empty()
    }
}

/// Per-key provenance for `[pack]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PackPolicyProvenance {
    pub url: PolicyOrigin,
    pub sha256: PolicyOrigin,
}

/// Per-key provenance for `[normalization]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct NormalizationProvenance {
    pub unicode: PolicyOrigin,
    pub case_policy: PolicyOrigin,
    pub case_locale: PolicyOrigin,
    pub equivalences: PolicyOrigin,
}

/// Per-key provenance for `[segmentation]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SegmentationProvenance {
    pub joiners: PolicyOrigin,
    pub strippable_edge_chars: PolicyOrigin,
}

/// Per-key provenance for `[non_word_rules]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct NonWordRulesProvenance {
    pub no_letter: PolicyOrigin,
    pub urls: PolicyOrigin,
    pub emails: PolicyOrigin,
    pub mentions: PolicyOrigin,
    pub hashtags: PolicyOrigin,
    pub paths_and_dates: PolicyOrigin,
    pub all_caps: PolicyOrigin,
    pub camel_case: PolicyOrigin,
    pub snake_case: PolicyOrigin,
    pub digit_mixed: PolicyOrigin,
    pub emoji_mixed: PolicyOrigin,
    pub all_caps_min_len: PolicyOrigin,
}

/// Per-key provenance for `[contact_languages]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ContactLanguagesProvenance {
    pub ordered: PolicyOrigin,
}

/// Per-key provenance across all effective keys.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TextPolicyProvenance {
    pub language: PolicyOrigin,
    pub pack: PackPolicyProvenance,
    pub normalization: NormalizationProvenance,
    pub segmentation: SegmentationProvenance,
    pub non_word_rules: NonWordRulesProvenance,
    pub contact_languages: ContactLanguagesProvenance,
}

/// Sparse delta for a string list field (`joiners`, `strippable_edge_chars`, `contact_languages.ordered`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListDelta {
    Replace(Vec<String>),
    Modify {
        add: Vec<String>,
        remove: Vec<String>,
    },
}

/// Sparse delta for `[normalization].equivalences`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EquivalencesDelta {
    Replace(Vec<EquivalenceRule>),
    Modify {
        add: Vec<EquivalenceRule>,
        remove: Vec<String>,
    },
}

/// Sparse override for `[non_word_rules]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NonWordRulesDelta {
    pub no_letter: Option<bool>,
    pub urls: Option<bool>,
    pub emails: Option<bool>,
    pub mentions: Option<bool>,
    pub hashtags: Option<bool>,
    pub paths_and_dates: Option<bool>,
    pub all_caps: Option<bool>,
    pub camel_case: Option<bool>,
    pub snake_case: Option<bool>,
    pub digit_mixed: Option<bool>,
    pub emoji_mixed: Option<bool>,
    pub all_caps_min_len: Option<usize>,
}

/// Validated `pangloss-text-policy/v1` sparse policy document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextPolicyDelta {
    pub language: Option<String>,
    pub pack_url: Option<String>,
    pub pack_sha256: Option<String>,
    pub unicode: Option<UnicodeNormalizationPolicy>,
    pub case_policy: Option<PolicyCasePolicy>,
    pub case_locale: Option<String>,
    pub equivalences: Option<EquivalencesDelta>,
    pub joiners: Option<ListDelta>,
    pub strippable_edge_chars: Option<ListDelta>,
    pub non_word_rules: NonWordRulesDelta,
    pub contact_languages: Option<ListDelta>,
}

impl TextPolicyDelta {
    /// Parses and strictly validates a `pangloss-text-policy/v1` TOML document.
    pub fn from_text(text: &str) -> Result<Self, crate::envelope::ErrorBody> {
        parse::parse_text_policy(text)
    }
}

/// Immutable snapshot of the effective policy and provenance read by requests and `inputsStamp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextPolicySnapshot {
    pub effective: EffectiveTextPolicy,
    pub provenance: TextPolicyProvenance,
    pub source_sha256: String,
    /// `None` when `effective` equals Layer-1 default so `inputsStamp` stays unchanged.
    pub(crate) stamp_sha256: Option<String>,
    pub has_pgpack_baseline: bool,
    pub has_workspace_override: bool,
}

impl Default for TextPolicySnapshot {
    fn default() -> Self {
        let effective = EffectiveTextPolicy::default();
        let source_sha256 = effective.canonical_sha256();
        Self {
            effective,
            provenance: TextPolicyProvenance::default(),
            source_sha256,
            stamp_sha256: None,
            has_pgpack_baseline: false,
            has_workspace_override: false,
        }
    }
}

impl TextPolicySnapshot {
    /// Whether the effective policy matches Layer-1 defaults.
    pub fn is_default(&self) -> bool {
        self.stamp_sha256.is_none()
    }
}

/// One validation error reported by `textPolicy` in `mode: "validate"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TextPolicyValidationError {
    pub message: String,
    /// 1-based line number (counting `\n`-delimited lines after stripping an optional leading BOM).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// 1-based column number in Unicode scalar values on `line`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    /// Offending TOML key or rule name when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// Session state holding Layer 2 (`pgpack`) and Layer 3 (`workspace`) overrides plus the merged snapshot.
#[derive(Debug, Clone)]
pub(crate) struct TextPolicyState {
    pgpack_baseline: Option<TextPolicyDelta>,
    workspace_override: Option<TextPolicyDelta>,
    snapshot: Arc<TextPolicySnapshot>,
}

impl Default for TextPolicyState {
    fn default() -> Self {
        Self {
            pgpack_baseline: None,
            workspace_override: None,
            snapshot: Arc::new(TextPolicySnapshot::default()),
        }
    }
}

impl TextPolicyState {
    pub(crate) fn snapshot(&self) -> Arc<TextPolicySnapshot> {
        Arc::clone(&self.snapshot)
    }

    pub(crate) fn set_pgpack_baseline(
        &mut self,
        baseline: Option<TextPolicyDelta>,
    ) -> Result<(), crate::envelope::ErrorBody> {
        let next = merge::build_snapshot(baseline.as_ref(), self.workspace_override.as_ref())?;
        self.pgpack_baseline = baseline;
        self.snapshot = Arc::new(next);
        Ok(())
    }

    pub(crate) fn set_workspace_override(
        &mut self,
        override_doc: TextPolicyDelta,
    ) -> Result<(Arc<TextPolicySnapshot>, Arc<TextPolicySnapshot>), crate::envelope::ErrorBody>
    {
        let before = Arc::clone(&self.snapshot);
        let next = Arc::new(merge::build_snapshot(
            self.pgpack_baseline.as_ref(),
            Some(&override_doc),
        )?);
        self.workspace_override = Some(override_doc);
        self.snapshot = Arc::clone(&next);
        Ok((before, next))
    }

    pub(crate) fn preview_workspace_override(
        &self,
        override_doc: &TextPolicyDelta,
    ) -> Result<TextPolicySnapshot, crate::envelope::ErrorBody> {
        merge::build_snapshot(self.pgpack_baseline.as_ref(), Some(override_doc))
    }

    pub(crate) fn clear_workspace_override(
        &mut self,
    ) -> Result<(Arc<TextPolicySnapshot>, Arc<TextPolicySnapshot>), crate::envelope::ErrorBody>
    {
        let before = Arc::clone(&self.snapshot);
        let next = Arc::new(merge::build_snapshot(self.pgpack_baseline.as_ref(), None)?);
        self.workspace_override = None;
        self.snapshot = Arc::clone(&next);
        Ok((before, next))
    }
}
