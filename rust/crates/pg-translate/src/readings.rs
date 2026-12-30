//! The readings of a word, one row per text, best first.

use serde::Serialize;

use pg_grammar_model::sem_op::{SemOpSource, SemWarningCode};

use crate::label_ops::parse_label;
use crate::lexicon::{Lexicon, Sense};
use crate::matching::{covers, Cover, Word};
use crate::meaning_node::{NodeBuildInput, NodePieceInput, PosCat};
use crate::node_builder::build_meaning_node;
use crate::sense_pref::{CompiledSensePref, SenseTier, TranslateOptions};
use crate::sorted::{insert_by, insert_new};
use crate::{Kind, Piece};

/// The most rows one word gets.
pub(crate) const MAX_READINGS: usize = 32;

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
    /// A human-approved wordform gloss from FieldWorks (when opted in).
    WordGloss,
    /// A lexicon entry's sense.
    Entry,
    /// An English phrase made from a sense and the labels of the other pieces.
    Composed,
    /// The pieces' glosses joined by hyphens.
    Literal,
    /// An unparsed proper name supplied with `name: true`.
    Name,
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

#[cfg(not(target_family = "wasm"))]
use crate::ir_export::{build_ir_readings, build_ir_way, ir_piece_from_lexicon, IrReading, IrWay};
pub(crate) use crate::provenance::{sem_source_str, warning_to_error};
pub use crate::provenance::{ExplainPiece, ExplainTie, PieceOutcome, ReadingExplain, TieKind};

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

/// One way to one text.
pub(crate) type Rank = (bool, usize, SenseTier, String, usize, usize);

pub(crate) struct Way {
    pub text: String,
    pub source: Source,
    pub senses: Vec<String>,
    pub marks: Marks,
    pub explain: Option<ReadingExplain>,
    #[cfg(not(target_family = "wasm"))]
    pub ir: Option<IrWay>,
}

/// The readings of one word, given the pieces of each of its analyses.
pub fn translate(lexicon: &Lexicon, analyses: &[Vec<Piece>]) -> Translation {
    translate_with_mode(lexicon, analyses, TranslateMode::Basic)
}

/// Readings of one surface word; when `include_wfi_glosses` is `true`, human-approved `WfiGloss` entries precede `entry`/`composed`/`literal` in deduped order.
pub fn translate_word(
    lexicon: &Lexicon,
    word: &str,
    analyses: &[Vec<Piece>],
    mode: TranslateMode,
    include_wfi_glosses: bool,
) -> Translation {
    let options = TranslateOptions {
        mode,
        ..Default::default()
    };
    translate_word_with_options(lexicon, word, analyses, &options, include_wfi_glosses)
}

/// Readings of one surface word with explicit options and optional `WfiGloss` merging.
///
/// Human-approved `WfiGloss` readings remain ahead of sense-based readings when
/// `include_wfi_glosses` is `true`; pass `false` to let `options.sense_preference` rank bare
/// readings first.
pub fn translate_word_with_options(
    lexicon: &Lexicon,
    word: &str,
    analyses: &[Vec<Piece>],
    options: &TranslateOptions,
    include_wfi_glosses: bool,
) -> Translation {
    let translation = translate_with_options(lexicon, analyses, options);
    if !include_wfi_glosses {
        return translation;
    }
    crate::word_gloss::merge_wfi_glosses(translation, lexicon, word, analyses, options.mode)
}

/// The readings of one word with explicit detail mode (`Basic`, `Explain`, or native-only `Ir`).
pub fn translate_with_mode(
    lexicon: &Lexicon,
    analyses: &[Vec<Piece>],
    mode: TranslateMode,
) -> Translation {
    let options = TranslateOptions {
        mode,
        ..Default::default()
    };
    translate_with_options(lexicon, analyses, &options)
}

