//! The readings of a word, one row per text, best first.

use serde::Serialize;

#[cfg(not(target_family = "wasm"))]
use pg_grammar_model::sem_op::SemOp;
use pg_grammar_model::sem_op::{CompiledMsaSemantics, SemOpSource, SemWarningCode};

use crate::english::phrase;
use crate::lexicon::{Lexicon, Sense};
use crate::matching::{covers, Cover, Word};
use crate::meaning::{Meaning, Pos};
use crate::sorted::{insert_by, insert_new};
use crate::word_forms::HeadKind;
use crate::{gloss, Kind, Piece};

/// The most rows one word gets.
pub(crate) const MAX_READINGS: usize = 32;

/// Cap on Cartesian expansion of ambiguous `SemOp` alternatives per analysis.
const MAX_AMBIGUOUS_COMBOS: usize = 16;

/// Which level of translation detail to produce.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TranslateMode {
    #[default]
    Basic,
    Explain,
    Ir,
}

// The names and doc comments below are those of the service contract's schema.

/// Where a reading's text comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationSource"))]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// A lexicon entry's sense.
    Entry,
    /// An English phrase made from a sense and the labels of the other pieces.
    Composed,
    /// The pieces' glosses joined by hyphens.
    Literal,
}

/// Why a reading's text is in doubt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationDoubt"))]
#[serde(rename_all = "kebab-case")]
pub enum Uncertain {
    Literal,
    NotSaid,
    Tie,
    AffixOrder,
    IrregularForm,
    Ambiguous,
}

/// Why a piece is missing from the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationMissing"))]
#[serde(rename_all = "kebab-case")]
pub enum Why {
    NotComposed,
    NoGloss,
    /// Its gloss is a label that has no wording.
    UnknownLabel,
    /// Its label has multiple candidate `SemOp` readings.
    AmbiguousTag,
}

/// Typed root-cause attribution emitted in `explain` provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationErrorReason"))]
#[serde(rename_all = "kebab-case")]
pub enum ErrorReason {
    UnmappedTag,
    MissingFwGloss,
    UnsupportedDerivation,
    SlotConflict,
    AmbiguousTag,
}

/// A piece the text does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationNotSaid"))]
pub struct NotSaid {
    /// Its index in the analysis's `morphOccurrences`.
    pub piece: usize,
    pub why: Why,
}

/// Why a piece was left out on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationDrop"))]
#[serde(rename_all = "kebab-case")]
pub enum DropReason {
    Repeated,
}

/// A piece left out on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationDropped"))]
pub struct Dropped {
    /// Its index in the analysis's `morphOccurrences`.
    pub piece: usize,
    pub why: DropReason,
}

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

/// What one analysis of a row leaves in doubt or out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationMarks"))]
#[serde(rename_all = "camelCase")]
pub struct Marks {
    pub analysis: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertain: Vec<Uncertain>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_said: Vec<NotSaid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<Dropped>,
}

/// One row: a text, where it comes from and what it leaves open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationReading"))]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub text: String,
    pub source: Source,
    /// Indexes into `analyses`.
    pub analyses: Vec<usize>,
    pub senses: Vec<String>,
    /// Empty when one analysis leaves no doubt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertain: Vec<Uncertain>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_said: Vec<NotSaid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<Dropped>,
    /// Each analysis's marks, only when they differ; `notSaid` and `dropped` above are then absent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per_analysis: Vec<Marks>,
    /// Per-piece provenance and named ties, present only when `translation: "explain"` is requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explain: Option<ReadingExplain>,
}

/// Why an analysis has no row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationLeftOutReason"))]
#[serde(rename_all = "kebab-case")]
pub enum LeftOutReason {
    /// Its reading is literal, and another reading of the same stem says every piece.
    Literal,
}

/// An analysis without a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationLeftOut"))]
pub struct LeftOut {
    pub analysis: usize,
    pub why: LeftOutReason,
}

/// The rows of one word.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Translation {
    pub readings: Vec<Reading>,
    pub left_out: Vec<LeftOut>,
    pub truncated: bool,
    #[cfg(not(target_family = "wasm"))]
    pub ir_readings: Vec<IrReading>,
}

/// Fewest units, entry order (which is entry id order: the catalog keeps no other), sense, analysis.
type Rank = (usize, String, usize, usize);

/// One way to one text.
struct Way {
    text: String,
    source: Source,
    senses: Vec<String>,
    marks: Marks,
    explain: Option<ReadingExplain>,
    #[cfg(not(target_family = "wasm"))]
    ir: Option<IrWay>,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone)]
struct IrWay {
    n_unmapped_tags: usize,
    n_slot_conflicts: usize,
    complex_form_id: Option<String>,
    pieces: Vec<IrPiece>,
}

/// The readings of one word, given the pieces of each of its analyses.
pub fn translate(lexicon: &Lexicon, analyses: &[Vec<Piece>]) -> Translation {
    translate_with_mode(lexicon, analyses, TranslateMode::Basic)
}

