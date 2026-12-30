//! Native/CLI-only IR export types and builder for `--translate=ir` (0 bytes in `pg-wasm`).

use pg_grammar_model::sem_op::{SemOp, SemOpSource};
use serde::Serialize;

use crate::lexicon::Lexicon;
use crate::matching::{Cover, Word};
use crate::meaning_node::{
    BuildConflict, ConcordNote, LexHead, MeaningNode, NodeBuildInput, NodePieceInput, NomHead,
    NominalNode, PosCat, RealizationTier,
};
use crate::node_builder::build_meaning_node;
use crate::readings::{sem_source_str, NotSaid, Rank, Source, Way};
use crate::sorted::insert_new;
use crate::{Kind, Piece};

#[cfg(feature = "schema")]
fn sem_ops_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "array",
        "items": {"type": "object"}
    })
}

/// Native/CLI-only IR record for one piece of a reading (0 bytes in `pg-wasm`).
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

/// Native/CLI-only gloss-independent IR entry for one reading (0 bytes in `pg-wasm`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationIrReading"))]
#[serde(rename_all = "camelCase")]
pub struct IrReading {
    // --- Existing Slice 3 fields (unchanged names, types, semantics) ---
    pub reading_id: String,
    pub source: Source,
    pub analyses: Vec<usize>,
    pub is_uncertain: bool,
    pub n_unmapped_tags: usize,
    pub n_slot_conflicts: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complex_form_id: Option<String>,
    pub pieces: Vec<IrPiece>,

    // --- Slice 4 append-only optional fields ---
    /// Gloss-independent scoped layer tree built from `pieces[].semOps`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning_node: Option<MeaningNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realization_tier: Option<RealizationTier>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub concord_absorbed: Vec<ConcordNote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub build_conflicts: Vec<BuildConflict>,
}

/// Per-way IR payload kept until rows are merged and truncated.
#[derive(Clone)]
pub(crate) struct IrWay {
    pub n_unmapped_tags: usize,
    pub n_slot_conflicts: usize,
    pub complex_form_id: Option<String>,
    pub pieces: Vec<IrPiece>,
    pub meaning_node: Option<MeaningNode>,
    pub realization_tier: Option<RealizationTier>,
    pub concord_absorbed: Vec<ConcordNote>,
    pub build_conflicts: Vec<BuildConflict>,
}

pub(crate) fn kind_str(kind: Kind) -> &'static str {
    match kind {
        Kind::Stem => "stem",
        Kind::Derivational => "derivational",
        Kind::Inflectional => "inflectional",
        Kind::Unclassified => "unclassified",
    }
}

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

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_ir_way(
    lexicon: &Lexicon,
    word: &Word,
    cover: &Cover,
    head_entry: &str,
    head_msa: Option<&str>,
    head_sense_id: Option<String>,
    n_unmapped_tags: usize,
    n_slot_conflicts: usize,
    pieces: Vec<IrPiece>,
    source: Source,
    not_said: &[NotSaid],
) -> IrWay {
    let repeats: Vec<usize> = word.repeats().collect();
    let secondaries = word.circumfix_secondaries();
    let stem_piece = word.pieces.iter().find(|p| p.kind == Kind::Stem);
    let head_pos = head_msa
        .and_then(|msa| lexicon.pos_cat(head_entry, msa))
        .or_else(|| {
            stem_piece.and_then(|p| lexicon.pos_cat(lexicon.entry_of(&p.entry, &p.msa), &p.msa))
        })
        .unwrap_or(PosCat::Other);
    let head = LexHead {
        entry: head_entry.to_string(),
        msa: head_msa.map(str::to_string),
        sense_id: head_sense_id,
        complex_form_id: cover.entry.map(str::to_string),
        is_proper_name: head_pos == PosCat::ProperNoun,
        root_key: stem_piece.and_then(|p| p.root.clone()),
    };

    let mut node_pieces = Vec::new();
    for (i, piece) in word.pieces.iter().enumerate() {
        if cover.covered.contains(&i) || repeats.contains(&i) || piece.kind == Kind::Stem {
            continue;
        }
        let sem = lexicon.msa_sem_ops(&piece.msa);
        let ir_match = pieces.iter().find(|ip| ip.piece == piece.place);
        let ops = ir_match
            .filter(|ip| !ip.sem_ops.is_empty())
            .map(|ip| ip.sem_ops.clone())
            .or_else(|| sem.and_then(|s| s.alternatives.first().cloned()))
            .unwrap_or_default();
        let sem_source = sem.map_or(SemOpSource::Unmapped, |s| s.source);
        let ambiguous = ir_match.is_some_and(|ip| ip.ambiguous) || sem.is_some_and(|s| s.ambiguous);
        node_pieces.push(NodePieceInput {
            place: piece.place,
            entry: piece.entry.clone(),
            msa: piece.msa.clone(),
            kind: piece.kind,
            position: piece.position,
            ops,
            sem_source,
            ambiguous,
            pos_transition: lexicon.msa_pos_transition(&piece.msa),
            is_circumfix_pair_secondary: secondaries.contains(&i),
        });
    }

    let built = build_meaning_node(&NodeBuildInput {
        head,
        head_pos,
        pieces: node_pieces,
    });

    let realization_tier = if source == Source::Literal
        || !built.conflicts.is_empty()
        || !built.unsupported_pieces.is_empty()
        || !built.deriv_depth_exceeded.is_empty()
        || !not_said.is_empty()
    {
        Some(RealizationTier::Tier3Fallback)
    } else if !built.concord_absorbed.is_empty() {
        Some(RealizationTier::Tier2Transparent)
    } else {
        Some(RealizationTier::Tier1Direct)
    };

    IrWay {
        n_unmapped_tags,
        n_slot_conflicts,
        complex_form_id: cover.entry.map(str::to_string),
        pieces,
        meaning_node: Some(built.node),
        realization_tier,
        concord_absorbed: built.concord_absorbed,
        build_conflicts: built.conflicts,
    }
}

