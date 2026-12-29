//! ADR 0034's matching: the longest entry from the stem outward, then again with its result.

use std::collections::BTreeSet;

use crate::lexicon::{Component, Lexicon};
use crate::{Kind, Piece, Position};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    Before,
    After,
}

/// The derivational affixes of one stem on one side that are one affix, nearest the stem first.
struct Run {
    stem: usize,
    side: Side,
    pieces: Vec<usize>,
}

/// One way the lexicon's entries cover a word.
#[derive(Debug, Clone)]
pub(crate) struct Cover<'a> {
    /// The complex form that is now the stem, when one matched.
    pub entry: Option<&'a str>,
    pub covered: BTreeSet<usize>,
    /// Covered repeats of an affix that no entry names.
    pub dropped: BTreeSet<usize>,
    pub tie: bool,
    /// One entry covers derivational affixes on both sides of the stem.
    pub spans_both_sides: bool,
}

/// The pieces one entry adds to a cover, with the repeats among them that it does not name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Added {
    taken: BTreeSet<usize>,
    dropped: BTreeSet<usize>,
}

impl Added {
    fn named(&self) -> usize {
        self.taken.len() - self.dropped.len()
    }
}

/// The word's pieces, with each derivational affix given to the stem it attaches to.
pub(crate) struct Word<'a> {
    pub pieces: &'a [Piece],
    entries: Vec<&'a str>,
    /// In order of stem, side and distance from the stem.
    runs: Vec<Run>,
    /// A derivational affix whose stem cannot be told.
    unplaced: bool,
}

impl<'a> Word<'a> {
    pub(crate) fn new(lexicon: &'a Lexicon, pieces: &'a [Piece]) -> Self {
        let entries = pieces
            .iter()
            .map(|p| lexicon.entry_of(&p.entry, &p.msa))
            .collect();
        let stems = || (0..pieces.len()).filter(|&i| pieces[i].kind == Kind::Stem);
        let mut placed = Vec::new();
        let mut unplaced = false;
        for (i, piece) in pieces.iter().enumerate() {
            if piece.kind != Kind::Derivational {
                continue;
            }
            let left = stems()
                .filter(|&s| pieces[s].place < piece.place)
                .max_by_key(|&s| pieces[s].place);
            let right = stems()
                .filter(|&s| pieces[s].place > piece.place)
                .min_by_key(|&s| pieces[s].place);
            let owner = match (left, right, piece.position) {
                (Some(stem), None, _) | (Some(stem), Some(_), Some(Position::Suffix)) => {
                    Some((stem, Side::After))
                }
                (None, Some(stem), _) | (Some(_), Some(stem), Some(Position::Prefix)) => {
                    Some((stem, Side::Before))
                }
                _ => None,
            };
            match owner {
                Some((stem, side)) => placed.push((stem, side, i)),
                None => unplaced = true,
            }
        }
        placed.sort_by_key(|&(stem, side, i)| {
            let distance = pieces[i].place.abs_diff(pieces[stem].place);
            (pieces[stem].place, side, distance)
        });
        let mut runs: Vec<Run> = Vec::new();
        for (stem, side, i) in placed {
            let repeats = |run: &Run| {
                let inner = run.pieces.last().map(|&p| &pieces[p]);
                run.stem == stem
                    && run.side == side
                    && inner.is_some_and(|p| {
                        p.msa == pieces[i].msa && p.place.abs_diff(pieces[i].place) == 1
                    })
            };
            match runs.last_mut() {
                Some(run) if repeats(run) => run.pieces.push(i),
                _ => runs.push(Run {
                    stem,
                    side,
                    pieces: vec![i],
                }),
            }
        }
        Word {
            pieces,
            entries,
            runs,
            unplaced,
        }
    }

