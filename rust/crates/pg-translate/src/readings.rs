//! The readings of a word, one row per text, best first.

use serde::Serialize;

use crate::english::phrase;
use crate::lexicon::{Lexicon, Sense};
use crate::matching::{covers, Cover, Word};
use crate::meaning::{Meaning, Pos};
use crate::sorted::{insert_by, insert_new};
use crate::word_forms::HeadKind;
use crate::{gloss, Kind, Piece};

/// The most rows one word gets.
pub(crate) const MAX_READINGS: usize = 32;

// The names and doc comments below are those of the service contract's schema.

/// Where a reading's text comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationSource"))]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    // A complex form over its parts, or the one stem of the word.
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
}

/// Why a piece is missing from the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TranslationMissing"))]
#[serde(rename_all = "kebab-case")]
pub enum Why {
    // No entry covers it, and it is not composed with the rest.
    NotComposed,
    NoGloss,
    /// Its gloss is a label that has no wording.
    UnknownLabel,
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
    // The same affix directly after itself counts once.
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
    // `not_said` and `dropped` hold for every analysis of the row; empty when they differ.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_said: Vec<NotSaid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<Dropped>,
    /// Each analysis's marks, only when they differ; `notSaid` and `dropped` above are then absent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per_analysis: Vec<Marks>,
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
}

/// Fewest units, entry order (which is entry id order: the catalog keeps no other), sense, analysis.
type Rank = (usize, String, usize, usize);

/// One way to one text.
struct Way {
    text: String,
    source: Source,
    senses: Vec<String>,
    marks: Marks,
}

/// The readings of one word, given the pieces of each of its analyses.
pub fn translate(lexicon: &Lexicon, analyses: &[Vec<Piece>]) -> Translation {
    let mut ways: Vec<(Rank, Way)> = Vec::new();
    for (analysis, pieces) in analyses.iter().enumerate() {
        let word = Word::new(lexicon, pieces);
        for cover in covers(lexicon, &word) {
            read(lexicon, &word, &cover, analysis, &mut ways);
        }
    }
    // One sort, not ordered insertion: a word can have thousands of ways. It keeps equal ranks in order.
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
    Translation {
        readings: rows.into_iter().take(MAX_READINGS).map(row).collect(),
        left_out,
        truncated,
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
    // An irregular form may say something that the phrase lost.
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
    // Of the ways of one analysis, the one with the least doubt speaks for it.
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
    Reading {
        text: ways[0].text.clone(),
        source: ways[0].source,
        analyses,
        senses,
        uncertain,
        not_said,
        dropped,
        per_analysis,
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

/// The parts of speech and the inflection around one entry's sense.
struct Around {
    meaning: Meaning,
    /// Each piece that says something, with the slots it fills.
    fills: Vec<(usize, u32)>,
    not_said: Vec<NotSaid>,
    /// Some piece or irregular form is to be said by the phrase.
    inflected: bool,
}

fn pos_of(kind: Option<HeadKind>) -> Option<Pos> {
    kind.map(|k| match k {
        HeadKind::Verb => Pos::Verb,
        HeadKind::Noun => Pos::Noun,
        HeadKind::Adjective => Pos::Adjective,
    })
}

fn around(lexicon: &Lexicon, word: &Word, cover: &Cover, kind: Option<HeadKind>) -> Around {
    let repeats: Vec<usize> = word.repeats().collect();
    let pos = pos_of(kind);
    let mut out = Around {
        meaning: Meaning::default(),
        fills: Vec::new(),
        not_said: Vec::new(),
        inflected: false,
    };
    for (i, piece) in word.pieces.iter().enumerate() {
        let variant = piece.kind == Kind::Stem && piece.infl_type.is_some();
        let covered = cover.covered.contains(&i);
        if covered || repeats.contains(&i) || (piece.kind == Kind::Stem && !variant) {
            // A second stem that no entry names is a member of a compound.
            if !covered && piece.kind == Kind::Stem && cover.entry.is_some() {
                out.not_said.push(missing(piece, Why::NotComposed));
            }
            continue;
        }
        let label = match piece.kind {
            Kind::Derivational | Kind::Unclassified => Err(Why::NotComposed),
            Kind::Stem => {
                let sense = senses_of(lexicon, piece).first().copied();
                match added_labels(piece, sense) {
                    Some(labels) => Ok(labels),
                    None => continue,
                }
            }
            Kind::Inflectional => piece
                .gloss
                .as_deref()
                .or_else(|| senses_of(lexicon, piece).first().map(|s| s.gloss.as_str()))
                .ok_or(Why::NoGloss),
        };
        let one = label.and_then(|label| {
            kind.ok_or(Why::NotComposed)?;
            Meaning::of_pos(label, pos).ok_or(Why::UnknownLabel)
        });
        out.inflected |= matches!(piece.kind, Kind::Stem | Kind::Inflectional) && kind.is_some();
        match one {
            Ok(one) => {
                out.fills.push((piece.place, one.filled()));
                out.meaning.add(&one);
            }
            Err(why) => out.not_said.push(missing(piece, why)),
        }
    }
    out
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
        return literal(lexicon, word, doubts, &[], analysis, ways);
    };
    let repeats: Vec<usize> = word.repeats().collect();
    let mut dropped = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        let covered = cover.covered.contains(&i);
        // An irregular form whose gloss adds no label says something the phrase cannot.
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
    // What the first phrase that could not be made leaves in doubt and unsaid.
    let mut refused: Option<(bool, Vec<NotSaid>)> = None;
    for (at, sense) in senses.iter().enumerate() {
        // A link's MSA can lack a part of speech that the stem it is made from has.
        let kind = sense
            .msa
            .as_deref()
            .and_then(|msa| lexicon.head_kind(entry, msa))
            .or_else(|| {
                let stem = pieces.iter().find(|p| p.kind == Kind::Stem)?;
                lexicon.head_kind(lexicon.entry_of(&stem.entry, &stem.msa), &stem.msa)
            });
        let around = around(lexicon, word, cover, kind);
        // Without a part of speech there is no phrase, and only an entry or a plain stem stands alone.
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
        let mut doubts = doubts.clone();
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
            // A phrase that misses a piece is printed grouped, so that it does not pass for the word.
            if source == Source::Composed {
                (text, source) = (text.replace(' ', "-"), Source::Literal);
                insert_new(&mut doubts, Uncertain::Literal);
            }
        }
        found = true;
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
        };
        ways.push(((units, entry.to_string(), at, analysis), way));
    }
    if !found {
        let (tie, not_said) = refused.unwrap_or_default();
        if tie {
            insert_new(&mut doubts, Uncertain::Tie);
        }
        literal(lexicon, word, doubts, &not_said, analysis, ways);
    }
}