/// The readings of one word with explicit detail mode (`Basic`, `Explain`, or native-only `Ir`).
pub fn translate_with_mode(
    lexicon: &Lexicon,
    analyses: &[Vec<Piece>],
    mode: TranslateMode,
) -> Translation {
    let mut ways: Vec<(Rank, Way)> = Vec::new();
    for (analysis, pieces) in analyses.iter().enumerate() {
        let word = Word::new(lexicon, pieces);
        for cover in covers(lexicon, &word) {
            read(lexicon, &word, &cover, analysis, mode, &mut ways);
        }
    }
    ways.sort_by(|a, b| a.0.cmp(&b.0));
    let stems: Vec<_> = analyses.iter().map(|a| stems_of(lexicon, a)).collect();
    let left_out = leave_out(&mut ways, &stems);
    let mut rows: Vec<Vec<Way>> = Vec::new();
    for (_, way) in ways {
        match rows.iter_mut().find(|row| row[0].text == way.text) {
            Some(row) => row.push(way),
            None => rows.push(vec![way]),
        }
    }
    let truncated = rows.len() > MAX_READINGS;
    let kept: Vec<Vec<Way>> = rows.into_iter().take(MAX_READINGS).collect();
    #[cfg(not(target_family = "wasm"))]
    let ir_readings = if mode == TranslateMode::Ir {
        kept.iter()
            .enumerate()
            .map(|(idx, group)| ir_reading(idx, group))
            .collect()
    } else {
        Vec::new()
    };
    Translation {
        readings: kept.into_iter().map(row).collect(),
        left_out,
        truncated,
        #[cfg(not(target_family = "wasm"))]
        ir_readings,
    }
}

#[cfg(not(target_family = "wasm"))]
fn ir_reading(idx: usize, ways: &[Way]) -> IrReading {
    let first = &ways[0];
    let mut analyses = Vec::new();
    for way in ways {
        insert_new(&mut analyses, way.marks.analysis);
    }
    let ir = first.ir.as_ref();
    IrReading {
        reading_id: format!("r{idx}"),
        source: first.source,
        analyses,
        is_uncertain: ways.iter().any(|w| !w.marks.uncertain.is_empty()),
        n_unmapped_tags: ir.map_or(0, |x| x.n_unmapped_tags),
        n_slot_conflicts: ir.map_or(0, |x| x.n_slot_conflicts),
        complex_form_id: ir.and_then(|x| x.complex_form_id.clone()),
        pieces: ir.map_or_else(Vec::new, |x| x.pieces.clone()),
    }
}

/// The stem entries of one analysis in written order; `None` when a stem cannot be told.
fn stems_of<'a>(lexicon: &'a Lexicon, pieces: &'a [Piece]) -> Option<Vec<(bool, &'a str)>> {
    let stems = pieces.iter().filter(|piece| piece.kind == Kind::Stem);
    let each = stems.map(|piece| match &piece.root {
        Some(root) => Some((false, root.as_str())),
        None => Some(lexicon.entry_of(&piece.entry, &piece.msa))
            .filter(|entry| !entry.is_empty())
            .map(|entry| (true, entry)),
    });
    each.collect()
}

/// Drops each literal way whose stems a way that says every piece has, and names the analyses left without one.
fn leave_out(ways: &mut Vec<(Rank, Way)>, stems: &[Option<Vec<(bool, &str)>>]) -> Vec<LeftOut> {
    let complete = |w: &Way| {
        w.source != Source::Literal
            && w.marks.not_said.is_empty()
            && !w.marks.uncertain.contains(&Uncertain::IrregularForm)
    };
    let said: Vec<usize> = ways
        .iter()
        .filter(|(_, way)| complete(way))
        .map(|(_, way)| way.marks.analysis)
        .collect();
    if said.is_empty() {
        return Vec::new();
    }
    let shared = |a: usize| stems[a].is_some() && said.iter().any(|&b| stems[a] == stems[b]);
    let goes = |way: &Way| way.source == Source::Literal && shared(way.marks.analysis);
    let mut analyses: Vec<usize> = Vec::new();
    for (_, way) in ways.iter().filter(|(_, way)| goes(way)) {
        insert_new(&mut analyses, way.marks.analysis);
    }
    ways.retain(|(_, way)| !goes(way));
    analyses.retain(|&a| !ways.iter().any(|(_, way)| way.marks.analysis == a));
    let why = LeftOutReason::Literal;
    let left = |analysis| LeftOut { analysis, why };
    analyses.into_iter().map(left).collect()
}

/// The ways to one text as a row; `ways` is not empty and is in rank order.
fn row(ways: Vec<Way>) -> Reading {
    let mut marks: Vec<Marks> = Vec::new();
    let doubt = |m: &Marks| (m.uncertain.len(), m.not_said.len());
    let mut senses: Vec<String> = Vec::new();
    for way in &ways {
        for sense in &way.senses {
            if !senses.contains(sense) {
                senses.push(sense.clone());
            }
        }
        match marks.binary_search_by_key(&way.marks.analysis, |m| m.analysis) {
            Ok(at) if doubt(&way.marks) < doubt(&marks[at]) => marks[at] = way.marks.clone(),
            Ok(_) => {}
            Err(at) => marks.insert(at, way.marks.clone()),
        }
    }
    let analyses: Vec<usize> = marks.iter().map(|m| m.analysis).collect();
    let same = marks.windows(2).all(|w| {
        (&w[0].uncertain, &w[0].not_said, &w[0].dropped)
            == (&w[1].uncertain, &w[1].not_said, &w[1].dropped)
    });
    let (uncertain, not_said, dropped, per_analysis) = if same {
        let shared = marks[0].clone();
        (
            shared.uncertain,
            shared.not_said,
            shared.dropped,
            Vec::new(),
        )
    } else if marks.iter().any(|m| m.uncertain.is_empty()) {
        (Vec::new(), Vec::new(), Vec::new(), marks)
    } else {
        let mut all = Vec::new();
        for &each in marks.iter().flat_map(|m| &m.uncertain) {
            insert_new(&mut all, each);
        }
        (all, Vec::new(), Vec::new(), marks)
    };
    let explain = ways[0].explain.clone();
    Reading {
        text: ways[0].text.clone(),
        source: ways[0].source,
        analyses,
        senses,
        uncertain,
        not_said,
        dropped,
        per_analysis,
        explain,
    }
}

