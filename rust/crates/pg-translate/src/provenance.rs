//! Provenance (`explain`) and native-only gloss-independent IR (`ir`) types and helpers.

use serde::Serialize;

#[cfg(not(target_family = "wasm"))]
use pg_grammar_model::sem_op::SemOp;
use pg_grammar_model::sem_op::{SemOpSource, SemWarningCode};

#[cfg(not(target_family = "wasm"))]
use crate::lexicon::Lexicon;
#[cfg(not(target_family = "wasm"))]
use crate::readings::Source;
use crate::readings::{DropReason, ErrorReason, Why};
#[cfg(not(target_family = "wasm"))]
use crate::readings::{Rank, Way};
#[cfg(not(target_family = "wasm"))]
use crate::sorted::insert_new;
#[cfg(not(target_family = "wasm"))]
use crate::Kind;
#[cfg(not(target_family = "wasm"))]
use crate::Piece;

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

/// Native/CLI-only IR record for one piece of a reading (0 bytes in `pg-wasm`).
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationIrPiece"))]
#[serde(rename_all = "camelCase")]
pub struct IrPiece {
    pub piece: usize,
    pub entry: String,
    pub msa: String,
    pub kind: &'static str,
    #[cfg_attr(feature = "schema", schemars(schema_with = "sem_ops_schema"))]
    pub sem_ops: Vec<SemOp>,
    pub source: &'static str,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ambiguous: bool,
}

#[cfg(all(feature = "schema", not(target_family = "wasm")))]
fn sem_ops_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "array",
        "items": {"type": "object"}
    })
}

/// Native/CLI-only gloss-independent IR entry for one reading (0 bytes in `pg-wasm`).
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationIrReading"))]
#[serde(rename_all = "camelCase")]
pub struct IrReading {
    pub reading_id: String,
    pub source: Source,
    pub analyses: Vec<usize>,
    pub is_uncertain: bool,
    pub n_unmapped_tags: usize,
    pub n_slot_conflicts: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complex_form_id: Option<String>,
    pub pieces: Vec<IrPiece>,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone)]
pub(crate) struct IrWay {
    pub n_unmapped_tags: usize,
    pub n_slot_conflicts: usize,
    pub complex_form_id: Option<String>,
    pub pieces: Vec<IrPiece>,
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

#[cfg(not(target_family = "wasm"))]
pub(crate) fn kind_str(kind: Kind) -> &'static str {
    match kind {
        Kind::Stem => "stem",
        Kind::Derivational => "derivational",
        Kind::Inflectional => "inflectional",
        Kind::Unclassified => "unclassified",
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

#[cfg(not(target_family = "wasm"))]
struct IrGroup<'a> {
    source: Source,
    complex_form_id: Option<&'a str>,
    pieces: &'a [IrPiece],
    analyses: Vec<usize>,
    is_uncertain: bool,
    n_unmapped_tags: usize,
    n_slot_conflicts: usize,
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn build_ir_readings(ways: &[(Rank, Way)]) -> Vec<IrReading> {
    let mut groups: Vec<IrGroup<'_>> = Vec::new();
    for (_, way) in ways {
        let Some(ir) = way.ir.as_ref() else {
            continue;
        };
        let cf = ir.complex_form_id.as_deref();
        let pieces = ir.pieces.as_slice();
        let uncertain = !way.marks.uncertain.is_empty();
        let existing = groups
            .iter_mut()
            .find(|g| g.source == way.source && g.complex_form_id == cf && g.pieces == pieces);
        match existing {
            Some(g) => {
                insert_new(&mut g.analyses, way.marks.analysis);
                g.is_uncertain |= uncertain;
                g.n_unmapped_tags = g.n_unmapped_tags.max(ir.n_unmapped_tags);
                g.n_slot_conflicts = g.n_slot_conflicts.max(ir.n_slot_conflicts);
            }
            None => {
                groups.push(IrGroup {
                    source: way.source,
                    complex_form_id: cf,
                    pieces,
                    analyses: vec![way.marks.analysis],
                    is_uncertain: uncertain,
                    n_unmapped_tags: ir.n_unmapped_tags,
                    n_slot_conflicts: ir.n_slot_conflicts,
                });
            }
        }
    }
    groups
        .into_iter()
        .enumerate()
        .map(|(idx, g)| IrReading {
            reading_id: format!("r{idx}"),
            source: g.source,
            analyses: g.analyses,
            is_uncertain: g.is_uncertain,
            n_unmapped_tags: g.n_unmapped_tags,
            n_slot_conflicts: g.n_slot_conflicts,
            complex_form_id: g.complex_form_id.map(str::to_string),
            pieces: g.pieces.to_vec(),
        })
        .collect()
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn ir_piece_from_lexicon(lexicon: &Lexicon, piece: &Piece) -> IrPiece {
    let sem = lexicon.msa_sem_ops(&piece.msa);
    IrPiece {
        piece: piece.place,
        entry: piece.entry.clone(),
        msa: piece.msa.clone(),
        kind: kind_str(piece.kind),
        sem_ops: sem
            .and_then(|s| s.alternatives.first().cloned())
            .unwrap_or_default(),
        source: sem.map_or("unmapped", |s| sem_source_str(s.source)),
        ambiguous: sem.is_some_and(|s| s.ambiguous),
    }
}