/// The readings of one word with explicit detail mode and contextual sense preferences.
pub fn translate_with_options(
    lexicon: &Lexicon,
    analyses: &[Vec<Piece>],
    options: &TranslateOptions,
) -> Translation {
    let mode = options.mode;
    let sense_pref = CompiledSensePref::compile(&options.sense_preference);
    let mut ways: Vec<(Rank, Way)> = Vec::new();
    for (analysis, pieces) in analyses.iter().enumerate() {
        let word = Word::new(lexicon, pieces);
        for cover in covers(lexicon, &word) {
            read(
                lexicon,
                &word,
                &cover,
                analysis,
                mode,
                &sense_pref,
                &mut ways,
            );
        }
    }
    ways.sort_by(|a, b| a.0.cmp(&b.0));
    let stems: Vec<_> = analyses.iter().map(|a| stems_of(lexicon, a)).collect();
    let left_out = leave_out(&mut ways, &stems);
    // In `Ir` mode, group by structural IR identity so distinct empty-gloss analyses never collide on English text.
    #[cfg(not(target_family = "wasm"))]
    let ir_readings = if mode == TranslateMode::Ir {
        build_ir_readings(&ways)
    } else {
        Vec::new()
    };
    let mut rows: Vec<Vec<Way>> = Vec::new();
    for (_, way) in ways {
        match rows.iter_mut().find(|row| row[0].text == way.text) {
            Some(row) => row.push(way),
            None => rows.push(vec![way]),
        }
    }
    let truncated = rows.len() > MAX_READINGS;
    let kept: Vec<Vec<Way>> = rows.into_iter().take(MAX_READINGS).collect();
    Translation {
        readings: kept.into_iter().map(row).collect(),
        left_out,
        truncated,
        #[cfg(not(target_family = "wasm"))]
        ir_readings,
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

/// The single stem of a word with no unclassified affixes or unmodeled derivations.
fn lone_stem<'a>(lexicon: &Lexicon, word: &Word<'a>) -> Option<&'a Piece> {
    let repeats: Vec<usize> = word.repeats().collect();
    let mut stem = None;
    for (i, piece) in word.pieces.iter().enumerate() {
        match piece.kind {
            Kind::Stem if stem.is_some() => return None,
            Kind::Stem => stem = Some(piece),
            Kind::Derivational
                if !repeats.contains(&i) && !crate::node_read::has_node_ops(lexicon, piece) =>
            {
                return None
            }
            Kind::Unclassified => return None,
            _ => {}
        }
    }
    stem
}

/// The senses of a piece's own entry.
pub(crate) fn senses_of<'a>(lexicon: &'a Lexicon, piece: &Piece) -> Vec<&'a Sense> {
    let entry = lexicon.entry_of(&piece.entry, &piece.msa);
    lexicon.senses(entry, Some(&piece.msa))
}