/// The one stem of a word that has no derivation but repeats, which only its inflection goes around.
fn lone_stem<'a>(word: &Word<'a>) -> Option<&'a Piece> {
    let repeats: Vec<usize> = word.repeats().collect();
    let mut stem = None;
    for (i, piece) in word.pieces.iter().enumerate() {
        match piece.kind {
            Kind::Stem if stem.is_some() => return None,
            Kind::Stem => stem = Some(piece),
            Kind::Derivational if !repeats.contains(&i) => return None,
            Kind::Unclassified => return None,
            _ => {}
        }
    }
    stem
}

/// The senses of a piece's own entry.
fn senses_of<'a>(lexicon: &'a Lexicon, piece: &Piece) -> Vec<&'a Sense> {
    let entry = lexicon.entry_of(&piece.entry, &piece.msa);
    lexicon.senses(entry, Some(&piece.msa))
}

/// What an irregular form's gloss adds to the gloss of its main entry, as labels.
fn added_labels<'a>(piece: &'a Piece, sense: Option<&Sense>) -> Option<&'a str> {
    let own = piece.gloss.as_deref()?;
    let main = &sense?.gloss;
    // A label is set off by a full stop; "seen" is not "see" and the label "n".
    let after = own.strip_prefix(main.as_str());
    let after = after.filter(|rest| rest.starts_with('.'));
    let rest = after.or_else(|| {
        own.strip_suffix(main.as_str())
            .filter(|rest| rest.ends_with('.'))
    })?;
    Some(rest.trim_matches('.')).filter(|rest| !rest.is_empty())
}

fn sem_source_str(source: SemOpSource) -> &'static str {
    match source {
        SemOpSource::FwCatalogId => "fw-catalog-id",
        SemOpSource::FwSlot => "fw-slot",
        SemOpSource::StdTag => "std-tag",
        SemOpSource::OverrideMap => "override-map",
        SemOpSource::Unmapped => "unmapped",
    }
}

#[cfg(not(target_family = "wasm"))]
fn kind_str(kind: Kind) -> &'static str {
    match kind {
        Kind::Stem => "stem",
        Kind::Derivational => "derivational",
        Kind::Inflectional => "inflectional",
        Kind::Unclassified => "unclassified",
    }
}

fn warning_to_error(code: Option<SemWarningCode>) -> ErrorReason {
    match code {
        Some(SemWarningCode::MissingFwGloss) => ErrorReason::MissingFwGloss,
        Some(SemWarningCode::AmbiguousTag) => ErrorReason::AmbiguousTag,
        Some(SemWarningCode::UnsupportedDerivation) => ErrorReason::UnsupportedDerivation,
        _ => ErrorReason::UnmappedTag,
    }
}

#[derive(Clone)]
struct ResolvedPiece {
    meaning: Meaning,
    fills: u32,
    transparent_concord: bool,
    slot_conflict: bool,
    sem_source: Option<SemOpSource>,
    #[cfg(not(target_family = "wasm"))]
    ops: Vec<SemOp>,
    ambiguous: bool,
}

enum PieceEval {
    SkipCovered,
    SkipRepeated,
    SkipStem,
    Missing(Why, ErrorReason, Option<SemOpSource>, Option<String>),
    Choices(Vec<ResolvedPiece>),
}

/// The parts of speech and the inflection around one entry's sense.
#[derive(Clone)]
struct Around {
    meaning: Meaning,
    /// Each piece that says something, with the slots it fills.
    fills: Vec<(usize, u32)>,
    not_said: Vec<NotSaid>,
    /// Some piece or irregular form is to be said by the phrase.
    inflected: bool,
    ambiguous: bool,
    slot_conflict: bool,
    n_unmapped_tags: usize,
    n_slot_conflicts: usize,
    explain_pieces: Vec<ExplainPiece>,
    ties: Vec<ExplainTie>,
    #[cfg(not(target_family = "wasm"))]
    ir_pieces: Vec<IrPiece>,
}

fn pos_of(kind: Option<HeadKind>) -> Option<Pos> {
    kind.map(|k| match k {
        HeadKind::Verb => Pos::Verb,
        HeadKind::Noun => Pos::Noun,
        HeadKind::Adjective => Pos::Adjective,
    })
}