/// One row per sense of the first stem; a doubled affix is said once and its repeat listed in `dropped`.
fn literal(
    lexicon: &Lexicon,
    word: &Word,
    mut doubts: Vec<Uncertain>,
    unsaid: &[NotSaid],
    analysis: usize,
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
        for (i, piece) in order.iter().enumerate() {
            if repeated.contains(&piece.place) {
                dropped.push(Dropped {
                    piece: piece.place,
                    why: DropReason::Repeated,
                });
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
                    gloss = main.map(|s| s.gloss.as_str());
                }
            }
            // A label without wording is named, never printed.
            if piece.kind == Kind::Inflectional
                && gloss.is_some_and(|g| Meaning::of_pos(g, head_pos).is_none())
            {
                not_said.push(missing(piece, Why::UnknownLabel));
                continue;
            }
            if matches!(piece.kind, Kind::Derivational | Kind::Unclassified) {
                not_said.push(missing(piece, Why::NotComposed));
            }
            match gloss {
                Some(gloss) => texts.push(gloss.replace(' ', ".")),
                None => {
                    texts.push("?".to_string());
                    not_said.push(missing(piece, Why::NoGloss));
                }
            }
        }
        for &missed in unsaid {
            if !not_said.iter().any(|n: &NotSaid| n.piece == missed.piece) {
                insert_new(&mut not_said, missed);
            }
        }
        let mut doubts = doubts.clone();
        if !not_said.is_empty() {
            insert_new(&mut doubts, Uncertain::NotSaid);
        }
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
        };
        ways.push(((order.len(), head_entry.to_string(), at, analysis), way));
    }
}
