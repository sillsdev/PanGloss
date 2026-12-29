//! Provenance (`explain`) types and shared source/error formatting helpers.

use serde::Serialize;

use pg_grammar_model::sem_op::{SemOpSource, SemWarningCode};

use crate::readings::{DropReason, ErrorReason, Why};

/// Per-piece provenance disposition reported in `explain` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationPieceOutcome"))]
#[serde(rename_all = "kebab-case")]
pub enum PieceOutcome {
    Said,
    CoveredByEntry,
    TransparentConcord,
    Dropped,
    NotSaid,
}

/// Detailed provenance for one piece of a reading, present only in `explain` mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationExplainPiece"))]
#[serde(rename_all = "camelCase")]
pub struct ExplainPiece {
    pub piece: usize,
    pub entry: String,
    pub msa: String,
    pub outcome: PieceOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sem_op_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_reason: Option<DropReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_said_why: Option<Why>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_reason: Option<ErrorReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covered_by_entry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Category of tie recorded in `explain` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationTieKind"))]
#[serde(rename_all = "kebab-case")]
pub enum TieKind {
    ComplexForm,
    SlotConflict,
    AmbiguousTag,
    AffixOrder,
}

/// A named tie between competing entries, pieces, or `SemOp` alternatives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationExplainTie"))]
#[serde(rename_all = "camelCase")]
pub struct ExplainTie {
    pub kind: TieKind,
    pub items: Vec<String>,
    pub reason: String,
}

/// Full per-reading provenance emitted when `translation: "explain"` is requested.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationReadingExplain"))]
#[serde(rename_all = "camelCase")]
pub struct ReadingExplain {
    pub pieces: Vec<ExplainPiece>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ties: Vec<ExplainTie>,
}

pub(crate) fn sem_source_str(source: SemOpSource) -> &'static str {
    match source {
        SemOpSource::FwCatalogId => "fw-catalog-id",
        SemOpSource::FwSlot => "fw-slot",
        SemOpSource::StdTag => "std-tag",
        SemOpSource::OverrideMap => "override-map",
        SemOpSource::Unmapped => "unmapped",
    }
}

pub(crate) fn warning_to_error(code: Option<SemWarningCode>) -> ErrorReason {
    match code {
        Some(SemWarningCode::MissingFwGloss) => ErrorReason::MissingFwGloss,
        Some(SemWarningCode::AmbiguousTag) => ErrorReason::AmbiguousTag,
        Some(SemWarningCode::UnsupportedDerivation) => ErrorReason::UnsupportedDerivation,
        _ => ErrorReason::UnmappedTag,
    }
}