fn eval_piece(
    lexicon: &Lexicon,
    cover: &Cover,
    repeats: &[usize],
    i: usize,
    piece: &Piece,
    kind: Option<HeadKind>,
    pos: Option<Pos>,
) -> PieceEval {
    let variant = piece.kind == Kind::Stem && piece.infl_type.is_some();
    let covered = cover.covered.contains(&i);
    if covered {
        return PieceEval::SkipCovered;
    }
    if repeats.contains(&i) {
        return PieceEval::SkipRepeated;
    }
    if piece.kind == Kind::Stem && !variant {
        if cover.entry.is_some() {
            return PieceEval::Missing(
                Why::NotComposed,
                ErrorReason::UnsupportedDerivation,
                None,
                Some("unlinked compound stem".to_string()),
            );
        }
        return PieceEval::SkipStem;
    }

    match piece.kind {
        Kind::Derivational | Kind::Unclassified => PieceEval::Missing(
            Why::NotComposed,
            ErrorReason::UnsupportedDerivation,
            lexicon.msa_sem_ops(&piece.msa).map(|s| s.source),
            None,
        ),
        Kind::Stem => {
            let sense = senses_of(lexicon, piece).first().copied();
            let Some(labels) = added_labels(piece, sense) else {
                return PieceEval::SkipStem;
            };
            if kind.is_none() {
                return PieceEval::Missing(
                    Why::NotComposed,
                    ErrorReason::UnsupportedDerivation,
                    None,
                    None,
                );
            }
            match Meaning::of_pos(labels, pos) {
                Some(m) => PieceEval::Choices(vec![ResolvedPiece {
                    fills: m.filled(),
                    slot_conflict: m.tie(),
                    meaning: m,
                    transparent_concord: false,
                    sem_source: None,
                    #[cfg(not(target_family = "wasm"))]
                    ops: Vec::new(),
                    ambiguous: false,
                }]),
                None => PieceEval::Missing(
                    Why::UnknownLabel,
                    ErrorReason::UnmappedTag,
                    None,
                    Some(labels.to_string()),
                ),
            }
        }
        Kind::Inflectional => {
            // Prefer compiled `SemOp`s when available and no runtime-supplied gloss overrides them.
            if piece.gloss.is_none() {
                if let Some(sem) = lexicon.msa_sem_ops(&piece.msa) {
                    return eval_from_sem_ops(sem, kind, pos, piece.kind);
                }
            }
            let label = piece
                .gloss
                .as_deref()
                .or_else(|| senses_of(lexicon, piece).first().map(|s| s.gloss.as_str()));
            let Some(label) = label else {
                return PieceEval::Missing(Why::NoGloss, ErrorReason::MissingFwGloss, None, None);
            };
            if kind.is_none() {
                return PieceEval::Missing(
                    Why::NotComposed,
                    ErrorReason::UnsupportedDerivation,
                    None,
                    None,
                );
            }
            match Meaning::of_pos(label, pos) {
                Some(m) => PieceEval::Choices(vec![ResolvedPiece {
                    fills: m.filled(),
                    slot_conflict: m.tie(),
                    meaning: m,
                    transparent_concord: false,
                    sem_source: Some(SemOpSource::StdTag),
                    #[cfg(not(target_family = "wasm"))]
                    ops: Vec::new(),
                    ambiguous: false,
                }]),
                None => PieceEval::Missing(
                    Why::UnknownLabel,
                    ErrorReason::UnmappedTag,
                    Some(SemOpSource::Unmapped),
                    Some(label.to_string()),
                ),
            }
        }
    }
}

fn eval_from_sem_ops(
    sem: &CompiledMsaSemantics,
    kind: Option<HeadKind>,
    pos: Option<Pos>,
    piece_kind: Kind,
) -> PieceEval {
    if sem.source == SemOpSource::Unmapped || sem.alternatives.is_empty() {
        let why = if sem.unmapped_reason == Some(SemWarningCode::MissingFwGloss) {
            Why::NoGloss
        } else {
            Why::UnknownLabel
        };
        return PieceEval::Missing(
            why,
            warning_to_error(sem.unmapped_reason),
            Some(sem.source),
            None,
        );
    }
    if kind.is_none() {
        return PieceEval::Missing(
            Why::NotComposed,
            ErrorReason::UnsupportedDerivation,
            Some(sem.source),
            None,
        );
    }
    let ambiguous = sem.ambiguous || sem.alternatives.len() > 1;
    let mut choices = Vec::new();
    for alt in &sem.alternatives {
        let conv = crate::sem_op_map::from_sem_ops(alt, pos, piece_kind);
        if !conv.unsupported_ops.is_empty() {
            return PieceEval::Missing(
                Why::NotComposed,
                ErrorReason::UnsupportedDerivation,
                Some(sem.source),
                None,
            );
        }
        choices.push(ResolvedPiece {
            fills: conv.meaning.filled(),
            meaning: conv.meaning,
            transparent_concord: conv.transparent_concord,
            slot_conflict: conv.slot_conflict,
            sem_source: Some(sem.source),
            #[cfg(not(target_family = "wasm"))]
            ops: alt.clone(),
            ambiguous,
        });
    }
    PieceEval::Choices(choices)
}