struct IrGroup<'a> {
    source: Source,
    complex_form_id: Option<&'a str>,
    pieces: &'a [IrPiece],
    meaning_node: Option<&'a MeaningNode>,
    realization_tier: Option<RealizationTier>,
    concord_absorbed: &'a [ConcordNote],
    build_conflicts: &'a [BuildConflict],
    analyses: Vec<usize>,
    is_uncertain: bool,
    n_unmapped_tags: usize,
    n_slot_conflicts: usize,
}

/// Groups IR readings structurally so distinct empty-gloss analyses stay separate `r0`/`r1` rows.
pub(crate) fn build_ir_readings(ways: &[(Rank, Way)]) -> Vec<IrReading> {
    let mut groups: Vec<IrGroup<'_>> = Vec::new();
    for (_, way) in ways {
        let Some(ir) = way.ir.as_ref() else {
            continue;
        };
        let cf = ir.complex_form_id.as_deref();
        let pieces = ir.pieces.as_slice();
        let mn = ir.meaning_node.as_ref();
        let uncertain = !way.marks.uncertain.is_empty();
        let existing = groups.iter_mut().find(|g| {
            g.source == way.source
                && g.complex_form_id == cf
                && g.pieces == pieces
                && g.meaning_node == mn
        });
        match existing {
            Some(g) => {
                insert_new(&mut g.analyses, way.marks.analysis);
                g.is_uncertain |= uncertain;
                g.n_unmapped_tags = g.n_unmapped_tags.max(ir.n_unmapped_tags);
                g.n_slot_conflicts = g.n_slot_conflicts.max(ir.n_slot_conflicts);
                g.realization_tier = g.realization_tier.max(ir.realization_tier);
            }
            None => {
                groups.push(IrGroup {
                    source: way.source,
                    complex_form_id: cf,
                    pieces,
                    meaning_node: mn,
                    realization_tier: ir.realization_tier,
                    concord_absorbed: ir.concord_absorbed.as_slice(),
                    build_conflicts: ir.build_conflicts.as_slice(),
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
            meaning_node: g.meaning_node.cloned(),
            realization_tier: g.realization_tier,
            concord_absorbed: g.concord_absorbed.to_vec(),
            build_conflicts: g.build_conflicts.to_vec(),
        })
        .collect()
}

/// Prepends `Source::WordGloss` IR rows ahead of parsed IR readings and renumbers `reading_id`.
pub(crate) fn prepend_word_gloss_ir_readings(
    ir_readings: &mut Vec<IrReading>,
    entries: &[(Vec<usize>, bool)],
) {
    let mut merged: Vec<IrReading> = Vec::with_capacity(entries.len() + ir_readings.len());
    for (analyses, is_uncertain) in entries {
        merged.push(IrReading {
            reading_id: String::new(),
            source: Source::WordGloss,
            analyses: analyses.clone(),
            is_uncertain: *is_uncertain,
            n_unmapped_tags: 0,
            n_slot_conflicts: 0,
            complex_form_id: None,
            pieces: Vec::new(),
            meaning_node: None,
            realization_tier: Some(RealizationTier::Tier1Direct),
            concord_absorbed: Vec::new(),
            build_conflicts: Vec::new(),
        });
    }
    merged.append(ir_readings);
    for (idx, reading) in merged.iter_mut().enumerate() {
        reading.reading_id = format!("r{idx}");
    }
    *ir_readings = merged;
}

/// Builds the gloss-independent IR entry for an unparsed `name: true` fallback reading (`#1879`).
pub fn name_fallback_ir_reading(surface: &str) -> IrReading {
    IrReading {
        reading_id: "r0".to_string(),
        source: Source::Name,
        analyses: Vec::new(),
        is_uncertain: false,
        n_unmapped_tags: 0,
        n_slot_conflicts: 0,
        complex_form_id: None,
        pieces: Vec::new(),
        meaning_node: Some(MeaningNode::Nominal(NominalNode {
            head: Box::new(NomHead::Lex {
                head: LexHead {
                    entry: String::new(),
                    msa: None,
                    sense_id: None,
                    complex_form_id: None,
                    is_proper_name: true,
                    root_key: Some(surface.to_string()),
                },
            }),
            definiteness: None,
            number: None,
            loose_clusivity: None,
            owner: None,
            possessive_mark: false,
            cases: Vec::new(),
        })),
        realization_tier: Some(RealizationTier::Tier1Direct),
        concord_absorbed: Vec::new(),
        build_conflicts: Vec::new(),
    }
}