    /// The pieces that repeat the affix just inside them, which count for nothing more.
    pub(crate) fn repeats(&self) -> impl Iterator<Item = usize> + '_ {
        self.runs
            .iter()
            .flat_map(|run| run.pieces.iter().skip(1).copied())
    }

    /// Whether the order of the derivations is in doubt under `cover`.
    pub(crate) fn order_in_doubt(&self, cover: &Cover) -> bool {
        let all = |_: &Run| true;
        self.unplaced || (self.on_both_sides(all) && !cover.spans_both_sides)
    }

    /// Affixes on both sides of one stem, or outside the first and the last stem of a compound.
    fn on_both_sides(&self, counts: impl Fn(&Run) -> bool) -> bool {
        let runs: Vec<&Run> = self.runs.iter().filter(|r| counts(r)).collect();
        let places = || {
            self.pieces
                .iter()
                .filter(|p| p.kind == Kind::Stem)
                .map(|p| p.place)
        };
        let outer = |side, end: Option<usize>| {
            runs.iter()
                .any(|r| r.side == side && Some(self.pieces[r.stem].place) == end)
        };
        (outer(Side::Before, places().min()) && outer(Side::After, places().max()))
            || runs
                .iter()
                .any(|a| runs.iter().any(|b| a.stem == b.stem && a.side != b.side))
    }

    fn is(&self, piece: usize, component: &Component) -> bool {
        self.entries[piece] == component.entry
            && component
                .msa
                .as_deref()
                .is_none_or(|msa| msa == self.pieces[piece].msa)
    }

    /// What `components` add to `cover`, or `None` when the entry does not match.
    fn added(&self, components: &[Component], cover: &Cover) -> Option<Added> {
        let mut added = Added {
            taken: BTreeSet::new(),
            dropped: BTreeSet::new(),
        };
        // Stems first, so that an affix is taken only from a stem the entry names.
        let mut affixes = Vec::new();
        let mut core = cover.entry;
        let mut last_stem = None;
        for (at, component) in components.iter().enumerate() {
            if core == Some(component.entry.as_str()) {
                core = None;
                continue;
            }
            let stem = (0..self.pieces.len()).find(|&i| {
                self.pieces[i].kind == Kind::Stem
                    && !cover.covered.contains(&i)
                    && last_stem.is_none_or(|last| i > last)
                    && self.is(i, component)
            });
            match stem {
                Some(i) => {
                    added.taken.insert(i);
                    last_stem = Some(i);
                }
                None => affixes.push(at),
            }
        }
        let mut used_runs: BTreeSet<usize> = BTreeSet::new();
        let mut inflected = false;
        let mut named_up_to = 0;
        for at in affixes {
            if at < named_up_to {
                continue;
            }
            let component = &components[at];
            let free = |i: usize| !cover.covered.contains(&i) && !added.taken.contains(&i);
            let held = |i: usize| !free(i);
            let run = self.runs.iter().enumerate().find(|(r, run)| {
                !used_runs.contains(r)
                    && free(run.pieces[0])
                    && held(run.stem)
                    && self.is(run.pieces[0], component)
            });
            if let Some((r, run)) = run {
                // An entry lists its affixes in the order applied, which on one side is outward from the stem.
                let applied_later = |&u: &usize| {
                    u > r && self.runs[u].stem == run.stem && self.runs[u].side == run.side
                };
                if used_runs.iter().any(applied_later) {
                    return None;
                }
                let listed = components[at..]
                    .iter()
                    .take_while(|c| *c == component)
                    .count();
                if listed > run.pieces.len() {
                    return None;
                }
                named_up_to = at + listed;
                used_runs.insert(r);
                added.taken.extend(run.pieces.iter().copied());
                added.dropped.extend(run.pieces[listed..].iter().copied());
                continue;
            }
            let inflection = (0..self.pieces.len()).find(|&i| {
                self.pieces[i].kind == Kind::Inflectional && free(i) && self.is(i, component)
            });
            added.taken.insert(inflection?);
            inflected = true;
        }
        let needs_core = cover.entry.is_some() && core.is_some();
        let has_stem = cover.entry.is_some() || last_stem.is_some();
        // A link to a lone stem adds nothing to it, and must not stand in its place.
        let adds = cover.entry.is_some() && !added.taken.is_empty() || added.named() >= 2;
        let matches = !needs_core
            && has_stem
            && adds
            && !self.passes_over(&added, &used_runs, inflected, cover);
        matches.then_some(added)
    }

    /// Whether a match would leave out a derivation that applies before something it covers.
    fn passes_over(
        &self,
        added: &Added,
        used_runs: &BTreeSet<usize>,
        inflected: bool,
        cover: &Cover,
    ) -> bool {
        let left = |i: usize| !cover.covered.contains(&i) && !added.taken.contains(&i);
        let inner_run = used_runs.iter().any(|&r| {
            let outer = &self.runs[r];
            self.runs[..r].iter().enumerate().any(|(inner, run)| {
                run.stem == outer.stem
                    && run.side == outer.side
                    && !used_runs.contains(&inner)
                    && !cover.covered.contains(&run.pieces[0])
            })
        });
        let stems = || {
            (0..self.pieces.len())
                .filter(|&i| self.pieces[i].kind == Kind::Stem && !left(i))
                .map(|i| self.pieces[i].place)
        };
        let (first, last) = (stems().min(), stems().max());
        // Inflection applies after every derivation, and a compound after those between its stems.
        let derivation = (0..self.pieces.len()).any(|i| {
            let place = Some(self.pieces[i].place);
            self.pieces[i].kind == Kind::Derivational
                && left(i)
                && (inflected || (first < place && place < last))
        });
        inner_run || derivation
    }

    fn sides(&self, pieces: &BTreeSet<usize>) -> bool {
        self.on_both_sides(|run| pieces.contains(&run.pieces[0]))
    }
}