fn around_variants(
    lexicon: &Lexicon,
    word: &Word,
    cover: &Cover,
    kind: Option<HeadKind>,
    mode: TranslateMode,
) -> Vec<Around> {
    let repeats: Vec<usize> = word.repeats().collect();
    let pos = pos_of(kind);
    let want_explain = mode == TranslateMode::Explain;
    #[cfg(not(target_family = "wasm"))]
    let want_ir = mode == TranslateMode::Ir;

    let mut base = Around {
        meaning: Meaning::default(),
        fills: Vec::new(),
        not_said: Vec::new(),
        inflected: false,
        ambiguous: false,
        slot_conflict: false,
        n_unmapped_tags: 0,
        n_slot_conflicts: 0,
        explain_pieces: Vec::new(),
        ties: Vec::new(),
        #[cfg(not(target_family = "wasm"))]
        ir_pieces: Vec::new(),
    };
    if want_explain && cover.tie && !cover.tie_entries.is_empty() {
        base.ties.push(ExplainTie {
            kind: TieKind::ComplexForm,
            items: cover.tie_entries.clone(),
            reason: "multiple complex-form entries cover the same pieces".to_string(),
        });
    }
    if want_explain && word.order_in_doubt(cover) {
        base.ties.push(ExplainTie {
            kind: TieKind::AffixOrder,
            items: word
                .pieces
                .iter()
                .filter(|p| p.kind == Kind::Derivational)
                .map(|p| format!("piece:{}", p.place))
                .collect(),
            reason: "derivational affixes appear on both sides of the stem".to_string(),
        });
    }

    let mut states = vec![base];
    for (i, piece) in word.pieces.iter().enumerate() {
        let eval = eval_piece(lexicon, cover, &repeats, i, piece, kind, pos);
        match eval {
            PieceEval::SkipCovered => {
                if want_explain {
                    for st in &mut states {
                        st.explain_pieces.push(ExplainPiece {
                            piece: piece.place,
                            entry: piece.entry.clone(),
                            msa: piece.msa.clone(),
                            outcome: PieceOutcome::CoveredByEntry,
                            sem_op_source: lexicon
                                .msa_sem_ops(&piece.msa)
                                .map(|s| sem_source_str(s.source).to_string()),
                            drop_reason: None,
                            not_said_why: None,
                            error_reason: None,
                            covered_by_entry: cover.entry.map(str::to_string),
                            note: None,
                        });
                    }
                }
                #[cfg(not(target_family = "wasm"))]
                if want_ir {
                    let irp = ir_piece_from_lexicon(lexicon, piece);
                    for st in &mut states {
                        st.ir_pieces.push(irp.clone());
                    }
                }
            }
            PieceEval::SkipRepeated => {
                if want_explain {
                    for st in &mut states {
                        st.explain_pieces.push(ExplainPiece {
                            piece: piece.place,
                            entry: piece.entry.clone(),
                            msa: piece.msa.clone(),
                            outcome: PieceOutcome::Dropped,
                            sem_op_source: lexicon
                                .msa_sem_ops(&piece.msa)
                                .map(|s| sem_source_str(s.source).to_string()),
                            drop_reason: Some(DropReason::Repeated),
                            not_said_why: None,
                            error_reason: None,
                            covered_by_entry: None,
                            note: None,
                        });
                    }
                }
                #[cfg(not(target_family = "wasm"))]
                if want_ir {
                    let irp = ir_piece_from_lexicon(lexicon, piece);
                    for st in &mut states {
                        st.ir_pieces.push(irp.clone());
                    }
                }
            }
            PieceEval::SkipStem => {
                if want_explain {
                    for st in &mut states {
                        st.explain_pieces.push(ExplainPiece {
                            piece: piece.place,
                            entry: piece.entry.clone(),
                            msa: piece.msa.clone(),
                            outcome: PieceOutcome::Said,
                            sem_op_source: None,
                            drop_reason: None,
                            not_said_why: None,
                            error_reason: None,
                            covered_by_entry: None,
                            note: Some("stem".to_string()),
                        });
                    }
                }
                #[cfg(not(target_family = "wasm"))]
                if want_ir {
                    let irp = ir_piece_from_lexicon(lexicon, piece);
                    for st in &mut states {
                        st.ir_pieces.push(irp.clone());
                    }
                }
            }
            PieceEval::Missing(why, err_reason, src, note) => {
                for st in &mut states {
                    st.inflected |=
                        matches!(piece.kind, Kind::Stem | Kind::Inflectional) && kind.is_some();
                    st.not_said.push(missing(piece, why));
                    if matches!(
                        err_reason,
                        ErrorReason::UnmappedTag | ErrorReason::MissingFwGloss
                    ) {
                        st.n_unmapped_tags += 1;
                    }
                    if want_explain {
                        st.explain_pieces.push(ExplainPiece {
                            piece: piece.place,
                            entry: piece.entry.clone(),
                            msa: piece.msa.clone(),
                            outcome: PieceOutcome::NotSaid,
                            sem_op_source: src.map(|s| sem_source_str(s).to_string()),
                            drop_reason: None,
                            not_said_why: Some(why),
                            error_reason: Some(err_reason),
                            covered_by_entry: None,
                            note: note.clone(),
                        });
                    }
                    #[cfg(not(target_family = "wasm"))]
                    if want_ir {
                        st.ir_pieces.push(ir_piece_from_lexicon(lexicon, piece));
                    }
                }
            }
            PieceEval::Choices(choices) => {
                let mut next_states = Vec::new();
                for st in states {
                    for choice in &choices {
                        if next_states.len() >= MAX_AMBIGUOUS_COMBOS {
                            break;
                        }
                        let mut cloned = st.clone();
                        cloned.inflected |=
                            matches!(piece.kind, Kind::Stem | Kind::Inflectional) && kind.is_some();
                        let prev_tie = cloned.meaning.tie();
                        if choice.fills != 0 {
                            cloned.fills.push((piece.place, choice.fills));
                        }
                        cloned.meaning.add(&choice.meaning);
                        let new_tie = cloned.meaning.tie();
                        let conflict = choice.slot_conflict || (new_tie && !prev_tie);
                        if conflict {
                            cloned.slot_conflict = true;
                            cloned.n_slot_conflicts += 1;
                            if want_explain {
                                cloned.ties.push(ExplainTie {
                                    kind: TieKind::SlotConflict,
                                    items: vec![format!("piece:{}", piece.place), piece.msa.clone()],
                                    reason: "multiple pieces fill the same semantic slot with different values".to_string(),
                                });
                            }
                        }
                        if choice.ambiguous {
                            cloned.ambiguous = true;
                            if want_explain {
                                cloned.ties.push(ExplainTie {
                                    kind: TieKind::AmbiguousTag,
                                    items: vec![
                                        format!("piece:{}", piece.place),
                                        piece.msa.clone(),
                                    ],
                                    reason: format!(
                                        "label has {} candidate SemOp readings",
                                        choices.len()
                                    ),
                                });
                            }
                        }
                        if want_explain {
                            let outcome = if choice.fills == 0 && choice.transparent_concord {
                                PieceOutcome::TransparentConcord
                            } else {
                                PieceOutcome::Said
                            };
                            cloned.explain_pieces.push(ExplainPiece {
                                piece: piece.place,
                                entry: piece.entry.clone(),
                                msa: piece.msa.clone(),
                                outcome,
                                sem_op_source: choice
                                    .sem_source
                                    .map(|s| sem_source_str(s).to_string()),
                                drop_reason: None,
                                not_said_why: None,
                                error_reason: if conflict {
                                    Some(ErrorReason::SlotConflict)
                                } else if choice.ambiguous {
                                    Some(ErrorReason::AmbiguousTag)
                                } else {
                                    None
                                },
                                covered_by_entry: None,
                                note: None,
                            });
                        }
                        #[cfg(not(target_family = "wasm"))]
                        if want_ir {
                            let src = choice
                                .sem_source
                                .or_else(|| lexicon.msa_sem_ops(&piece.msa).map(|s| s.source))
                                .unwrap_or(SemOpSource::Unmapped);
                            let ops = if !choice.ops.is_empty() {
                                choice.ops.clone()
                            } else {
                                lexicon
                                    .msa_sem_ops(&piece.msa)
                                    .and_then(|s| s.alternatives.first().cloned())
                                    .unwrap_or_default()
                            };
                            cloned.ir_pieces.push(IrPiece {
                                piece: piece.place,
                                entry: piece.entry.clone(),
                                msa: piece.msa.clone(),
                                kind: kind_str(piece.kind),
                                sem_ops: ops,
                                source: sem_source_str(src),
                                ambiguous: choice.ambiguous,
                            });
                        }
                        next_states.push(cloned);
                    }
                }
                states = next_states;
            }
        }
    }
    states
}

