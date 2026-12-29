//! The readings of a word, one row per text, best first.

use serde::Serialize;

use crate::lexicon::{Lexicon, Sense};
use crate::matching::{covers, Cover, Word};
use crate::sorted::{insert_by, insert_new};
use crate::{Kind, Piece};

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

/// The rows of one word.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Translation {
    pub readings: Vec<Reading>,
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

/// Puts a way at its rank, after the ways already there of the same rank.
fn rank(ways: &mut Vec<(Rank, Way)>, rank: Rank, way: Way) {
    insert_by(ways, (rank, way), |a, b| a.0.cmp(&b.0));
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
        truncated,
    }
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
    let bare = pieces.len() == 1 && pieces[0].kind == Kind::Stem && pieces[0].infl_type.is_none();
    let core = cover.entry.map(|entry| (entry, None)).or_else(|| {
        bare.then(|| {
            (
                lexicon.entry_of(&pieces[0].entry, &pieces[0].msa),
                Some(pieces[0].msa.as_str()),
            )
        })
    });
    if let Some((entry, msa)) = core {
        let repeats: Vec<usize> = word.repeats().collect();
        let (mut not_said, mut dropped) = (Vec::new(), Vec::new());
        for (i, piece) in pieces.iter().enumerate() {
            let covered = cover.covered.contains(&i);
            if covered && piece.infl_type.is_some() {
                insert_new(&mut doubts, Uncertain::IrregularForm);
            }
            if cover.dropped.contains(&i) || (!covered && repeats.contains(&i)) {
                dropped.push(Dropped {
                    piece: piece.place,
                    why: DropReason::Repeated,
                });
            } else if !covered && !bare {
                insert_new(&mut doubts, Uncertain::NotSaid);
                not_said.push(NotSaid {
                    piece: piece.place,
                    why: Why::NotComposed,
                });
            }
        }
        let units = 1 + pieces.len().saturating_sub(cover.covered.len().max(1));
        let senses = lexicon.senses(entry, msa);
        for (at, sense) in senses.iter().enumerate() {
            let way = Way {
                text: sense.gloss.clone(),
                source: Source::Entry,
                senses: vec![sense.id.clone()],
                marks: Marks {
                    analysis,
                    uncertain: doubts.clone(),
                    not_said: not_said.clone(),
                    dropped: dropped.clone(),
                },
            };
            rank(ways, (units, entry.to_string(), at, analysis), way);
        }
        if !senses.is_empty() {
            return;
        }
    }
    literal(lexicon, word, doubts, analysis, ways);
}

/// One row per sense of the first stem; a doubled affix is said once and its repeat listed in `dropped`.
fn literal(
    lexicon: &Lexicon,
    word: &Word,
    mut doubts: Vec<Uncertain>,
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
    let senses_of = |piece: &Piece| -> Vec<Option<&Sense>> {
        if piece.gloss.is_some() {
            return vec![None];
        }
        let entry = lexicon.entry_of(&piece.entry, &piece.msa);
        let senses = lexicon.senses(entry, Some(&piece.msa));
        if senses.is_empty() {
            vec![None]
        } else {
            senses.into_iter().map(Some).collect()
        }
    };
    let repeated: Vec<usize> = word.repeats().map(|i| word.pieces[i].place).collect();
    let head_entry = lexicon.entry_of(&order[head].entry, &order[head].msa);
    for (at, head_sense) in senses_of(order[head]).into_iter().enumerate() {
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
                senses_of(piece)[0]
            };
            if let Some(sense) = sense.filter(|s| !senses.contains(&s.id)) {
                senses.push(sense.id.clone());
            }
            match piece.gloss.as_deref().or(sense.map(|s| s.gloss.as_str())) {
                Some(gloss) => texts.push(gloss.replace(' ', ".")),
                None => {
                    texts.push("?".to_string());
                    not_said.push(NotSaid {
                        piece: piece.place,
                        why: Why::NoGloss,
                    });
                }
            }
        }
        let way = Way {
            text: texts.join("-"),
            source: Source::Literal,
            senses,
            marks: Marks {
                analysis,
                uncertain: doubts.clone(),
                not_said,
                dropped,
            },
        };
        rank(
            ways,
            (order.len(), head_entry.to_string(), at, analysis),
            way,
        );
    }
}