/// Every cover of the word; more than one only when entries tie.
pub(crate) fn covers<'a>(lexicon: &'a Lexicon, word: &Word<'a>) -> Vec<Cover<'a>> {
    let start = Cover {
        entry: None,
        covered: BTreeSet::new(),
        dropped: BTreeSet::new(),
        tie: false,
        spans_both_sides: false,
    };
    let mut done = Vec::new();
    let mut open = vec![start];
    // The same cover reached by two routes is followed once.
    let mut seen = BTreeSet::new();
    // Each step covers at least one more piece, so this ends.
    while let Some(cover) = open.pop() {
        let stems: Vec<&str> = match cover.entry {
            Some(entry) => vec![entry],
            None => (0..word.pieces.len())
                .filter(|&i| word.pieces[i].kind == Kind::Stem)
                .map(|i| word.entries[i])
                .collect(),
        };
        let candidates: BTreeSet<usize> = stems
            .iter()
            .flat_map(|s| lexicon.forms_containing(s).iter().copied())
            .collect();
        let found: BTreeSet<(&str, Added)> = candidates
            .into_iter()
            .filter_map(|f| {
                let form = &lexicon.forms[f];
                Some((form.entry.as_str(), word.added(&form.components, &cover)?))
            })
            .collect();
        let Some(longest) = found.iter().map(|(_, added)| added.named()).max() else {
            done.push(cover);
            continue;
        };
        let best: Vec<_> = found
            .iter()
            .filter(|(_, added)| added.named() == longest)
            .collect();
        for (entry, added) in best.iter().rev() {
            let tie = cover.tie
                || best
                    .iter()
                    .any(|(other, its)| other != entry && its.taken == added.taken);
            let spans = cover.spans_both_sides || word.sides(&added.taken);
            let covered: BTreeSet<usize> = cover.covered.union(&added.taken).copied().collect();
            let dropped: BTreeSet<usize> = cover.dropped.union(&added.dropped).copied().collect();
            if seen.insert((*entry, covered.clone(), dropped.clone(), tie, spans)) {
                open.push(Cover {
                    entry: Some(entry),
                    covered,
                    dropped,
                    tie,
                    spans_both_sides: spans,
                });
            }
        }
    }
    done
}