#[cfg(not(target_family = "wasm"))]
fn ir_piece_from_lexicon(lexicon: &Lexicon, piece: &Piece) -> IrPiece {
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

fn missing(piece: &Piece, why: Why) -> NotSaid {
    NotSaid {
        piece: piece.place,
        why,
    }
}

fn read(
    lexicon: &Lexicon,
    word: &Word,
    cover: &Cover,
    analysis: usize,
    mode: TranslateMode,
    ways: &mut Vec<(Rank, Way)>,
) {
    let pieces = word.pieces;
    let mut doubts = Vec::new();
    if cover.tie {
        insert_new(&mut doubts, Uncertain::Tie);
    }
    if word.order_in_doubt(cover) {
        insert_new(&mut doubts, Uncertain::AffixOrder);
    }
    let stem = lone_stem(word);
    let core = cover.entry.map(|entry| (entry, None)).or_else(|| {
        stem.map(|stem| {
            (
                lexicon.entry_of(&stem.entry, &stem.msa),
                Some(stem.msa.as_str()),
            )
        })
    });
    let Some((entry, msa)) = core else {
        return literal(lexicon, word, cover, doubts, &[], analysis, mode, ways);
    };
    let repeats: Vec<usize> = word.repeats().collect();
    let mut dropped = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        let covered = cover.covered.contains(&i);
        let silent = || added_labels(piece, senses_of(lexicon, piece).first().copied()).is_none();
        if piece.infl_type.is_some() && (covered || silent()) {
            insert_new(&mut doubts, Uncertain::IrregularForm);
        }
        if cover.dropped.contains(&i) || (!covered && repeats.contains(&i)) {
            dropped.push(Dropped {
                piece: piece.place,
                why: DropReason::Repeated,
            });
        }
    }
    let units = 1 + pieces.len().saturating_sub(cover.covered.len().max(1));
    let senses = lexicon.senses(entry, msa);
    let mut found = false;
    let mut refused: Option<(bool, Vec<NotSaid>)> = None;
    for (at, sense) in senses.iter().enumerate() {
        let kind = sense
            .msa
            .as_deref()
            .and_then(|msa| lexicon.head_kind(entry, msa))
            .or_else(|| {
                let stem = pieces.iter().find(|p| p.kind == Kind::Stem)?;
                lexicon.head_kind(lexicon.entry_of(&stem.entry, &stem.msa), &stem.msa)
            });
        let variants = around_variants(lexicon, word, cover, kind, mode);
        let plain = pieces.len() == 1 && pieces[0].infl_type.is_none();
        if kind.is_none() && cover.entry.is_none() && !plain {
            break;
        }
        let cleaned = gloss::clean(&sense.gloss);
        let cleaned = if cleaned.is_empty() {
            &sense.gloss
        } else {
            &cleaned
        };
        for around in variants {
            let mut doubts = doubts.clone();
            if around.ambiguous {
                insert_new(&mut doubts, Uncertain::Ambiguous);
            }
            if around.slot_conflict {
                insert_new(&mut doubts, Uncertain::Tie);
            }
            let (mut text, mut source) = match kind.filter(|_| around.inflected) {
                Some(kind) => {
                    let meaning = around.meaning;
                    let (text, left) = phrase(meaning, cleaned, kind, lexicon.exceptions());
                    if left.tie() || left.filled() != 0 {
                        refused.get_or_insert_with(|| {
                            let over = around.fills.iter();
                            let over = over.filter(|(_, fills)| fills & left.filled() != 0);
                            let not_said = over.map(|&(piece, _)| NotSaid {
                                piece,
                                why: Why::NotComposed,
                            });
                            (left.tie(), not_said.collect())
                        });
                        continue;
                    }
                    (text, Source::Composed)
                }
                None => (cleaned.to_string(), Source::Entry),
            };
            if !around.not_said.is_empty() {
                insert_new(&mut doubts, Uncertain::NotSaid);
                if source == Source::Composed {
                    (text, source) = (text.replace(' ', "-"), Source::Literal);
                    insert_new(&mut doubts, Uncertain::Literal);
                }
            }
            found = true;
            let explain = (mode == TranslateMode::Explain).then_some(ReadingExplain {
                pieces: around.explain_pieces,
                ties: around.ties,
            });
            #[cfg(not(target_family = "wasm"))]
            let ir = (mode == TranslateMode::Ir).then_some(IrWay {
                n_unmapped_tags: around.n_unmapped_tags,
                n_slot_conflicts: around.n_slot_conflicts,
                complex_form_id: cover.entry.map(str::to_string),
                pieces: around.ir_pieces,
            });
            let way = Way {
                text,
                source,
                senses: vec![sense.id.clone()],
                marks: Marks {
                    analysis,
                    uncertain: doubts,
                    not_said: around.not_said,
                    dropped: dropped.clone(),
                },
                explain,
                #[cfg(not(target_family = "wasm"))]
                ir,
            };
            ways.push(((units, entry.to_string(), at, analysis), way));
        }
    }
    if !found {
        let (tie, not_said) = refused.unwrap_or_default();
        if tie {
            insert_new(&mut doubts, Uncertain::Tie);
        }
        literal(
            lexicon, word, cover, doubts, &not_said, analysis, mode, ways,
        );
    }
}