/// What an irregular form's gloss adds to the gloss of its main entry, as labels.
pub(crate) fn added_labels<'a>(piece: &'a Piece, sense: Option<&Sense>) -> Option<&'a str> {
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
    sense_pref: &CompiledSensePref,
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
    let stem = lone_stem(lexicon, word);
    let core = cover.entry.map(|entry| (entry, None)).or_else(|| {
        stem.map(|stem| {
            (
                lexicon.entry_of(&stem.entry, &stem.msa),
                Some(stem.msa.as_str()),
            )
        })
    });
    let Some((entry, msa)) = core else {
        return literal(
            lexicon,
            word,
            cover,
            doubts,
            &[],
            analysis,
            mode,
            sense_pref,
            ways,
        );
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
    let mut refused: Option<(Vec<NotSaid>, Option<ReadingExplain>)> = None;
    for (at, sense) in senses.iter().enumerate() {
        let tier = sense_pref.tier(&sense.id);
        let head_pos = sense
            .msa
            .as_deref()
            .and_then(|m| lexicon.pos_cat(entry, m))
            .or_else(|| msa.and_then(|m| lexicon.pos_cat(entry, m)))
            .or_else(|| {
                let stem = pieces.iter().find(|p| p.kind == Kind::Stem)?;
                lexicon.pos_cat(lexicon.entry_of(&stem.entry, &stem.msa), &stem.msa)
            });
        let known_pos = head_pos.filter(|&p| p != PosCat::Other);
        let plain = pieces.len() == 1 && pieces[0].infl_type.is_none();
        if known_pos.is_none() && cover.entry.is_none() && !plain {
            break;
        }
        let node_outcomes = crate::node_read::read_via_node(
            lexicon,
            word,
            cover,
            entry,
            sense.msa.as_deref().or(msa),
            sense,
            head_pos,
            &doubts,
            mode,
        );
        for outcome in node_outcomes {
            if let Some(unsaid) = outcome.literal_fallback {
                refused.get_or_insert((unsaid, outcome.explain));
                continue;
            }
            found = true;
            let way = Way {
                text: outcome.text,
                source: outcome.source,
                senses: vec![sense.id.clone()],
                marks: Marks {
                    analysis,
                    uncertain: outcome.uncertain,
                    not_said: outcome.not_said,
                    dropped: dropped.clone(),
                },
                explain: outcome.explain,
                #[cfg(not(target_family = "wasm"))]
                ir: outcome.ir,
            };
            ways.push((
                (
                    tier != SenseTier::Override,
                    units,
                    tier,
                    entry.to_string(),
                    at,
                    analysis,
                ),
                way,
            ));
        }
    }
    if !found {
        let (not_said, refused_explain) = refused.unwrap_or_default();
        let before = ways.len();
        literal(
            lexicon, word, cover, doubts, &not_said, analysis, mode, sense_pref, ways,
        );
        if let Some(explain) = refused_explain {
            for (_, way) in &mut ways[before..] {
                way.explain = Some(explain.clone());
            }
        }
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
    sense_pref: &CompiledSensePref,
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
    let head_pos = lexicon.pos_cat(head_entry, &order[head].msa);
    for (at, head_sense) in choices(order[head]).into_iter().enumerate() {
        let head_tier = head_sense.map_or(SenseTier::Default, |s| sense_pref.tier(&s.id));
        let (mut texts, mut senses, mut not_said) = (Vec::new(), Vec::new(), Vec::new());
        let mut dropped = Vec::new();
        let mut explain_pieces = Vec::new();
        let mut ties = Vec::new();
        #[cfg(not(target_family = "wasm"))]
        let mut ir_pieces = Vec::new();
        let mut n_unmapped_tags = 0usize;
        let mut node_pieces: Vec<NodePieceInput> = Vec::new();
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
                let mut candidates = choices(piece);
                if !sense_pref.is_empty() {
                    candidates
                        .sort_by_key(|s| s.map_or(SenseTier::Default, |s| sense_pref.tier(&s.id)));
                }
                candidates[0]
            };
            if let Some(sense) = sense.filter(|s| !senses.contains(&s.id)) {
                senses.push(sense.id.clone());
            }
            let mut gloss = piece.gloss.as_deref().or(sense.map(|s| s.gloss.as_str()));
            if piece.kind == Kind::Stem && piece.infl_type.is_some() {
                let main = senses_of(lexicon, piece).first().copied();
                let added = added_labels(piece, main);
                if added.is_some_and(|labels| parse_label(labels, head_pos).is_none()) {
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
                        let mut first_supported = None;
                        let mut has_deriv_op = false;
                        for alt in &sem.alternatives {
                            let check = build_meaning_node(&NodeBuildInput {
                                head: crate::meaning_node::LexHead {
                                    entry: head_entry.to_string(),
                                    msa: Some(order[head].msa.clone()),
                                    sense_id: head_sense.map(|s| s.id.clone()),
                                    complex_form_id: cover.entry.map(str::to_string),
                                    is_proper_name: head_pos == Some(PosCat::ProperNoun),
                                    root_key: order[head].root.clone(),
                                },
                                head_pos: head_pos.unwrap_or(PosCat::Other),
                                pieces: vec![NodePieceInput {
                                    place: piece.place,
                                    entry: piece.entry.clone(),
                                    msa: piece.msa.clone(),
                                    kind: piece.kind,
                                    position: piece.position,
                                    ops: alt.clone(),
                                    sem_source: sem.source,
                                    ambiguous: sem.ambiguous,
                                    pos_transition: lexicon.msa_pos_transition(&piece.msa),
                                    is_circumfix_pair_secondary: false,
                                }],
                            });
                            if check.unsupported_pieces.is_empty() {
                                first_supported = Some(alt.clone());
                                break;
                            }
                            has_deriv_op |= alt.iter().any(|op| {
                                matches!(op, pg_grammar_model::sem_op::SemOp::Deriv { .. })
                            });
                        }
                        match first_supported {
                            Some(ops) => {
                                node_pieces.push(NodePieceInput {
                                    place: piece.place,
                                    entry: piece.entry.clone(),
                                    msa: piece.msa.clone(),
                                    kind: piece.kind,
                                    position: piece.position,
                                    ops,
                                    sem_source: sem.source,
                                    ambiguous: sem.ambiguous,
                                    pos_transition: lexicon.msa_pos_transition(&piece.msa),
                                    is_circumfix_pair_secondary: false,
                                });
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
                                let err_reason = if has_deriv_op {
                                    ErrorReason::UnsupportedDerivation
                                } else {
                                    ErrorReason::UnmappedTag
                                };
                                not_said.push(missing(piece, Why::NotComposed));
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
                                        not_said_why: Some(Why::NotComposed),
                                        error_reason: Some(err_reason),
                                        covered_by_entry: None,
                                        note: None,
                                    });
                                }
                            }
                        }
                    }
                    None => match gloss.and_then(|g| parse_label(g, head_pos)) {
                        Some(ops) => {
                            node_pieces.push(NodePieceInput {
                                place: piece.place,
                                entry: piece.entry.clone(),
                                msa: piece.msa.clone(),
                                kind: piece.kind,
                                position: piece.position,
                                ops,
                                sem_source: SemOpSource::StdTag,
                                ambiguous: false,
                                pos_transition: Default::default(),
                                is_circumfix_pair_secondary: false,
                            });
                        }
                        None if gloss.is_some() => {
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
                        None => {}
                    },
                }
            }
            if piece_unmapped {
                let marker = match gloss.filter(|g| !g.is_empty()) {
                    Some(g) => format!("[{}]", g.replace(' ', ".")),
                    None => "[?]".to_string(),
                };
                texts.push(marker);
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
        let n_slot_conflicts = if mode == TranslateMode::Ir && !node_pieces.is_empty() {
            build_meaning_node(&NodeBuildInput {
                head: crate::meaning_node::LexHead {
                    entry: head_entry.to_string(),
                    msa: Some(order[head].msa.clone()),
                    sense_id: head_sense.map(|s| s.id.clone()),
                    complex_form_id: cover.entry.map(str::to_string),
                    is_proper_name: head_pos == Some(PosCat::ProperNoun),
                    root_key: order[head].root.clone(),
                },
                head_pos: head_pos.unwrap_or(PosCat::Other),
                pieces: node_pieces,
            })
            .conflicts
            .len()
        } else {
            0
        };
        let explain = (mode == TranslateMode::Explain).then_some(ReadingExplain {
            pieces: explain_pieces,
            ties,
        });
        #[cfg(not(target_family = "wasm"))]
        let ir = (mode == TranslateMode::Ir).then(|| {
            build_ir_way(
                lexicon,
                word,
                cover,
                head_entry,
                Some(order[head].msa.as_str()),
                head_sense.map(|s| s.id.clone()),
                n_unmapped_tags,
                n_slot_conflicts,
                ir_pieces,
                Source::Literal,
                &not_said,
            )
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
        ways.push((
            (
                head_tier != SenseTier::Override,
                order.len(),
                head_tier,
                head_entry.to_string(),
                at,
                analysis,
            ),
            way,
        ));
    }
}
