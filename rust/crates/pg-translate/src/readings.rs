//! The readings of a word: the two sources of slice 1, one row per text, best first.

use std::collections::BTreeSet;

use crate::lexicon::{Lexicon, Sense};
use crate::matching::{covers, Cover, Word};
use crate::{Kind, Piece};

/// The most rows one word gets.
pub const MAX_READINGS: usize = 32;

/// Where a reading's text comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A lexicon entry's sense: a complex form over its parts, or the one stem of the word.
    Entry,
    /// The pieces' glosses joined by hyphens.
    Literal,
}

/// Why a reading's text is in doubt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Uncertain {
    Literal,
    NotSaid,
    Tie,
    AffixOrder,
    IrregularForm,
}

/// Why a piece is not in the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    /// No entry covers it, and nothing composes it yet.
    NotComposed,
    /// The same affix twice in a row counts once.
    Repeat,
    NoGloss,
}

/// A piece the text does not say, named by its place in the word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct NotSaid {
    pub piece: usize,
    pub why: Why,
}

/// One row: a text and where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub text: String,
    pub source: Source,
    pub analyses: Vec<usize>,
    pub senses: Vec<String>,
    pub uncertain: Vec<Uncertain>,
    pub not_said: Vec<NotSaid>,
}

/// The rows of one word.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Translation {
    pub readings: Vec<Reading>,
    pub truncated: bool,
}

/// Fewest units left, then entry order, sense order and the order of the analyses.
type Rank = (usize, String, usize, usize);

/// The readings of one word, given the pieces of each of its analyses.
pub fn translate(lexicon: &Lexicon, analyses: &[Vec<Piece>]) -> Translation {
    let mut rows: Vec<(Rank, Reading)> = Vec::new();
    for (analysis, pieces) in analyses.iter().enumerate() {
        let word = Word::new(lexicon, pieces);
        for cover in covers(lexicon, &word) {
            read(lexicon, &word, &cover, analysis, &mut rows);
        }
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let mut readings: Vec<Reading> = Vec::new();
    for (_, row) in rows {
        match readings.iter_mut().find(|r| r.text == row.text) {
            Some(same) => merge(same, row),
            None => readings.push(row),
        }
    }
    let truncated = readings.len() > MAX_READINGS;
    readings.truncate(MAX_READINGS);
    Translation {
        readings,
        truncated,
    }
}

/// A text is in doubt only when every way to it is.
fn merge(row: &mut Reading, other: Reading) {
    fn union<T: Ord + Copy>(into: &mut Vec<T>, from: &[T]) {
        let all: BTreeSet<T> = into.iter().chain(from).copied().collect();
        *into = all.into_iter().collect();
    }
    if other.uncertain.is_empty() {
        row.uncertain.clear();
    } else if !row.uncertain.is_empty() {
        union(&mut row.uncertain, &other.uncertain);
    }
    union(&mut row.not_said, &other.not_said);
    for analysis in other.analyses {
        if !row.analyses.contains(&analysis) {
            row.analyses.push(analysis);
        }
    }
    row.analyses.sort_unstable();
    for sense in other.senses {
        if !row.senses.contains(&sense) {
            row.senses.push(sense);
        }
    }
}

fn read(
    lexicon: &Lexicon,
    word: &Word,
    cover: &Cover,
    analysis: usize,
    rows: &mut Vec<(Rank, Reading)>,
) {
    let pieces = word.pieces;
    let mut doubts = BTreeSet::new();
    if cover.tie {
        doubts.insert(Uncertain::Tie);
    }
    if word.has_derivations_on_both_sides() && !cover.spans_both_sides {
        doubts.insert(Uncertain::AffixOrder);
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
        let repeats: BTreeSet<usize> = word.repeats().collect();
        let mut not_said = Vec::new();
        for (i, piece) in pieces.iter().enumerate() {
            let covered = cover.covered.contains(&i);
            if covered && piece.infl_type.is_some() {
                doubts.insert(Uncertain::IrregularForm);
            }
            let why = if repeats.contains(&i) {
                Why::Repeat
            } else if covered || bare {
                continue;
            } else {
                doubts.insert(Uncertain::NotSaid);
                Why::NotComposed
            };
            not_said.push(NotSaid {
                piece: piece.place,
                why,
            });
        }
        let units = 1 + pieces.len().saturating_sub(cover.covered.len().max(1));
        let senses = lexicon.senses(entry, msa);
        for (at, sense) in senses.iter().enumerate() {
            rows.push((
                (units, entry.to_string(), at, analysis),
                Reading {
                    text: sense.gloss.clone(),
                    source: Source::Entry,
                    analyses: vec![analysis],
                    senses: vec![sense.id.clone()],
                    uncertain: doubts.iter().copied().collect(),
                    not_said: not_said.clone(),
                },
            ));
        }
        if !senses.is_empty() {
            return;
        }
    }
    literal(lexicon, word, doubts, analysis, rows);
}

/// One row per sense of the first stem; every other piece takes its first sense.
fn literal(
    lexicon: &Lexicon,
    word: &Word,
    mut doubts: BTreeSet<Uncertain>,
    analysis: usize,
    rows: &mut Vec<(Rank, Reading)>,
) {
    doubts.insert(Uncertain::Literal);
    let mut order: Vec<&Piece> = word.pieces.iter().collect();
    order.sort_by_key(|p| p.place);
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
    let head_entry = lexicon.entry_of(&order[head].entry, &order[head].msa);
    for (at, head_sense) in senses_of(order[head]).into_iter().enumerate() {
        let (mut texts, mut senses, mut not_said) = (Vec::new(), Vec::new(), Vec::new());
        for (i, piece) in order.iter().enumerate() {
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
        rows.push((
            (order.len(), head_entry.to_string(), at, analysis),
            Reading {
                text: texts.join("-"),
                source: Source::Literal,
                analyses: vec![analysis],
                senses,
                uncertain: doubts.iter().copied().collect(),
                not_said,
            },
        ));
    }
}