/// One row per sense of the first stem; a doubled affix is said once and its repeat listed in `dropped`.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_family = "wasm", allow(unused_variables, unused_assignments))]
fn literal(
    lexicon: &Lexicon,
    word: &Word,
    cover: &Cover,
    mut doubts: Vec<Uncertain>,
    unsaid: &[NotSaid],
    analysis: usize,
    mode: TranslateMode,
    ways: &mut Vec<(Rank, Way)>,
) {
    insert_new(&mut doubts, Uncertain::Literal);
    let mut order: Vec<&Piece> = Vec::new();
    for piece in word.pieces {
        insert_by(&mut order, piece, |a, b| a.place.cmp(&b.place));
    }
    let Some(head) = order
        .iter()
        .position(|p| p.kind == Kind::Stem)
        .or_else(|| (!order.is_empty()).then_some(0))
    else {
        return;
    };
    let choices = |piece: &Piece| -> Vec<Option<&Sense>> {
        if piece.gloss.is_some() {
            return vec![None];
        }
        let senses = senses_of(lexicon, piece);
        if senses.is_empty() {
            vec![None]
        } else {
            senses.into_iter().map(Some).collect()
        }
    };
    let repeated: Vec<usize> = word.repeats().map(|i| word.pieces[i].place).collect();
    let head_entry = lexicon.entry_of(&order[head].entry, &order[head].msa);
    let head_pos = pos_of(lexicon.head_kind(head_entry, &order[head].msa));
    for (at, head_sense) in choices(order[head]).into_iter().enumerate() {
        let (mut texts, mut senses, mut not_said) = (Vec::new(), Vec::new(), Vec::new());
        let mut dropped = Vec::new();
        let mut explain_pieces = Vec::new();
        let mut ties = Vec::new();
        #[cfg(not(target_family = "wasm"))]
        let mut ir_pieces = Vec::new();
        let mut n_unmapped_tags = 0usize;
        let mut doubts = doubts.clone();

        for (i, piece) in order.iter().enumerate() {
            #[cfg(not(target_family = "wasm"))]
            if mode == TranslateMode::Ir {
                ir_pieces.push(ir_piece_from_lexicon(lexicon, piece));
            }
            if repeated.contains(&piece.place) {
                dropped.push(Dropped {
                    piece: piece.place,
                    why: DropReason::Repeated,
                });
                if mode == TranslateMode::Explain {
                    explain_pieces.push(ExplainPiece {
                        piece: piece.place,
                        entry: piece.entry.clone(),
                        msa: piece.msa.clone(),
                        outcome: PieceOutcome::Dropped,
                        sem_op_source: lexicon
                            .msa_sem_ops(&piece.msa)
                            .map(|s| sem_source_str(s.source).to_string()),
                        drop_reason: Some(DropReason::Repeated),
                        not_said_why: None,
                        error_reason: None,
                        covered_by_entry: None,
                        note: None,
                    });
                }
                continue;
            }
            let sense = if i == head {
                head_sense
            } else {
                choices(piece)[0]
            };
            if let Some(sense) = sense.filter(|s| !senses.contains(&s.id)) {
                senses.push(sense.id.clone());
            }
            let mut gloss = piece.gloss.as_deref().or(sense.map(|s| s.gloss.as_str()));
            if piece.kind == Kind::Stem && piece.infl_type.is_some() {
                let main = senses_of(lexicon, piece).first().copied();
                let added = added_labels(piece, main);
                if added.is_some_and(|labels| Meaning::of_pos(labels, head_pos).is_none()) {
                    not_said.push(missing(piece, Why::UnknownLabel));
                    n_unmapped_tags += 1;
                    gloss = main.map(|s| s.gloss.as_str());
                }
            }
            // Check compiled SemOps first for inflectional pieces without a runtime gloss override.
            let mut piece_unmapped = false;
            if piece.kind == Kind::Inflectional {
                let sem = if piece.gloss.is_none() {
                    lexicon.msa_sem_ops(&piece.msa)
                } else {
                    None
                };
                match sem {
                    Some(sem) if sem.source == SemOpSource::Unmapped => {
                        let why = if sem.unmapped_reason == Some(SemWarningCode::MissingFwGloss) {
                            Why::NoGloss
                        } else {
                            Why::UnknownLabel
                        };
                        not_said.push(missing(piece, why));
                        n_unmapped_tags += 1;
                        piece_unmapped = true;
                        if mode == TranslateMode::Explain {
                            explain_pieces.push(ExplainPiece {
                                piece: piece.place,
                                entry: piece.entry.clone(),
                                msa: piece.msa.clone(),
                                outcome: PieceOutcome::NotSaid,
                                sem_op_source: Some(sem_source_str(sem.source).to_string()),
                                drop_reason: None,
                                not_said_why: Some(why),
                                error_reason: Some(warning_to_error(sem.unmapped_reason)),
                                covered_by_entry: None,
                                note: None,
                            });
                        }
                    }
                    Some(sem) => {
                        if sem.ambiguous {
                            insert_new(&mut doubts, Uncertain::Ambiguous);
                            if mode == TranslateMode::Explain {
                                ties.push(ExplainTie {
                                    kind: TieKind::AmbiguousTag,
                                    items: vec![
                                        format!("piece:{}", piece.place),
                                        piece.msa.clone(),
                                    ],
                                    reason: format!(
                                        "label has {} candidate SemOp readings",
                                        sem.alternatives.len()
                                    ),
                                });
                            }
                        }
                    }
                    None => {
                        if gloss.is_some_and(|g| Meaning::of_pos(g, head_pos).is_none()) {
                            not_said.push(missing(piece, Why::UnknownLabel));
                            n_unmapped_tags += 1;
                            piece_unmapped = true;
                            if mode == TranslateMode::Explain {
                                explain_pieces.push(ExplainPiece {
                                    piece: piece.place,
                                    entry: piece.entry.clone(),
                                    msa: piece.msa.clone(),
                                    outcome: PieceOutcome::NotSaid,
                                    sem_op_source: Some("unmapped".to_string()),
                                    drop_reason: None,
                                    not_said_why: Some(Why::UnknownLabel),
                                    error_reason: Some(ErrorReason::UnmappedTag),
                                    covered_by_entry: None,
                                    note: None,
                                });
                            }
                        }
                    }
                }
            }
            if piece_unmapped {
                continue;
            }
            let mut err_reason = None;
            let mut ns_why = None;
            if matches!(piece.kind, Kind::Derivational | Kind::Unclassified) {
                not_said.push(missing(piece, Why::NotComposed));
                ns_why = Some(Why::NotComposed);
                err_reason = Some(ErrorReason::UnsupportedDerivation);
            }
            match gloss {
                Some(g) => {
                    texts.push(g.replace(' ', "."));
                    if mode == TranslateMode::Explain {
                        explain_pieces.push(ExplainPiece {
                            piece: piece.place,
                            entry: piece.entry.clone(),
                            msa: piece.msa.clone(),
                            outcome: if ns_why.is_some() {
                                PieceOutcome::NotSaid
                            } else {
                                PieceOutcome::Said
                            },
                            sem_op_source: lexicon
                                .msa_sem_ops(&piece.msa)
                                .map(|s| sem_source_str(s.source).to_string()),
                            drop_reason: None,
                            not_said_why: ns_why,
                            error_reason: err_reason,
                            covered_by_entry: None,
                            note: None,
                        });
                    }
                }
                None => {
                    texts.push("?".to_string());
                    not_said.push(missing(piece, Why::NoGloss));
                    n_unmapped_tags += 1;
                    if mode == TranslateMode::Explain {
                        explain_pieces.push(ExplainPiece {
                            piece: piece.place,
                            entry: piece.entry.clone(),
                            msa: piece.msa.clone(),
                            outcome: PieceOutcome::NotSaid,
                            sem_op_source: lexicon
                                .msa_sem_ops(&piece.msa)
                                .map(|s| sem_source_str(s.source).to_string()),
                            drop_reason: None,
                            not_said_why: Some(Why::NoGloss),
                            error_reason: Some(ErrorReason::MissingFwGloss),
                            covered_by_entry: None,
                            note: None,
                        });
                    }
                }
            }
        }
        for &missed in unsaid {
            if !not_said.iter().any(|n: &NotSaid| n.piece == missed.piece) {
                insert_new(&mut not_said, missed);
            }
        }
        if !not_said.is_empty() {
            insert_new(&mut doubts, Uncertain::NotSaid);
        }
        let explain = (mode == TranslateMode::Explain).then_some(ReadingExplain {
            pieces: explain_pieces,
            ties,
        });
        #[cfg(not(target_family = "wasm"))]
        let ir = (mode == TranslateMode::Ir).then_some(IrWay {
            n_unmapped_tags,
            n_slot_conflicts: 0,
            complex_form_id: cover.entry.map(str::to_string),
            pieces: ir_pieces,
        });
        let way = Way {
            text: texts.join("-"),
            source: Source::Literal,
            senses,
            marks: Marks {
                analysis,
                uncertain: doubts,
                not_said,
                dropped,
            },
            explain,
            #[cfg(not(target_family = "wasm"))]
            ir,
        };
        ways.push(((order.len(), head_entry.to_string(), at, analysis), way));
    }
}
